//! Bulk rename by one pattern.
//!
//! [`plan`] is pure: it returns the new names and does not change the list it is given.
//! The pattern is the new stem. The ending stays with it. The ending is the text from the
//! last `.` when both sides of that dot are non-empty. A name with no dot, a trailing dot,
//! or only a leading dot (`.gitignore`) has no ending, so the pattern replaces the whole name.
//!
//! `{n}` and `{số}` are 1, 2, 3, … in the order of the list. `{n:3}` and `{số:3}` write that
//! same count with at least the given width. The width is a number from 1 to 18; a count with
//! more digits is not cut. `{name}` and `{tên}` are the old stem. Every `{n}` and `{số}` in one
//! name shares one count. A brace that is not one of these, or that never closes, is copied.
//! The new name, copied braces included, is then [`legal`] for this system, the same cleaner
//! the folder patterns use. A colon in a copied brace therefore becomes `_` on Windows.
//!
//! A row conflicts when another row has the same new name. A file that keeps its name has that
//! name as its new name, so a second row that wants it conflicts too. A file that leaves its
//! name frees it. [`undo`] is the reversal of the plan: the last row first, with the names swapped.

use xd_core::names::{System, legal};

#[cfg(windows)]
const SYSTEM: System = System::Windows;
#[cfg(target_os = "macos")]
const SYSTEM: System = System::Mac;
#[cfg(not(any(windows, target_os = "macos")))]
const SYSTEM: System = System::Linux;

/// The widest `{n:width}` this plan writes. A wider request is left as text.
const MAX_WIDTH: usize = 18;

/// One file in a rename plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rename {
    /// The name before this step.
    pub from: String,
    /// The name after this step.
    pub to: String,
    /// Another row already has this new name.
    pub conflict: bool,
}

/// The plan for `names`, in the same order. Pure: `names` is not changed.
#[must_use]
pub fn plan(names: &[String], pattern: &str) -> Vec<Rename> {
    let rows = names
        .iter()
        .enumerate()
        .map(|(index, name)| drafted(name, pattern, index))
        .collect();
    mark(rows)
}

/// The reversal of a plan: the last row first, with the two names swapped.
///
/// Conflicts are decided again on the reversed rows. The old flag is not kept.
#[must_use]
pub fn undo(renames: &[Rename]) -> Vec<Rename> {
    let rows = renames.iter().rev().map(swapped).collect();
    mark(rows)
}

fn drafted(name: &str, pattern: &str, index: usize) -> Rename {
    Rename {
        from: name.to_owned(),
        to: target(name, pattern, (index as u64).wrapping_add(1)),
        conflict: false,
    }
}

fn swapped(rename: &Rename) -> Rename {
    Rename {
        from: rename.to.clone(),
        to: rename.from.clone(),
        conflict: false,
    }
}

fn target(name: &str, pattern: &str, count: u64) -> String {
    let (stem, ending) = parts(name);
    let mut built = written(pattern, stem, count);
    built.push_str(ending);
    legal(&built, SYSTEM)
}

fn parts(name: &str) -> (&str, &str) {
    match name.rsplit_once('.') {
        Some((stem, ending)) if !stem.is_empty() && !ending.is_empty() => {
            (stem, &name[stem.len()..])
        }
        _ => (name, ""),
    }
}

fn written(pattern: &str, stem: &str, count: u64) -> String {
    let mut out = String::new();
    let mut rest = pattern;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.split_once('}') {
            Some((token, tail)) => {
                out.push_str(&piece(token, stem, count));
                rest = tail;
            }
            None => {
                out.push('{');
                out.push_str(after);
                return out;
            }
        }
    }
    out.push_str(rest);
    out
}

fn piece(token: &str, stem: &str, count: u64) -> String {
    if let Some(text) = named(token, stem) {
        return text.to_owned();
    }
    if let Some(text) = digits(token, count) {
        return text;
    }
    format!("{{{token}}}")
}

fn named<'a>(token: &str, stem: &'a str) -> Option<&'a str> {
    matches!(token, "name" | "tên").then_some(stem)
}

fn digits(token: &str, count: u64) -> Option<String> {
    if matches!(token, "n" | "số") {
        return Some(count.to_string());
    }
    Some(pad(count, width_of(token)?))
}

fn width_of(token: &str) -> Option<usize> {
    let (word, text) = token.split_once(':')?;
    if !matches!(word, "n" | "số") {
        return None;
    }
    parse_width(text)
}

fn parse_width(text: &str) -> Option<usize> {
    if text.is_empty() || text.bytes().any(|byte| !byte.is_ascii_digit()) {
        return None;
    }
    let width = text.parse::<usize>().ok()?;
    (1..=MAX_WIDTH).contains(&width).then_some(width)
}

fn pad(count: u64, width: usize) -> String {
    format!("{count:0width$}")
}

fn mark(mut rows: Vec<Rename>) -> Vec<Rename> {
    let flags: Vec<bool> = (0..rows.len()).map(|index| clashes(&rows, index)).collect();
    for (row, flag) in rows.iter_mut().zip(flags) {
        row.conflict = flag;
    }
    rows
}

fn clashes(rows: &[Rename], index: usize) -> bool {
    let target = rows[index].to.as_str();
    rows.iter()
        .enumerate()
        .any(|(other, row)| other != index && row.to == target)
}
