//! XDWL-537: `Downloads::hold_failed` has a plain default (a start, then a hold) for a core that
//! cannot do both in one step; the supervisor does them in one step (see `supervisor.rs`).

use async_trait::async_trait;
use std::sync::Mutex;
use xd_core::control::{
    ControlError, Desired, Downloads, Failure, New, Page, Patch, Query, Snapshot,
};
use xd_core::files::Removal;

/// Records the calls it gets, in order; the start of a missing download is refused.
#[derive(Default)]
struct Recorder {
    calls: Mutex<Vec<String>>,
    missing: bool,
}

impl Recorder {
    fn note(&self, call: String) {
        self.calls.lock().unwrap().push(call);
    }
    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

#[async_trait]
impl Downloads for Recorder {
    async fn add(&self, _: New) -> Result<String, ControlError> {
        unreachable!()
    }
    async fn set(&self, id: &str, wish: Desired, _: Option<u64>) -> Result<(), ControlError> {
        if self.missing {
            return Err(ControlError::NotFound);
        }
        self.note(format!("set {id} {wish:?}"));
        Ok(())
    }
    async fn hold(&self, id: &str, why: Failure) -> Result<(), ControlError> {
        self.note(format!("hold {id} {}", why.code));
        Ok(())
    }
    async fn clear(&self, _: &str, _: &str) -> Result<(), ControlError> {
        unreachable!()
    }
    async fn patch(&self, _: &str, _: Patch, _: Option<u64>) -> Result<(), ControlError> {
        unreachable!()
    }
    async fn remove(
        &self,
        _: &str,
        _: Option<Removal>,
        _: Option<u64>,
    ) -> Result<(), ControlError> {
        unreachable!()
    }
    async fn get(&self, _: &str) -> Option<Snapshot> {
        None
    }
    async fn list(&self, _: Query) -> Page {
        Page::default()
    }
}

#[tokio::test]
async fn the_default_starts_the_download_and_holds_it() {
    let core = Recorder::default();
    let held = core
        .hold_failed("dl_a", Failure::new("source.human_check"))
        .await;
    assert_eq!(held, Ok(()));
    assert_eq!(
        core.calls(),
        ["set dl_a Running", "hold dl_a source.human_check"]
    );
}

#[tokio::test]
async fn the_default_holds_nothing_when_the_start_is_refused() {
    let core = Recorder {
        missing: true,
        ..Recorder::default()
    };
    let held = core.hold_failed("dl_a", Failure::new("x")).await;
    assert_eq!(held, Err(ControlError::NotFound));
    assert!(core.calls().is_empty());
}
