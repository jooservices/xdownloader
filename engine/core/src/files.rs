//! The only way to the disk. The core and the modules name a place; `platform/files` decides whether it is allowed.
use crate::control::Failure;
use async_trait::async_trait;
use bytes::Bytes;

/// A file inside an allowed folder. `path` is relative, uses `/` and never contains `..`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Place {
    /// Id of an allowed folder.
    pub root: String,
    /// Path below it.
    pub path: String,
}
/// What to do when the name is taken.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OnExisting {
    /// Ask the user; the download is held with `file.exists`.
    #[default]
    Ask,
    /// Save as `name (2).ext`.
    Rename,
    /// Move the old file to the recycle bin.
    Replace,
    /// Do not download.
    Skip,
}
/// How to remove a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Removal {
    /// Recycle bin of the system.
    Trash,
    /// For good.
    Delete,
}
/// An open file. Dropping it closes it.
#[async_trait]
pub trait FileHandle: Send + Sync {
    /// Writes at a position; parts may arrive in any order.
    async fn write_at(&self, offset: u64, data: Bytes) -> Result<(), Failure>;
    /// Reads back.
    async fn read_at(&self, offset: u64, len: u32) -> Result<Bytes, Failure>;
    /// Returns when the data is on the disk. A resume mark is written only after this.
    async fn sync(&self) -> Result<(), Failure>;
}
/// Files below allowed folders. Refuses links that lead outside with `disk.outside`.
#[async_trait]
pub trait Files: Send + Sync {
    /// Creates the unfinished file and reserves its size when it is known.
    async fn create(&self, at: &Place, size: Option<u64>) -> Result<Box<dyn FileHandle>, Failure>;
    /// Opens an unfinished file to continue.
    async fn open(&self, at: &Place) -> Result<Box<dyn FileHandle>, Failure>;
    /// Gives a complete file its final name in one step and returns the place it got.
    async fn publish(&self, from: &Place, to: &Place, rule: OnExisting) -> Result<Place, Failure>;
    /// Removes a file.
    async fn remove(&self, at: &Place, how: Removal) -> Result<(), Failure>;
    /// Free bytes in an allowed folder.
    async fn free(&self, root: &str) -> Result<u64, Failure>;
}
