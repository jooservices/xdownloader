//! Something to do with finished files.
use crate::{
    control::{Failure, Secrets, Snapshot, Stop},
    lane::Lanes,
};
use async_trait::async_trait;
use std::path::PathBuf;

/// Why a step did not work.
#[derive(Debug, PartialEq, Eq)]
pub struct StepError {
    /// Code and values for the user.
    pub failure: Failure,
    /// `true`: try again later without the user.
    pub retryable: bool,
}
/// What a step gets.
pub struct StepContext<'a> {
    /// The download the files belong to.
    pub download: &'a Snapshot,
    /// Passwords, for example of the NAS.
    pub secrets: &'a dyn Secrets,
    /// The only way to the network: a download that is limited to the VPN is not uploaded outside it.
    pub lanes: &'a dyn Lanes,
    /// When to end.
    pub stop: Stop,
}
/// Something to do after a download: check, unpack, upload.
#[async_trait]
pub trait Step: Send + Sync {
    /// Stable id.
    fn id(&self) -> &str;
    /// JSON Schema of `options`.
    fn options_schema(&self) -> &'static str {
        "{}"
    }
    /// Works on files that are complete and returns the files for the next step. Never changes its input unless that is its purpose.
    async fn run(
        &self,
        files: Vec<PathBuf>,
        options: &serde_json::Value,
        cx: StepContext<'_>,
    ) -> Result<Vec<PathBuf>, StepError>;
}
