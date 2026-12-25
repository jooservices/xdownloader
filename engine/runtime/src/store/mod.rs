//! The tables of the core in the database of the engine.
mod downloads;
mod page;
mod row;

pub use downloads::{SqliteDownloads, Turns};
pub(crate) use page::{MAIN, UNPLACED};
