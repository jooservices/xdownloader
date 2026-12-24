//! Stop on low battery: below the limit new downloads are held and running ones pause.
use async_trait::async_trait;
use std::sync::Arc;
use std::time::Duration;
use xd_core::control::{Downloads, Failure, Gate, New, Query, Snapshot, State, Stop, Verdict};
use xd_platform_os::Os;

/// Setting `battery_limit` when the user chose nothing, in percent.
pub const DEFAULT_LIMIT: u8 = 20;
/// Code of the hold while the battery is low.
pub const LOW: &str = "power.low";
/// How often the watcher asks the computer.
pub const PERIOD: Duration = Duration::from_secs(30);
/// Downloads read at once from the list.
const PAGE: u16 = 500;

/// Holds new downloads while the battery is below the limit; always allows on mains or without a battery.
pub struct BatteryGate {
    limit: u8,
    os: Arc<dyn Os>,
}

impl BatteryGate {
    /// A gate with the limit in percent.
    pub fn new(limit: u8, os: Arc<dyn Os>) -> Self {
        Self { limit, os }
    }

    /// Whether the computer runs on battery below the limit.
    fn is_low(&self) -> bool {
        self.os.battery_percent().is_some_and(|p| p < self.limit)
    }
}

#[async_trait]
impl Gate for BatteryGate {
    async fn check(&self, _new: &New) -> Verdict {
        if self.is_low() {
            Verdict::Hold(Failure::new(LOW))
        } else {
            Verdict::Allow
        }
    }
}

/// Holds the downloads that already exist when the battery gets low and lets them go on afterwards.
pub struct BatteryWatcher {
    gate: BatteryGate,
    downloads: Arc<dyn Downloads>,
}

impl BatteryWatcher {
    /// A watcher that commands `downloads` by the rule of `gate`.
    pub fn new(gate: BatteryGate, downloads: Arc<dyn Downloads>) -> Self {
        Self { gate, downloads }
    }

    /// Asks the computer every [`PERIOD`] until `stop`.
    pub async fn run(&self, mut stop: Stop) {
        let mut every = tokio::time::interval(PERIOD);
        loop {
            tokio::select! {
                () = stop.wait() => break,
                _ = every.tick() => self.tick().await,
            }
        }
    }

    /// One look at the battery: hold running and queued downloads when low, else clear what it held.
    pub async fn tick(&self) {
        if self.gate.is_low() {
            for id in self
                .ids(vec![State::Running, State::Queued], |_| true)
                .await
            {
                let _ = self.downloads.hold(&id, Failure::new(LOW)).await;
            }
        } else {
            for id in self.ids(vec![State::Held], held_by_us).await {
                let _ = self.downloads.clear(&id, LOW).await;
            }
        }
    }

    /// Ids of all downloads in `states` that `wanted` accepts, page by page.
    async fn ids(&self, states: Vec<State>, wanted: fn(&Snapshot) -> bool) -> Vec<String> {
        let mut ids = Vec::new();
        let mut after = None;
        loop {
            let query = Query {
                states: states.clone(),
                after: after.take(),
                limit: PAGE,
                ..Query::default()
            };
            let page = self.downloads.list(query).await;
            ids.extend(
                page.items
                    .iter()
                    .filter(|s| wanted(s))
                    .map(|s| s.id.clone()),
            );
            match page.next {
                Some(next) => after = Some(next),
                None => return ids,
            }
        }
    }
}

fn held_by_us(snapshot: &Snapshot) -> bool {
    snapshot.hold.as_ref().is_some_and(|h| h.code == LOW)
}
