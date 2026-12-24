//! What the tests of the API kit share: a state with a database in a temporary folder and a core
//! that has no downloads.

use std::sync::Arc;

use async_trait::async_trait;
use tempfile::TempDir;
use xd_api_kit::ApiState;
use xd_core::control::{
    ControlError, Desired, Downloads, Events, Failure, New, Page, Patch, Query, Snapshot,
};
use xd_core::files::Removal;

struct Nothing;

const GONE: ControlError = ControlError::NotFound;

#[async_trait]
impl Downloads for Nothing {
    async fn add(&self, _new: New) -> Result<String, ControlError> {
        Err(GONE)
    }
    async fn set(&self, _id: &str, _d: Desired, _rev: Option<u64>) -> Result<(), ControlError> {
        Err(GONE)
    }
    async fn hold(&self, _id: &str, _why: Failure) -> Result<(), ControlError> {
        Err(GONE)
    }
    async fn clear(&self, _id: &str, _code: &str) -> Result<(), ControlError> {
        Err(GONE)
    }
    async fn patch(&self, _id: &str, _p: Patch, _rev: Option<u64>) -> Result<(), ControlError> {
        Err(GONE)
    }
    async fn remove(
        &self,
        _id: &str,
        _files: Option<Removal>,
        _rev: Option<u64>,
    ) -> Result<(), ControlError> {
        Err(GONE)
    }
    async fn get(&self, _id: &str) -> Option<Snapshot> {
        None
    }
    async fn list(&self, _query: Query) -> Page {
        Page::default()
    }
}

/// A state whose database is in the returned folder; keep the folder as long as the state is used.
pub async fn state() -> (TempDir, ApiState) {
    let dir = TempDir::new().expect("temp dir");
    let pool = xd_store_kit::open(&dir.path().join("xd.db"))
        .await
        .expect("open");
    let (sender, _) = tokio::sync::broadcast::channel(4);
    let state = ApiState {
        downloads: Arc::new(Nothing),
        pool,
        events: Events(sender),
    };
    (dir, state)
}
