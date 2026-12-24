//! Replaces private names with placeholders before a text can leave, and puts them back.
use std::collections::BTreeMap;

/// A text safe to show or send, and the real names that stay here.
///
/// `names` maps a placeholder such as `LINK_1` to the real link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hidden {
    /// The text with the private names replaced.
    pub text: String,
    /// Placeholder to the real name. It is not sent.
    pub names: BTreeMap<String, String>,
}

/// The private names that may appear in a text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KnownNames {
    /// Links, including the path and the query.
    pub links: Vec<String>,
    /// File names.
    pub files: Vec<String>,
    /// User names.
    pub users: Vec<String>,
    /// Folders.
    pub folders: Vec<String>,
}

struct Hit<'a> {
    value: &'a str,
    kind: &'static str,
}

/// Replaces each known name with `KIND_n`, numbered from 1 in the order it first appears.
///
/// A longer name wins when two start at the same place, so a link is not broken by the file name
/// inside it. An empty name is ignored: it would match everywhere.
#[must_use]
pub fn hide_for_ai(text: &str, known: &KnownNames) -> Hidden {
    let hits = hits(known);
    let mut out = String::new();
    let mut names = BTreeMap::new();
    let mut numbers: BTreeMap<&'static str, u32> = BTreeMap::new();
    let mut skip = 0;
    for (index, ch) in text.char_indices() {
        if index < skip {
            continue;
        }
        match best(&text[index..], &hits) {
            Some(hit) => {
                out.push_str(&token(hit, &mut names, &mut numbers));
                skip = index + hit.value.len();
            }
            None => out.push(ch),
        }
    }
    Hidden { text: out, names }
}

/// Puts the real names back into `text`.
///
/// A longer placeholder is replaced first, because `LINK_1` is a prefix of `LINK_10`.
#[must_use]
pub fn put_back(text: &str, names: &BTreeMap<String, String>) -> String {
    let mut swaps: Vec<(&str, &str)> = names
        .iter()
        .map(|(token, value)| (token.as_str(), value.as_str()))
        .collect();
    swaps.sort_by_key(|swap| std::cmp::Reverse(swap.0.len()));
    let mut out = String::new();
    let mut skip = 0;
    for (index, ch) in text.char_indices() {
        if index < skip {
            continue;
        }
        match swaps.iter().find(|swap| text[index..].starts_with(swap.0)) {
            Some(swap) => {
                out.push_str(swap.1);
                skip = index + swap.0.len();
            }
            None => out.push(ch),
        }
    }
    out
}

fn hits(known: &KnownNames) -> Vec<Hit<'_>> {
    let mut found = Vec::new();
    add(&mut found, &known.links, "LINK");
    add(&mut found, &known.folders, "FOLDER");
    add(&mut found, &known.files, "FILE");
    add(&mut found, &known.users, "USER");
    found
}

fn add<'a>(found: &mut Vec<Hit<'a>>, values: &'a [String], kind: &'static str) {
    for value in values {
        if value.is_empty() || found.iter().any(|hit| hit.value == value) {
            continue;
        }
        found.push(Hit { value, kind });
    }
}

fn best<'a>(text: &str, hits: &'a [Hit<'a>]) -> Option<&'a Hit<'a>> {
    let mut found: Option<&Hit> = None;
    for hit in hits {
        if text.starts_with(hit.value) && found.is_none_or(|old| hit.value.len() > old.value.len())
        {
            found = Some(hit);
        }
    }
    found
}

fn token(
    hit: &Hit<'_>,
    names: &mut BTreeMap<String, String>,
    numbers: &mut BTreeMap<&'static str, u32>,
) -> String {
    if let Some((known, _)) = names.iter().find(|(_, value)| *value == hit.value) {
        return known.clone();
    }
    let count = numbers.entry(hit.kind).or_insert(0);
    *count += 1;
    let made = format!("{}_{count}", hit.kind);
    names.insert(made.clone(), hit.value.to_owned());
    made
}
