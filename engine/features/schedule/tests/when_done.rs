//! Shut down, sleep or quit when the downloads are finished.
use async_trait::async_trait;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::{broadcast, watch};
use xd_core::control::{
    ControlError, Desired, Downloads, Event, Events, Failure, New, Page, Patch, Query, Snapshot,
    State, Stop,
};
use xd_core::files::Removal;
use xd_feature_schedule::when_done::{COUNTDOWN, WhenDone, watch as watch_when_done};
use xd_platform_os::fake::FakeOs;
use xd_platform_os::{Call, PowerAction};

/// Lines the engine wrote to its log.
#[derive(Clone, Default)]
struct Lines(Arc<Mutex<String>>);
impl std::io::Write for Lines {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap()
            .push_str(&String::from_utf8_lossy(bytes));
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
static LOG: OnceLock<Lines> = OnceLock::new();
fn log_text() -> String {
    let lines = LOG.get_or_init(|| {
        let lines = Lines::default();
        let writer = lines.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .finish();
        tracing::subscriber::set_global_default(subscriber).expect("one subscriber");
        lines
    });
    lines.0.lock().unwrap().clone()
}

fn snap() -> Snapshot {
    Snapshot {
        id: "dl".into(),
        name: "dl".into(),
        target: Default::default(),
        request: Default::default(),
        desired: Desired::Running,
        state: State::Running,
        hold: None,
        paused_by: None,
        done: 0,
        size: None,
        owner: "local".into(),
        by: "user".into(),
        group: None,
        plan: Default::default(),
        failure: None,
        added_at: 0,
        revision: 1,
    }
}

/// Downloads whose states the test sets; only `list` is used by the watcher.
struct List(Mutex<Vec<State>>);
fn gone<T>() -> Result<T, ControlError> {
    Err(ControlError::NotFound)
}
#[async_trait]
impl Downloads for List {
    async fn add(&self, _: New) -> Result<String, ControlError> {
        gone()
    }
    async fn set(&self, _: &str, _: Desired, _: Option<u64>) -> Result<(), ControlError> {
        gone()
    }
    async fn hold(&self, _: &str, _: Failure) -> Result<(), ControlError> {
        gone()
    }
    async fn clear(&self, _: &str, _: &str) -> Result<(), ControlError> {
        gone()
    }
    async fn patch(&self, _: &str, _: Patch, _: Option<u64>) -> Result<(), ControlError> {
        gone()
    }
    async fn remove(
        &self,
        _: &str,
        _: Option<Removal>,
        _: Option<u64>,
    ) -> Result<(), ControlError> {
        gone()
    }
    async fn get(&self, _: &str) -> Option<Snapshot> {
        None
    }
    async fn list(&self, query: Query) -> Page {
        let states = self.0.lock().unwrap();
        let hit = states.iter().any(|s| query.states.contains(s));
        Page {
            items: if hit { vec![snap()] } else { vec![] },
            next: None,
        }
    }
}

struct Rig {
    choice: watch::Sender<WhenDone>,
    stop: watch::Sender<bool>,
    list: Arc<List>,
    os: Arc<FakeOs>,
    events: broadcast::Receiver<Event>,
    task: tokio::task::JoinHandle<WhenDone>,
}

fn rig(first: WhenDone, states: Vec<State>) -> Rig {
    let (choice, rx) = watch::channel(first);
    let (stop, stop_rx) = watch::channel(false);
    let list = Arc::new(List(Mutex::new(states)));
    let os = Arc::new(FakeOs::default());
    let (tx, events) = broadcast::channel(16);
    let task = tokio::spawn(watch_when_done(
        rx,
        list.clone(),
        os.clone(),
        Events(tx),
        Stop(stop_rx),
    ));
    Rig {
        choice,
        stop,
        list,
        os,
        events,
        task,
    }
}

async fn pass(seconds: u64) {
    tokio::time::sleep(Duration::from_secs(seconds)).await;
}

fn calls(os: &FakeOs) -> Vec<Call> {
    os.calls.lock().unwrap().clone()
}

#[test]
fn values_of_the_ticket() {
    assert_eq!(COUNTDOWN, Duration::from_secs(60));
}

#[tokio::test(start_paused = true)]
async fn ac2_shut_down_after_the_last_download_and_the_countdown() {
    let mut r = rig(WhenDone::ShutDown, vec![State::Running]);
    pass(30).await;
    assert!(calls(&r.os).is_empty());
    assert!(r.events.try_recv().is_err());
    *r.list.0.lock().unwrap() = vec![State::Completed];
    pass(1).await;
    assert_eq!(
        r.events.try_recv().unwrap(),
        Event::Module {
            name: "schedule.countdown".into(),
            version: 1,
            subject: String::new(),
            data: serde_json::json!({"seconds_left": 60, "action": "shut_down"}),
        }
    );
    pass(59).await;
    assert!(calls(&r.os).is_empty());
    pass(61).await;
    assert_eq!(calls(&r.os), vec![Call::Power(PowerAction::ShutDown)]);
    assert_eq!(r.task.await.unwrap(), WhenDone::ShutDown);
}

#[tokio::test(start_paused = true)]
async fn ac1_a_refusal_is_logged_and_never_forced() {
    log_text();
    let r = rig(WhenDone::ShutDown, vec![]);
    r.os.refuse.store(true, std::sync::atomic::Ordering::SeqCst);
    pass(70).await;
    assert!(calls(&r.os).is_empty());
    assert!(log_text().contains("os.refused"));
    assert_eq!(r.task.await.unwrap(), WhenDone::ShutDown);
}

#[tokio::test(start_paused = true)]
async fn sleep_and_hibernate_use_their_action() {
    for (choice, action, name) in [
        (WhenDone::Sleep, PowerAction::Sleep, "sleep"),
        (WhenDone::Hibernate, PowerAction::Hibernate, "hibernate"),
    ] {
        let mut r = rig(choice, vec![]);
        pass(61).await;
        assert_eq!(calls(&r.os), vec![Call::Power(action)]);
        let Event::Module { data, .. } = r.events.try_recv().unwrap() else {
            panic!("a module event");
        };
        assert_eq!(data["action"], name);
    }
}

#[tokio::test(start_paused = true)]
async fn quit_tells_and_returns_without_touching_the_computer() {
    let mut r = rig(WhenDone::Quit, vec![]);
    pass(61).await;
    assert!(calls(&r.os).is_empty());
    let Event::Module { data, .. } = r.events.try_recv().unwrap() else {
        panic!("a module event");
    };
    assert_eq!(data["action"], "quit");
    assert_eq!(r.task.await.unwrap(), WhenDone::Quit);
}

#[tokio::test(start_paused = true)]
async fn held_paused_and_failed_do_not_count() {
    let r = rig(
        WhenDone::Sleep,
        vec![State::Held, State::Paused, State::Failed, State::Completed],
    );
    pass(61).await;
    assert_eq!(calls(&r.os).len(), 1);
    assert_eq!(r.task.await.unwrap(), WhenDone::Sleep);
}

#[tokio::test(start_paused = true)]
async fn a_queued_download_is_waited_for() {
    let r = rig(WhenDone::Sleep, vec![State::Queued]);
    pass(120).await;
    assert!(calls(&r.os).is_empty());
    r.stop.send(true).unwrap();
    assert_eq!(r.task.await.unwrap(), WhenDone::Nothing);
}

#[tokio::test(start_paused = true)]
async fn nothing_does_nothing_until_a_choice_is_made() {
    let r = rig(WhenDone::Nothing, vec![]);
    pass(500).await;
    assert!(calls(&r.os).is_empty());
    r.choice.send(WhenDone::Sleep).unwrap();
    pass(61).await;
    assert_eq!(calls(&r.os), vec![Call::Power(PowerAction::Sleep)]);
    assert_eq!(r.task.await.unwrap(), WhenDone::Sleep);
}

#[tokio::test(start_paused = true)]
async fn changing_the_choice_during_the_countdown_cancels_it() {
    let r = rig(WhenDone::ShutDown, vec![]);
    pass(30).await;
    r.choice.send(WhenDone::Nothing).unwrap();
    pass(200).await;
    assert!(calls(&r.os).is_empty());
    r.choice.send(WhenDone::Hibernate).unwrap();
    pass(61).await;
    assert_eq!(calls(&r.os), vec![Call::Power(PowerAction::Hibernate)]);
}

#[tokio::test(start_paused = true)]
async fn stopping_the_engine_ends_the_watcher_at_every_step() {
    for (choice, states, wait) in [
        (WhenDone::Nothing, vec![], 5),
        (WhenDone::Sleep, vec![State::Running], 5),
        (WhenDone::Sleep, vec![], 30),
    ] {
        let r = rig(choice, states);
        pass(wait).await;
        r.stop.send(true).unwrap();
        assert_eq!(r.task.await.unwrap(), WhenDone::Nothing);
        assert!(calls(&r.os).is_empty());
    }
}

#[tokio::test(start_paused = true)]
async fn a_dropped_choice_sender_ends_the_watcher() {
    let r = rig(WhenDone::Nothing, vec![]);
    drop(r.choice);
    assert_eq!(r.task.await.unwrap(), WhenDone::Nothing);
}
