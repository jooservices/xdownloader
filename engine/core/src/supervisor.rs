//! Keeps the state of every download and does what the table in [`crate::transition`] says. No other code changes a state.
use crate::{
    admission,
    control::{ControlError, Desired, Event, Events, Failure, New, Snapshot, State, Stop, Target},
    files::OnExisting,
    names,
    resume::Mark,
    source::{Probe, Request, is_secret_header, merge_headers, same_headers},
    transition::{Effect, Goal, Next, Signal, next},
    worker::{MAX_CONNECTIONS_PER_FILE, MIN_CONNECTIONS_PER_FILE},
};
use async_trait::async_trait;
use std::{
    collections::{HashMap, hash_map::RandomState},
    future::Future,
    hash::BuildHasher,
    pin::Pin,
    sync::{
        Arc, Mutex as Lock, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::{
    sync::{Mutex, watch},
    task::{JoinHandle, JoinSet},
};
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
    /// Gives the complete file its final name using `rule` when a file already exists there.
    /// Defaults to [`Work::publish`] for implementations that have not wired `rule` yet.
    async fn publish_with(&self, download: &Snapshot, rule: OnExisting) -> Result<(), Failure> {
        let _ = rule;
        self.publish(download).await
    }
}

/// How an attempt tells the supervisor what happened. A signal of an older attempt is dropped.
#[derive(Clone)]
pub struct Report {
    inner: Arc<Inner>,
    id: String,
    attempt: u32,
    connection_updates: watch::Receiver<Option<u16>>,
}
impl Report {
    /// The attempt number of this download's current run.
    pub fn attempt(&self) -> u32 {
        self.attempt
    }

    /// Sends a signal of this attempt.
    pub async fn signal(&self, signal: Signal) {
        self.inner
            .clone()
            .signal(self.id.clone(), self.attempt, signal, None)
            .await;
    }

    /// Watches the requested number of connections for this download. `None` is automatic; the
    /// worker pool reads the latest value when it starts and receives changes while it runs.
    pub fn connection_updates(&self) -> watch::Receiver<Option<u16>> {
        self.connection_updates.clone()
    }
}

struct Entry {
    snapshot: Snapshot,
    goal: Option<Goal>,
    mark: Option<Mark>,
    attempt: u32,
    probe: Probe,
    stop: watch::Sender<bool>,
    connection_updates: watch::Sender<Option<u16>>,
}

struct Inner {
    keep: Arc<dyn Keep>,
    work: Arc<dyn Work>,
    events: Events,
    downloads: Lock<HashMap<String, Arc<Mutex<Entry>>>>,
    /// `true`: a queued download waits until the caller sends `Turn`; `false`: it has its turn at once.
    by_caller: bool,
    /// The tasks of the attempts (the probe and the workers of every download) that run now.
    attempts: Lock<JoinSet<()>>,
    /// Set by [`Supervisor::close`]: no step starts any more.
    closed: AtomicBool,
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
                attempts: Lock::default(),
                closed: AtomicBool::new(false),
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

    /// Ends the supervisor as a kill of the process would, and returns when nothing of it runs any
    /// more: the steps that run are finished, with their store, none starts after them, and the
    /// attempts are ended where they are. What was not stored before is not stored afterwards.
    pub async fn close(&self) {
        self.inner.closed.store(true, Ordering::SeqCst);
        let entries: Vec<_> = self
            .inner
            .downloads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .cloned()
            .collect();
        // A step holds the entry until it ends, and a step that starts later sees `closed`.
        for entry in entries {
            drop(entry.lock().await);
        }
        let mut attempts = std::mem::take(
            &mut *self
                .inner
                .attempts
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        attempts.shutdown().await;
    }

    /// Sends a signal. A signal of a worker with an older attempt number and a signal for an unknown id are ignored.
    pub async fn signal(&self, id: &str, attempt: u32, signal: Signal) {
        self.inner
            .clone()
            .signal(id.to_owned(), attempt, signal, None)
            .await;
    }

    /// Changes the requested connection count for a download. Running work receives the change
    /// through [`Report::connection_updates`]; queued or paused work uses it on its next attempt.
    /// `None` restores automatic selection.
    ///
    /// # Errors
    /// `NotFound` for an unknown id; `Denied` with `core.connections` outside 1 to 32; `Denied`
    /// with the store's failure code when the change cannot be saved.
    pub async fn resize(&self, id: &str, connections: Option<u16>) -> Result<(), ControlError> {
        let entry = self.inner.entry(id).ok_or(ControlError::NotFound)?;
        if !valid_connections(connections) {
            return Err(ControlError::Denied {
                code: "core.connections".into(),
            });
        }
        let mut entry = entry.lock().await;
        if entry.snapshot.plan.connections == connections {
            return Ok(());
        }
        let mut changed = entry.snapshot.clone();
        changed.plan.connections = connections;
        changed.revision += 1;
        let told = Event::Changed {
            id: changed.id.clone(),
            revision: changed.revision,
        };
        self.inner
            .keep
            .save(&changed, entry.mark.as_ref(), std::slice::from_ref(&told))
            .await
            .map_err(|failure| ControlError::Denied { code: failure.code })?;
        entry.snapshot = changed;
        entry.connection_updates.send_replace(connections);
        let _ = self.inner.events.0.send(told);
        Ok(())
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

    /// Merges hidden secret headers (`Cookie`, `Authorization`) from the stored request unless
    /// `headers` supplies them explicitly, then updates the headers of a held or paused download
    /// when the resulting set differs from the stored one, storing the change and emitting
    /// `Event::Changed` in one transaction.
    ///
    /// Returns `Ok(None)` when the merged header set equals the stored one (a no-op in every
    /// state: no revision bump, no save, no event), or `Ok(Some(state))` with the download's state
    /// when the headers were updated.
    ///
    /// # Errors
    /// `NotFound` for an unknown id; `Denied` with `download.completed`, `download.running`,
    /// `download.failed`, or the store failure code when the download cannot accept new headers.
    pub async fn set_headers(
        &self,
        id: &str,
        headers: Vec<(String, String)>,
    ) -> Result<Option<State>, ControlError> {
        let entry = self.inner.entry(id).ok_or(ControlError::NotFound)?;
        let mut entry = entry.lock().await;
        let merged = merge_headers(&entry.snapshot.request.headers, &headers);
        if same_headers(&entry.snapshot.request.headers, &merged) {
            return Ok(None);
        }
        let state = entry.snapshot.state;
        headers_allowed(state)?;
        let old_headers = std::mem::replace(&mut entry.snapshot.request.headers, merged);
        entry.snapshot.revision += 1;
        let told = Event::Changed {
            id: entry.snapshot.id.clone(),
            revision: entry.snapshot.revision,
        };
        let saved = self
            .inner
            .keep
            .save(
                &entry.snapshot,
                entry.mark.as_ref(),
                std::slice::from_ref(&told),
            )
            .await;
        if let Err(failure) = saved {
            warn!(id = %entry.snapshot.id, code = %failure.code, "not saved, headers undone");
            entry.snapshot.request.headers = old_headers;
            entry.snapshot.revision -= 1;
            return Err(ControlError::Denied { code: failure.code });
        }
        let _ = self.inner.events.0.send(told);
        Ok(Some(state))
    }

    /// Holds a download that has failed, for the reason, without letting it try again: the
    /// signals `Start` and `Hold` follow each other under one lock, and the `Turn` that the start
    /// would bring is dropped, so no worker gets a chance to fail the download once more before the
    /// hold. A download that has not failed (for example one that another caller held a moment
    /// ago) is left as it is, so two callers that hold the same failed download change it once.
    ///
    /// # Errors
    /// `NotFound` for an unknown id.
    pub async fn hold_failed(&self, id: &str, reason: Failure) -> Result<(), ControlError> {
        let entry = self.inner.entry(id).ok_or(ControlError::NotFound)?;
        let mut entry = entry.lock().await;
        if entry.snapshot.state != State::Failed {
            return Ok(());
        }
        who_paused(&mut entry, &Signal::Start, None);
        let _ = self.inner.apply(&mut entry, 0, Signal::Start).await;
        let _ = self.inner.apply(&mut entry, 0, Signal::Hold(reason)).await;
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

    /// Stores a new download and takes it under control.
    ///
    /// When `new.desired` is [`Desired::Paused`], it is stored as [`State::Paused`] with `done == 0`
    /// and nothing is probed or loaded until a later [`Signal::Start`]. When `new.desired` is
    /// [`Desired::Running`], it is stored as [`State::Queued`] and gets [`Signal::Turn`] at once,
    /// unless this supervisor was made [`Supervisor::by_caller`].
    ///
    /// # Errors
    /// `Denied` with the failure code of [`Keep::save`] when the download cannot be stored.
    pub async fn add(&self, new: New) -> Result<String, ControlError> {
        let snapshot = snapshot_from_new(new_id(), new);
        self.inner.store_and_adopt(snapshot).await
    }

    /// Starts a new download for the link and target of `id`, downloading to a temporary file and
    /// replacing the existing file only after completion. On failure the existing file is untouched.
    /// Returns the id of the new download.
    ///
    /// # Errors
    /// `NotFound` for an unknown id; `Denied` with the failure code of [`Keep::save`] when the new
    /// download cannot be stored.
    pub async fn again(&self, id: &str) -> Result<String, ControlError> {
        let entry = self.inner.entry(id).ok_or(ControlError::NotFound)?;
        let orig = entry.lock().await.snapshot.clone();
        let fresh = redownload_of(new_id(), orig);
        self.inner.store_and_adopt(fresh).await
    }

    /// The state of a download that is under control.
    pub async fn state(&self, id: &str) -> Option<State> {
        let entry = self.inner.entry(id)?;
        let entry = entry.lock().await;
        Some(entry.snapshot.state)
    }

    /// Current snapshot of a download that is under control.
    pub async fn snapshot(&self, id: &str) -> Option<Snapshot> {
        let entry = self.inner.entry(id)?;
        let entry = entry.lock().await;
        Some(entry.snapshot.clone())
    }

    /// Id of an existing download under control whose link has the same [`crate::dedupe::normal`]
    /// form as `link`, or `None` when none matches.
    pub async fn duplicate_of(&self, link: &str) -> Option<String> {
        let all = self.inner.snapshots().await;
        crate::dedupe::duplicate_of(link, &all)
    }
}

impl Entry {
    fn new(mut snapshot: Snapshot, mark: Option<Mark>) -> Self {
        snapshot.state = match (snapshot.state, snapshot.desired) {
            (State::Running | State::Queued, Desired::Paused) => State::Paused,
            (State::Running, Desired::Running) => State::Queued,
            (state, _) => state,
        };
        let connection_updates = watch::channel(snapshot.plan.connections).0;
        Self {
            snapshot,
            goal: None,
            mark,
            attempt: 0,
            probe: empty_probe(),
            stop: watch::channel(false).0,
            connection_updates,
        }
    }
}

fn valid_connections(connections: Option<u16>) -> bool {
    connections
        .is_none_or(|count| (MIN_CONNECTIONS_PER_FILE..=MAX_CONNECTIONS_PER_FILE).contains(&count))
}

fn headers_allowed(state: State) -> Result<(), ControlError> {
    match state {
        State::Held | State::Paused => Ok(()),
        State::Completed => Err(ControlError::Denied {
            code: "download.completed".into(),
        }),
        State::Running | State::Queued => Err(ControlError::Denied {
            code: "download.running".into(),
        }),
        State::Failed => Err(ControlError::Denied {
            code: "download.failed".into(),
        }),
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
    async fn store_and_adopt(self: &Arc<Self>, snapshot: Snapshot) -> Result<String, ControlError> {
        let id = snapshot.id.clone();
        let told = Event::Changed {
            id: id.clone(),
            revision: snapshot.revision,
        };
        self.keep
            .save(&snapshot, None, std::slice::from_ref(&told))
            .await
            .map_err(|failure| ControlError::Denied { code: failure.code })?;
        let queued = snapshot.state == State::Queued;
        self.downloads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id.clone(), Arc::new(Mutex::new(Entry::new(snapshot, None))));
        let _ = self.events.0.send(told);
        if queued && !self.by_caller {
            self.clone().signal(id.clone(), 0, Signal::Turn, None).await;
        }
        Ok(id)
    }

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
        if self.closed.load(Ordering::SeqCst) {
            return false;
        }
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
            Signal::Finished => e
                .snapshot
                .request
                .headers
                .retain(|(name, _)| !is_secret_header(name)),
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
        let rule = on_existing_of(&e.snapshot.request);
        let published = self.work.publish_with(&e.snapshot, rule).await;
        published.map_err(|failure| Some(Signal::Failed(failure)))
    }

    fn report(self: &Arc<Self>, e: &Entry) -> Report {
        Report {
            inner: self.clone(),
            id: e.snapshot.id.clone(),
            attempt: e.attempt,
            connection_updates: e.connection_updates.subscribe(),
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
/// The task ends with [`Supervisor::close`].
fn guard(report: Report, task: Task) {
    let inner = report.inner.clone();
    let mut attempts = inner
        .attempts
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    // Ended attempts are dropped here, so the set does not grow with every attempt.
    while attempts.try_join_next().is_some() {}
    attempts.spawn(async move {
        let mut task = Aborted(tokio::spawn(task));
        if (&mut task.0).await.is_err() {
            report
                .signal(Signal::Failed(Failure::new("source.crashed")))
                .await;
        }
    });
}

/// The task ends when this goes, so that ending the guard ends the task it watches.
struct Aborted(JoinHandle<()>);
impl Drop for Aborted {
    fn drop(&mut self) {
        self.0.abort();
    }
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

/// The duplicate-file rule carried in `Request::options["downloads"]["on_duplicate"]`.
/// Defaults to [`OnExisting::Ask`] when unset or unrecognised.
pub fn on_existing_of(request: &Request) -> OnExisting {
    let raw = request
        .options
        .get("downloads")
        .and_then(|value| value.get("on_duplicate"))
        .and_then(serde_json::Value::as_str);
    match raw {
        Some("rename") => OnExisting::Rename,
        Some("replace") => OnExisting::Replace,
        Some("skip") => OnExisting::Skip,
        _ => OnExisting::Ask,
    }
}

fn with_replace(request: &mut Request) {
    let mut map = match request.options.remove("downloads") {
        Some(serde_json::Value::Object(map)) => map,
        _ => serde_json::Map::new(),
    };
    map.insert(
        "on_duplicate".to_owned(),
        serde_json::Value::String("replace".into()),
    );
    request
        .options
        .insert("downloads".to_owned(), serde_json::Value::Object(map));
}

fn link_name(link: &str) -> &str {
    let clean = &link[..link.find(['?', '#']).unwrap_or(link.len())];
    let path = match clean.find("://") {
        Some(scheme) => {
            let after = &clean[scheme + 3..];
            after.find('/').map_or("", |slash| &after[slash + 1..])
        }
        None => clean,
    };
    path.rfind('/').map_or(path, |slash| &path[slash + 1..])
}

fn name_for(target: &Target, link: &str) -> String {
    let raw = target.name.as_deref().unwrap_or_else(|| link_name(link));
    names::legal(raw, names::System::Windows)
}

fn now_ms() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |t| i64::try_from(t.as_millis()).unwrap_or(i64::MAX))
}

/// 26 Crockford-base32 characters after `dl_`: millisecond timestamp followed by mixed entropy.
fn new_id() -> String {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let time = u64::try_from(now_ms()).unwrap_or_default();
    let mix = |salt: u64| RandomState::new().hash_one((time, seq, salt));
    let (hi, lo) = (mix(0), mix(1) ^ seq);
    let letter = |bits: u64| char::from(ALPHABET[(bits & 31) as usize]);
    let stamp = (0..10).rev().map(|n| letter(time >> (5 * n)));
    let body = (0..16).map(|n| {
        let word = if n < 8 { hi } else { lo };
        letter(word >> (5 * (n % 8)))
    });
    format!("dl_{}", stamp.chain(body).collect::<String>())
}

fn snapshot_from_new(id: String, new: New) -> Snapshot {
    let state = match new.desired {
        Desired::Running => State::Queued,
        Desired::Paused => State::Paused,
    };
    let name = name_for(&new.target, &new.request.link);
    Snapshot {
        id,
        name,
        target: new.target,
        request: new.request,
        desired: new.desired,
        state,
        hold: None,
        paused_by: None,
        done: 0,
        size: None,
        owner: new.owner,
        by: new.by,
        group: new.group,
        plan: new.plan,
        failure: None,
        added_at: now_ms(),
        revision: 1,
    }
}

fn redownload_of(id: String, orig: Snapshot) -> Snapshot {
    let mut request = orig.request;
    with_replace(&mut request);
    let mut target = orig.target;
    if target.name.is_none() {
        target.name = Some(orig.name.clone());
    }
    Snapshot {
        id,
        name: orig.name,
        target,
        request,
        desired: Desired::Running,
        state: State::Queued,
        hold: None,
        paused_by: None,
        done: 0,
        size: None,
        owner: orig.owner,
        by: orig.by,
        group: orig.group,
        plan: orig.plan,
        failure: None,
        added_at: now_ms(),
        revision: 1,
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

    #[test]
    fn on_existing_reads_all_rules_and_defaults_to_ask() {
        let mut req = Request::default();
        assert_eq!(on_existing_of(&req), OnExisting::Ask);
        for (raw, expected) in [
            ("ask", OnExisting::Ask),
            ("rename", OnExisting::Rename),
            ("replace", OnExisting::Replace),
            ("skip", OnExisting::Skip),
            ("unknown", OnExisting::Ask),
        ] {
            req.options.insert(
                "downloads".into(),
                serde_json::json!({ "on_duplicate": raw }),
            );
            assert_eq!(on_existing_of(&req), expected);
        }
    }

    #[test]
    fn with_replace_sets_replace_and_keeps_other_download_options() {
        let mut fresh = Request::default();
        with_replace(&mut fresh);
        assert_eq!(on_existing_of(&fresh), OnExisting::Replace);

        let mut non_object = Request::default();
        non_object
            .options
            .insert("downloads".into(), serde_json::json!("bad"));
        with_replace(&mut non_object);
        assert_eq!(on_existing_of(&non_object), OnExisting::Replace);

        let mut existing = Request::default();
        existing
            .options
            .insert("downloads".into(), serde_json::json!({ "mirrors": ["m"] }));
        with_replace(&mut existing);
        assert_eq!(on_existing_of(&existing), OnExisting::Replace);
        assert_eq!(
            existing.options["downloads"]["mirrors"],
            serde_json::json!(["m"])
        );
    }

    #[test]
    fn name_for_handles_explicit_names_and_all_link_shapes() {
        let explicit = Target {
            name: Some("mine.bin".into()),
            ..Target::default()
        };
        assert_eq!(name_for(&explicit, "https://a.test/other.bin"), "mine.bin");
        let empty = Target::default();
        assert_eq!(
            name_for(&empty, "https://a.test/dir/file.zip?x=1#y"),
            "file.zip"
        );
        assert_eq!(name_for(&empty, "https://a.test"), "download");
        assert_eq!(name_for(&empty, "https://a.test/"), "download");
        assert_eq!(name_for(&empty, "plain.bin"), "plain.bin");
        assert_eq!(name_for(&empty, "sub/plain.bin"), "plain.bin");
    }

    #[test]
    fn new_id_has_dl_prefix_26_base32_chars_and_is_unique() {
        let (a, b) = (new_id(), new_id());
        assert!(a.starts_with("dl_"), "{a}");
        assert_eq!(a.len(), 29, "{a}");
        assert!(a[3..].bytes().all(|c| c.is_ascii_alphanumeric()));
        assert_ne!(a, b);
    }
}
