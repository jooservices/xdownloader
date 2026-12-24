//! Stop on low battery: the gate for new downloads and the watcher for running ones.
use async_trait::async_trait;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::watch;
use xd_core::control::{
    ControlError, Desired, Downloads, Failure, Gate, New, Page, Patch, Query, Snapshot, State,
    Stop, Verdict,
};
use xd_core::files::Removal;
use xd_feature_schedule::power::{BatteryGate, BatteryWatcher, DEFAULT_LIMIT, LOW, PERIOD};
use xd_platform_os::fake::FakeOs;

/// A list of downloads whose states change like the core would change them.
#[derive(Default)]
struct Fake {
    items: Mutex<Vec<Snapshot>>,
    page: usize,
}

fn snapshot(id: &str, state: State, hold: Option<&str>) -> Snapshot {
    Snapshot {
        id: id.into(),
        name: id.into(),
        target: Default::default(),
        request: Default::default(),
        desired: Desired::Running,
        state,
        hold: hold.map(Failure::new),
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

impl Fake {
    fn with(items: Vec<Snapshot>, page: usize) -> Arc<Self> {
        Arc::new(Self {
            items: Mutex::new(items),
            page,
        })
    }
    fn states(&self) -> Vec<(String, State)> {
        let items = self.items.lock().unwrap();
        items.iter().map(|s| (s.id.clone(), s.state)).collect()
    }
}

#[async_trait]
impl Downloads for Fake {
    async fn add(&self, _new: New) -> Result<String, ControlError> {
        Err(ControlError::NotFound)
    }
    async fn set(&self, _: &str, _: Desired, _: Option<u64>) -> Result<(), ControlError> {
        Err(ControlError::NotFound)
    }
    async fn hold(&self, id: &str, reason: Failure) -> Result<(), ControlError> {
        let mut items = self.items.lock().unwrap();
        let item = items
            .iter_mut()
            .find(|s| s.id == id)
            .ok_or(ControlError::NotFound)?;
        item.state = State::Held;
        item.hold = Some(reason);
        Ok(())
    }
    async fn clear(&self, id: &str, code: &str) -> Result<(), ControlError> {
        let mut items = self.items.lock().unwrap();
        let item = items
            .iter_mut()
            .find(|s| s.id == id)
            .ok_or(ControlError::NotFound)?;
        if item.hold.as_ref().is_some_and(|h| h.code == code) {
            item.state = State::Queued;
            item.hold = None;
        }
        Ok(())
    }
    async fn patch(&self, _: &str, _: Patch, _: Option<u64>) -> Result<(), ControlError> {
        Err(ControlError::NotFound)
    }
    async fn remove(
        &self,
        _: &str,
        _: Option<Removal>,
        _: Option<u64>,
    ) -> Result<(), ControlError> {
        Err(ControlError::NotFound)
    }
    async fn get(&self, id: &str) -> Option<Snapshot> {
        self.items
            .lock()
            .unwrap()
            .iter()
            .find(|s| s.id == id)
            .cloned()
    }
    async fn list(&self, query: Query) -> Page {
        let items = self.items.lock().unwrap();
        let wanted: Vec<&Snapshot> = items
            .iter()
            .filter(|s| query.states.contains(&s.state))
            .collect();
        let from: usize = query.after.as_deref().map_or(0, |a| a.parse().unwrap());
        let end = (from + self.page).min(wanted.len());
        Page {
            items: wanted[from..end].iter().map(|s| (*s).clone()).collect(),
            next: (end < wanted.len()).then(|| end.to_string()),
        }
    }
}

fn os(percent: Option<u8>) -> Arc<FakeOs> {
    let os = FakeOs::default();
    *os.battery.lock().unwrap() = percent;
    Arc::new(os)
}

fn watcher(percent: Option<u8>, downloads: Arc<Fake>) -> BatteryWatcher {
    BatteryWatcher::new(BatteryGate::new(DEFAULT_LIMIT, os(percent)), downloads)
}

#[test]
fn values_of_the_ticket() {
    assert_eq!(DEFAULT_LIMIT, 20);
    assert_eq!(LOW, "power.low");
    assert_eq!(PERIOD, Duration::from_secs(30));
}

#[tokio::test]
async fn gate_holds_below_the_limit() {
    for percent in [0, 19] {
        let gate = BatteryGate::new(20, os(Some(percent)));
        assert_eq!(
            gate.check(&New::default()).await,
            Verdict::Hold(Failure::new("power.low"))
        );
    }
}

#[tokio::test]
async fn gate_allows_at_the_limit_and_above() {
    for percent in [20, 21, 100] {
        let gate = BatteryGate::new(20, os(Some(percent)));
        assert_eq!(gate.check(&New::default()).await, Verdict::Allow);
    }
}

#[tokio::test]
async fn gate_allows_without_a_battery() {
    let gate = BatteryGate::new(20, os(None));
    assert_eq!(gate.check(&New::default()).await, Verdict::Allow);
}

#[tokio::test]
async fn low_battery_holds_running_and_queued_and_mains_continues_them() {
    let fake = Fake::with(
        vec![
            snapshot("a", State::Running, None),
            snapshot("b", State::Queued, None),
            snapshot("c", State::Paused, None),
            snapshot("d", State::Completed, None),
        ],
        10,
    );
    watcher(Some(19), fake.clone()).tick().await;
    assert_eq!(
        fake.states(),
        vec![
            ("a".into(), State::Held),
            ("b".into(), State::Held),
            ("c".into(), State::Paused),
            ("d".into(), State::Completed),
        ]
    );
    assert_eq!(
        fake.get("a").await.unwrap().hold,
        Some(Failure::new("power.low"))
    );
    watcher(None, fake.clone()).tick().await;
    assert_eq!(fake.get("a").await.unwrap().state, State::Queued);
    assert_eq!(fake.get("b").await.unwrap().hold, None);
    assert_eq!(fake.get("c").await.unwrap().state, State::Paused);
}

#[tokio::test]
async fn charged_above_the_limit_continues_too() {
    let fake = Fake::with(vec![snapshot("a", State::Held, Some("power.low"))], 10);
    watcher(Some(20), fake.clone()).tick().await;
    assert_eq!(fake.get("a").await.unwrap().state, State::Queued);
}

#[tokio::test]
async fn other_holds_are_left_alone() {
    let fake = Fake::with(
        vec![
            snapshot("a", State::Held, Some("net.metered")),
            snapshot("b", State::Held, Some("power.low")),
        ],
        10,
    );
    watcher(None, fake.clone()).tick().await;
    assert_eq!(
        fake.get("a").await.unwrap().hold,
        Some(Failure::new("net.metered"))
    );
    assert_eq!(fake.get("b").await.unwrap().hold, None);
}

#[tokio::test]
async fn every_page_is_handled() {
    let items = (0..5)
        .map(|i| snapshot(&format!("d{i}"), State::Running, None))
        .collect();
    let fake = Fake::with(items, 2);
    watcher(Some(5), fake.clone()).tick().await;
    assert!(fake.states().iter().all(|(_, s)| *s == State::Held));
}

#[tokio::test]
async fn a_download_that_vanished_does_not_stop_the_others() {
    struct Vanishing(Arc<Fake>);
    #[async_trait]
    impl Downloads for Vanishing {
        async fn add(&self, new: New) -> Result<String, ControlError> {
            self.0.add(new).await
        }
        async fn set(&self, i: &str, d: Desired, r: Option<u64>) -> Result<(), ControlError> {
            self.0.set(i, d, r).await
        }
        async fn hold(&self, id: &str, reason: Failure) -> Result<(), ControlError> {
            if id == "a" {
                return Err(ControlError::NotFound);
            }
            self.0.hold(id, reason).await
        }
        async fn clear(&self, id: &str, code: &str) -> Result<(), ControlError> {
            self.0.clear(id, code).await
        }
        async fn patch(&self, i: &str, p: Patch, r: Option<u64>) -> Result<(), ControlError> {
            self.0.patch(i, p, r).await
        }
        async fn remove(
            &self,
            i: &str,
            f: Option<Removal>,
            r: Option<u64>,
        ) -> Result<(), ControlError> {
            self.0.remove(i, f, r).await
        }
        async fn get(&self, id: &str) -> Option<Snapshot> {
            self.0.get(id).await
        }
        async fn list(&self, query: Query) -> Page {
            self.0.list(query).await
        }
    }
    let fake = Fake::with(
        vec![
            snapshot("a", State::Running, None),
            snapshot("b", State::Running, None),
        ],
        10,
    );
    let gate = BatteryGate::new(20, os(Some(1)));
    BatteryWatcher::new(gate, Arc::new(Vanishing(fake.clone())))
        .tick()
        .await;
    assert_eq!(fake.get("b").await.unwrap().state, State::Held);
}

#[tokio::test(start_paused = true)]
async fn run_asks_every_period_until_stopped() {
    let fake = Fake::with(vec![snapshot("a", State::Running, None)], 10);
    let battery = os(None);
    let gate = BatteryGate::new(20, battery.clone());
    let watcher = BatteryWatcher::new(gate, fake.clone());
    let (tx, rx) = watch::channel(false);
    let task = tokio::spawn(async move { watcher.run(Stop(rx)).await });
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(fake.get("a").await.unwrap().state, State::Running);
    *battery.battery.lock().unwrap() = Some(10);
    tokio::time::sleep(PERIOD).await;
    assert_eq!(fake.get("a").await.unwrap().state, State::Held);
    *battery.battery.lock().unwrap() = None;
    tokio::time::sleep(PERIOD).await;
    assert_eq!(fake.get("a").await.unwrap().state, State::Queued);
    tx.send(true).unwrap();
    task.await.unwrap();
}
