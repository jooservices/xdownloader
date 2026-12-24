//! Looking into a folder of a remote server: one trait for every kind of server, the reading of
//! the two answers of an FTP server (`MLSD`, and `LIST` when `MLSD` is missing), and pages of 200.

use async_trait::async_trait;
use xd_core::{
    lane::Lane,
    source::{Request, SourceError},
};

/// Entries of one page.
pub const PAGE: usize = 200;

/// One file or folder in a folder of a server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListedEntry {
    /// Last part of the path.
    pub name: String,
    /// Whole path on the server, with `/` between the parts.
    pub path: String,
    /// A folder, not a file.
    pub folder: bool,
    /// Bytes; `None` when the server does not tell it.
    pub size: Option<u64>,
    /// Unix time in milliseconds; `None` when the server does not tell it.
    pub modified: Option<i64>,
}

/// A source that can show the content of a folder.
#[async_trait]
pub trait Listing: Send + Sync {
    /// One page of the folder `path`: the entries after the cursor `after`, and the cursor of the
    /// next page, `None` on the last one. The cursor is the path of the last entry of the page.
    ///
    /// # Errors
    /// [`SourceError`]; a folder that may not be read is `Permanent` with `remote.denied`.
    async fn list(
        &self,
        at: &Request,
        path: &str,
        after: Option<&str>,
        lane: &dyn Lane,
    ) -> Result<(Vec<ListedEntry>, Option<String>), SourceError>;
}

/// The page of [`PAGE`] entries that follows the cursor `after`, in the order of their paths, and
/// the cursor of the page after it.
#[must_use]
pub fn page(
    mut entries: Vec<ListedEntry>,
    after: Option<&str>,
) -> (Vec<ListedEntry>, Option<String>) {
    entries.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    let start = after.map_or(0, |cursor| {
        entries.partition_point(|entry| entry.path.as_str() <= cursor)
    });
    let mut rest = entries.split_off(start);
    let more = rest.len() > PAGE;
    rest.truncate(PAGE);
    let next = rest.last().filter(|_| more).map(|entry| entry.path.clone());
    (rest, next)
}

/// The entries of an `MLSD` answer in `folder`. Lines that make no sense are left out, and so are
/// the folder itself and its parent. The date has a precision of seconds.
#[must_use]
pub fn parse_mlsd(text: &str, folder: &str) -> Vec<ListedEntry> {
    text.lines()
        .filter_map(|line| mlsd_line(line, folder))
        .collect()
}

/// The entries of a `LIST` answer in the form of Unix servers, in `folder`. Lines that make no
/// sense (`total 12`) and the entries `.` and `..` are left out. The date is not read: the answer
/// has no year for recent files.
#[must_use]
pub fn parse_list(text: &str, folder: &str) -> Vec<ListedEntry> {
    text.lines()
        .filter_map(|line| list_line(line, folder))
        .collect()
}

fn join(folder: &str, name: &str) -> String {
    format!("{}/{name}", folder.trim_end_matches('/'))
}

fn mlsd_line(line: &str, folder: &str) -> Option<ListedEntry> {
    let (facts, name) = line.split_once(' ')?;
    let (mut kind, mut size, mut modified) = ("", None, None);
    for (key, value) in facts.split(';').filter_map(|fact| fact.split_once('=')) {
        match key.to_ascii_lowercase().as_str() {
            "type" => kind = value,
            "size" => size = value.parse().ok(),
            "modify" => modified = mlsd_time(value),
            _ => {}
        }
    }
    if kind.eq_ignore_ascii_case("cdir") || kind.eq_ignore_ascii_case("pdir") {
        return None;
    }
    Some(ListedEntry {
        name: name.to_owned(),
        path: join(folder, name),
        folder: kind.eq_ignore_ascii_case("dir"),
        size,
        modified,
    })
}

/// `20240102030405` (UTC, a fraction after it is ignored) as Unix milliseconds.
fn mlsd_time(text: &str) -> Option<i64> {
    let digits = text.as_bytes().get(..14)?;
    if !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let number = |from: usize, to: usize| {
        digits[from..to]
            .iter()
            .fold(0_i64, |sum, digit| sum * 10 + i64::from(digit - b'0'))
    };
    let (year, month, day) = (number(0, 4), number(4, 6), number(6, 8));
    let (hour, minute, second) = (number(8, 10), number(10, 12), number(12, 14));
    let fits = [
        (month, 1, 12),
        (day, 1, 31),
        (hour, 0, 23),
        (minute, 0, 59),
        (second, 0, 60),
    ]
    .iter()
    .all(|&(value, low, high)| (low..=high).contains(&value));
    fits.then(|| {
        let seconds =
            days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second;
        seconds * 1000
    })
}

/// Days from 1970-01-01 to a day of the civil calendar (Howard Hinnant).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn list_line(line: &str, folder: &str) -> Option<ListedEntry> {
    let (fields, rest) = split_fields(line, 8)?;
    let name = rest.split_once(" -> ").map_or(rest, |(name, _)| name);
    if name.is_empty() || matches!(name, "." | "..") {
        return None;
    }
    Some(ListedEntry {
        name: name.to_owned(),
        path: join(folder, name),
        folder: fields[0].starts_with('d'),
        size: fields[4].parse().ok(),
        modified: None,
    })
}

/// The first `count` words of a line and what follows them, without the blanks between.
fn split_fields(line: &str, count: usize) -> Option<(Vec<&str>, &str)> {
    let mut rest = line;
    let mut fields = Vec::with_capacity(count);
    for _ in 0..count {
        rest = rest.trim_start();
        let end = rest.find(char::is_whitespace)?;
        fields.push(&rest[..end]);
        rest = &rest[end..];
    }
    Some((fields, rest.trim_start()))
}
