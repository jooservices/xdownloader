//! The download list as a file: written on one computer, read on another.
//!
//! Version 1 holds the link, the folder, the name and the plan of each download. It holds no
//! cookie, no header, no password and no stored credential, and a login inside a link
//! (`user:password@host`) is cut off when the file is written. A CSV file has the columns
//! `url, folder, name, size, state, added_at` for people and spreadsheets; only the first three
//! are read back.
//!
//! Three kinds of text are read: the JSON of [`ListFile`], CSV with that header line, and plain
//! text with one link per line (the rules of a paste: blank lines and `#` lines are skipped and a
//! numbered pattern such as `img[1-3].jpg` is expanded).

use std::collections::{BTreeSet, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use xd_core::control::{Failure, Plan};
use xd_core::dedupe::normal;

use crate::domain::batch::{BatchError, expand, lines};

/// The version of the file that this code writes and the newest it reads.
pub const VERSION: u32 = 1;

/// Longest piece of a line that an entry of `invalid` repeats.
const CLIP: usize = 80;

/// The columns of a CSV file, in order.
const COLUMNS: [&str; 6] = ["url", "folder", "name", "size", "state", "added_at"];

/// The keys of an item of a JSON file that are ours.
const ITEM_KEYS: [&str; 4] = ["url", "folder", "name", "plan"];

/// The keys of a JSON file that are ours.
const FILE_KEYS: [&str; 2] = ["version", "items"];

/// A whole list file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListFile {
    /// Always [`VERSION`] when it is written.
    pub version: u32,
    /// The downloads, the oldest first.
    pub items: Vec<ListItem>,
}

/// One download of the list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListItem {
    /// The link, without a login.
    pub url: String,
    /// The folder below the download folder; empty: chosen by the category rules.
    pub folder: String,
    /// The name the user chose; `None`: the name the server gives.
    pub name: Option<String>,
    /// The choices of the user.
    pub plan: Plan,
}

/// One line of a CSV file: the item and what a person may want to see beside it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// What is read back.
    pub item: ListItem,
    /// Bytes; `None` while unknown.
    pub size: Option<u64>,
    /// The state of the download, for example `completed`.
    pub state: String,
    /// When it was added, RFC 3339.
    pub added_at: String,
}

/// What a text held.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reading {
    /// The items that can be added.
    pub file: ListFile,
    /// Where each item stands in the text, for example `line 12` or `item 3`. One for each item.
    pub places: Vec<String>,
    /// What could not be read, for example `line 12: xin chào`.
    pub invalid: Vec<String>,
    /// Names of fields that another program wrote and we do not have. Their values are dropped.
    pub not_supported: Vec<String>,
}

/// The items of a text.
///
/// # Errors
/// `import.newer` for a file of a newer version, `import.invalid` for a file that is not a list,
/// `batch.too_many` when it holds more than 10 000 items.
pub fn read(text: &str) -> Result<ListFile, Failure> {
    inspect(text, 10_000).map(|reading| reading.file)
}

/// Like [`read`], and it also tells what was skipped. At most `limit` items are accepted.
///
/// # Errors
/// As [`read`]; the limit is `limit`.
pub fn inspect(text: &str, limit: usize) -> Result<Reading, Failure> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut found = Found::new(limit);
    match kind(text) {
        Kind::Json => json_file(text, &mut found)?,
        Kind::Csv => csv_file(text, &mut found)?,
        Kind::Text => plain_file(text, &mut found)?,
    }
    Ok(found.done())
}

fn invalid() -> Failure {
    Failure::new("import.invalid")
}

enum Kind {
    Json,
    Csv,
    Text,
}

fn kind(text: &str) -> Kind {
    let first = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    if first.starts_with('{') {
        Kind::Json
    } else if header(first).is_some() {
        Kind::Csv
    } else {
        Kind::Text
    }
}

/// What the reader has collected.
struct Found {
    limit: usize,
    items: Vec<ListItem>,
    places: Vec<String>,
    invalid: Vec<String>,
    not_supported: BTreeSet<String>,
}

impl Found {
    fn new(limit: usize) -> Self {
        Self {
            limit,
            items: Vec::new(),
            places: Vec::new(),
            invalid: Vec::new(),
            not_supported: BTreeSet::new(),
        }
    }

    fn accept(&mut self, place: &str, item: ListItem) -> Result<(), Failure> {
        if self.items.len() >= self.limit {
            return Err(Failure::new("batch.too_many").with("limit", self.limit));
        }
        self.items.push(item);
        self.places.push(place.to_owned());
        Ok(())
    }

    fn reject(&mut self, place: &str, what: &str) {
        self.invalid.push(format!("{place}: {}", clip(what)));
    }

    fn other(&mut self, name: &str) {
        self.not_supported.insert(clip(name));
    }

    fn done(self) -> Reading {
        Reading {
            file: ListFile {
                version: VERSION,
                items: self.items,
            },
            places: self.places,
            invalid: self.invalid,
            not_supported: self.not_supported.into_iter().collect(),
        }
    }
}

fn clip(text: &str) -> String {
    let text = text.trim();
    if text.chars().count() <= CLIP {
        return text.to_owned();
    }
    let mut short: String = text.chars().take(CLIP).collect();
    short.push('…');
    short
}

/// A link that holds no space and no control character. Whether a source can load it is decided
/// when it is added.
fn usable(url: &str) -> bool {
    !url.is_empty() && !url.chars().any(|c| c.is_whitespace() || c.is_control())
}

// ---------------------------------------------------------------- plain text

fn plain_file(text: &str, found: &mut Found) -> Result<(), Failure> {
    let mut seen = false;
    for (index, raw) in text.lines().enumerate() {
        let place = format!("line {}", index + 1);
        for token in lines(raw) {
            seen = true;
            match token {
                Ok(link) => links_of(&link, &place, found)?,
                Err(_) => found.reject(&place, raw),
            }
        }
    }
    if seen { Ok(()) } else { Err(invalid()) }
}

fn links_of(link: &str, place: &str, found: &mut Found) -> Result<(), Failure> {
    let all = match expand(link, found.limit) {
        Ok(all) => all,
        Err(BatchError::TooMany { limit }) => {
            return Err(Failure::new("batch.too_many").with("limit", limit));
        }
        Err(BatchError::Pattern { .. }) => vec![link.to_owned()],
    };
    for url in all {
        found.accept(place, plain_item(url))?;
    }
    Ok(())
}

fn plain_item(url: String) -> ListItem {
    ListItem {
        url,
        folder: String::new(),
        name: None,
        plan: Plan::default(),
    }
}

// ---------------------------------------------------------------------- JSON

fn json_file(text: &str, found: &mut Found) -> Result<(), Failure> {
    let value: Value = serde_json::from_str(text).map_err(|_| invalid())?;
    let version = value.get("version").and_then(Value::as_u64);
    match version {
        Some(newer) if newer > u64::from(VERSION) => {
            return Err(Failure::new("import.newer")
                .with("version", newer)
                .with("supported", VERSION));
        }
        Some(now) if now == u64::from(VERSION) => {}
        _ => return Err(invalid()),
    }
    let items = value
        .get("items")
        .and_then(Value::as_array)
        .ok_or_else(invalid)?;
    for key in value.as_object().into_iter().flat_map(Map::keys) {
        if !FILE_KEYS.contains(&key.as_str()) {
            found.other(key);
        }
    }
    for (index, entry) in items.iter().enumerate() {
        json_item(&format!("item {}", index + 1), entry, found)?;
    }
    Ok(())
}

fn json_item(place: &str, entry: &Value, found: &mut Found) -> Result<(), Failure> {
    let Some(object) = entry.as_object() else {
        found.reject(place, "not an object");
        return Ok(());
    };
    for key in object
        .keys()
        .filter(|key| !ITEM_KEYS.contains(&key.as_str()))
    {
        found.other(key);
    }
    match json_values(object) {
        Ok(item) => found.accept(place, item),
        Err(what) => {
            found.reject(place, &what);
            Ok(())
        }
    }
}

/// The item of an object, or what is wrong with it.
fn json_values(object: &Map<String, Value>) -> Result<ListItem, String> {
    let url = match object.get("url") {
        Some(Value::String(url)) if usable(url) => url.clone(),
        Some(Value::String(url)) if !url.is_empty() => return Err(url.clone()),
        _ => return Err("no link".to_owned()),
    };
    Ok(ListItem {
        url,
        folder: text_of(object, "folder")?.unwrap_or_default(),
        name: text_of(object, "name")?.filter(|name| !name.is_empty()),
        plan: plan_of(object.get("plan"))?,
    })
}

fn text_of(object: &Map<String, Value>, key: &str) -> Result<Option<String>, String> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(key.to_owned()),
    }
}

fn plan_of(value: Option<&Value>) -> Result<Plan, String> {
    let Some(value) = value.filter(|value| !value.is_null()) else {
        return Ok(Plan::default());
    };
    let plan: Plan = serde_json::from_value(value.clone()).map_err(|_| "plan".to_owned())?;
    if (-1..=1).contains(&plan.priority) {
        Ok(plan)
    } else {
        Err("plan".to_owned())
    }
}

// ----------------------------------------------------------------------- CSV

/// The column names of a header line: it names the column `url` and has a comma.
fn header(line: &str) -> Option<Vec<String>> {
    let row = records(line).ok()?.into_iter().next()?.1;
    let names: Vec<String> = row.iter().map(|name| name.trim().to_lowercase()).collect();
    (row.len() > 1 && names.iter().any(|name| name == "url")).then_some(names)
}

fn csv_file(text: &str, found: &mut Found) -> Result<(), Failure> {
    let mut all = records(text)?.into_iter();
    let (_, head) = all.next().ok_or_else(invalid)?;
    let names: Vec<String> = head.iter().map(|name| name.trim().to_lowercase()).collect();
    for (name, shown) in names.iter().zip(&head) {
        if !COLUMNS.contains(&name.as_str()) {
            found.other(shown);
        }
    }
    let column = |name: &str| names.iter().position(|own| own == name);
    let (url, folder, name) = (column("url"), column("folder"), column("name"));
    for (number, row) in all {
        let cell = |index: Option<usize>| {
            index
                .and_then(|index| row.get(index))
                .map_or("", String::as_str)
        };
        let place = format!("line {number}");
        let link = cell(url).trim();
        if usable(link) {
            let item = ListItem {
                url: link.to_owned(),
                folder: cell(folder).to_owned(),
                name: Some(cell(name))
                    .filter(|name| !name.is_empty())
                    .map(str::to_owned),
                plan: Plan::default(),
            };
            found.accept(&place, item)?;
        } else {
            found.reject(&place, if link.is_empty() { "no link" } else { link });
        }
    }
    Ok(())
}

/// The records of CSV text with the line each starts on. A field may be in quotes, and then it
/// may hold commas, quotes (written twice) and line breaks. A blank line is no record.
fn records(text: &str) -> Result<Vec<(usize, Vec<String>)>, Failure> {
    let mut reader = Records::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let doubled = c == '"' && chars.peek() == Some(&'"');
        if reader.feed(c, doubled) {
            chars.next();
        }
    }
    reader.end()
}

struct Records {
    all: Vec<(usize, Vec<String>)>,
    row: Vec<String>,
    field: String,
    quoted: bool,
    line: usize,
    start: usize,
}

impl Records {
    fn new() -> Self {
        Self {
            all: Vec::new(),
            row: Vec::new(),
            field: String::new(),
            quoted: false,
            line: 1,
            start: 1,
        }
    }

    /// Takes one character; `true` when it was the first of a doubled quote inside quotes, so the
    /// caller drops the second.
    fn feed(&mut self, c: char, doubled: bool) -> bool {
        let skip = self.quoted && doubled;
        match (self.quoted, c) {
            (true, '"') if doubled => self.field.push('"'),
            (true, '"') => self.quoted = false,
            (true, _) => self.inside(c),
            (false, '"') if self.field.is_empty() => self.quoted = true,
            (false, ',') => self.cell(),
            (false, '\n') => self.record(),
            (false, '\r') => {}
            (false, _) => self.field.push(c),
        }
        skip
    }

    fn inside(&mut self, c: char) {
        if c == '\n' {
            self.line += 1;
        }
        self.field.push(c);
    }

    fn cell(&mut self) {
        self.row.push(std::mem::take(&mut self.field));
    }

    fn record(&mut self) {
        self.flush();
        self.line += 1;
        self.start = self.line;
    }

    fn flush(&mut self) {
        let blank = self.row.is_empty() && self.field.is_empty();
        self.cell();
        let row = std::mem::take(&mut self.row);
        if !blank {
            self.all.push((self.start, row));
        }
    }

    fn end(mut self) -> Result<Vec<(usize, Vec<String>)>, Failure> {
        if self.quoted {
            return Err(invalid());
        }
        self.flush();
        Ok(self.all)
    }
}

// -------------------------------------------------------------------- writing

/// The JSON file of `items`. A login inside a link is cut off.
#[must_use]
pub fn write_json(items: &[ListItem]) -> String {
    let all: Vec<Value> = items.iter().map(json_of).collect();
    let file = json!({ "version": VERSION, "items": all });
    format!("{file:#}\n")
}

fn json_of(item: &ListItem) -> Value {
    json!({
        "url": without_login(&item.url),
        "folder": item.folder,
        "name": item.name,
        "plan": item.plan,
    })
}

/// The CSV file of `rows`, with the header line. A login inside a link is cut off.
#[must_use]
pub fn write_csv(rows: &[Row]) -> String {
    let mut text = COLUMNS.join(",");
    text.push('\n');
    for row in rows {
        let size = row.size.map(|size| size.to_string()).unwrap_or_default();
        let cells = [
            without_login(&row.item.url),
            row.item.folder.clone(),
            row.item.name.clone().unwrap_or_default(),
            size,
            row.state.clone(),
            row.added_at.clone(),
        ];
        let written: Vec<String> = cells.iter().map(|cell| quoted(cell)).collect();
        text.push_str(&written.join(","));
        text.push('\n');
    }
    text
}

fn quoted(cell: &str) -> String {
    let plain = !cell.contains([',', '"', '\n', '\r']);
    if plain {
        cell.to_owned()
    } else {
        format!("\"{}\"", cell.replace('"', "\"\""))
    }
}

/// The link without `user:password@`. A link that has no `://` is left as it is.
fn without_login(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_owned();
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    format!("{scheme}://{host}{tail}")
}

// ----------------------------------------------------------------- duplicates

/// For each link: is it the same link as one in `known`, or as an earlier one of `links`? Two
/// links are the same when [`normal`] gives the same text. Every link is added to `known`.
pub fn duplicate_flags<'a>(
    known: &mut HashSet<String>,
    links: impl Iterator<Item = &'a str>,
) -> Vec<bool> {
    links.map(|link| !known.insert(normal(link))).collect()
}
