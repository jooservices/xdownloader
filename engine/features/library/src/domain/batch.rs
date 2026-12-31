//! Pasted lists and numbered links such as `img[001-100].jpg`.
//!
//! A bracket pair is a range only when it is `[start-end]` of digits, or of one
//! letter `a-z` or `A-Z`, and the end is not before the start. The width of a
//! number is the longer written endpoint, so `[001-100]` keeps its zeros and
//! `[8-10]` is `08` to `10`. Any other brackets are copied, which leaves an IPv6
//! address as written. A pair that contains `-` but is not such a range is an
//! error at the byte index of its `[`.
//!
//! Several ranges multiply. The last range changes fastest. The list is built
//! only when that product is at most `limit`. Callers pass 10_000.

/// Why a batch of links was not built.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatchError {
    /// The ranges would produce more than `limit` links. Nothing was built.
    TooMany { limit: usize },
    /// The brackets at this byte index are not a range.
    Pattern { position: usize },
}

/// One numbered run inside a pattern.
enum Range {
    Number {
        start: u64,
        width: usize,
        count: u128,
    },
    Letter {
        start: u8,
        count: u128,
    },
}

impl Range {
    fn count(&self) -> u128 {
        match self {
            Range::Number { count, .. } | Range::Letter { count, .. } => *count,
        }
    }

    fn write(&self, out: &mut String, index: u64) {
        match self {
            Range::Number { start, width, .. } => {
                let value = start.saturating_add(index);
                out.push_str(&format!("{value:0width$}"));
            }
            Range::Letter { start, .. } => {
                out.push(char::from(start.saturating_add(index as u8)));
            }
        }
    }
}

/// Literals and ranges of one pattern. `texts` always has one more item than `ranges`.
struct Parts {
    texts: Vec<String>,
    ranges: Vec<Range>,
}

/// The links named by `pattern`.
///
/// # Errors
/// [`BatchError::Pattern`] when a bracket pair contains `-` but is not an ascending
/// range. [`BatchError::TooMany`] when the ranges would pass `limit`, including when
/// `limit` is 0. In both cases no list is built.
pub fn expand(pattern: &str, limit: usize) -> Result<Vec<String>, BatchError> {
    let parts = parts(pattern)?;
    let total = count(&parts.ranges, limit)?;
    Ok(generate(&parts, total))
}

/// One link per line of pasted text or a `.txt` list.
///
/// Blank lines and lines whose first character is `#` are skipped. A line that
/// still contains whitespace or a control character is `Err` with its 1-based line
/// number. Every other line is the trimmed token. This does not decide whether the
/// token is a legal URL, and it does not apply `limit`. The caller does.
#[must_use]
pub fn lines(text: &str) -> Vec<Result<String, usize>> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    text.lines()
        .enumerate()
        .filter_map(|(index, line)| one_line(index + 1, line))
        .collect()
}

fn one_line(number: usize, line: &str) -> Option<Result<String, usize>> {
    let text = line.trim();
    if text.is_empty() || text.starts_with('#') {
        return None;
    }
    if text.chars().any(rejected) {
        return Some(Err(number));
    }
    Some(Ok(text.to_owned()))
}

fn rejected(character: char) -> bool {
    character.is_whitespace() || character.is_control()
}

fn parts(pattern: &str) -> Result<Parts, BatchError> {
    let mut texts = Vec::new();
    let mut ranges = Vec::new();
    let mut current = String::new();
    let mut rest = pattern;
    let mut offset = 0usize;
    while let Some(relative) = rest.find('[') {
        let next = take_bracket(
            &mut current,
            &mut texts,
            &mut ranges,
            rest,
            offset,
            relative,
        )?;
        offset += next;
        rest = &rest[next..];
    }
    current.push_str(rest);
    texts.push(current);
    Ok(Parts { texts, ranges })
}

fn take_bracket(
    current: &mut String,
    texts: &mut Vec<String>,
    ranges: &mut Vec<Range>,
    rest: &str,
    offset: usize,
    relative: usize,
) -> Result<usize, BatchError> {
    current.push_str(&rest[..relative]);
    let after = &rest[relative + 1..];
    let Some(end) = after.find(']') else {
        return Err(BatchError::Pattern {
            position: offset + relative,
        });
    };
    accept(current, texts, ranges, &after[..end], offset + relative)?;
    Ok(relative + end + 2)
}

fn accept(
    current: &mut String,
    texts: &mut Vec<String>,
    ranges: &mut Vec<Range>,
    inner: &str,
    position: usize,
) -> Result<(), BatchError> {
    if let Some(range) = range_of(inner) {
        texts.push(std::mem::take(current));
        ranges.push(range);
        return Ok(());
    }
    if inner.contains('-') {
        return Err(BatchError::Pattern { position });
    }
    current.push('[');
    current.push_str(inner);
    current.push(']');
    Ok(())
}

fn range_of(inner: &str) -> Option<Range> {
    let (left, right) = inner.split_once('-')?;
    number_range(left, right).or_else(|| letter_range(left, right))
}

fn number_range(left: &str, right: &str) -> Option<Range> {
    let start = digits(left)?;
    let end = digits(right)?;
    if start > end {
        return None;
    }
    Some(Range::Number {
        start,
        width: left.len().max(right.len()),
        count: u128::from(end) - u128::from(start) + 1,
    })
}

fn digits(text: &str) -> Option<u64> {
    if text.is_empty() || text.bytes().any(|byte| !byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn letter_range(left: &str, right: &str) -> Option<Range> {
    let start = one_letter(left)?;
    let end = one_letter(right)?;
    if start > end || start.is_ascii_lowercase() != end.is_ascii_lowercase() {
        return None;
    }
    Some(Range::Letter {
        start,
        count: u128::from(end - start) + 1,
    })
}

fn one_letter(text: &str) -> Option<u8> {
    let mut bytes = text.bytes();
    let byte = bytes.next()?;
    if bytes.next().is_some() || !byte.is_ascii_alphabetic() {
        return None;
    }
    Some(byte)
}

fn count(ranges: &[Range], limit: usize) -> Result<usize, BatchError> {
    let cap = limit as u128;
    let mut total = 1u128;
    if total > cap {
        return Err(BatchError::TooMany { limit });
    }
    for range in ranges {
        let len = range.count();
        if len > cap || total > cap / len {
            return Err(BatchError::TooMany { limit });
        }
        total *= len;
    }
    Ok(total as usize)
}

fn generate(parts: &Parts, total: usize) -> Vec<String> {
    let mut indexes = vec![0u64; parts.ranges.len()];
    let mut out = Vec::with_capacity(total);
    while out.len() < total {
        out.push(render(parts, &indexes));
        step(&mut indexes, &parts.ranges);
    }
    out
}

fn render(parts: &Parts, indexes: &[u64]) -> String {
    let mut out = String::new();
    for (position, range) in parts.ranges.iter().enumerate() {
        out.push_str(&parts.texts[position]);
        range.write(&mut out, indexes[position]);
    }
    out.push_str(&parts.texts[parts.ranges.len()]);
    out
}

fn step(indexes: &mut [u64], ranges: &[Range]) {
    for (index, range) in indexes.iter_mut().zip(ranges).rev() {
        *index += 1;
        if u128::from(*index) < range.count() {
            return;
        }
        *index = 0;
    }
}
