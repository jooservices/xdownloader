//! The error report: a text the user may send to us. It is built from a list of allowed kinds of
//! value and never by removing what is private, so something new that is private cannot get in.
use std::collections::{BTreeMap, HashSet};
use std::sync::LazyLock;

use xd_store_kit::{Pool, StoreError};

use crate::domain::moment::rfc3339;
use crate::store::log::since;

/// The fewest hours a report may cover.
pub const LEAST_HOURS: i64 = 1;
/// The most hours a report may cover.
pub const MOST_HOURS: i64 = 24;
/// The most events in one report.
const MOST_EVENTS: usize = 200;
const HOUR: i64 = 3_600_000;
const UNKNOWN: &str = "unknown";
const LONGEST_NAME: usize = 32;
const LONGEST_NUMBER: usize = 20;
const CODES: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../api/errors.toml"
));

/// What the report says about the engine and the system.
pub trait Build: Send + Sync {
    /// The version of the engine.
    fn engine(&self) -> String;
    /// The version of the Web UI.
    fn web(&self) -> String;
    /// The operating system, for example `linux`.
    fn system(&self) -> String;
    /// The processor family, for example `x86_64`.
    fn arch(&self) -> String;
    /// Every module with its version.
    fn modules(&self) -> Vec<(String, String)>;
    /// Now, as Unix time in milliseconds.
    fn now(&self) -> i64;
}

/// One thing that happened, with numbers and codes only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HiddenEvent {
    /// Unix time in milliseconds.
    pub at: i64,
    /// What happened, a code of `api/errors.toml`.
    pub code: String,
    /// Numbers and codes that belong to it.
    pub values: BTreeMap<String, String>,
}

/// The report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    /// Version of the engine.
    pub engine: String,
    /// Version of the Web UI.
    pub web: String,
    /// The operating system.
    pub system: String,
    /// The processor family.
    pub arch: String,
    /// Module and version.
    pub modules: Vec<(String, String)>,
    /// What happened in the hours asked for, oldest first.
    pub events: Vec<HiddenEvent>,
}

fn codes() -> &'static HashSet<&'static str> {
    static KNOWN: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
        CODES
            .lines()
            .filter_map(|line| line.strip_prefix("[\"")?.strip_suffix("\"]"))
            .collect()
    });
    &KNOWN
}

fn is_name(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_lowercase())
        && text.len() <= LONGEST_NAME
        && text
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

fn is_number(text: &str) -> bool {
    let digits = text.strip_prefix('-').unwrap_or(text);
    !digits.is_empty() && text.len() <= LONGEST_NUMBER && digits.chars().all(|c| c.is_ascii_digit())
}

fn is_version(text: &str) -> bool {
    let parts: Vec<&str> = text.split('.').collect();
    (2..=4).contains(&parts.len()) && parts.iter().all(|part| is_number(part))
}

fn is_time(text: &str) -> bool {
    text.ends_with('Z')
        && text.len() <= LONGEST_NAME
        && text
            .chars()
            .all(|c| c.is_ascii_digit() || "-:.TZ".contains(c))
        && text.parse::<jiff::Timestamp>().is_ok()
}

/// The value when it is a number, a code, a version or a time; everything else is `None`.
///
/// `code` is the code of the event the value belongs to and must be a code of `api/errors.toml`;
/// `name` must be a short lower-case word.
#[must_use]
pub fn allowed(code: &str, name: &str, value: &str) -> Option<String> {
    let known = codes().contains(code) && is_name(name);
    let fits = is_number(value) || is_version(value) || is_time(value) || codes().contains(value);
    (known && fits).then(|| value.to_owned())
}

fn hidden(entry: crate::store::log::Entry) -> Option<HiddenEvent> {
    let code = allowed(&entry.code, "code", &entry.code)?;
    let values = entry
        .values
        .iter()
        .filter_map(|(name, value)| Some((name.clone(), allowed(&code, name, value)?)))
        .collect();
    Some(HiddenEvent {
        at: entry.at,
        code,
        values,
    })
}

fn version(text: &str) -> String {
    if is_version(text) {
        text.to_owned()
    } else {
        UNKNOWN.to_owned()
    }
}

fn word(text: &str) -> String {
    if is_name(text) {
        text.to_owned()
    } else {
        UNKNOWN.to_owned()
    }
}

/// Builds the report of the last `hours` hours (1 to 24).
///
/// # Errors
/// The error of the store.
pub async fn build(pool: &Pool, facts: &dyn Build, hours: i64) -> Result<Report, StoreError> {
    let from = facts
        .now()
        .saturating_sub(hours.clamp(LEAST_HOURS, MOST_HOURS) * HOUR);
    let entries = since(pool, from, MOST_EVENTS).await?;
    Ok(Report {
        engine: version(&facts.engine()),
        web: version(&facts.web()),
        system: word(&facts.system()),
        arch: word(&facts.arch()),
        modules: facts
            .modules()
            .iter()
            .map(|(name, number)| (word(name), version(number)))
            .collect(),
        events: entries.into_iter().filter_map(hidden).collect(),
    })
}

impl Report {
    /// The report as text, one fact on each line.
    #[must_use]
    pub fn text(&self) -> String {
        let mut lines = vec![
            format!("engine {}", self.engine),
            format!("web {}", self.web),
            format!("system {}", self.system),
            format!("arch {}", self.arch),
        ];
        lines.extend(self.modules.iter().map(|(n, v)| format!("module {n} {v}")));
        lines.extend(self.events.iter().map(event_line));
        lines.join("\n") + "\n"
    }
}

fn event_line(event: &HiddenEvent) -> String {
    let values: String = event
        .values
        .iter()
        .map(|(n, v)| format!(" {n}={v}"))
        .collect();
    format!("{} {}{values}", rfc3339(event.at), event.code)
}
