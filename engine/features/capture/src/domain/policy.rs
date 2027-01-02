//! Pure capture policy rules: decides whether the engine takes a download or leaves it to the
//! browser, in the fixed order `off`, `private`, `key`, `once`, `site`, `inline`, `type`, `small`.
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::json;
use url::Url;
use utoipa::ToSchema;
use xd_core::control::Event;

/// The module event emitted whenever the capture policy changes.
pub const POLICY_CHANGED_EVENT: &str = "capture.policy_changed";

/// Default minimum file size (512 KB, 1 KB = 1,000 bytes) from V50.
pub const DEFAULT_MIN_BYTES: u64 = 512_000;

/// Default file types from V50.
const DEFAULT_TYPES: [&str; 10] = [
    "zip", "rar", "7z", "exe", "msi", "iso", "mp4", "mkv", "mp3", "pdf",
];

/// Whether the engine takes a click or leaves it to the browser.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Offer the download to the engine.
    Take,
    /// Leave the download to the browser for `reason`.
    Leave {
        /// First rule that declined capture.
        reason: Reason,
    },
}

/// Modifier key that skips capture for one click.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum BypassKey {
    /// Alt key.
    Alt,
    /// Ctrl key.
    Ctrl,
    /// Shift key.
    Shift,
}

/// Why a link was left to the browser or held instead of captured immediately.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// Browser capture is switched off.
    Off,
    /// File type is not in the configured list.
    Type,
    /// Known size is smaller than `min_bytes`.
    Small,
    /// Site is in `skip_sites`.
    Site,
    /// Bypass key was held during the click.
    Key,
    /// Download started in a private window while `private_windows` is off.
    Private,
    /// Browser opens the file inline and `take_inline` is off.
    Inline,
    /// Link is known to work only once.
    Once,
    /// Site asked for a human check (reported by XDWL-305).
    HumanCheck,
    /// Engine was unreachable (kept in extension session storage).
    EngineOff,
    /// Browser cookie permission was missing.
    Cookie,
}

const ALL_REASONS: [Reason; 11] = [
    Reason::Off,
    Reason::Type,
    Reason::Small,
    Reason::Site,
    Reason::Key,
    Reason::Private,
    Reason::Inline,
    Reason::Once,
    Reason::HumanCheck,
    Reason::EngineOff,
    Reason::Cookie,
];

impl Reason {
    /// Wire and API name of this reason.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Type => "type",
            Self::Small => "small",
            Self::Site => "site",
            Self::Key => "key",
            Self::Private => "private",
            Self::Inline => "inline",
            Self::Once => "once",
            Self::HumanCheck => "human_check",
            Self::EngineOff => "engine_off",
            Self::Cookie => "cookie",
        }
    }

    /// Parses a wire reason name.
    #[must_use]
    pub fn of(raw: &str) -> Option<Self> {
        ALL_REASONS.into_iter().find(|reason| reason.name() == raw)
    }
}

/// Site-specific override for capture types, size threshold, and inline handling.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CaptureRule {
    /// Host or parent domain this rule applies to.
    pub site: String,
    /// Allowed file types or MIME patterns for this site.
    pub types: Vec<String>,
    /// Minimum byte size for this site.
    pub min_bytes: u64,
    /// Whether top-level inline media on this site is captured.
    pub take_inline: bool,
}

/// Rules that decide what the extension and engine capture.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    /// Master switch for browser download capture.
    pub enabled: bool,
    /// Allowed file extensions or MIME types/wildcards.
    pub types: Vec<String>,
    /// Minimum file size in bytes (files without a known size are taken).
    pub min_bytes: u64,
    /// Hosts (and their subdomains) that are never captured.
    pub skip_sites: Vec<String>,
    /// Hosts where the floating/inline offer button is hidden.
    pub hidden_button_sites: Vec<String>,
    /// Modifier key that skips capture for one click.
    pub bypass_key: BypassKey,
    /// Whether private/incognito windows may be captured.
    pub private_windows: bool,
    /// Whether files the browser opens inline (PDF, audio, video) are captured.
    pub take_inline: bool,
    /// Whether clipboard watching is enabled.
    pub clipboard: bool,
    /// Whether signed site capture rules are fetched once a day; off only stops the fetching, the rules in use stay. A refused file is only logged, with one of the codes rules.signature, rules.invalid, rules.revoked, rules.expired, rules.old or rules.unavailable.
    pub update_rules: bool,
    /// Per-site overrides.
    pub site_rules: Vec<CaptureRule>,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            enabled: true,
            types: DEFAULT_TYPES.iter().map(|t| (*t).to_owned()).collect(),
            min_bytes: DEFAULT_MIN_BYTES,
            skip_sites: Vec::new(),
            hidden_button_sites: Vec::new(),
            bypass_key: BypassKey::Alt,
            private_windows: false,
            take_inline: true,
            clipboard: false,
            update_rules: true,
            site_rules: Vec::new(),
        }
    }
}

/// Policy with its revision, as returned by `GET` and `PATCH /capture-policy`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CapturePolicy {
    /// Master switch for browser download capture.
    pub enabled: bool,
    /// Allowed file extensions or MIME types/wildcards.
    pub types: Vec<String>,
    /// Minimum file size in bytes.
    pub min_bytes: u64,
    /// Hosts that are never captured.
    pub skip_sites: Vec<String>,
    /// Hosts where the offer button is hidden.
    pub hidden_button_sites: Vec<String>,
    /// Modifier key that skips capture for one click.
    pub bypass_key: BypassKey,
    /// Whether private windows may be captured.
    pub private_windows: bool,
    /// Whether inline files (PDF, audio, video) are captured.
    pub take_inline: bool,
    /// Whether clipboard watching is enabled.
    pub clipboard: bool,
    /// Whether the engine fetches a newer signed rule file once a day. Off: nothing is fetched and the
    /// rules that are already in use stay in use. A file that is refused is only logged, with the code
    /// `rules.signature`, `rules.invalid`, `rules.revoked`, `rules.expired`, `rules.old` or `rules.unavailable`.
    pub update_rules: bool,
    /// Per-site overrides.
    pub site_rules: Vec<CaptureRule>,
    /// Optimistic concurrency revision (sent as `ETag` and checked via `If-Match`).
    pub revision: u64,
}

impl CapturePolicy {
    /// Builds the API representation from a [`Policy`] and its revision.
    #[must_use]
    pub fn from_policy(policy: Policy, revision: u64) -> Self {
        Self {
            enabled: policy.enabled,
            types: policy.types,
            min_bytes: policy.min_bytes,
            skip_sites: policy.skip_sites,
            hidden_button_sites: policy.hidden_button_sites,
            bypass_key: policy.bypass_key,
            private_windows: policy.private_windows,
            take_inline: policy.take_inline,
            clipboard: policy.clipboard,
            update_rules: policy.update_rules,
            site_rules: policy.site_rules,
            revision,
        }
    }

    /// Converts back into the domain [`Policy`].
    #[must_use]
    pub fn into_policy(self) -> Policy {
        Policy {
            enabled: self.enabled,
            types: self.types,
            min_bytes: self.min_bytes,
            skip_sites: self.skip_sites,
            hidden_button_sites: self.hidden_button_sites,
            bypass_key: self.bypass_key,
            private_windows: self.private_windows,
            take_inline: self.take_inline,
            clipboard: self.clipboard,
            update_rules: self.update_rules,
            site_rules: self.site_rules,
        }
    }
}

/// Facts observed for one candidate download or response.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seen {
    /// Full URL of the file.
    pub link: String,
    /// Hostname of the site (falls back to the host of `link` when empty).
    pub site: String,
    /// File name if known (falls back to the path basename of `link` when empty).
    pub name: String,
    /// Response `Content-Type` header value if known.
    pub content_type: Option<String>,
    /// File size in bytes if known (`None` means unknown and is taken).
    pub size: Option<u64>,
    /// HTTP method (`GET`, `POST`, ...).
    pub method: String,
    /// Whether the request originated in a private/incognito window.
    pub private: bool,
    /// Whether the configured bypass key was held.
    pub key_held: bool,
    /// Whether the browser would open the response inline.
    pub inline: bool,
    /// Whether the link is known to work only once.
    pub once: bool,
}

/// One link that was left to the browser or refused, with the reason.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CaptureMiss {
    /// RFC 3339 UTC timestamp when the link was left.
    pub at: String,
    /// URL of the file.
    pub link: String,
    /// Referring page URL (empty when unknown).
    pub page: String,
    /// File name (empty when unknown).
    pub name: String,
    /// Hostname of the site.
    pub site: String,
    /// Why it was not captured.
    pub reason: Reason,
}

/// Extracts a normalized lowercase hostname from a URL or host/wildcard pattern.
#[must_use]
pub fn site_of(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.contains("://") {
        return Url::parse(trimmed)
            .ok()
            .and_then(|url| url.host_str().map(str::to_ascii_lowercase))
            .map(|host| host.trim_end_matches('.').to_owned())
            .unwrap_or_default();
    }
    let stripped = trimmed
        .strip_prefix("*.")
        .or_else(|| trimmed.strip_prefix('.'))
        .unwrap_or(trimmed);
    let cut = stripped
        .find(['/', '?', '#', ':'])
        .unwrap_or(stripped.len());
    stripped[..cut].trim_end_matches('.').to_ascii_lowercase()
}

/// True when `host` equals `site` or is a subdomain of `site`.
#[must_use]
pub fn on_site(host: &str, site: &str) -> bool {
    let wanted = site_of(site);
    if wanted.is_empty() || host.is_empty() {
        return false;
    }
    host == wanted
        || (host.len() > wanted.len()
            && host.ends_with(&wanted)
            && host.as_bytes()[host.len() - wanted.len() - 1] == b'.')
}

/// Extracts the last path segment from a URL, ignoring query string and fragment.
#[must_use]
pub fn name_from_link(link: &str) -> String {
    let without_fragment = link.split('#').next().unwrap_or(link);
    let without_query = without_fragment
        .split('?')
        .next()
        .unwrap_or(without_fragment);
    let path = Url::parse(without_query)
        .ok()
        .map(|url| url.path().to_owned())
        .unwrap_or_else(|| without_query.to_owned());
    path.rsplit('/').next().unwrap_or_default().to_owned()
}

fn ext_from_segment(segment: &str) -> Option<String> {
    let base = segment.rsplit(['/', '\\']).next().unwrap_or(segment);
    let dot = base.rfind('.')?;
    if dot == 0 || dot + 1 >= base.len() {
        return None;
    }
    Some(base[dot + 1..].to_ascii_lowercase())
}

fn ext_of(name: &str, link: &str) -> Option<String> {
    ext_from_segment(name).or_else(|| ext_from_segment(&name_from_link(link)))
}

fn media_type(raw: &str) -> String {
    raw.split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
}

fn mime_for_ext(ext: &str) -> &'static [&'static str] {
    match ext {
        "pdf" => &["application/pdf"],
        "mp3" => &["audio/mpeg", "audio/mp3"],
        "mp4" => &["video/mp4"],
        "mkv" => &["video/x-matroska"],
        "zip" => &["application/zip", "application/x-zip-compressed"],
        "rar" => &["application/vnd.rar", "application/x-rar-compressed"],
        "7z" => &["application/x-7z-compressed"],
        "iso" => &["application/x-iso9660-image"],
        "exe" => &[
            "application/vnd.microsoft.portable-executable",
            "application/x-msdownload",
        ],
        "msi" => &["application/x-msi"],
        "flac" => &["audio/flac"],
        "m4a" => &["audio/mp4"],
        "ogg" => &["audio/ogg"],
        "wav" => &["audio/wav"],
        "aac" => &["audio/aac"],
        "opus" => &["audio/opus"],
        "webm" => &["video/webm"],
        "mov" => &["video/quicktime"],
        "avi" => &["video/x-msvideo"],
        _ => &[],
    }
}

fn mime_matches(actual: &str, pattern: &str) -> bool {
    if let Some(prefix) = pattern.strip_suffix('*') {
        actual.starts_with(prefix)
    } else {
        actual == pattern
    }
}

fn listed_type(ext: Option<&str>, mime: Option<&str>, raw_wanted: &str) -> bool {
    let cleaned = media_type(raw_wanted);
    let wanted = cleaned.strip_prefix('.').unwrap_or(&cleaned);
    if wanted.is_empty() {
        return false;
    }
    if wanted == "*" || wanted == "*/*" {
        return true;
    }
    if wanted.contains('/') {
        return mime.is_some_and(|m| mime_matches(m, wanted))
            || ext.is_some_and(|e| mime_for_ext(e).iter().any(|m| mime_matches(m, wanted)));
    }
    if wanted == "audio" || wanted == "video" {
        let pattern = format!("{wanted}/*");
        return mime.is_some_and(|m| mime_matches(m, &pattern))
            || ext.is_some_and(|e| mime_for_ext(e).iter().any(|m| mime_matches(m, &pattern)));
    }
    ext == Some(wanted) || mime.is_some_and(|m| mime_for_ext(wanted).contains(&m))
}

fn type_allowed(types: &[String], seen: &Seen) -> bool {
    if types.is_empty() {
        return false;
    }
    let ext = ext_of(&seen.name, &seen.link);
    let mime = seen
        .content_type
        .as_deref()
        .map(media_type)
        .filter(|value| !value.is_empty());
    if ext.is_none() && mime.is_none() {
        return !seen.inline;
    }
    types
        .iter()
        .any(|wanted| listed_type(ext.as_deref(), mime.as_deref(), wanted))
}

fn seen_host(seen: &Seen) -> String {
    let explicit = site_of(&seen.site);
    if explicit.is_empty() {
        site_of(&seen.link)
    } else {
        explicit
    }
}

fn check_effective(policy: &Policy, signed: &[CaptureRule], host: &str, seen: &Seen) -> Decision {
    let rule = (!host.is_empty())
        .then(|| {
            let mine = |rule: &&CaptureRule| on_site(host, &rule.site);
            policy
                .site_rules
                .iter()
                .find(mine)
                .or_else(|| signed.iter().find(mine))
        })
        .flatten();
    let take_inline = rule.map_or(policy.take_inline, |r| r.take_inline);
    if seen.inline && !take_inline {
        return Decision::Leave {
            reason: Reason::Inline,
        };
    }
    let types = rule.map_or(policy.types.as_slice(), |r| r.types.as_slice());
    if !type_allowed(types, seen) {
        return Decision::Leave {
            reason: Reason::Type,
        };
    }
    let min_bytes = rule.map_or(policy.min_bytes, |r| r.min_bytes);
    if seen.size.is_some_and(|size| size < min_bytes) {
        return Decision::Leave {
            reason: Reason::Small,
        };
    }
    Decision::Take
}

/// Decides whether the engine takes `seen` under `policy`, or leaves it to the browser.
///
/// Checks run in the fixed order: `off`, `private`, `key`, `once`, `site`, `inline`, `type`,
/// `small`. A download without a known size passes the `small` check.
#[must_use]
pub fn decide(policy: &Policy, seen: &Seen) -> Decision {
    decide_with(policy, &[], seen)
}

/// [`decide`] with the verified rules of the signed rule file as a third input.
///
/// For the site of the link the first match wins: the rules of the user in
/// `policy.site_rules`, then `signed`, then the global values of the policy. `update_rules` only
/// stops the fetching of a new file; the signed rules that are in use are always read.
#[must_use]
pub fn decide_with(policy: &Policy, signed: &[CaptureRule], seen: &Seen) -> Decision {
    if !policy.enabled {
        return Decision::Leave {
            reason: Reason::Off,
        };
    }
    if seen.private && !policy.private_windows {
        return Decision::Leave {
            reason: Reason::Private,
        };
    }
    if seen.key_held {
        return Decision::Leave {
            reason: Reason::Key,
        };
    }
    if seen.once {
        return Decision::Leave {
            reason: Reason::Once,
        };
    }
    let host = seen_host(seen);
    if !host.is_empty() && policy.skip_sites.iter().any(|site| on_site(&host, site)) {
        return Decision::Leave {
            reason: Reason::Site,
        };
    }
    check_effective(policy, signed, &host, seen)
}

/// True when `raw` is a non-empty site pattern without whitespace or control characters.
#[must_use]
pub fn valid_site(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }
    !site_of(trimmed).is_empty()
}

/// True when `raw` is a non-empty file type or MIME pattern.
#[must_use]
pub fn valid_type(raw: &str) -> bool {
    let cleaned = media_type(raw);
    let wanted = cleaned.strip_prefix('.').unwrap_or(&cleaned);
    !wanted.is_empty() && !wanted.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// Validates a complete [`Policy`], returning the first invalid field name on failure.
///
/// # Errors
/// Returns the field name (`types`, `skip_sites`, `hidden_button_sites`, `site_rules`).
pub fn validate_policy(policy: &Policy) -> Result<(), &'static str> {
    if !policy.types.iter().all(|t| valid_type(t)) {
        return Err("types");
    }
    if !policy.skip_sites.iter().all(|s| valid_site(s)) {
        return Err("skip_sites");
    }
    if !policy.hidden_button_sites.iter().all(|s| valid_site(s)) {
        return Err("hidden_button_sites");
    }
    for rule in &policy.site_rules {
        if !valid_site(&rule.site) || !rule.types.iter().all(|t| valid_type(t)) {
            return Err("site_rules");
        }
    }
    Ok(())
}

/// Formats UTC milliseconds since 1970 as an RFC 3339 timestamp.
#[must_use]
pub fn format_timestamp(ms: i64) -> String {
    Timestamp::from_millisecond(ms)
        .unwrap_or(Timestamp::UNIX_EPOCH)
        .to_string()
}

/// Parses an RFC 3339 timestamp into UTC milliseconds since 1970.
#[must_use]
pub fn parse_timestamp(raw: &str) -> Option<i64> {
    raw.parse::<Timestamp>().ok().map(Timestamp::as_millisecond)
}

/// Builds a [`Seen`] from the fields of a `POST /captures` request.
#[must_use]
pub fn seen_from_capture(
    link: &str,
    method: &str,
    name: Option<&str>,
    size: Option<u64>,
    private: bool,
) -> Seen {
    let resolved_name = name
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| name_from_link(link));
    Seen {
        link: link.to_owned(),
        site: site_of(link),
        name: resolved_name,
        content_type: None,
        size,
        method: method.to_owned(),
        private,
        key_held: false,
        inline: false,
        once: false,
    }
}

/// Builds the `capture.policy_changed` module event carrying the full updated policy.
#[must_use]
pub fn policy_changed_event(policy: &CapturePolicy) -> Event {
    Event::Module {
        name: POLICY_CHANGED_EVENT.to_owned(),
        version: 1,
        subject: "capture_policy".to_owned(),
        data: json!(policy),
    }
}
