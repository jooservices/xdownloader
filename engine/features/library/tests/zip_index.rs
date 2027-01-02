//! Read the list of files of a ZIP from its end, before the file is complete.

use async_trait::async_trait;
use bytes::Bytes;
use std::ops::Range;
use std::sync::Mutex;
use xd_core::control::Failure;
use xd_core::source::SourceError;
use xd_feature_library::domain::zip_index::{RangeRead, ZipEntry, ZipError, entries};

/// One entry of a test archive: name, flags, sizes and where its local header is.
struct Spec {
    name: &'static str,
    flags: u16,
    packed: u64,
    size: u64,
    at: u64,
}

fn spec(name: &'static str, packed: u64, at: u64) -> Spec {
    Spec {
        name,
        flags: 0,
        packed,
        size: packed,
        at,
    }
}

fn put16(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_le_bytes());
}
fn put32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}
fn put64(out: &mut Vec<u8>, v: u64) {
    out.extend_from_slice(&v.to_le_bytes());
}

/// One record of the central directory. A field that does not fit in 32 bits goes to the ZIP64
/// extra field and is written as `0xFFFFFFFF`.
fn record(s: &Spec) -> Vec<u8> {
    let big = s.packed >= 0xFFFF_FFFF || s.size >= 0xFFFF_FFFF || s.at >= 0xFFFF_FFFF;
    let mut extra = Vec::new();
    if big {
        put16(&mut extra, 1);
        put16(&mut extra, 24);
        put64(&mut extra, s.size);
        put64(&mut extra, s.packed);
        put64(&mut extra, s.at);
    }
    let mut out = Vec::new();
    put32(&mut out, 0x0201_4b50);
    put16(&mut out, 45);
    put16(&mut out, 45);
    put16(&mut out, s.flags);
    put16(&mut out, 0);
    put32(&mut out, 0);
    put32(&mut out, 0);
    put32(&mut out, if big { u32::MAX } else { s.packed as u32 });
    put32(&mut out, if big { u32::MAX } else { s.size as u32 });
    put16(&mut out, s.name.len() as u16);
    put16(&mut out, extra.len() as u16);
    put16(&mut out, 0);
    put16(&mut out, 0);
    put16(&mut out, 0);
    put32(&mut out, 0);
    put32(&mut out, if big { u32::MAX } else { s.at as u32 });
    out.extend_from_slice(s.name.as_bytes());
    out.extend_from_slice(&extra);
    out
}

/// The end of an archive: directory, and the end records. `dir_at` is where the directory starts.
fn tail(specs: &[Spec], dir_at: u64, zip64: bool, comment: &[u8]) -> Vec<u8> {
    let dir: Vec<u8> = specs.iter().flat_map(record).collect();
    let mut out = dir.clone();
    let count = specs.len() as u64;
    if zip64 {
        let z64_at = dir_at + dir.len() as u64;
        put32(&mut out, 0x0606_4b50);
        put64(&mut out, 44);
        put16(&mut out, 45);
        put16(&mut out, 45);
        put32(&mut out, 0);
        put32(&mut out, 0);
        put64(&mut out, count);
        put64(&mut out, count);
        put64(&mut out, dir.len() as u64);
        put64(&mut out, dir_at);
        put32(&mut out, 0x0706_4b50);
        put32(&mut out, 0);
        put64(&mut out, z64_at);
        put32(&mut out, 1);
    }
    put32(&mut out, 0x0605_4b50);
    put16(&mut out, 0);
    put16(&mut out, 0);
    put16(&mut out, if zip64 { 0xFFFF } else { count as u16 });
    put16(&mut out, if zip64 { 0xFFFF } else { count as u16 });
    put32(&mut out, if zip64 { u32::MAX } else { dir.len() as u32 });
    put32(&mut out, if zip64 { u32::MAX } else { dir_at as u32 });
    put16(&mut out, comment.len() as u16);
    out.extend_from_slice(comment);
    out
}

/// A big file of which only the end exists. Any other byte is an error, and it counts what it sent.
struct Tail {
    size: u64,
    bytes: Vec<u8>,
    sent: Mutex<u64>,
    fail: bool,
}

impl Tail {
    fn new(size: u64, bytes: Vec<u8>) -> Self {
        Self {
            size,
            bytes,
            sent: Mutex::new(0),
            fail: false,
        }
    }
    fn sent(&self) -> u64 {
        *self.sent.lock().unwrap()
    }
}

#[async_trait]
impl RangeRead for Tail {
    async fn read(&self, range: Range<u64>) -> Result<Bytes, SourceError> {
        if self.fail {
            return Err(SourceError::AuthRequired);
        }
        let start = self.size - self.bytes.len() as u64;
        // The last 64 KiB are written; what is before the real bytes there is zeros.
        assert!(
            range.start >= self.size.saturating_sub(64 * 1024),
            "asked for a byte that is not written"
        );
        assert!(range.end <= self.size);
        *self.sent.lock().unwrap() += range.end - range.start;
        let data = (range.start..range.end)
            .map(|at| at.checked_sub(start).map_or(0, |i| self.bytes[i as usize]))
            .collect::<Vec<u8>>();
        Ok(Bytes::from(data))
    }
}

/// A whole small archive: `front` bytes of data, then the tail.
fn small(specs: &[Spec], front: u64, comment: &[u8]) -> Tail {
    let bytes = tail(specs, front, false, comment);
    Tail::new(front + bytes.len() as u64, bytes)
}

fn names(list: &[ZipEntry]) -> Vec<&str> {
    list.iter().map(|e| e.name.as_str()).collect()
}

const GIB: u64 = 1 << 30;

#[tokio::test]
async fn zip_index_of_3_gb_reads_only_the_directory_ac1() {
    let specs = [
        spec("a.bin", GIB - 100, 0),
        spec("dir/b.bin", GIB - 100, GIB),
        spec("c.txt", GIB - 100, 2 * GIB),
    ];
    let dir_at = 3 * GIB - 1000;
    let bytes = tail(&specs, dir_at, false, b"");
    let size = dir_at + bytes.len() as u64;
    let read = Tail::new(size, bytes);
    let list = entries(&read, size).await.unwrap();
    assert_eq!(names(&list), ["a.bin", "dir/b.bin", "c.txt"]);
    assert_eq!(list[1].size, GIB - 100);
    assert_eq!(list[0].packed, 0..GIB);
    assert_eq!(list[1].packed, GIB..2 * GIB);
    assert_eq!(list[2].packed, 2 * GIB..dir_at);
    assert!(read.sent() < 1024 * 1024, "sent {}", read.sent());
    assert!(!list.iter().any(|e| e.encrypted));
}

#[tokio::test]
async fn zip_index_reads_zip64_offsets_above_4_gib_ac1() {
    let big = 6 * GIB;
    let specs = [spec("one", big, 0), spec("two", big, big)];
    let dir_at = 2 * big;
    let bytes = tail(&specs, dir_at, true, b"");
    let size = dir_at + bytes.len() as u64;
    let read = Tail::new(size, bytes);
    let list = entries(&read, size).await.unwrap();
    assert_eq!(names(&list), ["one", "two"]);
    assert_eq!(list[1].size, big);
    assert_eq!(list[1].packed, big..dir_at);
    assert!(read.sent() < 1024 * 1024);
}

#[tokio::test]
async fn zip_index_takes_a_small_file_whole_and_skips_a_comment_ac1() {
    let read = small(&[spec("x", 10, 0)], 10, b"PK\x05\x06 not an end");
    let list = entries(&read, read.size).await.unwrap();
    assert_eq!(names(&list), ["x"]);
    assert_eq!(list[0].packed, 0..10);
}

#[tokio::test]
async fn zip_index_of_an_empty_archive_is_empty_ac1() {
    let read = small(&[], 0, b"");
    assert!(entries(&read, read.size).await.unwrap().is_empty());
}

#[tokio::test]
async fn zip_index_marks_encrypted_entries_ac2() {
    let mut locked = spec("secret.txt", 10, 0);
    locked.flags = 1;
    let read = small(&[locked, spec("open.txt", 10, 10)], 20, b"");
    let list = entries(&read, read.size).await.unwrap();
    assert!(list[0].encrypted);
    assert!(!list[1].encrypted);
}

/// The archive with its directory changed by `change` (a position in the tail and a byte).
async fn changed(at: usize, byte: u8) -> Result<Vec<ZipEntry>, ZipError> {
    let mut read = small(&[spec("a", 10, 0), spec("b", 10, 10)], 20, b"");
    read.bytes[at] = byte;
    entries(&read, read.size).await
}

#[tokio::test]
async fn zip_index_of_a_changed_directory_is_damaged_ac2() {
    // The signature of the first record, the signature of the second, the offset of the second.
    assert!(matches!(changed(0, 0).await, Err(ZipError::Damaged)));
    let second = record(&spec("a", 10, 0)).len();
    assert!(matches!(changed(second, 0).await, Err(ZipError::Damaged)));
    assert!(matches!(
        changed(second + 42, 0xFF).await,
        Err(ZipError::Damaged)
    ));
}

#[tokio::test]
async fn zip_index_of_a_wrong_count_or_length_is_damaged_ac2() {
    let dir = record(&spec("a", 10, 0)).len() * 2;
    // Count of entries one too many, one too few; name too long; directory size off by one.
    assert!(matches!(changed(dir + 10, 3).await, Err(ZipError::Damaged)));
    assert!(matches!(changed(dir + 10, 1).await, Err(ZipError::Damaged)));
    assert!(matches!(changed(28, 200).await, Err(ZipError::Damaged)));
    assert!(matches!(changed(dir + 12, 1).await, Err(ZipError::Damaged)));
    assert!(matches!(
        changed(dir + 12, 0xFF).await,
        Err(ZipError::Damaged)
    ));
    // The directory starts after the end record.
    assert!(matches!(
        changed(dir + 16, 0xFF).await,
        Err(ZipError::Damaged)
    ));
}

#[tokio::test]
async fn zip_index_with_an_entry_after_the_directory_is_damaged_ac2() {
    let read = small(&[spec("a", 10, 500)], 20, b"");
    assert!(matches!(
        entries(&read, read.size).await,
        Err(ZipError::Damaged)
    ));
}

#[tokio::test]
async fn zip_index_of_a_zip64_entry_without_its_extra_field_is_damaged_ac2() {
    let big = Spec {
        name: "a",
        flags: 0,
        packed: 5,
        size: 5,
        at: 0,
    };
    let mut read = small(&[big], 5, b"");
    // Says "see the extra field" for the size, but the record has none.
    read.bytes[24..28].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(matches!(
        entries(&read, read.size).await,
        Err(ZipError::Damaged)
    ));
}

#[tokio::test]
async fn zip_index_of_a_zip64_end_without_its_locator_is_damaged_ac2() {
    let specs = [spec("a", 10, 0)];
    let mut bytes = tail(&specs, 10, true, b"");
    // Break the signature of the locator.
    let at = bytes.len() - 22 - 20;
    bytes[at] = 0;
    let size = 10 + bytes.len() as u64;
    let read = Tail::new(size, bytes);
    assert!(matches!(entries(&read, size).await, Err(ZipError::Damaged)));
    // Break the signature of the ZIP64 record.
    let mut bytes = tail(&specs, 10, true, b"");
    let at = bytes.len() - 22 - 20 - 56;
    bytes[at] = 0;
    let read = Tail::new(size, bytes);
    assert!(matches!(entries(&read, size).await, Err(ZipError::Damaged)));
}

#[tokio::test]
async fn zip_index_with_a_zip64_end_too_close_to_the_start_is_damaged_ac2() {
    // A ZIP64 end that claims to be before the first 20 bytes has no room for its locator.
    let mut bytes = Vec::new();
    put32(&mut bytes, 0x0605_4b50);
    put16(&mut bytes, 0);
    put16(&mut bytes, 0);
    put16(&mut bytes, 0xFFFF);
    put16(&mut bytes, 0xFFFF);
    put32(&mut bytes, 0);
    put32(&mut bytes, 0);
    put16(&mut bytes, 0);
    let size = bytes.len() as u64;
    let read = Tail::new(size, bytes);
    assert!(matches!(entries(&read, size).await, Err(ZipError::Damaged)));
}

#[tokio::test]
async fn zip_index_refuses_more_than_100000_entries_or_32_mib_ac2() {
    let mut many = tail(&[spec("a", 1, 0)], 1, false, b"");
    let n = many.len();
    many[n - 12..n - 10].copy_from_slice(&u16::MAX.to_le_bytes());
    many[n - 14..n - 12].copy_from_slice(&u16::MAX.to_le_bytes());
    let read = Tail::new(1 + n as u64, many);
    // 65535 entries with a directory of one record: the sizes do not fit.
    assert!(matches!(
        entries(&read, read.size).await,
        Err(ZipError::Damaged)
    ));

    // A ZIP64 archive that says 100 001 entries.
    let count = 100_001u64;
    let mut z = tail(&[spec("a", 1, 0)], 1, true, b"");
    let at = z.len() - 22 - 20 - 56 + 32;
    z[at..at + 8].copy_from_slice(&count.to_le_bytes());
    let size = 1 + z.len() as u64;
    let read = Tail::new(size, z);
    assert!(matches!(entries(&read, size).await, Err(ZipError::Damaged)));

    // A ZIP64 archive that says its directory is 32 MiB and one byte.
    let mut z = tail(&[spec("a", 1, 0)], 1, true, b"");
    let at = z.len() - 22 - 20 - 56 + 40;
    z[at..at + 8].copy_from_slice(&((32 << 20) + 1u64).to_le_bytes());
    let read = Tail::new(size, z);
    assert!(matches!(entries(&read, size).await, Err(ZipError::Damaged)));
}

#[tokio::test]
async fn zip_index_of_something_else_is_not_a_zip_ac2() {
    let read = Tail::new(100, vec![7u8; 100]);
    assert!(matches!(entries(&read, 100).await, Err(ZipError::NotAZip)));
    let read = Tail::new(10, vec![7u8; 10]);
    assert!(matches!(entries(&read, 10).await, Err(ZipError::NotAZip)));
    // An end record whose comment length does not reach the end of the file.
    let mut bytes = tail(&[spec("a", 1, 0)], 1, false, b"");
    let n = bytes.len();
    bytes[n - 2] = 9;
    let read = Tail::new(1 + n as u64, bytes);
    assert!(matches!(
        entries(&read, read.size).await,
        Err(ZipError::NotAZip)
    ));
}

#[tokio::test]
async fn zip_index_short_answer_is_damaged_and_source_error_is_passed_ac2() {
    struct Short;
    #[async_trait]
    impl RangeRead for Short {
        async fn read(&self, _range: Range<u64>) -> Result<Bytes, SourceError> {
            Ok(Bytes::from_static(b"PK"))
        }
    }
    assert!(matches!(
        entries(&Short, 1000).await,
        Err(ZipError::Damaged)
    ));
    let mut read = Tail::new(1000, vec![0; 100]);
    read.fail = true;
    assert!(matches!(
        entries(&read, 1000).await,
        Err(ZipError::Source(SourceError::AuthRequired))
    ));
}

#[test]
fn zip_index_failures_have_a_code_ac2() {
    let code = |e: ZipError| e.failure().code;
    assert_eq!(code(ZipError::Damaged), "zip.damaged");
    assert_eq!(code(ZipError::NotAZip), "zip.not_a_zip");
    assert_eq!(
        code(ZipError::Source(SourceError::Changed)),
        "source.changed"
    );
    assert_eq!(
        code(ZipError::Source(SourceError::AuthRequired)),
        "source.sign_in"
    );
    let transient = SourceError::Transient {
        reason: xd_core::source::TransientReason::Interrupted,
        retry_after_secs: None,
    };
    assert_eq!(code(ZipError::Source(transient)), "source.unreachable");
    let own = Failure::new("disk.full");
    assert_eq!(
        code(ZipError::Source(SourceError::Permanent(own))),
        "disk.full"
    );
}
