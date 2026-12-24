//! What both suites share: naming the case that failed, checking, and never waiting for ever.

use std::any::Any;
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::time::Duration;

use futures_util::FutureExt;
use tokio::time::timeout;

/// The longest any single step of a case may take, so that code that hangs fails the case and not the test run.
const STEP: Duration = Duration::from_secs(30);

/// Runs one case. A failure of any kind, a panic inside the code under test too, is reported with the name of the case.
pub(crate) async fn run_case(name: &str, case: impl Future<Output = ()>) {
    if let Err(payload) = AssertUnwindSafe(case).catch_unwind().await {
        panic!("{name}: {}", describe(payload.as_ref()));
    }
}

fn describe(payload: &(dyn Any + Send)) -> String {
    if let Some(text) = payload.downcast_ref::<String>() {
        text.clone()
    } else if let Some(text) = payload.downcast_ref::<&str>() {
        (*text).to_owned()
    } else {
        "a panic that is not text".to_owned()
    }
}

/// Ends the case with a reason.
pub(crate) fn fail(reason: &str) -> ! {
    panic!("{reason}")
}

/// Ends the case with `reason` unless `ok`.
pub(crate) fn check(ok: bool, reason: &str) {
    if !ok {
        fail(reason);
    }
}

/// Waits for one step of a case. A step that takes longer than [`STEP`] ends the case.
pub(crate) async fn within<T>(what: &str, step: impl Future<Output = T>) -> T {
    match timeout(STEP, step).await {
        Ok(value) => value,
        Err(_) => fail(&format!("{what} took longer than {} s", STEP.as_secs())),
    }
}
