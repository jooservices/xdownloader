//! What is remembered about an unfinished file.
use serde::{Deserialize, Serialize};

/// One part of a file. `end` is exclusive, as in `start..end`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedPiece {
    /// First byte.
    pub start: u64,
    /// Byte after the last one.
    pub end: u64,
    /// Bytes from `start` that are safe on the disk.
    pub done: u64,
}
/// What the server says about the version of a file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Validator {
    /// ETag or Last-Modified as it was sent.
    pub value: String,
    /// Only a strong ETag proves that the file is the same.
    pub strong: bool,
}
/// Saved after the data. Stored as JSON.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mark {
    /// Layout of this record, now 1.
    pub version: u32,
    /// Version of the file on the server.
    pub validator: Option<Validator>,
    /// Size the server told.
    pub size: Option<u64>,
    /// Date the server told, Unix time in milliseconds.
    pub modified: Option<i64>,
    /// Sorted, never overlapping.
    pub pieces: Vec<SavedPiece>,
}
