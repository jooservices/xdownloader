//! A fake list of downloads: `mine` belongs to `local`, `other` to someone else.
use async_trait::async_trait;
use xd_core::control::{
    ControlError, Desired, Downloads, Failure, New, Page, Patch, Plan, Query, Snapshot, State,
    Target,
};
use xd_core::files::Removal;
use xd_core::source::Request;

pub struct Known;

#[async_trait]
impl Downloads for Known {
    async fn add(&self, _new: New) -> Result<String, ControlError> {
        Err(ControlError::NotFound)
    }
    async fn set(&self, _id: &str, _d: Desired, _rev: Option<u64>) -> Result<(), ControlError> {
        Err(ControlError::NotFound)
    }
    async fn hold(&self, _id: &str, _why: Failure) -> Result<(), ControlError> {
        Err(ControlError::NotFound)
    }
    async fn clear(&self, _id: &str, _code: &str) -> Result<(), ControlError> {
        Err(ControlError::NotFound)
    }
    async fn patch(&self, _id: &str, _p: Patch, _rev: Option<u64>) -> Result<(), ControlError> {
        Err(ControlError::NotFound)
    }
    async fn remove(
        &self,
        _id: &str,
        _files: Option<Removal>,
        _rev: Option<u64>,
    ) -> Result<(), ControlError> {
        Err(ControlError::NotFound)
    }
    async fn get(&self, id: &str) -> Option<Snapshot> {
        let owner = match id {
            "mine" => "local",
            "other" => "someone",
            _ => return None,
        };
        Some(Snapshot {
            id: id.to_string(),
            name: String::new(),
            target: Target::default(),
            request: Request::default(),
            desired: Desired::Running,
            state: State::Queued,
            hold: None,
            paused_by: None,
            done: 0,
            size: None,
            owner: owner.to_string(),
            by: "user".to_string(),
            group: None,
            plan: Plan::default(),
            failure: None,
            added_at: 0,
            revision: 1,
        })
    }
    async fn list(&self, _query: Query) -> Page {
        Page::default()
    }
}
