//! The writer puts data on the disk first; only then a piece may say that the bytes are safe.
#![cfg(test)]

use async_trait::async_trait;
use bytes::Bytes;
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex};
use xd_core::{
    control::Failure,
    files::FileHandle,
    resume::SavedPiece,
    writer::{Chunk, Writer},
};

/// A disk that remembers every call and what was on it at the last sync.
#[derive(Default)]
struct Disk {
    calls: Vec<String>,
    data: Vec<u8>,
    synced: Vec<u8>,
    write_fails: bool,
    sync_fails: bool,
}
#[derive(Clone, Default)]
struct Fake(Arc<Mutex<Disk>>);
impl Fake {
    fn failing_write() -> Self {
        let fake = Self::default();
        fake.0.lock().unwrap().write_fails = true;
        fake
    }
    fn failing_sync() -> Self {
        let fake = Self::default();
        fake.0.lock().unwrap().sync_fails = true;
        fake
    }
    fn heal(&self) {
        let mut disk = self.0.lock().unwrap();
        disk.write_fails = false;
        disk.sync_fails = false;
    }
    fn calls(&self) -> Vec<String> {
        self.0.lock().unwrap().calls.clone()
    }
    fn data(&self) -> Vec<u8> {
        self.0.lock().unwrap().data.clone()
    }
    fn synced(&self) -> Vec<u8> {
        self.0.lock().unwrap().synced.clone()
    }
}
#[async_trait]
impl FileHandle for Fake {
    async fn write_at(&self, offset: u64, data: Bytes) -> Result<(), Failure> {
        let mut disk = self.0.lock().unwrap();
        disk.calls.push(format!("write {offset}+{}", data.len()));
        if disk.write_fails {
            return Err(Failure::new("disk.full").with("needed", data.len()));
        }
        if offset > 1 << 20 {
            return Ok(());
        }
        let end = offset as usize + data.len();
        if disk.data.len() < end {
            disk.data.resize(end, 0);
        }
        disk.data[offset as usize..end].copy_from_slice(&data);
        Ok(())
    }
    async fn read_at(&self, offset: u64, len: u32) -> Result<Bytes, Failure> {
        let disk = self.0.lock().unwrap();
        let start = offset as usize;
        Ok(Bytes::copy_from_slice(
            &disk.data[start..start + len as usize],
        ))
    }
    async fn sync(&self) -> Result<(), Failure> {
        let mut disk = self.0.lock().unwrap();
        disk.calls.push("sync".into());
        if disk.sync_fails {
            return Err(Failure::new("disk.io"));
        }
        disk.synced = disk.data.clone();
        Ok(())
    }
}

fn piece(start: u64, end: u64, done: u64) -> SavedPiece {
    SavedPiece { start, end, done }
}
fn chunk(offset: u64, data: &'static [u8], attempt: u32) -> Chunk {
    Chunk {
        offset,
        data: Bytes::from_static(data),
        attempt,
    }
}
fn writer(fake: &Fake, attempt: u32, pieces: Vec<SavedPiece>) -> Writer {
    Writer::new(Box::new(fake.clone()), attempt, pieces)
}

#[tokio::test]
async fn ac1_the_mark_holds_only_bytes_that_were_synced_before_a_kill() {
    let fake = Fake::default();
    let mut w = writer(&fake, 1, vec![piece(0, 12, 0)]);
    w.write(chunk(0, b"aaaa", 1)).await.unwrap();
    let mark = w.checkpoint().await.unwrap();
    w.write(chunk(4, b"bbbb", 1)).await.unwrap();
    // The engine is killed here: after the write, before the next sync.
    drop(w);
    assert_eq!(mark, vec![piece(0, 12, 4)]);
    assert_eq!(fake.data(), b"aaaabbbb");
    assert_eq!(fake.synced(), b"aaaa");
    assert!(fake.synced().len() as u64 >= mark[0].done);
    assert_eq!(fake.calls(), ["write 0+4", "sync", "write 4+4"]);
}

#[tokio::test]
async fn ac1_the_mark_is_made_after_the_sync_and_never_when_it_fails() {
    let fake = Fake::failing_sync();
    let mut w = writer(&fake, 1, vec![piece(0, 8, 0)]);
    w.write(chunk(0, b"aaaa", 1)).await.unwrap();
    let failure = w.checkpoint().await.unwrap_err();
    assert_eq!(failure.code, "disk.io");
    // Nothing is claimed after a failed sync, and the written bytes are not forgotten.
    fake.heal();
    assert_eq!(w.checkpoint().await.unwrap(), vec![piece(0, 8, 4)]);
}

#[tokio::test]
async fn ac2_chunks_out_of_order_make_one_right_file() {
    let fake = Fake::default();
    let mut w = writer(&fake, 1, vec![piece(0, 12, 0)]);
    w.write(chunk(8, b"cccc", 1)).await.unwrap();
    w.write(chunk(0, b"aaaa", 1)).await.unwrap();
    w.write(chunk(4, b"bbbb", 1)).await.unwrap();
    let pieces = w.checkpoint().await.unwrap();
    assert_eq!(pieces, vec![piece(0, 12, 12)]);
    let back = fake.read_at(0, 12).await.unwrap();
    assert_eq!(&back[..], b"aaaabbbbcccc");
}

#[tokio::test]
async fn ac3_a_full_disk_comes_back_with_its_code_and_changes_no_piece() {
    let fake = Fake::failing_write();
    let mut w = writer(&fake, 1, vec![piece(0, 8, 0)]);
    let failure = w.write(chunk(0, b"aaaa", 1)).await.unwrap_err();
    assert_eq!(failure, Failure::new("disk.full").with("needed", 4));
    fake.heal();
    assert_eq!(w.checkpoint().await.unwrap(), vec![piece(0, 8, 0)]);
}

#[tokio::test]
async fn a_chunk_of_an_old_attempt_is_dropped() {
    let fake = Fake::default();
    let mut w = writer(&fake, 2, vec![piece(0, 8, 0)]);
    w.write(chunk(0, b"old!", 1)).await.unwrap();
    assert!(fake.calls().is_empty());
    w.write(chunk(0, b"new!", 2)).await.unwrap();
    assert_eq!(w.checkpoint().await.unwrap(), vec![piece(0, 8, 4)]);
    assert_eq!(fake.data(), b"new!");
}

#[tokio::test]
async fn late_race_bytes_are_dropped_and_the_winner_hash_is_right_ac2() {
    let fake = Fake::default();
    let mut w = writer(&fake, 1, vec![piece(0, 11, 0)]);
    w.write(chunk(0, b"winner-data", 1)).await.unwrap();
    w.advance_attempt();
    // The loser returned after the winner completed the range.
    w.write(chunk(0, b"loser-data!", 1)).await.unwrap();
    let pieces = w.checkpoint().await.unwrap();
    assert_eq!(pieces, vec![piece(0, 11, 11)]);
    let digest = Sha256::digest(fake.data());
    assert_eq!(digest[..], Sha256::digest(b"winner-data")[..]);
}

#[tokio::test]
async fn advancing_a_maximum_attempt_still_rejects_late_bytes() {
    let fake = Fake::default();
    let mut w = writer(&fake, u32::MAX, vec![piece(0, 4, 0)]);
    w.advance_attempt();
    w.write(chunk(0, b"keep", u32::MAX)).await.unwrap();
    assert!(fake.calls().is_empty());
    assert_eq!(w.checkpoint().await.unwrap(), vec![piece(0, 4, 0)]);
}

#[tokio::test]
async fn an_empty_chunk_touches_nothing() {
    let fake = Fake::default();
    let mut w = writer(&fake, 1, vec![piece(0, 8, 0)]);
    w.write(chunk(0, b"", 1)).await.unwrap();
    assert!(fake.calls().is_empty());
}

#[tokio::test]
async fn a_gap_keeps_done_at_the_joint_until_it_is_filled() {
    let fake = Fake::default();
    let mut w = writer(&fake, 1, vec![piece(0, 12, 0)]);
    w.write(chunk(8, b"cccc", 1)).await.unwrap();
    w.write(chunk(0, b"aaaa", 1)).await.unwrap();
    assert_eq!(w.checkpoint().await.unwrap(), vec![piece(0, 12, 4)]);
    w.write(chunk(4, b"bbbb", 1)).await.unwrap();
    assert_eq!(w.checkpoint().await.unwrap(), vec![piece(0, 12, 12)]);
}

#[tokio::test]
async fn a_continued_piece_goes_on_where_the_mark_stopped() {
    let fake = Fake::default();
    let mut w = writer(&fake, 1, vec![piece(0, 12, 4)]);
    w.write(chunk(4, b"bbbb", 1)).await.unwrap();
    assert_eq!(w.checkpoint().await.unwrap(), vec![piece(0, 12, 8)]);
}

#[tokio::test]
async fn data_that_overlaps_or_repeats_counts_once() {
    let fake = Fake::default();
    let mut w = writer(&fake, 1, vec![piece(0, 12, 0)]);
    w.write(chunk(2, b"cccc", 1)).await.unwrap();
    w.write(chunk(0, b"aaaa", 1)).await.unwrap();
    w.write(chunk(0, b"aaaa", 1)).await.unwrap();
    w.write(chunk(8, b"dddd", 1)).await.unwrap();
    w.write(chunk(5, b"eeee", 1)).await.unwrap();
    assert_eq!(w.checkpoint().await.unwrap(), vec![piece(0, 12, 12)]);
}

#[tokio::test]
async fn pieces_are_tracked_one_by_one_and_stop_at_their_end() {
    let fake = Fake::default();
    let mut w = writer(
        &fake,
        1,
        vec![piece(0, 4, 0), piece(8, 12, 0), piece(20, 24, 0)],
    );
    w.write(chunk(2, b"aaaa", 1)).await.unwrap();
    w.write(chunk(8, b"bbbb", 1)).await.unwrap();
    let pieces = w.checkpoint().await.unwrap();
    assert_eq!(
        pieces,
        vec![piece(0, 4, 0), piece(8, 12, 4), piece(20, 24, 0)]
    );
}

#[tokio::test]
async fn a_range_without_an_end_has_no_overflow() {
    let fake = Fake::default();
    let mut w = writer(&fake, 1, vec![piece(0, u64::MAX, 0)]);
    w.write(chunk(0, b"aaaa", 1)).await.unwrap();
    assert_eq!(w.checkpoint().await.unwrap(), vec![piece(0, u64::MAX, 4)]);
    w.write(chunk(u64::MAX - 1, b"zzzz", 1)).await.unwrap();
    assert_eq!(w.checkpoint().await.unwrap(), vec![piece(0, u64::MAX, 4)]);
}

#[tokio::test]
async fn a_checkpoint_without_news_is_the_same_mark() {
    let fake = Fake::default();
    let mut w = writer(&fake, 1, vec![piece(0, 8, 0)]);
    assert_eq!(w.checkpoint().await.unwrap(), vec![piece(0, 8, 0)]);
    assert_eq!(w.checkpoint().await.unwrap(), vec![piece(0, 8, 0)]);
}
