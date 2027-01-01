//! Puts data on the disk and says how much of it is safe. The resume mark is made only from what `sync` has confirmed.
use crate::{control::Failure, files::FileHandle, resume::SavedPiece};
use bytes::Bytes;
use std::ops::Range;

/// Data of one range, as a source delivered it.
pub struct Chunk {
    /// Position in the file of the first byte.
    pub offset: u64,
    /// The bytes, at most 256 KiB.
    pub data: Bytes,
    /// Attempt that loaded it. A chunk of an older attempt is dropped.
    pub attempt: u32,
}
/// Takes chunks in any order and keeps what was written since the last sync.
pub struct Writer {
    file: Box<dyn FileHandle>,
    attempt: u64,
    pieces: Vec<SavedPiece>,
    /// Sorted ranges that were written but not yet synced; they never touch each other.
    pending: Vec<Range<u64>>,
    /// The same for ranges that are on the disk but behind a gap, so no piece may claim them yet.
    synced: Vec<Range<u64>>,
}
impl Writer {
    /// Starts at the pieces that are already safe, for example the ones of the mark. `attempt` is the current attempt number.
    pub fn new(file: Box<dyn FileHandle>, attempt: u32, pieces: Vec<SavedPiece>) -> Self {
        Self {
            file,
            attempt: u64::from(attempt),
            pieces,
            pending: Vec::new(),
            synced: Vec::new(),
        }
    }
    /// Moves to a newer attempt so chunks still queued by ended workers are dropped.
    pub fn advance_attempt(&mut self) {
        self.attempt = self.attempt.saturating_add(1);
    }
    /// Writes the chunk where it belongs. A chunk of an old attempt, or without data, is dropped without an error.
    /// A failure of the disk, for example `disk.full`, comes back as it is and changes no piece.
    pub async fn write(&mut self, chunk: Chunk) -> Result<(), Failure> {
        if u64::from(chunk.attempt) < self.attempt || chunk.data.is_empty() {
            return Ok(());
        }
        let end = chunk.offset.saturating_add(chunk.data.len() as u64);
        self.file.write_at(chunk.offset, chunk.data).await?;
        merge(&mut self.pending, chunk.offset..end);
        Ok(())
    }
    /// Syncs the file and only then returns the pieces, so a mark made from them never claims bytes that are not on the disk.
    /// When the sync fails the pieces stay as they were and the written ranges are kept for the next try.
    pub async fn checkpoint(&mut self) -> Result<Vec<SavedPiece>, Failure> {
        self.file.sync().await?;
        for range in std::mem::take(&mut self.pending) {
            merge(&mut self.synced, range);
        }
        for piece in &mut self.pieces {
            advance(piece, &self.synced);
        }
        Ok(self.pieces.clone())
    }
}
/// Adds a range to a sorted list and joins it with every range it touches.
fn merge(list: &mut Vec<Range<u64>>, range: Range<u64>) {
    let (mut start, mut end) = (range.start, range.end);
    list.retain(|old| {
        let touches = old.start <= end && start <= old.end;
        if touches {
            start = start.min(old.start);
            end = end.max(old.end);
        }
        !touches
    });
    let at = list.partition_point(|old| old.start < start);
    list.insert(at, start..end);
}
/// Moves `done` over every written range that starts at the first byte that is not safe yet.
fn advance(piece: &mut SavedPiece, written: &[Range<u64>]) {
    let mut safe = piece.start.saturating_add(piece.done);
    for range in written {
        if range.contains(&safe) {
            safe = range.end.min(piece.end);
        }
    }
    piece.done = safe - piece.start;
}
