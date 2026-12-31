//! Small shared helpers: hiding private data and loading programs of others.
//!
//! [`hide`] and [`log`] keep private data out of everything that is written for people.
//!
//! [`list`] and [`ensure`] are for programs of others, such as ffmpeg: they have their own licence,
//! so they are not in our package. The user agrees first; then [`ensure`] loads the file, checks its
//! SHA-256 and renames it into place. The programs and their builds are in `tools.toml`.

mod catalogue;
mod install;

pub mod fits;
pub mod hide;
pub mod log;

pub use fits::{Arch, best_fit, current_arch, current_system, fits_this_computer};

use std::fmt;
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use xd_core::control::{Failure, Stop};
use xd_core::source::{ByteStream, SourceError};

use install::{Install, open_stream};

/// The table of the `media` module that remembers what the user decided about each tool: whether
/// it may be loaded (`accepted`), the version that is installed and the older one that is kept.
///
/// The module that owns the table uses this text in its migration.
pub const MEDIA_TOOL_TABLE: &str =
    "CREATE TABLE media_tool(name TEXT PRIMARY KEY, accepted INTEGER, version TEXT, older TEXT)";

/// A program of others, with the build for this system.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tool {
    /// `ffmpeg`, `yt-dlp`, `unrar` or `whisper`.
    pub name: &'static str,
    /// What the program prints for its version; it is part of the name of the file.
    pub version: String,
    /// Where the file is loaded from. Empty when there is no build for this system.
    pub link: String,
    /// SHA-256 of the file in hexadecimal. Empty when there is no build for this system.
    pub sha256: String,
    /// Licence of the program, shown when the user is asked.
    pub licence: &'static str,
}

/// Why a tool is not ready. [`From`] gives the failure of the answer to the client.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToolError {
    /// The file is not the one of `tools.toml`: `tool.checksum`. It is deleted and was not started.
    Checksum,
    /// The loading ended with this failure: `source.*` of the transfer, `disk.*` of the disk, or
    /// `tool.stopped` when the engine ended it.
    Network(Failure),
    /// `tools.toml` has no build for this system: `tool.no_build`.
    NotForThisSystem,
}

impl ToolError {
    fn code(&self) -> &str {
        match self {
            ToolError::Checksum => "tool.checksum",
            ToolError::Network(failure) => &failure.code,
            ToolError::NotForThisSystem => "tool.no_build",
        }
    }
}

impl fmt::Display for ToolError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.code())
    }
}

impl std::error::Error for ToolError {}

impl From<ToolError> for Failure {
    fn from(error: ToolError) -> Self {
        match error {
            ToolError::Network(failure) => failure,
            other => Failure::new(other.code()),
        }
    }
}

/// Opens a link and gives its bytes from the first one.
///
/// This kit opens no connection itself: every connection goes through a lane and the rules of
/// net-kit. The runtime builds a `Fetch` from a source and a lane, and a test builds one from memory.
#[async_trait]
pub trait Fetch: Send + Sync {
    /// The bytes behind `link`; the transfer follows redirects and tells its failure as a [`SourceError`].
    async fn open(&self, link: &str) -> Result<ByteStream, SourceError>;
}

/// The programs of `tools.toml`, each with its build for this system.
///
/// A program that has no build for this system is listed too, with an empty `link` and `sha256`;
/// [`ensure`] answers it with [`ToolError::NotForThisSystem`].
pub fn list() -> Vec<Tool> {
    catalogue::tools_for(&catalogue::this_system())
}

/// The size of the file of `tool` in bytes, as `tools.toml` says it, so the user can be asked before
/// anything is loaded. 0 when `tools.toml` has no build with this link.
pub fn bytes(tool: &Tool) -> u64 {
    catalogue::size_of(&tool.link)
}

/// Makes sure `tool` is in `folder` and returns the path of the program.
///
/// A file that is there and has the SHA-256 of `tool` is not loaded again. Otherwise the file is
/// loaded through `fetch` under a hidden name, its SHA-256 is checked and only then it is made a
/// program and renamed to `<folder>/<name>-<version>`. A file with another SHA-256 is deleted and
/// is never started. Other versions in the folder stay.
///
/// # Errors
/// [`ToolError::NotForThisSystem`] without a link or a SHA-256, [`ToolError::Checksum`] for another
/// file and [`ToolError::Network`] for everything that ends the loading, `stop` included.
pub async fn ensure(
    tool: &Tool,
    folder: &Path,
    mut stop: Stop,
    fetch: &dyn Fetch,
) -> Result<PathBuf, ToolError> {
    if tool.link.is_empty() || tool.sha256.is_empty() {
        return Err(ToolError::NotForThisSystem);
    }
    let install = Install::new(folder, tool)?;
    if install.is_ready(&tool.sha256).await {
        return Ok(install.place().to_owned());
    }
    let mut file = install.open().await?;
    let stream = open_stream(&mut stop, fetch.open(&tool.link)).await?;
    let found = install.receive(stream, &mut file, &mut stop).await?;
    if !found.eq_ignore_ascii_case(&tool.sha256) {
        return Err(ToolError::Checksum);
    }
    install.put_in_place(file).await?;
    Ok(install.place().to_owned())
}
