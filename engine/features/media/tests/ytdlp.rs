//! Integration and domain tests for XDWL-340 (`yt-dlp` resolver and separate updater).
//!
//! No test touches the network: release metadata, `SHA2-256SUMS` and binaries are served from
//! memory through [`Fetch`], and `yt-dlp` invocations run the local `xd-fake-yt-dlp` helper binary.

use std::collections::HashMap;
use std::net::IpAddr;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use futures_util::{StreamExt, stream};
use sha2::{Digest, Sha256};
use tokio::sync::watch;
use xd_core::control::{Failure, Stop};
use xd_core::lane::{Endpoint, Lane, LaneError, Stream};
use xd_core::source::{ByteStream, Fit, FoundKind, Purpose, Request, Resolver, SourceError};
use xd_feature_media::app::ytdlp::{DEFAULT_TIMEOUT, MAX_OUTPUT_BYTES, YtDlp, read};
use xd_feature_media::domain::parse::media_meta;
use xd_feature_media::domain::release::{
    GITHUB_LATEST_RELEASE_URL, WEEK_MS, asset_name_for, build_tool, current_asset_name,
    find_checksum, parse_release, update_due,
};
use xd_feature_media::domain::sites::{default_sites, matches_site};
use xd_tool_kit::{Fetch, ToolError};

const BBB_JSON: &str = include_str!("fixtures/bbb.json");

struct DummyLane;

#[async_trait]
impl Lane for DummyLane {
    fn id(&self) -> &str {
        "direct"
    }

    async fn lookup(&self, _host: &str) -> Result<Option<Vec<IpAddr>>, LaneError> {
        Err(LaneError::Refused)
    }

    async fn connect(&self, _to: &Endpoint) -> Result<Box<dyn Stream>, LaneError> {
        Err(LaneError::Refused)
    }
}

enum ServedResponse {
    Bytes(Vec<u8>),
    Error(SourceError),
    Breaks(Vec<u8>),
    Hangs,
}

struct MemoryFetch {
    routes: Mutex<HashMap<String, Vec<ServedResponse>>>,
    seen: Mutex<Vec<String>>,
}

impl MemoryFetch {
    fn new() -> Self {
        Self {
            routes: Mutex::new(HashMap::new()),
            seen: Mutex::new(Vec::new()),
        }
    }

    fn insert(&self, url: &str, body: Vec<u8>) {
        self.routes
            .lock()
            .expect("lock")
            .entry(url.to_owned())
            .or_default()
            .push(ServedResponse::Bytes(body));
    }

    fn insert_response(&self, url: &str, resp: ServedResponse) {
        self.routes
            .lock()
            .expect("lock")
            .entry(url.to_owned())
            .or_default()
            .push(resp);
    }

    fn seen_urls(&self) -> Vec<String> {
        self.seen.lock().expect("lock").clone()
    }
}

#[async_trait]
impl Fetch for MemoryFetch {
    async fn open(&self, link: &str) -> Result<ByteStream, SourceError> {
        self.seen.lock().expect("lock").push(link.to_owned());
        let resp = {
            let mut routes = self.routes.lock().expect("lock");
            let list = routes.get_mut(link);
            match list {
                Some(items) if items.len() > 1 => items.remove(0),
                Some(items) if items.len() == 1 => match &items[0] {
                    ServedResponse::Bytes(b) => ServedResponse::Bytes(b.clone()),
                    ServedResponse::Breaks(b) => ServedResponse::Breaks(b.clone()),
                    ServedResponse::Hangs => ServedResponse::Hangs,
                    ServedResponse::Error(_) => items.remove(0),
                },
                _ => {
                    return Err(SourceError::Permanent(Failure::new("source.missing")));
                }
            }
        };
        match resp {
            ServedResponse::Bytes(data) => {
                let chunks: Vec<Result<Bytes, SourceError>> = data
                    .chunks(8192)
                    .map(|c| Ok(Bytes::copy_from_slice(c)))
                    .collect();
                Ok(stream::iter(chunks).boxed())
            }
            ServedResponse::Error(err) => Err(err),
            ServedResponse::Breaks(data) => {
                let items = vec![
                    Ok(Bytes::from(data)),
                    Err(SourceError::Transient {
                        reason: xd_core::source::TransientReason::Interrupted,
                        retry_after_secs: None,
                    }),
                ];
                Ok(stream::iter(items).boxed())
            }
            ServedResponse::Hangs => Ok(stream::pending().boxed()),
        }
    }
}

fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn fake_yt_dlp_bytes() -> Vec<u8> {
    std::fs::read(env!("CARGO_BIN_EXE_xd-fake-yt-dlp")).expect("read fake yt-dlp binary")
}

fn running() -> (watch::Sender<bool>, Stop) {
    let (tx, rx) = watch::channel(false);
    (tx, Stop(rx))
}

fn write_sidecar_cfg(bin_path: &Path, content: &str) {
    let mut path = bin_path.as_os_str().to_os_string();
    path.push(".cfg");
    std::fs::write(path, content).expect("write fake yt-dlp cfg");
}

fn read_calls(bin_path: &Path) -> Vec<String> {
    let mut path = bin_path.as_os_str().to_os_string();
    path.push(".calls");
    match std::fs::read_to_string(path) {
        Ok(text) => text.lines().map(ToOwned::to_owned).collect(),
        Err(_) => Vec::new(),
    }
}

fn release_json(version: &str, asset_name: &str, asset_url: &str, sums_url: &str) -> String {
    serde_json::json!({
        "tag_name": version,
        "assets": [
            { "name": asset_name, "browser_download_url": asset_url },
            { "name": "SHA2-256SUMS", "browser_download_url": sums_url }
        ]
    })
    .to_string()
}

fn request(link: &str) -> Request {
    Request {
        link: link.to_owned(),
        ..Request::default()
    }
}

fn serve_release(
    fetch: &MemoryFetch,
    release_url: &str,
    version: &str,
    binary: &[u8],
    sums_override: Option<&str>,
) {
    let asset = current_asset_name().expect("supported test host");
    let asset_url = format!("https://github.com/yt-dlp/yt-dlp/releases/download/{version}/{asset}");
    let sums_url =
        format!("https://github.com/yt-dlp/yt-dlp/releases/download/{version}/SHA2-256SUMS");
    let json = release_json(version, asset, &asset_url, &sums_url);
    let sums = match sums_override {
        Some(text) => text.to_owned(),
        None => format!("{}  {asset}\n", sha256(binary)),
    };
    fetch.insert(release_url, json.into_bytes());
    fetch.insert(&sums_url, sums.into_bytes());
    fetch.insert(&asset_url, binary.to_vec());
}

#[tokio::test]
async fn test_update_verifies_checksum_keeps_older_and_supports_use_older_ac1() {
    let root = tempfile::tempdir().expect("tempdir");
    let tools = root.path().join("tools");
    let binary = fake_yt_dlp_bytes();
    let fetch = MemoryFetch::new();
    let (_alive, stop) = running();

    let mut ytdlp = YtDlp::new(tools.clone());
    assert!(!ytdlp.is_enabled(), "off at the start");
    assert!(!ytdlp.set_use_older(true), "no older yet");

    // First install: version 2026.11.01
    let rel_v1 = "https://api.github.com/repos/yt-dlp/yt-dlp/releases/v1";
    serve_release(&fetch, rel_v1, "2026.11.01", &binary, None);
    let v1_path = ytdlp
        .update(rel_v1, stop.clone(), &fetch)
        .await
        .expect("v1 installed");
    assert!(v1_path.exists());
    assert_eq!(ytdlp.tool().version, "2026.11.01");
    assert_eq!(ytdlp.tool().licence, "Unlicense");
    assert!(ytdlp.older().is_none());

    // Second install: version 2026.12.01 with valid SHA-256
    let rel_v2 = "https://api.github.com/repos/yt-dlp/yt-dlp/releases/v2";
    serve_release(&fetch, rel_v2, "2026.12.01", &binary, None);
    let v2_path = ytdlp
        .update(rel_v2, stop.clone(), &fetch)
        .await
        .expect("v2 installed");

    assert!(v1_path.exists(), "older version still in tools/");
    assert!(v2_path.exists(), "new version installed in tools/");
    assert_ne!(v1_path, v2_path);
    assert_eq!(ytdlp.tool().version, "2026.12.01");
    assert_eq!(ytdlp.older(), Some(v1_path.as_path()));
    assert_eq!(ytdlp.active_path(), Some(v2_path.clone()));

    // PUT /tools/yt-dlp { use_older: true } switches active binary to the kept older version
    assert!(ytdlp.set_use_older(true));
    assert!(ytdlp.is_using_older());
    assert_eq!(ytdlp.active_path(), Some(v1_path.clone()));

    // And expanding now uses the older version directly
    let fixture = root.path().join("bbb.json");
    std::fs::write(&fixture, BBB_JSON).expect("write fixture");
    write_sidecar_cfg(&v1_path, &format!("ok:{}", fixture.display()));
    write_sidecar_cfg(&v2_path, "fail:1");
    ytdlp.set_enabled(true);

    let found = ytdlp
        .expand(&request("https://www.youtube.com/watch?v=bbb"), &DummyLane)
        .await
        .expect("older version runs");
    assert_eq!(found.len(), 2);
    assert_eq!(read_calls(&v1_path).len(), 1);
    assert_eq!(read_calls(&v2_path).len(), 0);

    // Switching back to new version works
    assert!(ytdlp.set_use_older(false));
    assert!(!ytdlp.is_using_older());
    assert_eq!(ytdlp.active_path(), Some(v2_path));

    // Re-updating to the same version does not clobber older with v2
    serve_release(&fetch, rel_v2, "2026.12.01", &binary, None);
    let _ = ytdlp
        .update(rel_v2, stop, &fetch)
        .await
        .expect("same version idempotent");
    assert_eq!(ytdlp.older(), Some(v1_path.as_path()));
    assert!(!fetch.seen_urls().is_empty());
}

#[test]
fn test_read_bbb_json_returns_1080_and_720_with_en_audio_ac2() {
    let entries = read(BBB_JSON).expect("read bbb.json");
    let summary: Vec<_> = entries
        .iter()
        .map(|entry| {
            let meta = media_meta(entry).expect("meta");
            (
                entry.name.as_str(),
                entry.kind,
                entry.size,
                meta.height,
                meta.audio,
            )
        })
        .collect();
    assert_eq!(
        summary,
        vec![
            (
                "Big Buck Bunny (1080p)",
                FoundKind::Media,
                Some(56_000_000),
                Some(1080),
                vec!["en".into()]
            ),
            (
                "Big Buck Bunny (720p)",
                FoundKind::Media,
                Some(30_000_000),
                Some(720),
                vec!["en".into()]
            ),
        ]
    );
}

#[test]
fn test_read_bbb_json_preserves_request_links_headers_and_audio_tracks() {
    let entries = read(BBB_JSON).expect("read bbb.json");
    let links: Vec<&str> = entries.iter().map(|e| e.request.link.as_str()).collect();
    assert_eq!(
        links,
        vec![
            "https://cdn.example.com/bbb-1080.mp4",
            "https://cdn.example.com/bbb-720.mp4",
        ]
    );
    assert_eq!(
        entries[0].request.page.as_deref(),
        Some("https://www.youtube.com/watch?v=bbb")
    );
    assert_eq!(entries[0].request.purpose, Purpose::Page);
    assert_eq!(
        entries[0].request.headers,
        vec![("User-Agent".into(), "xDownloader-Test/1.0".into())]
    );
    let meta = media_meta(&entries[0]).expect("meta");
    assert_eq!(meta.audio_tracks.len(), 1);
    assert_eq!(
        meta.audio_tracks[0].url,
        "https://cdn.example.com/bbb-en.m4a"
    );
}

async fn install_two_versions(
    root: &Path,
) -> (
    YtDlp,
    std::path::PathBuf,
    std::path::PathBuf,
    std::path::PathBuf,
) {
    let binary = fake_yt_dlp_bytes();
    let fetch = MemoryFetch::new();
    let (_alive, stop) = running();
    let mut ytdlp = YtDlp::new(root.join("tools")).with_enabled(true);
    let rel_v1 = "https://api.github.com/repos/yt-dlp/yt-dlp/releases/v1";
    let rel_v2 = "https://api.github.com/repos/yt-dlp/yt-dlp/releases/v2";
    serve_release(&fetch, rel_v1, "2026.11.01", &binary, None);
    let v1_path = ytdlp
        .update(rel_v1, stop.clone(), &fetch)
        .await
        .expect("v1");
    serve_release(&fetch, rel_v2, "2026.12.01", &binary, None);
    let v2_path = ytdlp.update(rel_v2, stop, &fetch).await.expect("v2");
    let fixture = root.join("bbb.json");
    std::fs::write(&fixture, BBB_JSON).expect("write fixture");
    (ytdlp, v1_path, v2_path, fixture)
}

#[tokio::test]
async fn test_new_version_failure_falls_back_to_older_once_ac3() {
    let root = tempfile::tempdir().expect("tempdir");
    let (ytdlp, v1_path, v2_path, fixture) = install_two_versions(root.path()).await;
    write_sidecar_cfg(&v2_path, "fail:1");
    write_sidecar_cfg(&v1_path, &format!("ok:{}", fixture.display()));

    let link = "https://www.youtube.com/watch?v=bbb";
    let found = ytdlp
        .expand(&request(link), &DummyLane)
        .await
        .expect("fallback succeeds");

    assert_eq!(found.len(), 2);
    assert_eq!(media_meta(&found[0]).expect("meta").height, Some(1080));
    assert_eq!(media_meta(&found[1]).expect("meta").height, Some(720));

    // Verify exact argument list including `--` before the link, and each binary asked once.
    let expected_call = format!("-J\t--no-exec\t--no-config\t--no-cache-dir\t--\t{link}");
    assert_eq!(read_calls(&v2_path), vec![expected_call.clone()]);
    assert_eq!(read_calls(&v1_path), vec![expected_call]);
}

#[tokio::test]
async fn test_wrong_checksum_keeps_old_version_in_use_ac3() {
    let root = tempfile::tempdir().expect("tempdir");
    let tools = root.path().join("tools");
    let binary = fake_yt_dlp_bytes();
    let fetch = MemoryFetch::new();
    let (_alive, stop) = running();

    let mut ytdlp = YtDlp::new(tools).with_enabled(true);
    let rel_v1 = "https://api.github.com/repos/yt-dlp/yt-dlp/releases/v1";
    serve_release(&fetch, rel_v1, "2026.11.01", &binary, None);
    let v1_path = ytdlp
        .update(rel_v1, stop.clone(), &fetch)
        .await
        .expect("v1");

    // Attempt update to v2 with a wrong checksum in SHA2-256SUMS
    let asset = current_asset_name().expect("host");
    let wrong_sums = format!("{}  {asset}\n", sha256(b"tampered"));
    let rel_v2 = "https://api.github.com/repos/yt-dlp/yt-dlp/releases/v2";
    serve_release(&fetch, rel_v2, "2026.12.01", &binary, Some(&wrong_sums));

    let err = ytdlp
        .update(rel_v2, stop, &fetch)
        .await
        .expect_err("wrong checksum must fail");
    assert_eq!(err, ToolError::Checksum);
    assert_eq!(ytdlp.tool().version, "2026.11.01");
    assert_eq!(ytdlp.active_path(), Some(v1_path.clone()));
    assert!(ytdlp.older().is_none());

    // Old version still works
    let fixture = root.path().join("bbb.json");
    std::fs::write(&fixture, BBB_JSON).expect("write fixture");
    write_sidecar_cfg(&v1_path, &format!("ok:{}", fixture.display()));
    let found = ytdlp
        .expand(&request("https://www.youtube.com/watch?v=bbb"), &DummyLane)
        .await
        .expect("old version still works");
    assert_eq!(found.len(), 2);
}

#[tokio::test]
async fn test_invalid_json_from_new_version_falls_back_to_older() {
    let root = tempfile::tempdir().expect("tempdir");
    let (ytdlp, v1_path, v2_path, fixture) = install_two_versions(root.path()).await;
    write_sidecar_cfg(&v2_path, "json:{not valid json");
    write_sidecar_cfg(&v1_path, &format!("ok:{}", fixture.display()));

    let found = ytdlp
        .expand(&request("https://www.youtube.com/watch?v=bbb"), &DummyLane)
        .await
        .expect("fallback succeeds after invalid json");
    assert_eq!(found.len(), 2);
    assert_eq!(read_calls(&v2_path).len(), 1);
    assert_eq!(read_calls(&v1_path).len(), 1);
}

#[tokio::test]
async fn test_fit_off_at_start_and_exact_when_enabled() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut ytdlp = YtDlp::new(root.path().join("tools"));

    assert_eq!(ytdlp.id(), "yt-dlp");
    assert_eq!(DEFAULT_TIMEOUT, Duration::from_secs(60));
    assert_eq!(MAX_OUTPUT_BYTES, 20_000_000);
    assert_eq!(
        ytdlp.fit(&request("https://www.youtube.com/watch?v=1")),
        Fit::No
    );

    // Disabled expand returns tool.off with name yt-dlp
    let err = ytdlp
        .expand(&request("https://www.youtube.com/watch?v=1"), &DummyLane)
        .await
        .expect_err("disabled");
    match err {
        SourceError::Permanent(f) => {
            assert_eq!(f.code, "tool.off");
            assert_eq!(f.values.get("name").map(String::as_str), Some("yt-dlp"));
        }
        other => panic!("unexpected error: {other:?}"),
    }

    ytdlp.set_enabled(true);
    assert_eq!(
        ytdlp.fit(&request("https://www.youtube.com/watch?v=1")),
        Fit::Exact
    );
    assert_eq!(ytdlp.fit(&request("https://youtu.be/abc")), Fit::Exact);
    assert_eq!(ytdlp.fit(&request("https://vimeo.com/12345")), Fit::Exact);
    assert_eq!(
        ytdlp.fit(&request("https://notyoutube.com/watch?v=1")),
        Fit::No
    );
    assert_eq!(ytdlp.fit(&request("https://example.com/file.zip")), Fit::No);
    assert_eq!(ytdlp.fit(&request("ftp://youtube.com/watch?v=1")), Fit::No);
    assert_eq!(ytdlp.fit(&request("not a url")), Fit::No);

    let custom = ytdlp.with_sites(vec!["custom.video".into()]);
    assert_eq!(
        custom.fit(&request("https://m.custom.video/v/1")),
        Fit::Exact
    );
    assert_eq!(
        custom.fit(&request("https://youtube.com/watch?v=1")),
        Fit::No
    );
}

#[tokio::test]
async fn test_timeout_and_output_limit_kill_child_and_never_leak_link() {
    let root = tempfile::tempdir().expect("tempdir");
    let tools = root.path().join("tools");
    let binary = fake_yt_dlp_bytes();
    let fetch = MemoryFetch::new();
    let (_alive, stop) = running();

    let mut ytdlp = YtDlp::new(tools)
        .with_enabled(true)
        .with_timeout(Duration::from_millis(200))
        .with_max_bytes(1024);
    let rel = "https://api.github.com/repos/yt-dlp/yt-dlp/releases/latest";
    serve_release(&fetch, rel, "2026.12.01", &binary, None);
    let bin_path = ytdlp.update(rel, stop, &fetch).await.expect("install");

    let secret_link = "https://www.youtube.com/watch?v=secret_token_xyz";

    // Timeout
    write_sidecar_cfg(&bin_path, "sleep:5000");
    let err = ytdlp
        .expand(&request(secret_link), &DummyLane)
        .await
        .expect_err("must time out");
    match err {
        SourceError::Permanent(f) => {
            assert_eq!(f.code, "source.interrupted");
            assert!(f.values.is_empty(), "must not leak link or path");
        }
        other => panic!("unexpected error: {other:?}"),
    }

    // Output limit exceeded
    write_sidecar_cfg(&bin_path, "flood:100000");
    let err = ytdlp
        .expand(&request(secret_link), &DummyLane)
        .await
        .expect_err("must fail on oversized output");
    match err {
        SourceError::Permanent(f) => {
            assert_eq!(f.code, "media.damaged");
            assert!(f.values.is_empty());
        }
        other => panic!("unexpected error: {other:?}"),
    }

    // Invalid UTF-8 output
    write_sidecar_cfg(&bin_path, "bad-utf8");
    let err = ytdlp
        .expand(&request(secret_link), &DummyLane)
        .await
        .expect_err("must fail on invalid utf-8");
    match err {
        SourceError::Permanent(f) => assert_eq!(f.code, "media.damaged"),
        other => panic!("unexpected error: {other:?}"),
    }
}

#[tokio::test]
async fn test_expand_error_paths_bad_link_no_binary_and_both_fail() {
    let root = tempfile::tempdir().expect("tempdir");
    let tools = root.path().join("tools");

    // Enabled but no binary installed yet
    let empty = YtDlp::new(tools.clone()).with_enabled(true);
    assert!(empty.active_path().is_none());
    let err = empty
        .expand(&request("https://www.youtube.com/watch?v=1"), &DummyLane)
        .await
        .expect_err("no binary");
    match err {
        SourceError::Permanent(f) => assert_eq!(f.code, "tool.no_build"),
        other => panic!("unexpected: {other:?}"),
    }

    // Bad link refused before running any binary
    let err = empty
        .expand(&request("file:///etc/passwd"), &DummyLane)
        .await
        .expect_err("bad link");
    match err {
        SourceError::Permanent(f) => assert_eq!(f.code, "source.bad_link"),
        other => panic!("unexpected: {other:?}"),
    }

    // Missing binary on disk + missing older -> both fail cleanly
    let tool = xd_tool_kit::Tool {
        name: "yt-dlp",
        version: "2026.12.01".into(),
        link: "https://example.com/yt-dlp".into(),
        sha256: "a".repeat(64),
        licence: "Unlicense",
    };
    let missing_old = tools.join("yt-dlp-missing");
    let broken = YtDlp::from_installed(tool, Some(missing_old), tools).with_enabled(true);
    let err = broken
        .expand(&request("https://www.youtube.com/watch?v=1"), &DummyLane)
        .await
        .expect_err("both missing");
    match err {
        SourceError::Permanent(f) => assert_eq!(f.code, "source.crashed"),
        other => panic!("unexpected: {other:?}"),
    }
}

#[test]
fn test_release_asset_selection_for_supported_and_unsupported_hosts() {
    assert_eq!(
        GITHUB_LATEST_RELEASE_URL,
        "https://api.github.com/repos/yt-dlp/yt-dlp/releases/latest"
    );
    let cases = [
        ("linux", "x86_64", Some("yt-dlp_linux")),
        ("linux", "aarch64", Some("yt-dlp_linux_aarch64")),
        ("macos", "x86_64", Some("yt-dlp_macos")),
        ("macos", "aarch64", Some("yt-dlp_macos")),
        ("windows", "x86_64", Some("yt-dlp.exe")),
        ("windows", "aarch64", None),
        ("freebsd", "x86_64", None),
    ];
    let actual: Vec<_> = cases
        .iter()
        .map(|&(os, arch, _)| asset_name_for(os, arch))
        .collect();
    let expected: Vec<_> = cases.iter().map(|&(_, _, want)| want).collect();
    assert_eq!(actual, expected);
}

#[test]
fn test_checksum_lookup_and_weekly_cadence() {
    let hash_lin = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let hash_win = "ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789";
    let sums = format!(
        "\n{hash_lin}  yt-dlp_linux\r\n{hash_win} *./yt-dlp.exe\r\nshort  yt-dlp_macos\n{hash_lin}  yt-dlp_linux extra\n"
    );
    assert_eq!(
        find_checksum(&sums, "yt-dlp_linux").as_deref(),
        Some(hash_lin)
    );
    assert_eq!(
        find_checksum(&sums, "yt-dlp.exe").as_deref(),
        Some(hash_win.to_ascii_lowercase().as_str())
    );
    assert_eq!(find_checksum(&sums, "yt-dlp_macos"), None);
    assert_eq!(find_checksum(&sums, "yt-dlp_linux_aarch64"), None);

    let cadence = [
        update_due(None, 0),
        update_due(Some(1_000), 1_000 + WEEK_MS - 1),
        update_due(Some(1_000), 1_000 + WEEK_MS),
        update_due(Some(1_000), 1_000 + WEEK_MS + 5_000),
        update_due(Some(10_000), 5_000),
    ];
    assert_eq!(cadence, [true, false, true, true, false]);
}

#[test]
fn test_parse_release_build_tool_and_default_sites() {
    let hash_lin = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let sums = format!("{hash_lin}  yt-dlp_linux\n");
    let json = release_json(
        "2026.12.01",
        "yt-dlp_linux",
        "https://github.com/yt-dlp/yt-dlp/releases/download/2026.12.01/yt-dlp_linux",
        "https://github.com/yt-dlp/yt-dlp/releases/download/2026.12.01/SHA2-256SUMS",
    );
    let plan = parse_release(&json, "linux", "x86_64").expect("plan");
    let tool = build_tool(&plan, &sums).expect("tool");
    assert_eq!(
        (
            tool.name,
            tool.version.as_str(),
            tool.sha256.as_str(),
            tool.licence
        ),
        ("yt-dlp", "2026.12.01", hash_lin, "Unlicense")
    );
    assert_eq!(build_tool(&plan, "wrong"), Err(ToolError::Checksum));
    assert_eq!(
        parse_release(&json, "freebsd", "x86_64"),
        Err(ToolError::NotForThisSystem)
    );
    assert_eq!(
        parse_release(&json, "windows", "x86_64"),
        Err(ToolError::NotForThisSystem)
    );
    assert_eq!(
        parse_release("not json", "linux", "x86_64"),
        Err(ToolError::Network(Failure::new("source.bad_response")))
    );
    let default = default_sites();
    assert!(matches_site("https://WWW.YOUTUBE.COM/watch?v=1", &default));
    assert!(!matches_site(
        "https://evil-youtube.com/watch?v=1",
        &default
    ));
}

#[test]
fn test_read_rejects_invalid_and_empty_inputs() {
    assert_eq!(read("not json").unwrap_err().code, "media.damaged");
    assert_eq!(read("[]").unwrap_err().code, "media.damaged");
    assert_eq!(read("{}").unwrap_err().code, "media.empty");
}

#[test]
fn test_read_handles_muxed_and_audio_only_outputs() {
    let muxed = serde_json::json!({
        "title": "Clip",
        "formats": [{
            "format_id": "22",
            "url": "https://cdn.example.com/clip-720.mp4",
            "ext": "mp4",
            "height": 720,
            "vcodec": "avc1",
            "acodec": "mp4a",
            "language": "vi",
            "filesize_approx": 12345
        }]
    })
    .to_string();
    let entries = read(&muxed).expect("muxed");
    let meta = media_meta(&entries[0]).expect("meta");
    assert_eq!(
        (
            entries.len(),
            entries[0].size,
            meta.height,
            meta.audio,
            meta.audio_tracks.is_empty()
        ),
        (1, Some(12345), Some(720), vec!["vi".into()], true)
    );

    let audio_only = serde_json::json!({
        "id": "track1",
        "formats": [{
            "format_id": "a1",
            "url": "https://cdn.example.com/song.opus",
            "ext": "opus",
            "vcodec": "none",
            "acodec": "opus",
            "language": "en",
            "filesize": 3000
        }]
    })
    .to_string();
    let entries = read(&audio_only).expect("audio only");
    let meta = media_meta(&entries[0]).expect("meta");
    assert_eq!(
        (
            entries.len(),
            entries[0].name.as_str(),
            meta.height,
            meta.audio
        ),
        (1, "track1 (audio)", None, vec!["en".into()])
    );
}

#[test]
fn test_read_handles_direct_url_and_playlist() {
    let direct = serde_json::json!({
        "title": "Direct",
        "format_id": "best",
        "url": "https://cdn.example.com/direct.mp4",
        "ext": "mp4",
        "height": 480
    })
    .to_string();
    let entries = read(&direct).expect("direct");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].name, "Direct (480p)");

    let playlist = serde_json::json!({
        "_type": "playlist",
        "title": "My List",
        "entries": [
            { "title": "Part 1", "url": "https://cdn.example.com/p1.mp4", "height": 1080 },
            { "title": "Part 2", "url": "https://cdn.example.com/p2.mp4", "height": 720 }
        ]
    })
    .to_string();
    let entries = read(&playlist).expect("playlist");
    assert_eq!(entries.len(), 2);
}

#[tokio::test]
async fn test_update_handles_fetch_errors_and_stop() {
    let root = tempfile::tempdir().expect("tempdir");
    let fetch = MemoryFetch::new();
    let mut ytdlp = YtDlp::new(root.path().join("tools"));

    // Release URL fails to fetch
    let (tx, stop) = running();
    let err = ytdlp
        .update("https://api.github.com/missing", stop.clone(), &fetch)
        .await
        .expect_err("missing");
    assert_eq!(err, ToolError::Network(Failure::new("source.missing")));

    // Stream breaks mid-body
    fetch.insert_response(
        "https://api.github.com/breaks",
        ServedResponse::Breaks(b"{\"tag_name\":".to_vec()),
    );
    let err = ytdlp
        .update("https://api.github.com/breaks", stop.clone(), &fetch)
        .await
        .expect_err("breaks");
    assert_eq!(err, ToolError::Network(Failure::new("source.interrupted")));

    // Auth error on release fetch
    fetch.insert_response(
        "https://api.github.com/auth",
        ServedResponse::Error(SourceError::AuthRequired),
    );
    let err = ytdlp
        .update("https://api.github.com/auth", stop.clone(), &fetch)
        .await
        .expect_err("auth required");
    assert_eq!(err, ToolError::Network(Failure::new("source.sign_in")));

    // Stopped while waiting for release JSON
    fetch.insert_response("https://api.github.com/hangs", ServedResponse::Hangs);
    let _ = tx.send(true);
    let err = ytdlp
        .update("https://api.github.com/hangs", stop, &fetch)
        .await
        .expect_err("stopped");
    assert_eq!(err, ToolError::Network(Failure::new("tool.stopped")));
}
