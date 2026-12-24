//! Sends finished files to a folder (also a mounted NAS), an SFTP server or S3.
//!
//! A file goes first under a temporary name and gets its final name only when it is complete and its size is right, so
//! a break never leaves a half file under the final name. The next run starts the temporary file again.
//! Folder is built here; SFTP and S3 come from [`Remotes`], which the module that stores the remotes (XDWL-354) gives.
use async_trait::async_trait;
use serde::Deserialize;
use std::{path::Path, sync::Arc};
use xd_core::{
    control::{Failure, Stop},
    lane::Lanes,
};

mod folder;
mod step;

pub use folder::FolderTarget;
pub use step::Upload;

/// One place files are sent to.
#[async_trait]
pub trait UploadTarget: Send + Sync {
    /// Writes the file under the temporary name, replaces an older temporary file and confirms the checksum.
    async fn put(
        &self,
        file: &Path,
        temporary: &str,
        lanes: &dyn Lanes,
        stop: Stop,
    ) -> Result<(), Failure>;
    /// Gives the temporary file its final name. A target without rename makes the file visible here.
    async fn publish(&self, temporary: &str, name: &str) -> Result<(), Failure>;
    /// Size in bytes of what the target holds under this name.
    async fn size(&self, name: &str) -> Result<u64, Failure>;
}

/// The kind of place.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UploadKind {
    /// A folder of this computer, also a mounted NAS.
    Folder,
    /// An SFTP server.
    Sftp,
    /// An S3 bucket.
    S3,
}

/// The options of the step.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct UploadOptions {
    /// Kind of place.
    pub kind: UploadKind,
    /// Id of the remote (XDWL-354); needed for SFTP and S3.
    #[serde(default)]
    pub remote: Option<String>,
    /// Folder of this computer; needed for `Folder`.
    #[serde(default)]
    pub root: Option<String>,
    /// Folder below the root or the remote, `/` between names; empty for the top.
    #[serde(default)]
    pub folder: String,
}

/// Opens the targets that need a remote.
#[async_trait]
pub trait Remotes: Send + Sync {
    /// The target of the remote with this id, for `Sftp` or `S3`. The password is read from `secrets`.
    async fn open(
        &self,
        kind: UploadKind,
        remote: &str,
        secrets: &dyn xd_core::control::Secrets,
    ) -> Result<Arc<dyn UploadTarget>, Failure>;
}
