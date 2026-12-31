//! One page of the list: the query becomes one statement, and `next` is the place after the last
//! entry, as the pair (sort key, id) in base64url.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rusqlite::types::Value;
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};
use xd_core::control::{Query, Sort, SortBy};
use xd_store_kit::StoreError;

use super::row::{COLUMNS, damaged, state_rank, state_text};

const FIRST_PAGE: u16 = 100;
const MOST: u16 = 500;
/// The id of the main queue; a download without a queue is in it.
pub(crate) const MAIN: &str = "main";
/// Added to the priority of a download that has no place yet, so it comes after the placed ones.
pub(crate) const UNPLACED: i64 = 1_000_000;

/// The value an entry is ordered by; a name is text, everything else a number.
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
pub(super) enum Key {
    Number(i64),
    Text(String),
}

impl Key {
    fn value(self) -> Value {
        match self {
            Self::Number(number) => Value::Integer(number),
            Self::Text(text) => Value::Text(text),
        }
    }
}

/// A statement with what it binds.
pub(super) struct Built {
    pub sql: String,
    pub params: Vec<Value>,
    /// How many entries one page holds.
    pub limit: usize,
    /// The key column is text.
    pub text_key: bool,
}

/// The `next` that starts after the entry with this key and id. A pair of text and numbers is
/// always written; were it not, the token is empty and `place` refuses it.
pub(super) fn token(key: &Key, id: &str) -> String {
    URL_SAFE_NO_PAD.encode(serde_json::to_vec(&(key, id)).unwrap_or_default())
}

fn place(after: &str) -> Result<(Key, String), StoreError> {
    let bytes = URL_SAFE_NO_PAD.decode(after).map_err(damaged)?;
    serde_json::from_slice(&bytes).map_err(damaged)
}

/// The SQL of the value the list is ordered by.
fn key_sql(sort: Sort) -> String {
    match sort.by {
        SortBy::Added => "added_at".into(),
        SortBy::Name => "name COLLATE NOCASE".into(),
        SortBy::Size => {
            let unknown = if sort.down { -1 } else { i64::MAX };
            format!("COALESCE(size, {unknown})")
        }
        SortBy::State => state_rank(),
        SortBy::Place => place_key(),
    }
}

/// The place a user gave in the queue of the download; a download without one comes after every
/// placed one, in the order of its priority.
pub(super) fn place_key() -> String {
    format!(
        "COALESCE((SELECT place FROM core_queue_place WHERE download_id = core_download.id \
         AND queue = COALESCE(core_download.queue, '{MAIN}')), {UNPLACED} + priority)"
    )
}

fn like(text: &str) -> String {
    let escaped = text
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    format!("%{escaped}%")
}

/// The conditions of a query and the values they bind.
#[derive(Default)]
struct Conditions {
    clauses: Vec<String>,
    params: Vec<Value>,
}

impl Conditions {
    fn add(&mut self, clause: &str, values: impl IntoIterator<Item = Value>) {
        self.clauses.push(clause.to_owned());
        self.params.extend(values);
    }

    fn equal(&mut self, column: &str, wanted: Option<&String>) {
        if let Some(text) = wanted {
            self.add(&format!("{column} = ?"), [Value::Text(text.clone())]);
        }
    }

    fn module_filter(&mut self, field: &str, text: &str) {
        match field {
            "site" => self.add("site LIKE ? ESCAPE '\\'", [Value::Text(like(text))]),
            "size_from" => self.bound("size >= ?", text, true),
            "size_to" => self.bound("size <= ?", text, false),
            "added_within" => self.recent(text),
            "duplicate" => self.flag("library_duplicate", "", text),
            "missing" => self.flag("library_presence", " AND presence = 'gone'", text),
            "tag" | "kind" => self.add("0", []),
            _ => self.add("0", []),
        }
    }

    fn bound(&mut self, clause: &str, text: &str, lower: bool) {
        match text.parse::<i64>() {
            Ok(value) => self.add(clause, [Value::Integer(value)]),
            Err(_) if lower => self.add("0", []),
            Err(_) => {}
        }
    }

    fn recent(&mut self, text: &str) {
        let seconds = text.parse::<u64>().ok();
        let millis = seconds.and_then(|value| value.checked_mul(1000));
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX))
            .unwrap_or(0);
        if let Some(window) = millis {
            let cutoff = now.saturating_sub(i64::try_from(window).unwrap_or(i64::MAX));
            self.add("added_at >= ?", [Value::Integer(cutoff)]);
        }
    }

    /// `true` wants a row in `table` (with `extra` true) for the download, `false` wants none.
    fn flag(&mut self, table: &str, extra: &str, text: &str) {
        let found = format!("SELECT 1 FROM {table} WHERE download_id = core_download.id{extra}");
        let clause = match text {
            "true" => format!("EXISTS ({found})"),
            "false" => format!("NOT EXISTS ({found})"),
            _ => "0".to_owned(),
        };
        self.add(&clause, []);
    }

    fn of(query: &Query) -> Self {
        let mut found = Self::default();
        found.equal("owner", query.owner.as_ref());
        found.equal(&format!("COALESCE(queue, '{MAIN}')"), query.queue.as_ref());
        found.equal("group_id", query.group.as_ref());
        if !query.states.is_empty() {
            let marks = vec!["?"; query.states.len()].join(", ");
            let states = query
                .states
                .iter()
                .map(|s| Value::Text(state_text(*s).into()));
            found.add(&format!("state IN ({marks})"), states);
        }
        if let Some(text) = &query.search {
            let pattern = Value::Text(like(&xd_feature_library::fold(text)));
            let clause = "library_search.folded LIKE ? ESCAPE '\\'";
            found.add(clause, [pattern]);
        }
        for (field, value) in &query.filter {
            found.module_filter(field, value);
        }
        found
    }
}

pub(super) fn build(query: &Query) -> Result<Built, StoreError> {
    let key = key_sql(query.sort);
    let mut found = Conditions::of(query);
    if let Some(after) = &query.after {
        let (value, id) = place(after)?;
        let beyond = if query.sort.down { "<" } else { ">" };
        let clause = format!("({key} {beyond} ? OR ({key} = ? AND id > ?))");
        let value = value.value();
        found.add(&clause, [value.clone(), value, Value::Text(id)]);
    }
    let limit = usize::from(match query.limit {
        0 => FIRST_PAGE,
        n => n.min(MOST),
    });
    let wanted = if found.clauses.is_empty() {
        "1".into()
    } else {
        found.clauses.join(" AND ")
    };
    let way = if query.sort.down { "DESC" } else { "ASC" };
    let sql = format!(
        "SELECT {COLUMNS}, {key} FROM core_download LEFT JOIN library_search ON library_search.download_id = core_download.id WHERE {wanted} \
         ORDER BY {key} {way}, id LIMIT {} OFFSET {}",
        limit + 1,
        query.skip
    );
    Ok(Built {
        sql,
        params: found.params,
        limit,
        text_key: query.sort.by == SortBy::Name,
    })
}
