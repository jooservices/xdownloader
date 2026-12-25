//! Folders from a pattern such as `{type}/{year}-{month}`.
//! `web/data/pattern.ts` does the same; `api/pattern-cases.json` holds them together.

use xd_core::names::{System, legal};

#[cfg(windows)]
const SYSTEM: System = System::Windows;
#[cfg(target_os = "macos")]
const SYSTEM: System = System::Mac;
#[cfg(not(any(windows, target_os = "macos")))]
const SYSTEM: System = System::Linux;

/// What the words of a pattern stand for. The time is already in the zone of the user.
pub struct Words {
    pub kind: String,
    pub year: String,
    pub month: String,
    pub site: String,
    pub name: String,
}

/// Why a pattern gives no folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PatternError {
    /// The text between braces is no word.
    UnknownWord(String),
    /// The pattern starts at the top of the disk, not in the folder.
    Outside,
}

/// The relative folder of `pattern`, its parts separated by `/`.
///
/// # Errors
/// [`PatternError`] for an unknown word or a pattern that does not stay in the folder.
pub fn expand(pattern: &str, words: &Words) -> Result<String, PatternError> {
    if pattern.starts_with(['/', '\\']) {
        return Err(PatternError::Outside);
    }
    let parts = pattern
        .split('/')
        .filter(|part| !part.is_empty())
        .map(|part| replaced(part, words).map(|text| legal(&text, SYSTEM)))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(parts.join("/"))
}

/// A brace that does not close is text.
fn replaced(part: &str, words: &Words) -> Result<String, PatternError> {
    let mut pieces = part.split('{');
    let mut text = pieces.next().unwrap_or_default().to_owned();
    for piece in pieces {
        if let Some((word, rest)) = piece.split_once('}') {
            text.push_str(value(word, words)?);
            text.push_str(rest);
        } else {
            text.push('{');
            text.push_str(piece);
        }
    }
    Ok(text)
}

fn value<'a>(word: &str, words: &'a Words) -> Result<&'a str, PatternError> {
    let value = match word {
        "type" | "loai" | "loại" => &words.kind,
        "year" | "nam" | "năm" => &words.year,
        "month" | "thang" | "tháng" => &words.month,
        "site" | "trang" => &words.site,
        "name" | "ten" | "tên" => &words.name,
        _ => return Err(PatternError::UnknownWord(word.to_owned())),
    };
    Ok(value)
}
