//! Pure rules for `yt-dlp` GitHub release selection, `SHA2-256SUMS` lookup and weekly cadence.

use serde::Deserialize;
use xd_core::control::Failure;
use xd_tool_kit::{Tool, ToolError};

use crate::domain::sites::is_http_url;

/// Official GitHub API URL for the latest `yt-dlp` release.
pub const GITHUB_LATEST_RELEASE_URL: &str =
    "https://api.github.com/repos/yt-dlp/yt-dlp/releases/latest";

/// One week in milliseconds (`7 * 24 * 60 * 60 * 1000`).
pub const WEEK_MS: i64 = 7 * 24 * 60 * 60 * 1_000;

const SUMS_ASSET: &str = "SHA2-256SUMS";

/// Parsed release metadata needed to verify and fetch a `yt-dlp` binary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleasePlan {
    /// Release tag / version string, such as `2026.12.01`.
    pub version: String,
    /// Platform-specific binary asset name in the release.
    pub asset_name: &'static str,
    /// Direct download URL of the binary asset.
    pub asset_url: String,
    /// Direct download URL of the `SHA2-256SUMS` file.
    pub sums_url: String,
}

#[derive(Deserialize)]
struct ReleaseAsset {
    name: String,
    browser_download_url: String,
}

#[derive(Deserialize)]
struct GithubRelease {
    tag_name: String,
    #[serde(default)]
    assets: Vec<ReleaseAsset>,
}

fn bad_response() -> ToolError {
    ToolError::Network(Failure::new("source.bad_response"))
}

fn find_asset_url(assets: &[ReleaseAsset], name: &str) -> Option<String> {
    assets
        .iter()
        .find(|asset| asset.name == name && is_http_url(&asset.browser_download_url))
        .map(|asset| asset.browser_download_url.clone())
}

fn is_sha256_hex(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

fn checksum_line(line: &str, asset_name: &str) -> Option<String> {
    let mut parts = line.split_whitespace();
    let hash = parts.next()?;
    let raw_name = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    let clean_name = raw_name.trim_start_matches('*').trim_start_matches("./");
    if clean_name != asset_name || !is_sha256_hex(hash) {
        return None;
    }
    Some(hash.to_ascii_lowercase())
}

/// Returns the `yt-dlp` release asset name for `(os, arch)`, or `None` if unsupported.
#[must_use]
pub fn asset_name_for(os: &str, arch: &str) -> Option<&'static str> {
    match (os, arch) {
        ("linux", "x86_64") => Some("yt-dlp_linux"),
        ("linux", "aarch64") => Some("yt-dlp_linux_aarch64"),
        ("macos", "x86_64" | "aarch64") => Some("yt-dlp_macos"),
        ("windows", "x86_64") => Some("yt-dlp.exe"),
        _ => None,
    }
}

/// Returns the `yt-dlp` release asset name for the current operating system and architecture.
#[must_use]
pub fn current_asset_name() -> Option<&'static str> {
    asset_name_for(std::env::consts::OS, std::env::consts::ARCH)
}

/// Parses a GitHub release JSON payload for `(os, arch)`.
///
/// # Errors
/// [`ToolError::NotForThisSystem`] if the system or asset is missing; [`ToolError::Network`] with
/// `source.bad_response` if the JSON is malformed or lacks `SHA2-256SUMS`.
pub fn parse_release(json: &str, os: &str, arch: &str) -> Result<ReleasePlan, ToolError> {
    let asset_name = asset_name_for(os, arch).ok_or(ToolError::NotForThisSystem)?;
    let release: GithubRelease = serde_json::from_str(json).map_err(|_| bad_response())?;
    let version = release.tag_name.trim().to_owned();
    if version.is_empty() {
        return Err(bad_response());
    }
    let asset_url =
        find_asset_url(&release.assets, asset_name).ok_or(ToolError::NotForThisSystem)?;
    let sums_url = find_asset_url(&release.assets, SUMS_ASSET).ok_or_else(bad_response)?;
    Ok(ReleasePlan {
        version,
        asset_name,
        asset_url,
        sums_url,
    })
}

/// Finds the lowercase 64-character hex SHA-256 for `asset_name` inside `SHA2-256SUMS` text.
#[must_use]
pub fn find_checksum(sums_text: &str, asset_name: &str) -> Option<String> {
    sums_text
        .lines()
        .find_map(|line| checksum_line(line, asset_name))
}

/// Builds a [`Tool`] ready for `xd_tool_kit::ensure` from a [`ReleasePlan`] and `SHA2-256SUMS`.
///
/// # Errors
/// [`ToolError::Checksum`] when `SHA2-256SUMS` does not contain a valid SHA-256 for the asset.
pub fn build_tool(plan: &ReleasePlan, sums_text: &str) -> Result<Tool, ToolError> {
    let sha256 = find_checksum(sums_text, plan.asset_name).ok_or(ToolError::Checksum)?;
    Ok(Tool {
        name: "yt-dlp",
        version: plan.version.clone(),
        link: plan.asset_url.clone(),
        sha256,
        licence: "Unlicense",
    })
}

/// Returns whether a weekly update check is due at `now_ms` given `last_checked_ms`.
#[must_use]
pub fn update_due(last_checked_ms: Option<i64>, now_ms: i64) -> bool {
    match last_checked_ms {
        None => true,
        Some(last) => now_ms.saturating_sub(last) >= WEEK_MS,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_release_rejects_empty_tag_and_missing_sums() {
        let empty_tag = r#"{"tag_name":"   ","assets":[]}"#;
        assert_eq!(
            parse_release(empty_tag, "linux", "x86_64"),
            Err(bad_response())
        );

        let no_sums = r#"{
            "tag_name":"2026.12.01",
            "assets":[{"name":"yt-dlp_linux","browser_download_url":"https://example.com/yt-dlp_linux"}]
        }"#;
        assert_eq!(
            parse_release(no_sums, "linux", "x86_64"),
            Err(bad_response())
        );

        let bad_hex = format!("{}  yt-dlp_linux", "z".repeat(64));
        assert_eq!(find_checksum(&bad_hex, "yt-dlp_linux"), None);
        assert_eq!(find_checksum("only_one_token", "yt-dlp_linux"), None);
    }
}
