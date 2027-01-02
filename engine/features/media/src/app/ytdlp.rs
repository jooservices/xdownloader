//! `yt-dlp` resolver and separate updater.
//!
//! Downloading `yt-dlp` itself (release metadata, `SHA2-256SUMS` and the binary) goes through
//! [`xd_tool_kit::Fetch`] and [`xd_tool_kit::ensure`], reusing SHA-256 verification and previous
//! version retention. `yt-dlp` page extraction runs as a direct subprocess without a shell, bounded
//! by [`DEFAULT_TIMEOUT`] and [`MAX_OUTPUT_BYTES`]; `Lane` exposes TCP connections rather than a
//! proxy URL, so `yt-dlp`'s own page requests cannot be forced through a lane, while the engine
//! downloads the resolved media URLs through configured lanes.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use xd_core::control::{Failure, Stop};
use xd_core::lane::Lane;
use xd_core::source::{Fit, Found, Request, Resolver, SourceError};
use xd_tool_kit::{Fetch, Tool, ToolError, ensure};

use crate::app::process::{RunError, run_ytdlp};
use crate::domain::release::{build_tool, parse_release};
use crate::domain::sites::{default_sites, is_http_url, matches_site};

/// Default maximum wall-clock time allowed for a single `yt-dlp` invocation (60 seconds).
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(60);

/// Default maximum stdout size read from a single `yt-dlp` invocation (20 MB).
pub const MAX_OUTPUT_BYTES: usize = 20_000_000;

/// Maximum bytes read for release metadata or `SHA2-256SUMS` (2 MB).
const MAX_METADATA_BYTES: usize = 2_000_000;

/// Resolver backed by `yt-dlp`, keeping the previous verified binary for fallback and rollback.
pub struct YtDlp {
    tool: Tool,
    older: Option<PathBuf>,
    folder: PathBuf,
    enabled: bool,
    use_older: bool,
    timeout: Duration,
    max_bytes: usize,
    sites: Vec<String>,
}

/// Parses `yt-dlp -J` JSON output into downloadable media entries.
///
/// # Errors
/// `media.damaged` when `json` is invalid; `media.empty` when no usable streams are found.
pub fn read(json: &str) -> Result<Vec<Found>, Failure> {
    crate::domain::parse::read(json)
}

async fn unless_stopped<T>(stop: &mut Stop, work: impl Future<Output = T>) -> Result<T, ToolError> {
    tokio::select! {
        biased;
        () = stop.wait() => Err(ToolError::Network(Failure::new("tool.stopped"))),
        value = work => Ok(value),
    }
}

fn source_to_tool_error(error: SourceError) -> ToolError {
    let failure = match error {
        SourceError::Transient { .. } => Failure::new("source.interrupted"),
        SourceError::Changed => Failure::new("source.changed"),
        SourceError::AuthRequired => Failure::new("source.sign_in"),
        SourceError::Permanent(failure) => failure,
    };
    ToolError::Network(failure)
}

async fn fetch_text(
    url: &str,
    max_bytes: usize,
    stop: &mut Stop,
    fetch: &dyn Fetch,
) -> Result<String, ToolError> {
    let mut stream = unless_stopped(stop, fetch.open(url))
        .await?
        .map_err(source_to_tool_error)?;
    let mut bytes = Vec::new();
    while let Some(next) = unless_stopped(stop, stream.next()).await? {
        let chunk = next.map_err(source_to_tool_error)?;
        if bytes.len().saturating_add(chunk.len()) > max_bytes {
            return Err(ToolError::Network(Failure::new("source.bad_response")));
        }
        bytes.extend_from_slice(&chunk);
    }
    String::from_utf8(bytes).map_err(|_| ToolError::Network(Failure::new("source.bad_response")))
}

async fn run_one(
    program: &Path,
    link: &str,
    timeout: Duration,
    max_bytes: usize,
) -> Result<Vec<Found>, Failure> {
    let raw = run_ytdlp(program, link, timeout, max_bytes)
        .await
        .map_err(|err| match err {
            RunError::Failed => Failure::new("source.crashed"),
            RunError::TimedOut => Failure::new("source.interrupted"),
            RunError::TooLarge => Failure::new("media.damaged"),
        })?;
    let json = String::from_utf8(raw).map_err(|_| Failure::new("media.damaged"))?;
    read(&json)
}

impl YtDlp {
    /// Creates a `yt-dlp` resolver storing binaries in `folder`, switched off by default.
    #[must_use]
    pub fn new(folder: PathBuf) -> Self {
        Self {
            tool: Tool {
                name: "yt-dlp",
                version: String::new(),
                link: String::new(),
                sha256: String::new(),
                licence: "Unlicense",
            },
            older: None,
            folder,
            enabled: false,
            use_older: false,
            timeout: DEFAULT_TIMEOUT,
            max_bytes: MAX_OUTPUT_BYTES,
            sites: default_sites(),
        }
    }

    /// Creates a `yt-dlp` resolver from an already installed [`Tool`] and optional older binary.
    #[must_use]
    pub fn from_installed(tool: Tool, older: Option<PathBuf>, folder: PathBuf) -> Self {
        Self {
            tool,
            older,
            folder,
            enabled: false,
            use_older: false,
            timeout: DEFAULT_TIMEOUT,
            max_bytes: MAX_OUTPUT_BYTES,
            sites: default_sites(),
        }
    }

    /// Builder method to switch `yt-dlp` on or off.
    #[must_use]
    pub fn with_enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Switches `yt-dlp` on or off.
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    /// Whether the user has switched `yt-dlp` on.
    #[must_use]
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Selects or clears the older binary (`PUT /tools/yt-dlp { use_older }`).
    ///
    /// Returns `false` if `use_older` is `true` and no older binary is kept.
    pub fn set_use_older(&mut self, use_older: bool) -> bool {
        if use_older && self.older.is_none() {
            return false;
        }
        self.use_older = use_older;
        true
    }

    /// Whether the older binary is explicitly selected.
    #[must_use]
    pub fn is_using_older(&self) -> bool {
        self.use_older
    }

    /// Overrides the per-invocation timeout.
    #[must_use]
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Overrides the maximum stdout size read from `yt-dlp`.
    #[must_use]
    pub fn with_max_bytes(mut self, max_bytes: usize) -> Self {
        self.max_bytes = max_bytes;
        self
    }

    /// Overrides the list of supported site hostnames.
    #[must_use]
    pub fn with_sites(mut self, sites: Vec<String>) -> Self {
        self.sites = sites;
        self
    }

    /// The currently recorded `yt-dlp` tool metadata.
    #[must_use]
    pub fn tool(&self) -> &Tool {
        &self.tool
    }

    /// The path to the kept older binary, if any.
    #[must_use]
    pub fn older(&self) -> Option<&Path> {
        self.older.as_deref()
    }

    fn current_path(&self) -> Option<PathBuf> {
        if self.tool.version.is_empty() {
            return None;
        }
        Some(Self::tool_path(&self.folder, &self.tool))
    }

    /// The binary path that will be invoked first for link extraction.
    #[must_use]
    pub fn active_path(&self) -> Option<PathBuf> {
        if self.use_older {
            return self.older.clone();
        }
        self.current_path()
    }

    fn fallback_path(&self, primary: &Path) -> Option<&Path> {
        if self.use_older {
            return None;
        }
        self.older.as_deref().filter(|old| *old != primary)
    }

    /// Expected installed path `<folder>/<name>-<version><exe>` matching `xd_tool_kit::ensure`.
    #[must_use]
    pub fn tool_path(folder: &Path, tool: &Tool) -> PathBuf {
        folder.join(format!(
            "{}-{}{}",
            tool.name,
            tool.version,
            std::env::consts::EXE_SUFFIX
        ))
    }

    /// Fetches the latest release metadata and `SHA2-256SUMS`, verifies and installs `yt-dlp` for
    /// the current system, and retains the previously installed version as `older`.
    ///
    /// # Errors
    /// [`ToolError`] from release parsing, checksum verification or transfer. On error, the
    /// previous version remains active.
    pub async fn update(
        &mut self,
        release_url: &str,
        stop: Stop,
        fetch: &dyn Fetch,
    ) -> Result<PathBuf, ToolError> {
        self.update_for(
            release_url,
            std::env::consts::OS,
            std::env::consts::ARCH,
            stop,
            fetch,
        )
        .await
    }

    /// Same as [`Self::update`] for an explicit `(os, arch)` pair.
    ///
    /// # Errors
    /// [`ToolError`] from release parsing, checksum verification or transfer.
    pub async fn update_for(
        &mut self,
        release_url: &str,
        os: &str,
        arch: &str,
        mut stop: Stop,
        fetch: &dyn Fetch,
    ) -> Result<PathBuf, ToolError> {
        let release_json = fetch_text(release_url, MAX_METADATA_BYTES, &mut stop, fetch).await?;
        let plan = parse_release(&release_json, os, arch)?;
        let sums_text = fetch_text(&plan.sums_url, MAX_METADATA_BYTES, &mut stop, fetch).await?;
        let new_tool = build_tool(&plan, &sums_text)?;
        let installed = ensure(&new_tool, &self.folder, stop, fetch).await?;
        if !self.tool.version.is_empty() && self.tool.version != new_tool.version {
            self.older = Some(Self::tool_path(&self.folder, &self.tool));
        }
        self.tool = new_tool;
        self.use_older = false;
        Ok(installed)
    }
}

#[async_trait]
impl Resolver for YtDlp {
    fn id(&self) -> &str {
        "yt-dlp"
    }

    fn fit(&self, req: &Request) -> Fit {
        if self.enabled && matches_site(&req.link, &self.sites) {
            Fit::Exact
        } else {
            Fit::No
        }
    }

    async fn expand(&self, req: &Request, _lane: &dyn Lane) -> Result<Vec<Found>, SourceError> {
        if !self.enabled {
            return Err(SourceError::Permanent(
                Failure::new("tool.off").with("name", "yt-dlp"),
            ));
        }
        if !is_http_url(&req.link) {
            return Err(SourceError::Permanent(Failure::new("source.bad_link")));
        }
        let Some(primary) = self.active_path() else {
            return Err(SourceError::Permanent(Failure::new("tool.no_build")));
        };
        match run_one(&primary, &req.link, self.timeout, self.max_bytes).await {
            Ok(found) => Ok(found),
            Err(primary_err) => {
                if let Some(older) = self.fallback_path(&primary) {
                    run_one(older, &req.link, self.timeout, self.max_bytes)
                        .await
                        .map_err(SourceError::Permanent)
                } else {
                    Err(SourceError::Permanent(primary_err))
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use bytes::Bytes;
    use futures_util::stream;
    use tokio::sync::watch;
    use xd_core::source::ByteStream;

    use super::*;

    struct FixedFetch(Vec<u8>);

    #[async_trait]
    impl Fetch for FixedFetch {
        async fn open(&self, _link: &str) -> Result<ByteStream, SourceError> {
            let chunk = Bytes::copy_from_slice(&self.0);
            Ok(stream::iter(vec![Ok(chunk)]).boxed())
        }
    }

    #[test]
    fn test_source_to_tool_error_maps_all_variants() {
        assert_eq!(
            source_to_tool_error(SourceError::Transient {
                reason: xd_core::source::TransientReason::Interrupted,
                retry_after_secs: Some(1)
            }),
            ToolError::Network(Failure::new("source.interrupted"))
        );
        assert_eq!(
            source_to_tool_error(SourceError::Changed),
            ToolError::Network(Failure::new("source.changed"))
        );
        assert_eq!(
            source_to_tool_error(SourceError::AuthRequired),
            ToolError::Network(Failure::new("source.sign_in"))
        );
        assert_eq!(
            source_to_tool_error(SourceError::Permanent(Failure::new("source.missing"))),
            ToolError::Network(Failure::new("source.missing"))
        );
    }

    #[tokio::test]
    async fn test_fetch_text_rejects_oversized_and_invalid_utf8() {
        let (_tx, mut stop) = {
            let (tx, rx) = watch::channel(false);
            (tx, Stop(rx))
        };
        let huge = FixedFetch(vec![b'a'; 64]);
        let err = fetch_text("https://example.com", 16, &mut stop, &huge)
            .await
            .expect_err("oversized");
        assert_eq!(err, ToolError::Network(Failure::new("source.bad_response")));

        let bad = FixedFetch(vec![0xff, 0xfe]);
        let err = fetch_text("https://example.com", 16, &mut stop, &bad)
            .await
            .expect_err("bad utf8");
        assert_eq!(err, ToolError::Network(Failure::new("source.bad_response")));
    }

    #[test]
    fn test_fallback_path_is_none_when_using_older() {
        let mut ytdlp = YtDlp::from_installed(
            Tool {
                name: "yt-dlp",
                version: "2".into(),
                link: String::new(),
                sha256: String::new(),
                licence: "Unlicense",
            },
            Some(PathBuf::from("tools/yt-dlp-1")),
            PathBuf::from("tools"),
        );
        assert_eq!(
            ytdlp.fallback_path(Path::new("tools/yt-dlp-2")),
            Some(Path::new("tools/yt-dlp-1"))
        );
        assert!(ytdlp.set_use_older(true));
        assert_eq!(ytdlp.fallback_path(Path::new("tools/yt-dlp-1")), None);
    }
}
