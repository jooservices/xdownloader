//! Shut down, sleep or quit when the downloads are finished.
//!
//! The watcher waits until nothing runs or waits in the queue, tells the countdown and then asks the computer.
//! It never forces: a refusal is logged and the computer stays as it is.
use serde::{Deserialize, Serialize};
use std::future::{Future, pending};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;
use xd_core::control::{Downloads, Event, Events, Query, State, Stop};
use xd_platform_os::{Os, PowerAction};

/// Time between the telling and the action.
pub const COUNTDOWN: Duration = Duration::from_secs(60);
/// How often the list is looked at while downloads are still working.
pub const LOOK: Duration = Duration::from_secs(1);

/// What to do when the work is finished.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WhenDone {
    /// Nothing.
    Nothing,
    /// End the engine.
    Quit,
    /// Sleep.
    Sleep,
    /// Hibernate.
    Hibernate,
    /// Turn off.
    ShutDown,
}

impl WhenDone {
    /// The request to the computer; quit and nothing do not touch it.
    fn power(self) -> Option<PowerAction> {
        match self {
            Self::Sleep => Some(PowerAction::Sleep),
            Self::Hibernate => Some(PowerAction::Hibernate),
            Self::ShutDown => Some(PowerAction::ShutDown),
            Self::Nothing | Self::Quit => None,
        }
    }
}

/// Why a wait ended before its end.
enum Interrupt {
    /// The choice changed.
    Choice,
    /// The engine ends, or nobody can choose any more.
    Stopped,
}

/// Waits for the work and the countdown, then applies the choice once.
///
/// Returns what was applied. `Quit` is left to the caller to carry out, and the caller sets the choice
/// to `Nothing` again. `Nothing` is returned when the engine ended first.
/// A change of the choice during the wait starts the wait again.
pub async fn watch(
    mut choice: watch::Receiver<WhenDone>,
    downloads: Arc<dyn Downloads>,
    os: Arc<dyn Os>,
    events: Events,
    mut stop: Stop,
) -> WhenDone {
    loop {
        let wanted = *choice.borrow_and_update();
        let plan = async {
            if wanted == WhenDone::Nothing {
                pending::<()>().await;
            }
            idle(downloads.as_ref()).await;
            // Nobody listening is not an error.
            let _ = events.0.send(countdown(wanted));
            tokio::time::sleep(COUNTDOWN).await;
        };
        match until(plan, &mut choice, &mut stop).await {
            Ok(()) => {
                apply(wanted, os.as_ref());
                return wanted;
            }
            Err(Interrupt::Choice) => {}
            Err(Interrupt::Stopped) => return WhenDone::Nothing,
        }
    }
}

/// Runs `work` unless the choice changes or the engine ends first.
async fn until<T>(
    work: impl Future<Output = T>,
    choice: &mut watch::Receiver<WhenDone>,
    stop: &mut Stop,
) -> Result<T, Interrupt> {
    tokio::select! {
        out = work => Ok(out),
        () = stop.wait() => Err(Interrupt::Stopped),
        sent = choice.changed() => Err(if sent.is_ok() { Interrupt::Choice } else { Interrupt::Stopped }),
    }
}

/// Returns when no download is running or queued; held, paused and failed ones do not count.
async fn idle(downloads: &dyn Downloads) {
    let query = Query {
        states: vec![State::Running, State::Queued],
        limit: 1,
        ..Query::default()
    };
    while !downloads.list(query.clone()).await.items.is_empty() {
        tokio::time::sleep(LOOK).await;
    }
}

fn countdown(action: WhenDone) -> Event {
    Event::Module {
        name: "schedule.countdown".into(),
        version: 1,
        subject: String::new(),
        data: serde_json::json!({ "seconds_left": COUNTDOWN.as_secs(), "action": action }),
    }
}

/// Asks the computer once. A refusal is logged and not repeated with force.
fn apply(action: WhenDone, os: &dyn Os) {
    if let Some(power) = action.power()
        && let Err(failure) = os.power(power)
    {
        tracing::warn!(code = %failure.code, "the computer did not do what was asked when finished");
    }
}
