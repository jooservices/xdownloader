//! A core that holds the downloads it was given and refuses every command.

use async_trait::async_trait;
use xd_core::control::{
    ControlError, Desired, Downloads, Failure, New, Page, Patch, Query, Snapshot,
};
use xd_core::files::Removal;

/// The downloads that `list` shows, one on each page; every other command is refused.
#[derive(Default)]
pub struct Fake {
    pub items: Vec<Snapshot>,
}

#[async_trait]
impl Downloads for Fake {
    async fn add(&self, _what: New) -> Result<String, ControlError> {
        Err(ControlError::NotFound)
    }
    async fn set(&self, _a: &str, _b: Desired, _c: Option<u64>) -> Result<(), ControlError> {
        Err(ControlError::NotFound)
    }
    async fn hold(&self, _a: &str, _b: Failure) -> Result<(), ControlError> {
        Err(ControlError::NotFound)
    }
    async fn clear(&self, _a: &str, _b: &str) -> Result<(), ControlError> {
        Err(ControlError::NotFound)
    }
    async fn patch(&self, _a: &str, _b: Patch, _c: Option<u64>) -> Result<(), ControlError> {
        Err(ControlError::NotFound)
    }
    async fn remove(
        &self,
        _a: &str,
        _b: Option<Removal>,
        _c: Option<u64>,
    ) -> Result<(), ControlError> {
        Err(ControlError::NotFound)
    }
    async fn get(&self, _a: &str) -> Option<Snapshot> {
        None
    }
    async fn list(&self, query: Query) -> Page {
        let shown: Vec<&Snapshot> = self
            .items
            .iter()
            .filter(|item| query.states.contains(&item.state))
            .collect();
        let at: usize = query
            .after
            .and_then(|after| after.parse().ok())
            .unwrap_or(0);
        Page {
            items: shown
                .get(at)
                .map(|item| (*item).clone())
                .into_iter()
                .collect(),
            next: (at + 1 < shown.len()).then(|| (at + 1).to_string()),
        }
    }
}
