//! Keeps the state of every download and does what the table in [`crate::transition`] says. No other code changes a state.
use crate::{
    admission,
    control::{ControlError, Desired, Event, Events, Failure, Snapshot, State, Stop},
    resume::Mark,
    source::Probe,
    transition::{Effect, Goal, Next, Signal, next},
};
use async_trait::async_trait;
use std::{
    collections::HashMap,
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex as Lock, PoisonError},
};
use tokio::sync::{Mutex, watch};
use tracing::{debug, warn};

type Task = Pin<Box<dyn Future<Output = ()> + Send>>;

/// Where downloads are kept. The store behind it writes the download, its mark and the events in one transaction.
#[async_trait]
pub trait Keep: Send + Sync {
    /// Stores the download, its mark and the events of the same step all together or not at all.
    async fn save(
        &self,
        download: &Snapshot,
        mark: Option<&Mark>,
        events: &[Event],
    ) -> Result<(), Failure>;
}

/// What the supervisor needs from the transfer side: it asks the source, runs the workers and gives the file its place.
#[async_trait]
pub trait Work: Send + Sync {
    /// Asks the source for name, size and version.
    async fn probe(&self, download: &Snapshot) -> Result<Probe, Failure>;
    /// Runs the workers and returns when they have all ended. They report through `report`; the last one says `Drained`.
    async fn load(
        &self,
        download: &Snapshot,
        probe: Probe,
        mark: Option<Mark>,
        stop: Stop,
        report: Report,
    );
    /// Bytes that are safe on the disk now, and the mark that says so. Asked at every `Checkpoint`.
    async fn progress(&self, download: &Snapshot) -> Option<(u64, Mark)>;
    /// Gives the complete file its final name.
    async fn publish(&self, download: &Snapshot) -> Result<(), Failure>;
}

/// How an attempt tells the supervisor what happened. A signal of an older attempt is dropped.
#[derive(Clone)]
pub struct Report {
    inner: Arc<Inner>,
    id: String,
    attempt: u32,
}
impl Report {
    /// Sends a signal of this attempt.
    pub async fn signal(&self, signal: Signal) {
        self.inner
            .clone()
            .signal(self.id.clone(), self.attempt, signal, None)
            .await;
    }
}

struct Entry {
    snapshot: Snapshot,
    goal: Option<Goal>,
    mark: Option<Mark>,
    attempt: u32,
    probe: Probe,
    stop: watch::Sender<bool>,
}

struct Inner {
    keep: Arc<dyn Keep>,
    work: Arc<dyn Work>,
    events: Events,
    downloads: Lock<HashMap<String, Arc<Mutex<Entry>>>>,
    /// `true`: a queued download waits until the caller sends `Turn`; `false`: it has its turn at once.
    by_caller: bool,
}

/// One download at a time is handled: the signals of the same download wait for each other, those of others do not.
pub struct Supervisor {
    inner: Arc<Inner>,
}

impl Supervisor {
    /// A supervisor without downloads.
    pub fn new(keep: Arc<dyn Keep>, work: Arc<dyn Work>, events: Events) -> Self {
        Self::made(keep, work, events, false)
    }

    /// A supervisor that never starts a queued download by itself: the caller decides, for example
    /// by the limits of the queues, and sends `Turn` to the ones that may start.
    pub fn by_caller(keep: Arc<dyn Keep>, work: Arc<dyn Work>, events: Events) -> Self {
        Self::made(keep, work, events, true)
    }

    fn made(keep: Arc<dyn Keep>, work: Arc<dyn Work>, events: Events, by_caller: bool) -> Self {
        Self {
            inner: Arc::new(Inner {
                keep,
                work,
                events,
                downloads: Lock::default(),
                by_caller,
            }),
        }
    }

    /// Takes a new or stored download under control. A queued one gets the signal `Turn` at once, unless the supervisor is made [`Supervisor::by_caller`].
    /// A stored download that was running has no workers any more, so it is queued again.
    pub async fn adopt(&self, snapshot: Snapshot, mark: Option<Mark>) {
        let id = snapshot.id.clone();
        let entry = Entry::new(snapshot, mark);
        let queued = entry.snapshot.state == State::Queued;
        self.inner
            .downloads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id.clone(), Arc::new(Mutex::new(entry)));
        if queued && !self.inner.by_caller {
            self.signal(&id, 0, Signal::Turn).await;
        }
    }

    /// Sends a signal. A signal of a worker with an older attempt number and a signal for an unknown id are ignored.
    pub async fn signal(&self, id: &str, attempt: u32, signal: Signal) {
        self.inner
            .clone()
            .signal(id.to_owned(), attempt, signal, None)
            .await;
    }

    /// Makes a download urgent: the others of its queue that run or wait are paused and get
    /// `paused_by` set to it, then it starts at once, whatever the limits of the queue say. When it
    /// completes or fails, exactly those that it paused start again; what the user paused stays.
    ///
    /// # Errors
    /// `NotFound` for an unknown id; `Denied` with `download.completed` when it is complete.
    pub async fn urgent(&self, id: &str) -> Result<(), ControlError> {
        let all = self.inner.snapshots().await;
        let urgent = all
            .iter()
            .find(|s| s.id == id)
            .ok_or(ControlError::NotFound)?;
        if urgent.state == State::Completed {
            return Err(ControlError::Denied {
                code: "download.completed".into(),
            });
        }
        let queue = admission::queue_of(urgent);
        let same: Vec<Snapshot> = all
            .iter()
            .filter(|s| admission::queue_of(s) == queue)
            .cloned()
            .collect();
        for other in admission::to_pause(id, &same) {
            let by = Some(id.to_owned());
            self.inner.clone().signal(other, 0, Signal::Stop, by).await;
        }
        self.signal(id, 0, Signal::Start).await;
        self.signal(id, 0, Signal::Turn).await;
        Ok(())
    }

    /// Takes a download out of the control: its workers are told to stop and later signals of it
    /// are ignored. Gives back what the supervisor knew, so the caller can take it back with
    /// [`Supervisor::adopt`] when the removal fails; `None` for an unknown id. The downloads it
    /// paused stay paused until [`Supervisor::release`].
    pub async fn forget(&self, id: &str) -> Option<(Snapshot, Option<Mark>)> {
        let entry = self.inner.entry(id)?;
        let entry = entry.lock().await;
        entry.stop.send_replace(true);
        self.inner
            .downloads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(id);
        Some((entry.snapshot.clone(), entry.mark.clone()))
    }

    /// Starts again the downloads that the urgent download `id` paused, and no other: what the
    /// user paused has no `paused_by` and stays paused. Used when `id` is gone without having
    /// completed or failed.
    pub async fn release(&self, id: &str) {
        self.inner.wake(id).await;
    }

    /// The state of a download that is under control.
    pub async fn state(&self, id: &str) -> Option<State> {
        let entry = self.inner.entry(id)?;
        let entry = entry.lock().await;
        Some(entry.snapshot.state)
    }
}

impl Entry {
    fn new(mut snapshot: Snapshot, mark: Option<Mark>) -> Self {
        if snapshot.state == State::Running {
            snapshot.state = State::Queued;
        }
        Self {
            snapshot,
            goal: None,
            mark,
            attempt: 0,
            probe: empty_probe(),
            stop: watch::channel(false).0,
        }
    }
}

fn empty_probe() -> Probe {
    Probe {
        items: vec![],
        resumable: false,
    }
}

/// An effect that did not happen: `None` when the store refused, a failure signal when the file could not be given its place.
type Undone = Option<Signal>;

impl Inner {
    fn entry(&self, id: &str) -> Option<Arc<Mutex<Entry>>> {
        let downloads = self
            .downloads
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        downloads.get(id).cloned()
    }

    /// `by` is the urgent download that sends a `Stop`; `None` for a user or any other sender.
    fn signal(
        self: Arc<Self>,
        id: String,
        attempt: u32,
        signal: Signal,
        by: Option<String>,
    ) -> Task {
        Box::pin(async move {
            let Some(entry) = self.entry(&id) else {
                debug!(%id, signal = signal.name(), "ignored: unknown download");
                return;
            };
            let ended = self.step(&entry, attempt, signal, by).await;
            if ended {
                self.wake(&id).await;
            }
        })
    }

    /// Handles a signal and what follows from it. `true` when the download has just ended
    /// (completed or failed) by it.
    async fn step(
        self: &Arc<Self>,
        entry: &Mutex<Entry>,
        attempt: u32,
        signal: Signal,
        by: Option<String>,
    ) -> bool {
        let mut entry = entry.lock().await;
        let before = entry.snapshot.state;
        let (marked, revision) = (entry.snapshot.paused_by.clone(), entry.snapshot.revision);
        let mut pending = Some(signal);
        while let Some(signal) = pending.take() {
            who_paused(&mut entry, &signal, by.as_ref());
            pending = self.apply(&mut entry, attempt, signal).await;
        }
        if entry.snapshot.paused_by != marked && entry.snapshot.revision == revision {
            self.keep_mark(&mut entry, marked).await;
        }
        let after = entry.snapshot.state;
        before != after && matches!(after, State::Completed | State::Failed)
    }

    /// `paused_by` changed without a step that saves, so it is saved by itself and told, like any
    /// change. When the store refuses, the old value comes back.
    async fn keep_mark(&self, e: &mut Entry, old: Option<String>) {
        e.snapshot.revision += 1;
        let told = Event::Changed {
            id: e.snapshot.id.clone(),
            revision: e.snapshot.revision,
        };
        let saved = self
            .keep
            .save(&e.snapshot, e.mark.as_ref(), std::slice::from_ref(&told))
            .await;
        if let Err(failure) = saved {
            warn!(id = %e.snapshot.id, code = %failure.code, "not saved, the mark is undone");
            e.snapshot.revision -= 1;
            e.snapshot.paused_by = old;
            return;
        }
        let _ = self.events.0.send(told);
    }

    /// Snapshots of every download that is under control.
    async fn snapshots(&self) -> Vec<Snapshot> {
        let entries: Vec<_> = self
            .downloads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .cloned()
            .collect();
        let mut all = Vec::with_capacity(entries.len());
        for entry in entries {
            all.push(entry.lock().await.snapshot.clone());
        }
        all
    }

    /// Starts again the downloads that the urgent download `ended` paused.
    async fn wake(self: &Arc<Self>, ended: &str) {
        let all = self.snapshots().await;
        for id in admission::to_wake(ended, &all) {
            self.clone().signal(id, 0, Signal::Start, None).await;
        }
    }

    /// Returns a signal that follows from this one.
    async fn apply(
        self: &Arc<Self>,
        e: &mut Entry,
        attempt: u32,
        signal: Signal,
    ) -> Option<Signal> {
        if older(e, attempt, &signal) {
            return None;
        }
        let verdict = next(
            e.snapshot.state,
            e.snapshot.desired,
            e.goal.as_ref(),
            &signal,
        );
        match verdict {
            Next::Ignore => ignored(e, &signal),
            Next::Refuse(code) => refused(e, &signal, code),
            Next::To {
                state,
                goal,
                effects,
            } => self.enter(e, signal, (state, goal), effects).await,
        }
    }

    async fn enter(
        self: &Arc<Self>,
        e: &mut Entry,
        signal: Signal,
        (state, goal): (State, Option<Goal>),
        effects: Vec<Effect>,
    ) -> Option<Signal> {
        let backup = (e.snapshot.clone(), e.goal.clone(), e.attempt);
        e.snapshot.hold = hold_after(&e.snapshot.hold, &signal, e.goal.as_ref(), state);
        e.snapshot.failure = failure_after(&signal);
        if effects.contains(&Effect::Save)
            && !matches!(signal, Signal::Checkpoint | Signal::Probed(_))
        {
            e.snapshot.revision += 1;
        }
        self.learn(e, signal).await;
        e.snapshot.state = state;
        e.goal = goal;
        let Err(undone) = self.run(e, &effects).await else {
            // A download that is queued has its turn at once, unless the caller gives the turns.
            return (state == State::Queued && !self.by_caller).then_some(Signal::Turn);
        };
        (e.snapshot, e.goal, e.attempt) = backup;
        undone
    }

    /// What the signal itself changes besides the state.
    async fn learn(&self, e: &mut Entry, signal: Signal) {
        match signal {
            Signal::Start => e.snapshot.desired = Desired::Running,
            Signal::Stop => e.snapshot.desired = Desired::Paused,
            Signal::Turn => e.attempt += 1,
            Signal::Probed(probe) => keep_probe(e, probe),
            Signal::Checkpoint => self.pull(e).await,
            _ => {}
        }
    }

    async fn pull(&self, e: &mut Entry) {
        if let Some((done, mark)) = self.work.progress(&e.snapshot).await {
            e.snapshot.done = done;
            e.mark = Some(mark);
        }
    }

    /// Does the effects in the order of the table. The events are delivered after they are stored.
    async fn run(self: &Arc<Self>, e: &mut Entry, effects: &[Effect]) -> Result<(), Undone> {
        let told: Vec<Event> = effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::Tell(event) => Some(stamp(event, &e.snapshot)),
                _ => None,
            })
            .collect();
        for effect in effects {
            self.effect(e, effect, &told).await?;
        }
        for event in told {
            let _ = self.events.0.send(event);
        }
        Ok(())
    }

    async fn effect(
        self: &Arc<Self>,
        e: &mut Entry,
        effect: &Effect,
        told: &[Event],
    ) -> Result<(), Undone> {
        match effect {
            Effect::Probe => self.probe(e),
            Effect::OpenWorkers => self.open(e),
            Effect::StopWorkers => {
                e.stop.send_replace(true);
            }
            Effect::Save => self.save(e, told).await?,
            Effect::Publish => self.publish(e).await?,
            Effect::Tell(_) => {}
        }
        Ok(())
    }

    async fn save(&self, e: &Entry, told: &[Event]) -> Result<(), Undone> {
        let saved = self.keep.save(&e.snapshot, e.mark.as_ref(), told).await;
        saved.map_err(|failure| {
            warn!(id = %e.snapshot.id, code = %failure.code, "not saved, the step is undone");
            None
        })
    }

    async fn publish(&self, e: &Entry) -> Result<(), Undone> {
        let published = self.work.publish(&e.snapshot).await;
        published.map_err(|failure| Some(Signal::Failed(failure)))
    }

    fn report(self: &Arc<Self>, e: &Entry) -> Report {
        Report {
            inner: self.clone(),
            id: e.snapshot.id.clone(),
            attempt: e.attempt,
        }
    }

    fn probe(self: &Arc<Self>, e: &Entry) {
        let (report, work, download) = (self.report(e), self.work.clone(), e.snapshot.clone());
        guard(
            report.clone(),
            Box::pin(async move {
                let answer = match work.probe(&download).await {
                    Ok(probe) => Signal::Probed(probe),
                    Err(failure) => Signal::Failed(failure),
                };
                report.signal(answer).await;
            }),
        );
    }

    fn open(self: &Arc<Self>, e: &mut Entry) {
        let (stop, wait) = watch::channel(false);
        e.stop = stop;
        let probe = std::mem::replace(&mut e.probe, empty_probe());
        let (report, work) = (self.report(e), self.work.clone());
        let (download, mark) = (e.snapshot.clone(), e.mark.clone());
        guard(
            report.clone(),
            Box::pin(async move {
                work.load(&download, probe, mark, Stop(wait), report).await;
            }),
        );
    }
}

/// Runs a task of an attempt. When it panics, only this download fails, with the code `source.crashed`.
fn guard(report: Report, task: Task) {
    tokio::spawn(async move {
        if tokio::spawn(task).await.is_err() {
            report
                .signal(Signal::Failed(Failure::new("source.crashed")))
                .await;
        }
    });
}

/// Who decided that a download stops or starts. A start or a stop of the user takes the mark of an
/// urgent download away; the stop of an urgent one puts it on a download that runs or waits.
fn who_paused(e: &mut Entry, signal: &Signal, by: Option<&String>) {
    match (signal, by) {
        (Signal::Start, _) | (Signal::Stop, None) => e.snapshot.paused_by = None,
        (Signal::Stop, Some(urgent))
            if matches!(e.snapshot.state, State::Running | State::Queued) =>
        {
            e.snapshot.paused_by = Some(urgent.clone());
        }
        _ => {}
    }
}

/// The probe waits for the workers; the size it found is the size of the download, so the list can show it.
fn keep_probe(e: &mut Entry, probe: Probe) {
    let found = probe.items.first().and_then(|item| item.size);
    e.snapshot.size = found.or(e.snapshot.size);
    e.probe = probe;
}

/// A signal of a worker that belongs to an older attempt is dropped.
fn older(e: &Entry, attempt: u32, signal: &Signal) -> bool {
    let older = signal.from_worker() && attempt != e.attempt;
    if older {
        debug!(id = %e.snapshot.id, signal = signal.name(), "ignored: older attempt");
    }
    older
}

fn refused(e: &Entry, signal: &Signal, code: &str) -> Option<Signal> {
    debug!(id = %e.snapshot.id, signal = signal.name(), code, "refused");
    None
}

/// A probe that comes back while a goal is set finds no workers to wait for, so they have ended already.
fn ignored(e: &Entry, signal: &Signal) -> Option<Signal> {
    debug!(id = %e.snapshot.id, signal = signal.name(), "ignored");
    let no_workers = matches!(signal, Signal::Probed(_)) && e.snapshot.state == State::Running;
    no_workers.then_some(Signal::Drained)
}

/// The reason of a hold lives as long as the download is held.
fn hold_after(
    old: &Option<Failure>,
    signal: &Signal,
    goal: Option<&Goal>,
    new: State,
) -> Option<Failure> {
    match (new, signal, goal) {
        (State::Held, Signal::Hold(reason), _) => Some(reason.clone()),
        (State::Held, _, Some(Goal::Hold(reason))) => Some(reason.clone()),
        (State::Held, _, _) => old.clone(),
        _ => None,
    }
}

/// The failure of a download lives as long as it is failed.
fn failure_after(signal: &Signal) -> Option<Failure> {
    match signal {
        Signal::Failed(failure) => Some(failure.clone()),
        _ => None,
    }
}

/// `next` cannot know the id and the revision, so its events hold none; this puts those of the download in.
/// Events of the other kinds are not about a step and come back unchanged.
pub fn stamp(event: &Event, d: &Snapshot) -> Event {
    match event {
        Event::Changed { .. } => Event::Changed {
            id: d.id.clone(),
            revision: d.revision,
        },
        Event::Completed { .. } => Event::Completed { id: d.id.clone() },
        Event::Failed { failure, .. } => Event::Failed {
            id: d.id.clone(),
            failure: failure.clone(),
        },
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(state: State, paused_by: Option<&str>) -> Entry {
        let snapshot = Snapshot {
            id: "dl_a".into(),
            name: "a.bin".into(),
            target: Default::default(),
            request: Default::default(),
            desired: Desired::Running,
            state,
            hold: None,
            paused_by: paused_by.map(Into::into),
            done: 0,
            size: None,
            owner: "local".into(),
            by: "user".into(),
            group: None,
            plan: Default::default(),
            failure: None,
            added_at: 0,
            revision: 1,
        };
        Entry::new(snapshot, None)
    }

    #[test]
    fn the_stop_of_an_urgent_download_marks_what_runs_or_waits() {
        let urgent = "dl_d".to_owned();
        for state in [State::Running, State::Queued] {
            let mut e = entry(state, None);
            who_paused(&mut e, &Signal::Stop, Some(&urgent));
            assert_eq!(e.snapshot.paused_by.as_deref(), Some("dl_d"));
        }
    }

    #[test]
    fn the_stop_of_an_urgent_download_marks_nothing_that_has_ended_or_is_paused() {
        let urgent = "dl_d".to_owned();
        for state in [State::Completed, State::Failed, State::Paused, State::Held] {
            let mut e = entry(state, None);
            who_paused(&mut e, &Signal::Stop, Some(&urgent));
            assert_eq!(e.snapshot.paused_by, None);
        }
    }

    #[test]
    fn a_start_or_a_stop_of_the_user_takes_the_mark_away_and_other_signals_keep_it() {
        for signal in [Signal::Start, Signal::Stop] {
            let mut e = entry(State::Paused, Some("dl_d"));
            who_paused(&mut e, &signal, None);
            assert_eq!(e.snapshot.paused_by, None);
        }
        let mut e = entry(State::Paused, Some("dl_d"));
        who_paused(&mut e, &Signal::Turn, None);
        assert_eq!(e.snapshot.paused_by.as_deref(), Some("dl_d"));
    }
}
