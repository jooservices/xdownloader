//! AC2 and AC3 of XDWL-99, and the rest of what the supervisor does with the table.

use async_trait::async_trait;
use bytes::Bytes;
use futures_core::Stream;
use std::{
    collections::HashMap,
    ops::Range,
    pin::Pin,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    task::{Context, Poll},
    time::Duration,
};
use tokio::sync::{Semaphore, broadcast};
use tracing_subscriber::fmt::MakeWriter;
use xd_core::control::{
    ControlError, Desired, Event, Events, Failure, New, Plan, Snapshot, State, Stop, Target,
};
use xd_core::files::OnExisting;
use xd_core::lane::{Endpoint, Lane, LaneError, Stream as Connection};
use xd_core::resume::{Mark, SavedPiece};
use xd_core::source::{Item, Opened, Probe, RangedSource, Request, SourceError};
use xd_core::supervisor::{Keep, Report, Supervisor, Work, on_existing_of, stamp};
use xd_core::transition::Signal;

/// What the engine wrote to its log; the debug lines of the supervisor end here.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);
impl std::io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl<'a> MakeWriter<'a> for Log {
    type Writer = Log;
    fn make_writer(&'a self) -> Log {
        self.clone()
    }
}
impl Log {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}
static LOG: OnceLock<Log> = OnceLock::new();

fn log() -> &'static Log {
    LOG.get_or_init(|| {
        let log = Log::default();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::DEBUG)
            .with_ansi(false)
            .with_writer(log.clone())
            .finish();
        tracing::subscriber::set_global_default(subscriber).expect("one subscriber");
        log
    })
}

struct Saved {
    download: Snapshot,
    mark: Option<Mark>,
    events: Vec<Event>,
}

struct Store {
    saved: Mutex<Vec<Saved>>,
    refuse: AtomicBool,
    /// A save waits for a permit of `release` when this is set, and tells with `entered` that it does.
    gate: AtomicBool,
    entered: Semaphore,
    release: Semaphore,
}
impl Default for Store {
    fn default() -> Self {
        Self {
            saved: Mutex::default(),
            refuse: AtomicBool::default(),
            gate: AtomicBool::default(),
            entered: Semaphore::new(0),
            release: Semaphore::new(0),
        }
    }
}
impl Store {
    fn last(&self) -> Snapshot {
        let saved = self.saved.lock().unwrap();
        saved.last().expect("something was saved").download.clone()
    }
    fn states(&self) -> Vec<State> {
        let saved = self.saved.lock().unwrap();
        saved.iter().map(|s| s.download.state).collect()
    }
    fn count(&self) -> usize {
        self.saved.lock().unwrap().len()
    }
}
#[async_trait]
impl Keep for Store {
    async fn save(
        &self,
        download: &Snapshot,
        mark: Option<&Mark>,
        events: &[Event],
    ) -> Result<(), Failure> {
        if self.refuse.load(Ordering::SeqCst) {
            return Err(Failure::new("store.full"));
        }
        if self.gate.load(Ordering::SeqCst) {
            self.entered.add_permits(1);
            self.release.acquire().await.unwrap().forget();
        }
        self.saved.lock().unwrap().push(Saved {
            download: download.clone(),
            mark: mark.cloned(),
            events: events.to_vec(),
        });
        Ok(())
    }
}

struct Way;
#[async_trait]
impl Lane for Way {
    fn id(&self) -> &str {
        "way"
    }
    async fn lookup(&self, _: &str) -> Result<Option<Vec<std::net::IpAddr>>, LaneError> {
        Ok(None)
    }
    async fn connect(&self, _: &Endpoint) -> Result<Box<dyn Connection>, LaneError> {
        Err(LaneError::Unreachable)
    }
}

struct Nothing;
impl Stream for Nothing {
    type Item = Result<Bytes, SourceError>;
    fn poll_next(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Poll::Ready(None)
    }
}

struct Works;
#[async_trait]
impl RangedSource for Works {
    async fn open(
        &self,
        _: &Request,
        _: &Item,
        _: Range<u64>,
        _: &dyn Lane,
    ) -> Result<Opened, SourceError> {
        Ok(Opened {
            stream: Box::pin(Nothing),
            start: 0,
            size: Some(0),
            validator: None,
        })
    }
}

struct Panics;
#[async_trait]
impl RangedSource for Panics {
    async fn open(
        &self,
        _: &Request,
        _: &Item,
        _: Range<u64>,
        _: &dyn Lane,
    ) -> Result<Opened, SourceError> {
        panic!("the source is broken")
    }
}

/// Counts a worker while it exists, also when its future is dropped.
struct Alive<'a>(&'a AtomicU32);
impl<'a> Alive<'a> {
    fn start(count: &'a AtomicU32) -> Self {
        count.fetch_add(1, Ordering::SeqCst);
        Self(count)
    }
}
impl Drop for Alive<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The transfer side. What a download does depends on its link.
struct Lab {
    sources: HashMap<&'static str, Arc<dyn RangedSource>>,
    /// One permit when a probe has started.
    probing: Semaphore,
    /// A probe of `slow-probe` waits for a permit.
    probe_gate: Semaphore,
    /// One permit for every start of workers.
    loaded: Semaphore,
    /// A worker waits for a permit before it ends.
    worker_gate: Semaphore,
    last_bytes: AtomicU32,
    /// The workers that run now.
    alive: AtomicU32,
    published: Mutex<Vec<String>>,
    publish_fails: AtomicBool,
    progress: Mutex<Option<(u64, Mark)>>,
    connection_updates: Mutex<Option<tokio::sync::watch::Receiver<Option<u16>>>>,
}

impl Lab {
    fn new() -> Self {
        Self {
            sources: HashMap::new(),
            probing: Semaphore::new(0),
            probe_gate: Semaphore::new(0),
            loaded: Semaphore::new(0),
            worker_gate: Semaphore::new(0),
            last_bytes: AtomicU32::new(0),
            alive: AtomicU32::new(0),
            published: Mutex::new(vec![]),
            publish_fails: AtomicBool::new(false),
            progress: Mutex::new(None),
            connection_updates: Mutex::new(None),
        }
    }

    async fn probe_of(&self, link: &str) -> Result<Probe, Failure> {
        match link {
            "probe-fails" => return Err(Failure::new("source.missing")),
            "probe-panics" => panic!("the probe is broken"),
            "slow-probe" => {
                self.probing.add_permits(1);
                self.probe_gate.acquire().await.unwrap().forget();
            }
            _ => {}
        }
        let item = Item {
            name: "f.bin".into(),
            size: Some(8),
            validator: None,
            modified: None,
            content_type: None,
            digests: vec![],
            mirrors: vec![],
        };
        Ok(Probe {
            items: vec![item],
            resumable: true,
        })
    }

    async fn worker(&self, mut stop: Stop) {
        let _alive = Alive::start(&self.alive);
        stop.wait().await;
        self.worker_gate.acquire().await.unwrap().forget();
        self.last_bytes.fetch_add(1, Ordering::SeqCst);
    }

    async fn two_workers(&self, stop: Stop, report: Report) {
        tokio::join!(self.worker(stop.clone()), self.worker(stop));
        report.signal(Signal::Drained).await;
    }

    async fn through(&self, source: &dyn RangedSource, probe: Probe, download: &Snapshot) -> bool {
        let item = &probe.items[0];
        source
            .open(&download.request, item, 0..8, &Way)
            .await
            .is_ok()
    }
}

#[async_trait]
impl Work for Lab {
    async fn probe(&self, download: &Snapshot) -> Result<Probe, Failure> {
        self.probe_of(&download.request.link).await
    }

    async fn load(
        &self,
        download: &Snapshot,
        probe: Probe,
        _: Option<Mark>,
        stop: Stop,
        report: Report,
    ) {
        *self.connection_updates.lock().unwrap() = Some(report.connection_updates());
        self.loaded.add_permits(1);
        let link = download.request.link.as_str();
        if let Some(source) = self.sources.get(link) {
            if self.through(source.as_ref(), probe, download).await {
                report.signal(Signal::Finished).await;
            }
            return;
        }
        match link {
            "two-workers" => self.two_workers(stop, report).await,
            "plain" | "publish-fails" => report.signal(Signal::Finished).await,
            _ => {}
        }
    }

    async fn progress(&self, _: &Snapshot) -> Option<(u64, Mark)> {
        self.progress.lock().unwrap().clone()
    }

    async fn publish(&self, download: &Snapshot) -> Result<(), Failure> {
        if self.publish_fails.load(Ordering::SeqCst) {
            return Err(Failure::new("file.exists"));
        }
        self.published.lock().unwrap().push(download.id.clone());
        Ok(())
    }
}

struct Rig {
    supervisor: Supervisor,
    store: Arc<Store>,
    lab: Arc<Lab>,
    events: broadcast::Receiver<Event>,
}

fn rig() -> Rig {
    rig_with(Lab::new())
}

fn rig_with(lab: Lab) -> Rig {
    rig_made(lab, Supervisor::new)
}

fn rig_made(lab: Lab, make: fn(Arc<dyn Keep>, Arc<dyn Work>, Events) -> Supervisor) -> Rig {
    log();
    let (tx, events) = broadcast::channel(64);
    let (store, lab) = (Arc::new(Store::default()), Arc::new(lab));
    Rig {
        supervisor: make(store.clone(), lab.clone(), Events(tx)),
        store,
        lab,
        events,
    }
}

fn download(id: &str, state: State, link: &str) -> Snapshot {
    Snapshot {
        id: id.into(),
        name: "f.bin".into(),
        target: Target::default(),
        request: Request {
            link: link.into(),
            ..Request::default()
        },
        desired: if state == State::Paused {
            Desired::Paused
        } else {
            Desired::Running
        },
        state,
        hold: None,
        paused_by: None,
        done: 0,
        size: None,
        owner: "local".into(),
        by: "user".into(),
        group: None,
        plan: Plan::default(),
        failure: None,
        added_at: 0,
        revision: 1,
    }
}

fn mark(done: u64) -> Mark {
    Mark {
        version: 1,
        validator: None,
        size: Some(8),
        modified: None,
        pieces: vec![SavedPiece {
            start: 0,
            end: done,
            done,
        }],
    }
}

impl Rig {
    async fn reaches(&self, id: &str, state: State) {
        // The wait ends with the state itself: no clock decides.
        while self.supervisor.state(id).await != Some(state) {
            tokio::task::yield_now().await;
        }
    }

    async fn event(&mut self) -> Event {
        self.events.recv().await.expect("the channel is open")
    }

    async fn runs(&self, workers: u32) {
        let permit = self.lab.loaded.acquire_many(workers).await;
        permit.unwrap().forget();
    }

    async fn adopt(&self, id: &str, state: State, link: &str) {
        self.supervisor.adopt(download(id, state, link), None).await;
    }
}

#[tokio::test]
async fn ac2_a_stop_ends_in_paused_only_after_the_workers_saved_their_last_byte() {
    let mut rig = rig();
    rig.adopt("dl_a", State::Queued, "two-workers").await;
    rig.runs(1).await;
    assert!(matches!(rig.event().await, Event::Changed { .. }));

    rig.supervisor.signal("dl_a", 0, Signal::Stop).await;
    assert_eq!(rig.supervisor.state("dl_a").await, Some(State::Running));
    assert_eq!(rig.lab.last_bytes.load(Ordering::SeqCst), 0);

    rig.lab.worker_gate.add_permits(1);
    tokio::task::yield_now().await;
    assert_eq!(rig.supervisor.state("dl_a").await, Some(State::Running));

    rig.lab.worker_gate.add_permits(1);
    rig.reaches("dl_a", State::Paused).await;
    assert_eq!(rig.lab.last_bytes.load(Ordering::SeqCst), 2);
    let last = rig.store.last();
    assert_eq!(last.state, State::Paused);
    assert_eq!(last.desired, Desired::Paused);
    assert!(matches!(rig.event().await, Event::Changed { .. }));
}

#[tokio::test]
async fn ac3_a_source_that_panics_fails_its_download_and_the_other_one_completes() {
    let mut lab = Lab::new();
    lab.sources.insert("source:a", Arc::new(Panics));
    lab.sources.insert("source:b", Arc::new(Works));
    let mut rig = rig_with(lab);
    rig.adopt("dl_a", State::Queued, "source:a").await;
    rig.adopt("dl_b", State::Queued, "source:b").await;

    rig.reaches("dl_a", State::Failed).await;
    rig.reaches("dl_b", State::Completed).await;
    let saved = rig.store.saved.lock().unwrap();
    let failed = saved
        .iter()
        .find(|s| s.download.id == "dl_a" && s.download.state == State::Failed)
        .expect("the failure is saved");
    assert_eq!(
        failed.download.failure,
        Some(Failure::new("source.crashed"))
    );
    assert_eq!(
        failed.events,
        [Event::Failed {
            id: "dl_a".into(),
            failure: Failure::new("source.crashed")
        }]
    );
    drop(saved);
    assert_eq!(rig.lab.published.lock().unwrap().as_slice(), ["dl_b"]);
    let mut told = vec![];
    while let Ok(event) = rig.events.try_recv() {
        told.push(event);
    }
    assert!(told.contains(&Event::Completed { id: "dl_b".into() }));
}

#[tokio::test]
async fn a_download_goes_from_queued_to_completed_with_a_revision_and_an_event_for_each_step() {
    let mut rig = rig();
    rig.adopt("dl_a", State::Queued, "plain").await;
    rig.reaches("dl_a", State::Completed).await;

    assert_eq!(
        rig.store.states(),
        [State::Running, State::Running, State::Completed]
    );
    assert_eq!(rig.store.last().revision, 3);
    assert_eq!(rig.lab.published.lock().unwrap().as_slice(), ["dl_a"]);
    assert_eq!(
        rig.event().await,
        Event::Changed {
            id: "dl_a".into(),
            revision: 2
        }
    );
    assert_eq!(rig.event().await, Event::Completed { id: "dl_a".into() });
}

#[tokio::test]
async fn a_completed_download_forgets_its_request_headers() {
    let rig = rig();
    let mut item = download("dl_a", State::Queued, "plain");
    item.request.headers = vec![
        ("Cookie".into(), "session-secret".into()),
        ("Authorization".into(), "Bearer secret".into()),
        ("User-Agent".into(), "Browser/1".into()),
    ];
    rig.supervisor.adopt(item, None).await;
    rig.reaches("dl_a", State::Completed).await;

    assert_eq!(
        rig.store.last().request.headers,
        [("User-Agent".into(), "Browser/1".into())]
    );
}

#[tokio::test]
async fn a_signal_of_an_older_attempt_is_dropped() {
    let rig = rig();
    rig.adopt("dl_a", State::Queued, "two-workers").await;
    rig.runs(1).await;

    rig.supervisor.signal("dl_a", 99, Signal::Finished).await;
    assert_eq!(rig.supervisor.state("dl_a").await, Some(State::Running));
    rig.supervisor.signal("dl_a", 1, Signal::Finished).await;
    assert_eq!(rig.supervisor.state("dl_a").await, Some(State::Completed));
}

/// AC1: reducing the requested count updates the running worker pool without ending the download.
#[tokio::test]
async fn ac1_resize_changes_the_running_download_and_keeps_the_other_workers_running() {
    let rig = rig();
    let mut initial = download("dl_a", State::Queued, "two-workers");
    initial.plan.connections = Some(8);
    rig.supervisor.adopt(initial, None).await;
    rig.runs(1).await;
    let mut updates = rig.lab.connection_updates.lock().unwrap().clone().unwrap();

    assert_eq!(
        rig.supervisor
            .snapshot("dl_a")
            .await
            .unwrap()
            .plan
            .connections,
        Some(8)
    );
    rig.supervisor.resize("dl_a", Some(4)).await.unwrap();

    assert_eq!(
        rig.supervisor
            .snapshot("dl_a")
            .await
            .unwrap()
            .plan
            .connections,
        Some(4)
    );
    updates.changed().await.unwrap();
    assert_eq!(*updates.borrow_and_update(), Some(4));
    assert_eq!(rig.supervisor.state("dl_a").await, Some(State::Running));
}

/// AC1: counts outside the accepted range are denied with the stable core.connections code.
#[tokio::test]
async fn ac1_resize_outside_one_to_thirty_two_is_denied_with_core_connections() {
    let rig = rig();
    rig.adopt("dl_a", State::Queued, "two-workers").await;
    rig.runs(1).await;

    for connections in [Some(0), Some(33)] {
        assert_eq!(
            rig.supervisor.resize("dl_a", connections).await,
            Err(ControlError::Denied {
                code: "core.connections".into()
            })
        );
    }

    assert_eq!(
        rig.supervisor
            .snapshot("dl_a")
            .await
            .unwrap()
            .plan
            .connections,
        None
    );
}

#[tokio::test]
async fn resize_can_restore_automatic_selection() {
    let rig = rig();
    let mut initial = download("dl_a", State::Queued, "two-workers");
    initial.plan.connections = Some(4);
    rig.supervisor.adopt(initial, None).await;
    rig.runs(1).await;
    let mut updates = rig.lab.connection_updates.lock().unwrap().clone().unwrap();

    rig.supervisor.resize("dl_a", None).await.unwrap();

    updates.changed().await.unwrap();
    assert_eq!(*updates.borrow_and_update(), None);
    assert_eq!(
        rig.supervisor
            .snapshot("dl_a")
            .await
            .unwrap()
            .plan
            .connections,
        None
    );
}

#[tokio::test]
async fn a_refused_save_does_not_publish_a_connection_change() {
    let rig = rig();
    rig.adopt("dl_a", State::Queued, "two-workers").await;
    rig.runs(1).await;
    let updates = rig.lab.connection_updates.lock().unwrap().clone().unwrap();
    rig.store.refuse.store(true, Ordering::SeqCst);

    assert_eq!(
        rig.supervisor.resize("dl_a", Some(4)).await,
        Err(ControlError::Denied {
            code: "store.full".into()
        })
    );

    assert_eq!(
        rig.supervisor
            .snapshot("dl_a")
            .await
            .unwrap()
            .plan
            .connections,
        None
    );
    assert!(!updates.has_changed().unwrap());
}

#[tokio::test]
async fn a_restart_gives_the_next_attempt_a_new_number() {
    let rig = rig();
    rig.adopt("dl_a", State::Queued, "two-workers").await;
    rig.runs(1).await;
    rig.supervisor.signal("dl_a", 0, Signal::Stop).await;
    rig.supervisor.signal("dl_a", 0, Signal::Start).await;
    rig.lab.worker_gate.add_permits(2);

    rig.runs(1).await;
    rig.supervisor.signal("dl_a", 1, Signal::Finished).await;
    assert_eq!(rig.supervisor.state("dl_a").await, Some(State::Running));
    rig.supervisor.signal("dl_a", 2, Signal::Finished).await;
    assert_eq!(rig.supervisor.state("dl_a").await, Some(State::Completed));
}

#[tokio::test]
async fn a_hold_ends_in_held_with_its_reason_until_it_is_cleared() {
    let rig = rig();
    rig.adopt("dl_a", State::Queued, "two-workers").await;
    rig.runs(1).await;
    let battery = Failure::new("battery.low");
    rig.supervisor
        .signal("dl_a", 0, Signal::Hold(battery.clone()))
        .await;
    rig.lab.worker_gate.add_permits(2);
    rig.reaches("dl_a", State::Held).await;
    assert_eq!(rig.store.last().hold, Some(battery));

    let vpn = Failure::new("vpn.down");
    rig.supervisor
        .signal("dl_a", 0, Signal::Hold(vpn.clone()))
        .await;
    assert_eq!(rig.store.last().hold, Some(vpn.clone()));
    rig.supervisor.signal("dl_a", 0, Signal::Start).await;
    assert_eq!(rig.store.last().hold, Some(vpn));

    rig.supervisor.signal("dl_a", 0, Signal::Clear).await;
    rig.runs(1).await;
    assert_eq!(rig.supervisor.state("dl_a").await, Some(State::Running));
    assert_eq!(rig.store.last().hold, None);
}

#[tokio::test]
async fn a_hold_that_is_cleared_before_the_workers_end_restarts_the_download() {
    let rig = rig();
    rig.adopt("dl_a", State::Queued, "two-workers").await;
    rig.runs(1).await;
    rig.supervisor
        .signal("dl_a", 0, Signal::Hold(Failure::new("quota.used")))
        .await;
    rig.supervisor.signal("dl_a", 0, Signal::Clear).await;
    rig.lab.worker_gate.add_permits(2);

    rig.runs(1).await;
    assert_eq!(rig.supervisor.state("dl_a").await, Some(State::Running));
}

#[tokio::test]
async fn a_stop_during_the_probe_ends_in_paused_when_the_answer_comes() {
    let rig = rig();
    rig.adopt("dl_a", State::Queued, "slow-probe").await;
    rig.lab.probing.acquire().await.unwrap().forget();
    rig.supervisor.signal("dl_a", 0, Signal::Stop).await;
    assert_eq!(rig.supervisor.state("dl_a").await, Some(State::Running));

    rig.lab.probe_gate.add_permits(1);
    rig.reaches("dl_a", State::Paused).await;
    assert_eq!(rig.lab.loaded.available_permits(), 0);
}

#[tokio::test]
async fn a_checkpoint_saves_what_is_on_the_disk() {
    let rig = rig();
    rig.adopt("dl_a", State::Queued, "two-workers").await;
    rig.runs(1).await;
    *rig.lab.progress.lock().unwrap() = Some((5, mark(5)));
    rig.supervisor.signal("dl_a", 1, Signal::Checkpoint).await;

    let (done, saved_mark) = {
        let saved = rig.store.saved.lock().unwrap();
        let last = saved.last().unwrap();
        (last.download.done, last.mark.clone())
    };
    assert_eq!((done, saved_mark), (5, Some(mark(5))));
    assert_eq!(rig.store.last().revision, 2);

    *rig.lab.progress.lock().unwrap() = None;
    rig.supervisor.signal("dl_a", 1, Signal::Checkpoint).await;
    assert_eq!(rig.store.last().done, 5);
}

#[tokio::test]
async fn a_failure_ends_the_download_and_a_start_tries_it_again() {
    let mut rig = rig();
    rig.adopt("dl_a", State::Queued, "two-workers").await;
    rig.runs(1).await;
    let failure = Failure::new("disk.full").with("free", 3);
    rig.supervisor
        .signal("dl_a", 1, Signal::Failed(failure.clone()))
        .await;
    assert_eq!(rig.supervisor.state("dl_a").await, Some(State::Failed));
    assert_eq!(rig.store.last().failure, Some(failure));

    rig.supervisor.signal("dl_a", 0, Signal::Start).await;
    rig.runs(1).await;
    assert_eq!(rig.supervisor.state("dl_a").await, Some(State::Running));
    assert_eq!(rig.store.last().failure, None);
    assert!(matches!(rig.event().await, Event::Changed { .. }));
}

// XDWL-537: a failed download is held in one step; the start that brings it back must not get
// a turn (a worker that fails it again) before the hold, and a second caller changes nothing.
#[tokio::test]
async fn a_failed_download_is_held_in_one_step_and_a_second_hold_changes_nothing() {
    let rig = rig();
    rig.adopt("dl_a", State::Queued, "two-workers").await;
    rig.runs(1).await;
    rig.supervisor
        .signal("dl_a", 1, Signal::Failed(Failure::new("source.refused")))
        .await;
    assert_eq!(rig.supervisor.state("dl_a").await, Some(State::Failed));

    let why = Failure::new("source.human_check");
    assert_eq!(
        rig.supervisor.hold_failed("dl_a", why.clone()).await,
        Ok(())
    );
    let held = rig.store.last();
    assert_eq!(held.state, State::Held);
    assert_eq!(held.hold, Some(why.clone()));
    assert_eq!(held.desired, Desired::Running);
    assert_eq!(held.failure, None);
    assert_eq!(rig.store.states().last(), Some(&State::Held));
    assert_eq!(rig.lab.loaded.available_permits(), 0, "no new attempt");

    let saves = rig.store.count();
    assert_eq!(rig.supervisor.hold_failed("dl_a", why).await, Ok(()));
    assert_eq!(rig.store.count(), saves);
    assert_eq!(rig.store.last().revision, held.revision);

    let other = rig
        .supervisor
        .hold_failed("dl_none", Failure::new("x"))
        .await;
    assert_eq!(other, Err(ControlError::NotFound));
}

// XDWL-537, the cause: with two plain signals the start is followed by its turn, so the new
// attempt is running before the hold comes and the hold only orders it to stop.
#[tokio::test]
async fn a_start_and_a_hold_after_it_do_not_hold_a_failed_download_at_once() {
    let rig = rig();
    rig.adopt("dl_a", State::Queued, "two-workers").await;
    rig.runs(1).await;
    rig.supervisor
        .signal("dl_a", 1, Signal::Failed(Failure::new("source.refused")))
        .await;

    rig.supervisor.signal("dl_a", 0, Signal::Start).await;
    rig.runs(1).await;
    let why = Failure::new("source.human_check");
    rig.supervisor.signal("dl_a", 0, Signal::Hold(why)).await;
    assert_eq!(rig.supervisor.state("dl_a").await, Some(State::Running));
}

#[tokio::test]
async fn a_download_that_has_not_failed_is_left_alone_by_a_hold_of_the_failed() {
    let rig = rig();
    rig.adopt("dl_a", State::Queued, "two-workers").await;
    rig.runs(1).await;
    let before = rig.store.count();
    let held = rig.supervisor.hold_failed("dl_a", Failure::new("x")).await;
    assert_eq!(held, Ok(()));
    assert_eq!(rig.supervisor.state("dl_a").await, Some(State::Running));
    assert_eq!(rig.store.count(), before);
}

#[tokio::test]
async fn a_probe_that_fails_or_panics_fails_the_download_with_a_code() {
    let rig = rig();
    rig.adopt("dl_a", State::Queued, "probe-fails").await;
    rig.reaches("dl_a", State::Failed).await;
    assert_eq!(
        rig.store.last().failure,
        Some(Failure::new("source.missing"))
    );

    rig.adopt("dl_b", State::Queued, "probe-panics").await;
    rig.reaches("dl_b", State::Failed).await;
    assert_eq!(
        rig.store.last().failure,
        Some(Failure::new("source.crashed"))
    );
}

#[tokio::test]
async fn a_file_that_cannot_be_published_fails_the_download() {
    let rig = rig();
    rig.lab.publish_fails.store(true, Ordering::SeqCst);
    rig.adopt("dl_a", State::Queued, "publish-fails").await;
    rig.reaches("dl_a", State::Failed).await;

    assert_eq!(rig.store.last().failure, Some(Failure::new("file.exists")));
    assert!(rig.lab.published.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_step_that_cannot_be_saved_is_undone_and_uses_no_network() {
    let mut rig = rig();
    rig.store.refuse.store(true, Ordering::SeqCst);
    rig.adopt("dl_a", State::Queued, "plain").await;
    assert_eq!(rig.supervisor.state("dl_a").await, Some(State::Queued));
    assert_eq!(rig.lab.probing.available_permits(), 0);
    assert_eq!(rig.lab.loaded.available_permits(), 0);
    assert!(rig.events.try_recv().is_err());

    rig.store.refuse.store(false, Ordering::SeqCst);
    rig.supervisor.signal("dl_a", 0, Signal::Turn).await;
    rig.reaches("dl_a", State::Completed).await;
}

#[tokio::test]
async fn a_download_that_was_running_when_the_engine_ended_is_queued_again() {
    let rig = rig();
    rig.supervisor
        .adopt(download("dl_a", State::Running, "plain"), Some(mark(4)))
        .await;
    rig.reaches("dl_a", State::Completed).await;
}

#[tokio::test]
async fn a_paused_download_waits_for_a_start_and_then_has_its_turn_at_once() {
    let rig = rig();
    rig.adopt("dl_a", State::Paused, "plain").await;
    assert_eq!(rig.supervisor.state("dl_a").await, Some(State::Paused));
    assert_eq!(rig.store.count(), 0);

    rig.supervisor.signal("dl_a", 0, Signal::Start).await;
    rig.reaches("dl_a", State::Completed).await;
    assert_eq!(rig.store.states()[0], State::Queued);
}

#[tokio::test]
async fn a_completed_download_refuses_a_start_and_changes_nothing() {
    let rig = rig();
    rig.adopt("dl_a", State::Queued, "plain").await;
    rig.reaches("dl_a", State::Completed).await;
    let saves = rig.store.count();

    rig.supervisor.signal("dl_a", 0, Signal::Start).await;
    assert_eq!(rig.supervisor.state("dl_a").await, Some(State::Completed));
    assert_eq!(rig.store.count(), saves);
}

#[tokio::test]
async fn the_size_the_probe_found_is_stored_with_the_download() {
    let rig = rig();
    rig.adopt("dl_a", State::Queued, "plain").await;
    rig.reaches("dl_a", State::Completed).await;

    assert_eq!(rig.store.last().size, Some(8));
}

#[tokio::test]
async fn a_probe_without_a_size_leaves_the_size_unknown() {
    let rig = rig();
    rig.adopt("dl_a", State::Running, "plain").await;
    let probe = Probe {
        items: vec![],
        resumable: false,
    };
    rig.supervisor
        .signal("dl_a", 0, Signal::Probed(probe))
        .await;

    assert_eq!(rig.store.last().size, None);
}

#[tokio::test]
async fn late_signals_of_an_ended_attempt_and_unknown_ids_change_nothing() {
    let rig = rig();
    rig.adopt("dl_a", State::Held, "plain").await;
    let probe = Probe {
        items: vec![],
        resumable: false,
    };
    rig.supervisor
        .signal("dl_a", 0, Signal::Probed(probe))
        .await;
    rig.supervisor.signal("dl_a", 0, Signal::Drained).await;
    rig.supervisor.signal("dl_none", 0, Signal::Start).await;

    assert_eq!(rig.supervisor.state("dl_a").await, Some(State::Held));
    assert_eq!(rig.supervisor.state("dl_none").await, None);
    assert_eq!(rig.store.count(), 0);
}

#[tokio::test]
async fn what_is_ignored_or_refused_is_written_as_a_debug_line_without_private_data() {
    let rig = rig();
    let mut secret = download("dl_log", State::Completed, "https://x.test/f?token=SECRET");
    secret.name = "private-name.pdf".into();
    rig.supervisor.adopt(secret, None).await;
    rig.supervisor.signal("dl_log", 0, Signal::Start).await;
    rig.supervisor.signal("dl_log", 0, Signal::Stop).await;
    rig.supervisor.signal("dl_log", 7, Signal::Drained).await;
    rig.supervisor.signal("dl_log_none", 0, Signal::Stop).await;

    let text = log().text();
    for line in [
        "refused",
        "download.completed",
        "ignored: older attempt",
        "ignored: unknown download",
        "dl_log_none",
    ] {
        assert!(text.contains(line), "{line} is not in the log:\n{text}");
    }
    assert!(text.contains("signal=\"Stop\""), "{text}");
    assert!(
        !text.contains("SECRET") && !text.contains("private-name"),
        "{text}"
    );
}

#[test]
fn an_event_of_a_step_gets_the_id_and_the_revision_and_other_events_stay() {
    let mut d = download("dl_1", State::Queued, "plain");
    d.revision = 4;
    let changed = Event::Changed {
        id: String::new(),
        revision: 0,
    };
    let completed = Event::Completed { id: String::new() };
    let failure = Failure::new("disk.full");
    let failed = Event::Failed {
        id: String::new(),
        failure: failure.clone(),
    };
    let removed = Event::Removed { id: "dl_9".into() };

    assert_eq!(
        stamp(&changed, &d),
        Event::Changed {
            id: "dl_1".into(),
            revision: 4
        }
    );
    assert_eq!(
        stamp(&completed, &d),
        Event::Completed { id: "dl_1".into() }
    );
    assert_eq!(
        stamp(&failed, &d),
        Event::Failed {
            id: "dl_1".into(),
            failure
        }
    );
    assert_eq!(stamp(&removed, &d), removed);
}

#[tokio::test]
async fn a_supervisor_by_the_caller_starts_a_queued_download_only_on_the_turn_the_caller_sends() {
    let rig = rig_made(Lab::new(), Supervisor::by_caller);
    rig.adopt("dl_a", State::Queued, "plain").await;
    rig.supervisor.signal("dl_a", 0, Signal::Stop).await;
    rig.reaches("dl_a", State::Paused).await;
    rig.supervisor.signal("dl_a", 0, Signal::Start).await;
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
    assert_eq!(rig.supervisor.state("dl_a").await, Some(State::Queued));

    rig.supervisor.signal("dl_a", 0, Signal::Turn).await;
    rig.reaches("dl_a", State::Completed).await;
}

// ---- XDWL-140: urgent downloads ----

impl Rig {
    /// The saved copies of a download, oldest first.
    fn saved_of(&self, id: &str) -> Vec<Snapshot> {
        let saved = self.store.saved.lock().unwrap();
        let of = saved.iter().filter(|s| s.download.id == id);
        of.map(|s| s.download.clone()).collect()
    }

    /// Two downloads that run, `a.bin` and `b.bin`, and `c.bin` that the user paused.
    async fn three(&self) {
        self.adopt("dl_a", State::Queued, "two-workers").await;
        self.adopt("dl_b", State::Queued, "two-workers").await;
        self.adopt("dl_c", State::Paused, "two-workers").await;
        self.runs(2).await;
        self.lab.worker_gate.add_permits(8);
    }

    /// `a.bin` and `b.bin` run again with no mark; what the user paused (`c.bin`) stays paused.
    async fn only_the_paused_by_it_run_again(&self) {
        self.runs(3).await;
        self.all_reach(State::Running, &["dl_a", "dl_b"]).await;
        assert_eq!(self.supervisor.state("dl_c").await, Some(State::Paused));
        assert!(self.saved_of("dl_c").is_empty());
        for id in ["dl_a", "dl_b"] {
            assert_eq!(self.saved_of(id).pop().unwrap().paused_by, None);
        }
    }

    async fn all_reach(&self, state: State, ids: &[&str]) {
        for id in ids {
            self.reaches(id, state).await;
        }
    }
}

#[tokio::test]
async fn ac1_the_others_pause_while_the_urgent_one_runs_and_start_again_when_it_completes() {
    let rig = rig();
    rig.three().await;
    rig.adopt("dl_d", State::Paused, "two-workers").await;

    rig.supervisor.urgent("dl_d").await.unwrap();
    rig.all_reach(State::Paused, &["dl_a", "dl_b"]).await;
    assert_eq!(rig.supervisor.state("dl_d").await, Some(State::Running));
    for id in ["dl_a", "dl_b"] {
        let last = rig.saved_of(id).pop().unwrap();
        assert_eq!(last.state, State::Paused);
        assert_eq!(last.paused_by.as_deref(), Some("dl_d"));
    }

    rig.supervisor.signal("dl_d", 1, Signal::Finished).await;
    rig.only_the_paused_by_it_run_again().await;
}

/// XDWL-140 promises that the others run again "within 2 seconds"; a busy machine cannot prove it,
/// so the duration is measured here and the behaviour is asserted by the test below.
#[tokio::test]
#[ignore = "wall-clock benchmark; run manually on a dedicated idle host"]
async fn benchmark_ac3_the_others_run_again_within_two_seconds_when_the_urgent_one_fails() {
    let rig = rig();
    rig.three().await;
    rig.adopt("dl_d", State::Paused, "probe-fails").await;

    rig.supervisor.urgent("dl_d").await.unwrap();
    rig.reaches("dl_d", State::Failed).await;
    let again = async {
        rig.runs(2).await;
        rig.all_reach(State::Running, &["dl_a", "dl_b"]).await;
    };
    tokio::time::timeout(Duration::from_secs(2), again)
        .await
        .expect("a.bin and b.bin run again");
}

#[tokio::test]
async fn ac3_the_others_run_again_when_the_urgent_one_fails() {
    let rig = rig();
    rig.three().await;
    rig.adopt("dl_d", State::Paused, "probe-fails").await;

    rig.supervisor.urgent("dl_d").await.unwrap();
    rig.reaches("dl_d", State::Failed).await;
    rig.runs(2).await;
    rig.all_reach(State::Running, &["dl_a", "dl_b"]).await;
    assert_eq!(rig.supervisor.state("dl_c").await, Some(State::Paused));
}

#[tokio::test]
async fn an_urgent_download_pauses_the_waiting_ones_of_its_queue_and_starts_at_once() {
    let rig = rig_made(Lab::new(), Supervisor::by_caller);
    rig.adopt("dl_w", State::Queued, "plain").await;
    let mut other = download("dl_o", State::Queued, "plain");
    other.plan.queue = Some("night".into());
    rig.supervisor.adopt(other, None).await;
    rig.adopt("dl_d", State::Queued, "two-workers").await;

    rig.supervisor.urgent("dl_d").await.unwrap();
    assert_eq!(rig.supervisor.state("dl_w").await, Some(State::Paused));
    assert_eq!(rig.supervisor.state("dl_o").await, Some(State::Queued));
    assert_eq!(rig.supervisor.state("dl_d").await, Some(State::Running));
    assert_eq!(rig.saved_of("dl_w")[0].paused_by.as_deref(), Some("dl_d"));

    rig.supervisor.signal("dl_d", 1, Signal::Finished).await;
    assert_eq!(rig.supervisor.state("dl_w").await, Some(State::Queued));
    assert_eq!(rig.supervisor.state("dl_o").await, Some(State::Queued));
}

/// `dl_a` ran and is paused by the urgent `dl_d`, which runs.
async fn paused_by_urgent() -> Rig {
    let rig = rig();
    rig.adopt("dl_a", State::Queued, "two-workers").await;
    rig.runs(1).await;
    rig.lab.worker_gate.add_permits(8);
    rig.adopt("dl_d", State::Paused, "two-workers").await;
    rig.supervisor.urgent("dl_d").await.unwrap();
    rig.reaches("dl_a", State::Paused).await;
    rig
}

#[tokio::test]
async fn a_stop_of_the_user_keeps_a_download_paused_when_the_urgent_one_ends() {
    let rig = paused_by_urgent().await;

    rig.supervisor.signal("dl_a", 0, Signal::Stop).await;
    assert_eq!(rig.saved_of("dl_a").pop().unwrap().paused_by, None);
    rig.supervisor.signal("dl_d", 1, Signal::Finished).await;
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
    assert_eq!(rig.supervisor.state("dl_a").await, Some(State::Paused));
}

#[tokio::test]
async fn a_start_of_the_user_takes_a_download_out_of_the_hands_of_the_urgent_one() {
    let rig = paused_by_urgent().await;

    rig.supervisor.signal("dl_a", 0, Signal::Start).await;
    rig.runs(2).await;
    rig.reaches("dl_a", State::Running).await;
    assert_eq!(rig.saved_of("dl_a").pop().unwrap().paused_by, None);
}

#[tokio::test]
async fn an_unknown_or_completed_download_cannot_be_urgent() {
    let rig = rig();
    assert_eq!(
        rig.supervisor.urgent("dl_x").await,
        Err(ControlError::NotFound)
    );
    rig.adopt("dl_a", State::Queued, "plain").await;
    rig.reaches("dl_a", State::Completed).await;
    assert_eq!(
        rig.supervisor.urgent("dl_a").await,
        Err(ControlError::Denied {
            code: "download.completed".into()
        })
    );
}

#[tokio::test]
async fn a_mark_that_cannot_be_saved_is_undone_and_nothing_is_told() {
    let mut rig = paused_by_urgent().await;
    while rig.events.try_recv().is_ok() {}
    let saves = rig.store.count();
    rig.store.refuse.store(true, Ordering::SeqCst);

    rig.supervisor.signal("dl_a", 0, Signal::Stop).await;
    assert_eq!(rig.store.count(), saves);
    assert!(rig.events.try_recv().is_err());
    rig.store.refuse.store(false, Ordering::SeqCst);
    rig.supervisor.signal("dl_d", 1, Signal::Finished).await;
    rig.runs(2).await;
    rig.reaches("dl_a", State::Running).await;
}

#[tokio::test]
async fn a_mark_that_changes_alone_is_saved_with_a_new_revision_and_told() {
    let mut rig = paused_by_urgent().await;
    let revision = rig.saved_of("dl_a").pop().unwrap().revision;
    while rig.events.try_recv().is_ok() {}

    rig.supervisor.signal("dl_a", 0, Signal::Stop).await;
    let last = rig.saved_of("dl_a").pop().unwrap();
    assert_eq!((last.paused_by, last.revision), (None, revision + 1));
    let told = Event::Changed {
        id: "dl_a".into(),
        revision: revision + 1,
    };
    assert_eq!(rig.event().await, told);
}

#[tokio::test]
async fn a_download_that_is_taken_out_is_gone_and_gives_back_what_it_held() {
    let rig = paused_by_urgent().await;

    let (snapshot, _) = rig.supervisor.forget("dl_d").await.unwrap();
    assert_eq!(snapshot.id, "dl_d");
    assert_eq!(rig.supervisor.state("dl_d").await, None);
    assert!(rig.supervisor.forget("dl_d").await.is_none());
    // Nothing woke yet: the caller says when the others may go on.
    assert_eq!(rig.supervisor.state("dl_a").await, Some(State::Paused));
}

#[tokio::test]
async fn releasing_wakes_exactly_the_downloads_the_taken_out_one_paused() {
    let rig = rig();
    rig.three().await;
    rig.adopt("dl_d", State::Paused, "two-workers").await;
    rig.supervisor.urgent("dl_d").await.unwrap();
    rig.all_reach(State::Paused, &["dl_a", "dl_b"]).await;

    rig.supervisor.forget("dl_d").await.unwrap();
    rig.supervisor.release("dl_d").await;
    rig.only_the_paused_by_it_run_again().await;
}

#[tokio::test]
async fn a_signal_of_a_download_that_was_taken_out_is_ignored() {
    let rig = paused_by_urgent().await;
    rig.supervisor.forget("dl_d").await.unwrap();
    let saved = rig.saved_of("dl_d").len();

    rig.supervisor.signal("dl_d", 1, Signal::Finished).await;
    assert_eq!(rig.saved_of("dl_d").len(), saved);
    assert_eq!(rig.supervisor.state("dl_d").await, None);
}

// ---- XDWL-150: add without starting, download a finished file again ----

#[derive(Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Succeed,
    FailProbe,
    FailLoad,
    FailPublish,
}

/// Transfer lab backed by an in-memory file map: writes to `<name>.dang-tai` while running,
/// and replaces `<name>` only inside `publish_with`.
struct DiskLab {
    files: Mutex<HashMap<String, Vec<u8>>>,
    payload: Mutex<Vec<u8>>,
    outcome: Mutex<Outcome>,
    probes: AtomicU32,
    loads: AtomicU32,
    rules: Mutex<Vec<(String, OnExisting)>>,
    hold_load: AtomicBool,
    load_entered: Semaphore,
    load_release: Semaphore,
}

impl DiskLab {
    fn new(payload: &[u8]) -> Self {
        Self {
            files: Mutex::default(),
            payload: Mutex::new(payload.to_vec()),
            outcome: Mutex::new(Outcome::Succeed),
            probes: AtomicU32::new(0),
            loads: AtomicU32::new(0),
            rules: Mutex::default(),
            hold_load: AtomicBool::new(false),
            load_entered: Semaphore::new(0),
            load_release: Semaphore::new(0),
        }
    }

    fn read(&self, name: &str) -> Option<Vec<u8>> {
        self.files.lock().unwrap().get(name).cloned()
    }

    fn set_payload(&self, bytes: &[u8]) {
        *self.payload.lock().unwrap() = bytes.to_vec();
    }

    fn set_outcome(&self, outcome: Outcome) {
        *self.outcome.lock().unwrap() = outcome;
    }

    fn partial_name(download: &Snapshot) -> String {
        format!("{}.dang-tai", download.name)
    }
}

#[async_trait]
impl Work for DiskLab {
    async fn probe(&self, download: &Snapshot) -> Result<Probe, Failure> {
        self.probes.fetch_add(1, Ordering::SeqCst);
        if *self.outcome.lock().unwrap() == Outcome::FailProbe {
            return Err(Failure::new("source.missing"));
        }
        let len = self.payload.lock().unwrap().len() as u64;
        Ok(Probe {
            items: vec![Item {
                name: download.name.clone(),
                size: Some(len),
                validator: None,
                modified: None,
                content_type: None,
                digests: vec![],
                mirrors: vec![],
            }],
            resumable: true,
        })
    }

    async fn load(&self, download: &Snapshot, _: Probe, _: Option<Mark>, _: Stop, report: Report) {
        self.loads.fetch_add(1, Ordering::SeqCst);
        let bytes = self.payload.lock().unwrap().clone();
        self.files
            .lock()
            .unwrap()
            .insert(Self::partial_name(download), bytes);
        if self.hold_load.load(Ordering::SeqCst) {
            self.load_entered.add_permits(1);
            self.load_release.acquire().await.unwrap().forget();
        }
        if *self.outcome.lock().unwrap() == Outcome::FailLoad {
            report
                .signal(Signal::Failed(Failure::new("source.interrupted")))
                .await;
            return;
        }
        report.signal(Signal::Finished).await;
    }

    async fn progress(&self, _: &Snapshot) -> Option<(u64, Mark)> {
        None
    }

    async fn publish(&self, download: &Snapshot) -> Result<(), Failure> {
        self.publish_with(download, OnExisting::Ask).await
    }

    async fn publish_with(&self, download: &Snapshot, rule: OnExisting) -> Result<(), Failure> {
        self.rules.lock().unwrap().push((download.id.clone(), rule));
        if *self.outcome.lock().unwrap() == Outcome::FailPublish {
            return Err(Failure::new("disk.full"));
        }
        let mut files = self.files.lock().unwrap();
        if files.contains_key(&download.name) && rule == OnExisting::Ask {
            return Err(Failure::new("file.exists"));
        }
        let staged = files
            .remove(&Self::partial_name(download))
            .ok_or_else(|| Failure::new("file.missing"))?;
        files.insert(download.name.clone(), staged);
        Ok(())
    }
}

struct DiskRig {
    supervisor: Supervisor,
    store: Arc<Store>,
    lab: Arc<DiskLab>,
    events: broadcast::Receiver<Event>,
}

fn disk_rig(
    payload: &[u8],
    make: fn(Arc<dyn Keep>, Arc<dyn Work>, Events) -> Supervisor,
) -> DiskRig {
    log();
    let (tx, events) = broadcast::channel(64);
    let store = Arc::new(Store::default());
    let lab = Arc::new(DiskLab::new(payload));
    DiskRig {
        supervisor: make(store.clone(), lab.clone(), Events(tx)),
        store,
        lab,
        events,
    }
}

fn new_download(link: &str, name: Option<&str>, desired: Desired) -> New {
    New {
        request: Request {
            link: link.into(),
            ..Request::default()
        },
        target: Target {
            root: "downloads".into(),
            folder: String::new(),
            name: name.map(Into::into),
        },
        desired,
        owner: "local".into(),
        by: "user".into(),
        group: None,
        plan: Plan::default(),
    }
}

impl DiskRig {
    async fn reaches(&self, id: &str, state: State) {
        // The wait ends with the state itself: no clock decides.
        while self.supervisor.state(id).await != Some(state) {
            tokio::task::yield_now().await;
        }
    }

    async fn finish_initial(&self, name: &str) -> String {
        let url = format!("https://files.example/{name}");
        let id = self
            .supervisor
            .add(new_download(&url, Some(name), Desired::Running))
            .await
            .unwrap();
        self.reaches(&id, State::Completed).await;
        id
    }
}

#[tokio::test]
async fn test_ac1_finished_file_stays_readable_while_again_runs_and_is_replaced_on_completion() {
    let mut rig = disk_rig(b"old-content-v1", Supervisor::new);
    let first = rig.finish_initial("a.bin").await;
    assert_eq!(
        rig.lab.read("a.bin").as_deref(),
        Some(&b"old-content-v1"[..])
    );
    assert_eq!(rig.lab.read("a.bin.dang-tai"), None);
    while rig.events.try_recv().is_ok() {}

    rig.lab.set_payload(b"new-content-v2-updated");
    rig.lab.hold_load.store(true, Ordering::SeqCst);

    let second = rig.supervisor.again(&first).await.unwrap();
    assert_ne!(second, first);
    assert!(second.starts_with("dl_") && second.len() == 29, "{second}");
    assert_eq!(rig.supervisor.state(&first).await, Some(State::Completed));

    // Wait until the second download is mid-flight with bytes written to the temporary file.
    rig.lab
        .load_entered
        .acquire()
        .await
        .expect("second download starts loading")
        .forget();
    assert_eq!(rig.supervisor.state(&second).await, Some(State::Running));
    // Old a.bin stays readable with its original bytes while the new download runs.
    assert_eq!(
        rig.lab.read("a.bin").as_deref(),
        Some(&b"old-content-v1"[..])
    );
    assert_eq!(
        rig.lab.read("a.bin.dang-tai").as_deref(),
        Some(&b"new-content-v2-updated"[..])
    );

    // Let the second download complete: a.bin is replaced only now.
    rig.lab.load_release.add_permits(1);
    rig.reaches(&second, State::Completed).await;
    assert_eq!(
        rig.lab.read("a.bin").as_deref(),
        Some(&b"new-content-v2-updated"[..])
    );
    assert_eq!(rig.lab.read("a.bin.dang-tai"), None);

    let rules = rig.lab.rules.lock().unwrap();
    assert!(
        rules
            .iter()
            .any(|(id, rule)| id == &second && *rule == OnExisting::Replace)
    );
    let mut told = vec![];
    while let Ok(event) = rig.events.try_recv() {
        told.push(event);
    }
    assert!(told.contains(&Event::Changed {
        id: second.clone(),
        revision: 1,
    }));
    assert!(told.contains(&Event::Completed { id: second }));
}

#[tokio::test(start_paused = true)]
async fn test_ac2_paused_add_stays_paused_with_done_zero_and_no_server_request() {
    let mut rig = disk_rig(b"payload", Supervisor::new);
    let id = rig
        .supervisor
        .add(new_download(
            "https://files.example/later.bin",
            None,
            Desired::Paused,
        ))
        .await
        .unwrap();

    // Let a full minute pass: state stays paused, done stays 0, server sees zero requests.
    tokio::time::advance(Duration::from_secs(60)).await;
    for _ in 0..10 {
        tokio::task::yield_now().await;
    }

    assert_eq!(rig.supervisor.state(&id).await, Some(State::Paused));
    let snap = rig.supervisor.snapshot(&id).await.unwrap();
    assert_eq!(snap.state, State::Paused);
    assert_eq!(snap.desired, Desired::Paused);
    assert_eq!(snap.done, 0);
    assert_eq!(snap.name, "later.bin");
    assert_eq!(rig.store.last().state, State::Paused);
    assert_eq!(rig.store.last().done, 0);
    assert_eq!(rig.lab.probes.load(Ordering::SeqCst), 0);
    assert_eq!(rig.lab.loads.load(Ordering::SeqCst), 0);
    assert_eq!(
        rig.events.try_recv().unwrap(),
        Event::Changed {
            id: id.clone(),
            revision: 1,
        }
    );

    // Adopting a snapshot whose wish is paused also loads nothing.
    let mut adopted = download(
        "dl_adopted_paused",
        State::Queued,
        "https://files.example/x.bin",
    );
    adopted.desired = Desired::Paused;
    rig.supervisor.adopt(adopted, None).await;
    assert_eq!(
        rig.supervisor.state("dl_adopted_paused").await,
        Some(State::Paused)
    );
    assert_eq!(rig.lab.probes.load(Ordering::SeqCst), 0);

    // A later Start actually downloads the paused file.
    rig.supervisor.signal(&id, 0, Signal::Start).await;
    rig.reaches(&id, State::Completed).await;
    assert_eq!(rig.lab.read("later.bin").as_deref(), Some(&b"payload"[..]));
}

#[tokio::test]
async fn test_ac3_failed_redownload_leaves_first_file_unchanged_byte_for_byte() {
    let original = b"original-exact-bytes-0123456789";
    let rig = disk_rig(original, Supervisor::new);
    let first = rig.finish_initial("a.bin").await;
    assert_eq!(rig.lab.read("a.bin").as_deref(), Some(&original[..]));

    // Failure during load after writing partial bytes to the temporary file.
    rig.lab.set_payload(b"corrupted-partial-bytes");
    rig.lab.set_outcome(Outcome::FailLoad);
    let failed_load = rig.supervisor.again(&first).await.unwrap();
    rig.reaches(&failed_load, State::Failed).await;
    assert_eq!(rig.lab.read("a.bin").as_deref(), Some(&original[..]));
    assert!(
        !rig.lab
            .rules
            .lock()
            .unwrap()
            .iter()
            .any(|(id, _)| id == &failed_load)
    );

    // Failure during probe.
    rig.lab.set_outcome(Outcome::FailProbe);
    let failed_probe = rig.supervisor.again(&first).await.unwrap();
    rig.reaches(&failed_probe, State::Failed).await;
    assert_eq!(rig.lab.read("a.bin").as_deref(), Some(&original[..]));

    // Failure during publish before replacement.
    rig.lab.set_outcome(Outcome::FailPublish);
    let failed_publish = rig.supervisor.again(&first).await.unwrap();
    rig.reaches(&failed_publish, State::Failed).await;
    assert_eq!(rig.lab.read("a.bin").as_deref(), Some(&original[..]));
}

#[tokio::test]
async fn again_and_add_handle_missing_id_and_store_refusal() {
    let mut rig = disk_rig(b"abc", Supervisor::new);
    assert_eq!(
        rig.supervisor.again("dl_missing").await,
        Err(ControlError::NotFound)
    );
    assert!(rig.supervisor.snapshot("dl_missing").await.is_none());

    let first = rig.finish_initial("a.bin").await;
    while rig.events.try_recv().is_ok() {}
    let saves = rig.store.count();

    rig.store.refuse.store(true, Ordering::SeqCst);
    assert_eq!(
        rig.supervisor.again(&first).await,
        Err(ControlError::Denied {
            code: "store.full".into()
        })
    );
    assert_eq!(
        rig.supervisor
            .add(new_download(
                "https://files.example/b.bin",
                None,
                Desired::Paused
            ))
            .await,
        Err(ControlError::Denied {
            code: "store.full".into()
        })
    );
    assert_eq!(rig.store.count(), saves);
    assert!(rig.events.try_recv().is_err());
}

#[tokio::test]
async fn again_on_by_caller_waits_for_turn_and_keeps_target_plan_and_options() {
    let rig = disk_rig(b"v1", Supervisor::by_caller);
    let mut new = new_download(
        "https://files.example/sub/doc.pdf?x=1",
        None,
        Desired::Running,
    );
    new.plan.queue = Some("night".into());
    new.plan.priority = 1;
    new.group = Some("grp_1".into());
    new.request.options.insert(
        "downloads".into(),
        serde_json::json!({ "mirrors": ["https://m.example/doc.pdf"] }),
    );
    let first = rig.supervisor.add(new).await.unwrap();
    assert_eq!(rig.supervisor.state(&first).await, Some(State::Queued));
    assert_eq!(rig.lab.probes.load(Ordering::SeqCst), 0);

    rig.supervisor.signal(&first, 0, Signal::Turn).await;
    rig.reaches(&first, State::Completed).await;

    rig.lab.set_payload(b"v2");
    let second = rig.supervisor.again(&first).await.unwrap();
    assert_eq!(rig.supervisor.state(&second).await, Some(State::Queued));
    assert_eq!(rig.lab.probes.load(Ordering::SeqCst), 1);

    let snap = rig.supervisor.snapshot(&second).await.unwrap();
    assert_eq!(snap.name, "doc.pdf");
    assert_eq!(snap.target.name.as_deref(), Some("doc.pdf"));
    assert_eq!(snap.plan.queue.as_deref(), Some("night"));
    assert_eq!(snap.plan.priority, 1);
    assert_eq!(snap.group.as_deref(), Some("grp_1"));
    assert_eq!(on_existing_of(&snap.request), OnExisting::Replace);
    assert_eq!(
        snap.request.options["downloads"]["mirrors"],
        serde_json::json!(["https://m.example/doc.pdf"])
    );

    rig.supervisor.signal(&second, 0, Signal::Turn).await;
    rig.reaches(&second, State::Completed).await;
    assert_eq!(rig.lab.read("doc.pdf").as_deref(), Some(&b"v2"[..]));
}

#[tokio::test]
async fn set_headers_updates_held_and_paused_rolls_back_on_error_and_refuses_other_states() {
    let mut rig = rig();
    assert_eq!(
        rig.supervisor.set_headers("dl_missing", vec![]).await,
        Err(ControlError::NotFound)
    );

    rig.adopt("dl_held", State::Held, "plain").await;
    let headers = vec![
        ("Cookie".into(), "k=v".into()),
        ("Authorization".into(), "Bearer tok".into()),
    ];
    assert_eq!(
        rig.supervisor.set_headers("dl_held", headers.clone()).await,
        Ok(Some(State::Held))
    );
    assert_eq!(
        rig.supervisor
            .snapshot("dl_held")
            .await
            .unwrap()
            .request
            .headers,
        headers
    );
    assert_eq!(
        rig.event().await,
        Event::Changed {
            id: "dl_held".into(),
            revision: 2,
        }
    );

    // Sending back empty visible headers keeps both secret headers and is a no-op (no revision bump).
    assert_eq!(
        rig.supervisor.set_headers("dl_held", vec![]).await,
        Ok(None)
    );
    let after_noop = rig.supervisor.snapshot("dl_held").await.unwrap();
    assert_eq!(after_noop.request.headers, headers);
    assert_eq!(after_noop.revision, 2);

    // Adding a visible header merges back Cookie and Authorization.
    assert_eq!(
        rig.supervisor
            .set_headers("dl_held", vec![("X-Added".into(), "1".into())])
            .await,
        Ok(Some(State::Held))
    );
    let merged = vec![
        ("Cookie".into(), "k=v".into()),
        ("Authorization".into(), "Bearer tok".into()),
        ("X-Added".into(), "1".into()),
    ];
    assert_eq!(
        rig.supervisor
            .snapshot("dl_held")
            .await
            .unwrap()
            .request
            .headers,
        merged
    );
    assert_eq!(
        rig.event().await,
        Event::Changed {
            id: "dl_held".into(),
            revision: 3,
        }
    );

    // Store failure restores the previous headers and revision.
    rig.store.refuse.store(true, Ordering::SeqCst);
    let err = rig
        .supervisor
        .set_headers("dl_held", vec![("X-Fail".into(), "1".into())])
        .await;
    assert_eq!(
        err,
        Err(ControlError::Denied {
            code: "store.full".into()
        })
    );
    let snap = rig.supervisor.snapshot("dl_held").await.unwrap();
    assert_eq!(snap.request.headers, merged);
    assert_eq!(snap.revision, 3);
    rig.store.refuse.store(false, Ordering::SeqCst);

    rig.adopt("dl_paused", State::Paused, "plain").await;
    assert_eq!(
        rig.supervisor
            .set_headers("dl_paused", vec![("X-Paused".into(), "1".into())])
            .await,
        Ok(Some(State::Paused))
    );

    let changed = vec![("X-New".into(), "1".into())];
    rig.adopt("dl_done", State::Completed, "plain").await;
    assert_eq!(
        rig.supervisor.set_headers("dl_done", vec![]).await,
        Ok(None)
    );
    assert_eq!(
        rig.supervisor.set_headers("dl_done", changed.clone()).await,
        Err(ControlError::Denied {
            code: "download.completed".into()
        })
    );

    rig.adopt("dl_failed", State::Failed, "plain").await;
    assert_eq!(
        rig.supervisor.set_headers("dl_failed", vec![]).await,
        Ok(None)
    );
    assert_eq!(
        rig.supervisor
            .set_headers("dl_failed", changed.clone())
            .await,
        Err(ControlError::Denied {
            code: "download.failed".into()
        })
    );

    rig.adopt("dl_run", State::Queued, "two-workers").await;
    rig.runs(1).await;
    assert_eq!(rig.supervisor.set_headers("dl_run", vec![]).await, Ok(None));
    assert_eq!(
        rig.supervisor.set_headers("dl_run", changed).await,
        Err(ControlError::Denied {
            code: "download.running".into()
        })
    );
}

#[tokio::test]
async fn a_close_waits_for_the_step_that_is_saving_and_lets_no_other_step_start() {
    let rig = rig();
    rig.store.gate.store(true, Ordering::SeqCst);
    let closing = async {
        rig.store.entered.acquire().await.unwrap().forget();
        let close = rig.supervisor.close();
        tokio::pin!(close);
        // The save has not ended, so the close has not.
        tokio::select! {
            () = &mut close => panic!("the close did not wait for the save"),
            () = tokio::task::yield_now() => {}
        }
        assert_eq!(rig.store.count(), 0);
        rig.store.release.add_permits(1);
        close.await;
    };
    tokio::join!(rig.adopt("dl_a", State::Queued, "plain"), closing);
    // The step that was saving is stored; nothing after it is, not even what it started.
    assert_eq!(rig.store.states(), [State::Running]);
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
    rig.supervisor.signal("dl_a", 0, Signal::Stop).await;
    assert_eq!(rig.store.states(), [State::Running]);
    assert_eq!(rig.supervisor.state("dl_a").await, Some(State::Running));
}

#[tokio::test]
async fn a_close_ends_the_workers_that_run_and_stores_nothing() {
    let rig = rig();
    rig.adopt("dl_a", State::Queued, "two-workers").await;
    rig.runs(1).await;
    while rig.lab.alive.load(Ordering::SeqCst) < 2 {
        tokio::task::yield_now().await;
    }
    let stored = rig.store.count();
    rig.supervisor.close().await;
    assert_eq!(rig.lab.alive.load(Ordering::SeqCst), 0);
    assert_eq!(rig.store.count(), stored);
    assert_eq!(rig.supervisor.state("dl_a").await, Some(State::Running));
}
