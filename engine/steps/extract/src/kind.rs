//! Which files are archives, and which files are the parts of one archive.
use std::path::{Path, PathBuf};

/// The format of an archive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Format {
    Zip,
    SevenZ,
    Rar,
}

/// How the parts of an archive are named.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Scheme {
    /// One file.
    Single(String),
    /// `prefix` + a number of `width` digits + `suffix`, from 1.
    Numbered {
        prefix: String,
        width: usize,
        suffix: String,
    },
    /// `base` + the ending of the first file (`.rar`), then `base.r00`, `base.r01`, ...
    Old(String, String),
}

impl Scheme {
    fn name(&self, number: u32) -> String {
        match self {
            Self::Single(name) => name.clone(),
            Self::Numbered {
                prefix,
                width,
                suffix,
            } => format!("{prefix}{number:0width$}{suffix}"),
            Self::Old(base, ending) if number == 1 => format!("{base}{ending}"),
            Self::Old(base, _) => format!("{base}.r{:02}", number - 2),
        }
    }
}

/// A file that is an archive or a part of one.
#[derive(Clone, Debug)]
pub(crate) struct Member {
    pub(crate) format: Format,
    /// The first part, the one that is opened.
    pub(crate) first: PathBuf,
    /// This file is the first part.
    pub(crate) is_first: bool,
    /// The name without the endings of an archive.
    pub(crate) stem: String,
    scheme: Scheme,
}

impl Member {
    /// The first part and every part after it that is on the disk.
    pub(crate) fn parts(&self) -> Vec<PathBuf> {
        if matches!(self.scheme, Scheme::Single(_)) {
            return vec![self.first.clone()];
        }
        (1..)
            .map(|number| self.first.with_file_name(self.scheme.name(number)))
            .take_while(|part| part.is_file())
            .collect()
    }
}

/// What the name says before the folder is known.
struct Parsed {
    format: Format,
    stem: String,
    scheme: Scheme,
    number: u32,
}

/// `Some` when the name of the file is the name of an archive or of one of its parts.
pub(crate) fn classify(path: &Path) -> Option<Member> {
    let name = path.file_name().and_then(|name| name.to_str())?;
    let lower = name.to_ascii_lowercase();
    let parsed = single(name, &lower, ".zip", Format::Zip)
        .or_else(|| single(name, &lower, ".7z", Format::SevenZ))
        .or_else(|| seven_part(name, &lower))
        .or_else(|| rar_part(name, &lower))
        .or_else(|| single(name, &lower, ".rar", Format::Rar).map(|parsed| old_rar(parsed, name)))
        .or_else(|| old_part(name, &lower))?;
    Some(Member {
        format: parsed.format,
        first: path.with_file_name(parsed.scheme.name(1)),
        is_first: parsed.number == 1,
        stem: parsed.stem,
        scheme: parsed.scheme,
    })
}

fn digits(text: &str) -> usize {
    text.bytes().rev().take_while(u8::is_ascii_digit).count()
}

fn single(name: &str, lower: &str, ending: &str, format: Format) -> Option<Parsed> {
    let stem = name[..lower.strip_suffix(ending)?.len()].to_owned();
    Some(Parsed {
        format,
        stem,
        scheme: Scheme::Single(name.to_owned()),
        number: 1,
    })
}

/// A single `.rar` is the first file of a list that goes on with `.r00`.
fn old_rar(parsed: Parsed, name: &str) -> Parsed {
    let ending = name[parsed.stem.len()..].to_owned();
    Parsed {
        scheme: Scheme::Old(parsed.stem.clone(), ending),
        ..parsed
    }
}

/// `a.7z.001`, `a.7z.002`, ...
fn seven_part(name: &str, lower: &str) -> Option<Parsed> {
    let width = digits(lower);
    let head = lower.len() - width;
    let stem = lower[..head].strip_suffix(".7z.")?;
    Some(Parsed {
        format: Format::SevenZ,
        stem: name[..stem.len()].to_owned(),
        scheme: Scheme::Numbered {
            prefix: name[..head].to_owned(),
            width,
            suffix: String::new(),
        },
        number: lower[head..].parse().ok().filter(|_| width >= 3)?,
    })
}

/// `a.part1.rar`, `a.part2.rar`, ...
fn rar_part(name: &str, lower: &str) -> Option<Parsed> {
    let base = lower.strip_suffix(".rar")?;
    let width = digits(base);
    let head = base.len() - width;
    let stem = base[..head].strip_suffix(".part")?;
    Some(Parsed {
        format: Format::Rar,
        stem: name[..stem.len()].to_owned(),
        scheme: Scheme::Numbered {
            prefix: name[..head].to_owned(),
            width,
            suffix: name[base.len()..].to_owned(),
        },
        number: base[head..].parse().ok().filter(|_| width > 0)?,
    })
}

/// `a.r00`, `a.r01`, ...: the parts after `a.rar`.
fn old_part(name: &str, lower: &str) -> Option<Parsed> {
    let at = lower.len().checked_sub(4)?;
    let tail = lower.get(at..)?.strip_prefix(".r")?;
    if digits(tail) != 2 {
        return None;
    }
    let base = name[..at].to_owned();
    Some(Parsed {
        format: Format::Rar,
        stem: base.clone(),
        scheme: Scheme::Old(base, ".rar".to_owned()),
        number: tail
            .bytes()
            .fold(0, |sum, digit| sum * 10 + u32::from(digit - b'0'))
            + 2,
    })
}
