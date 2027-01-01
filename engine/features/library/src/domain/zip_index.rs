//! The list of files of a ZIP, read from its end.
//!
//! A ZIP keeps its list of files (the central directory) at the end. [`entries`] asks a
//! [`RangeRead`] for the last 64 KiB to find the end record, follows the ZIP64 records when the
//! end record says so, and then asks for the directory alone. No byte of the packed data is read,
//! so it works while the file is still being written, as long as its end is there.
//!
//! An entry has the range `packed`: from its local header to the start of the next thing in the
//! file (the next local header, or the directory). The reader never opens a local header, so this
//! range is the whole record of the entry with its header and any data descriptor.
//!
//! The limits are 100 000 entries and 32 MiB of directory; more is [`ZipError::Damaged`].
//! A directory that is itself encrypted cannot be parsed and is also `Damaged`.

use async_trait::async_trait;
use bytes::Bytes;
use std::ops::Range;
use xd_core::control::Failure;
use xd_core::source::SourceError;

/// How much of the end of the file is read to find the end record.
const TAIL: u64 = 64 * 1024;
/// Most entries that are read.
const MAX_ENTRIES: u64 = 100_000;
/// Most bytes of directory that are read.
const MAX_DIRECTORY: u64 = 32 << 20;

const END: [u8; 4] = [b'P', b'K', 5, 6];
const END_LEN: usize = 22;
const LOCATOR: [u8; 4] = [b'P', b'K', 6, 7];
const LOCATOR_LEN: u64 = 20;
const END64: [u8; 4] = [b'P', b'K', 6, 6];
const END64_LEN: u64 = 56;
const RECORD: [u8; 4] = [b'P', b'K', 1, 2];
const RECORD_LEN: usize = 46;
/// A 16 or 32 bit field that holds this has its real value in the ZIP64 records.
const SEE_ZIP64_16: u64 = 0xFFFF;
const SEE_ZIP64_32: u64 = 0xFFFF_FFFF;
/// Bit 0: encrypted. Bit 6: strong encryption.
const ENCRYPTED: u16 = 1 | 1 << 6;

/// Where the bytes of a file can be read, also while it is not complete.
#[async_trait]
pub trait RangeRead: Send + Sync {
    /// Exactly the bytes of `range` (end exclusive).
    async fn read(&self, range: Range<u64>) -> Result<Bytes, SourceError>;
}

/// One file inside the ZIP.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZipEntry {
    /// Path inside the ZIP, as written.
    pub name: String,
    /// Size when unpacked.
    pub size: u64,
    /// Where the record of the entry is in the ZIP: its local header and packed data.
    pub packed: Range<u64>,
    /// The entry needs a password.
    pub encrypted: bool,
}

/// Why the list could not be read.
#[derive(Debug)]
pub enum ZipError {
    /// It is a ZIP, but its directory is wrong or too big: `zip.damaged`.
    Damaged,
    /// There is no end record: `zip.not_a_zip`.
    NotAZip,
    /// The bytes could not be read.
    Source(SourceError),
}

impl ZipError {
    /// The code and values for the answer.
    pub fn failure(&self) -> Failure {
        match self {
            Self::Damaged => Failure::new("zip.damaged"),
            Self::NotAZip => Failure::new("zip.not_a_zip"),
            Self::Source(SourceError::Changed) => Failure::new("source.changed"),
            Self::Source(SourceError::AuthRequired) => Failure::new("source.sign_in"),
            Self::Source(SourceError::Transient { .. }) => Failure::new("source.unreachable"),
            Self::Source(SourceError::Permanent(failure)) => failure.clone(),
        }
    }
}

/// Where the directory is and how many records it has.
struct Directory {
    at: u64,
    size: u64,
    count: u64,
    /// The first byte after the directory that is not part of the list of entries.
    limit: u64,
}

/// The files of the ZIP of `size` bytes, in the order of its directory.
pub async fn entries(read: &dyn RangeRead, size: u64) -> Result<Vec<ZipEntry>, ZipError> {
    let dir = locate(read, size).await?;
    let bytes = fetch(read, dir.at..dir.at + dir.size).await?;
    parse(&bytes, &dir)
}

async fn fetch(read: &dyn RangeRead, range: Range<u64>) -> Result<Bytes, ZipError> {
    let want = range.end - range.start;
    let got = read.read(range).await.map_err(ZipError::Source)?;
    if got.len() as u64 == want {
        Ok(got)
    } else {
        Err(ZipError::Damaged)
    }
}

fn take<const N: usize>(bytes: &[u8], at: usize) -> Result<[u8; N], ZipError> {
    let end = at.checked_add(N).ok_or(ZipError::Damaged)?;
    let part = bytes.get(at..end).ok_or(ZipError::Damaged)?;
    part.try_into().map_err(|_| ZipError::Damaged)
}
fn le16(bytes: &[u8], at: usize) -> Result<u16, ZipError> {
    take(bytes, at).map(u16::from_le_bytes)
}
fn le32(bytes: &[u8], at: usize) -> Result<u32, ZipError> {
    take(bytes, at).map(u32::from_le_bytes)
}
fn le64(bytes: &[u8], at: usize) -> Result<u64, ZipError> {
    take(bytes, at).map(u64::from_le_bytes)
}

/// The position of the end record in the tail: the last one whose comment reaches the last byte.
fn find_end(tail: &[u8]) -> Option<usize> {
    let last = tail.len().checked_sub(END_LEN)?;
    (0..=last).rev().find(|&at| {
        tail[at..at + 4] == END
            && le16(tail, at + 20).is_ok_and(|n| at + END_LEN + usize::from(n) == tail.len())
    })
}

async fn locate(read: &dyn RangeRead, size: u64) -> Result<Directory, ZipError> {
    let start = size.saturating_sub(TAIL);
    let tail = fetch(read, start..size).await?;
    let at = find_end(&tail).ok_or(ZipError::NotAZip)?;
    let end_at = start + at as u64;
    let count = u64::from(le16(&tail, at + 10)?);
    let length = u64::from(le32(&tail, at + 12)?);
    let offset = u64::from(le32(&tail, at + 16)?);
    let dir = if count == SEE_ZIP64_16 || length == SEE_ZIP64_32 || offset == SEE_ZIP64_32 {
        locate64(read, end_at).await?
    } else {
        Directory {
            at: offset,
            size: length,
            count,
            limit: end_at,
        }
    };
    check(&dir)?;
    Ok(dir)
}

/// The directory of a ZIP64 file: the locator is just before the end record and points to the
/// ZIP64 end record.
async fn locate64(read: &dyn RangeRead, end_at: u64) -> Result<Directory, ZipError> {
    let locator_at = end_at.checked_sub(LOCATOR_LEN).ok_or(ZipError::Damaged)?;
    let locator = fetch(read, locator_at..end_at).await?;
    if locator[..4] != LOCATOR {
        return Err(ZipError::Damaged);
    }
    let at = le64(&locator, 8)?;
    let stop = at.checked_add(END64_LEN).ok_or(ZipError::Damaged)?;
    if stop > locator_at {
        return Err(ZipError::Damaged);
    }
    let record = fetch(read, at..stop).await?;
    if record[..4] != END64 {
        return Err(ZipError::Damaged);
    }
    Ok(Directory {
        count: le64(&record, 32)?,
        size: le64(&record, 40)?,
        at: le64(&record, 48)?,
        limit: at,
    })
}

/// The limits, and that the directory is before the end records.
fn check(dir: &Directory) -> Result<(), ZipError> {
    let end = dir.at.checked_add(dir.size).ok_or(ZipError::Damaged)?;
    let room = dir.count.checked_mul(RECORD_LEN as u64);
    if dir.count > MAX_ENTRIES
        || dir.size > MAX_DIRECTORY
        || end > dir.limit
        || room > Some(dir.size)
    {
        return Err(ZipError::Damaged);
    }
    Ok(())
}

/// A record of the directory before its packed range is known.
struct Raw {
    name: String,
    size: u64,
    start: u64,
    encrypted: bool,
}

fn parse(bytes: &[u8], dir: &Directory) -> Result<Vec<ZipEntry>, ZipError> {
    let mut raw = Vec::new();
    let mut at = 0;
    for _ in 0..dir.count {
        let (one, next) = record(bytes, at)?;
        raw.push(one);
        at = next;
    }
    if at != bytes.len() {
        return Err(ZipError::Damaged);
    }
    ranges(raw, dir.at)
}

/// One record at `at`, and where the next one starts.
fn record(bytes: &[u8], at: usize) -> Result<(Raw, usize), ZipError> {
    if take::<4>(bytes, at)? != RECORD {
        return Err(ZipError::Damaged);
    }
    let flags = le16(bytes, at + 8)?;
    let name_len = usize::from(le16(bytes, at + 28)?);
    let extra_len = usize::from(le16(bytes, at + 30)?);
    let comment_len = usize::from(le16(bytes, at + 32)?);
    let name_at = at + RECORD_LEN;
    let extra_at = name_at + name_len;
    let next = extra_at + extra_len + comment_len;
    let name = bytes.get(name_at..extra_at).ok_or(ZipError::Damaged)?;
    let extra = bytes
        .get(extra_at..extra_at + extra_len)
        .ok_or(ZipError::Damaged)?;
    if next > bytes.len() {
        return Err(ZipError::Damaged);
    }
    let mut wide = Zip64Fields::new(extra);
    let size = wide.field(u64::from(le32(bytes, at + 24)?))?;
    wide.field(u64::from(le32(bytes, at + 20)?))?;
    let start = wide.field(u64::from(le32(bytes, at + 42)?))?;
    let raw = Raw {
        name: String::from_utf8_lossy(name).into_owned(),
        size,
        start,
        encrypted: flags & ENCRYPTED != 0,
    };
    Ok((raw, next))
}

/// The values of the ZIP64 extra field, taken in the order the fields that need them appear.
struct Zip64Fields<'a> {
    data: &'a [u8],
}

impl<'a> Zip64Fields<'a> {
    fn new(extra: &'a [u8]) -> Self {
        Self {
            data: Self::find(extra),
        }
    }

    /// The data of the field with id 1, or nothing.
    fn find(mut extra: &[u8]) -> &[u8] {
        while let (Ok(id), Ok(len)) = (le16(extra, 0), le16(extra, 2)) {
            let end = 4 + usize::from(len);
            let Some(body) = extra.get(4..end) else {
                return &[];
            };
            if id == 1 {
                return body;
            }
            extra = &extra[end..];
        }
        &[]
    }

    /// `value` itself, or the next number of the extra field when `value` says to look there.
    fn field(&mut self, value: u64) -> Result<u64, ZipError> {
        if value != SEE_ZIP64_32 {
            return Ok(value);
        }
        let number = le64(self.data, 0)?;
        self.data = &self.data[8..];
        Ok(number)
    }
}

/// Adds the packed range: from the local header to the next start in the file.
fn ranges(raw: Vec<Raw>, dir_at: u64) -> Result<Vec<ZipEntry>, ZipError> {
    let mut starts: Vec<u64> = raw.iter().map(|r| r.start).collect();
    starts.push(dir_at);
    starts.sort_unstable();
    starts.dedup();
    raw.into_iter()
        .map(|r| {
            let next = starts.partition_point(|&s| s <= r.start);
            let end = *starts.get(next).ok_or(ZipError::Damaged)?;
            Ok(ZipEntry {
                name: r.name,
                size: r.size,
                packed: r.start..end,
                encrypted: r.encrypted,
            })
        })
        .collect()
}
