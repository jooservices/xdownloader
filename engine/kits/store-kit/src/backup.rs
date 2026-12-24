//! Copies of the download list: made with the online backup of SQLite, checked, and kept in a
//! number. A damaged database gets the last good copy back.
//!
//! A copy is the file `list-<milliseconds>-<a|m>.db` (`a` made by the clock, `m` by the user) in
//! the folder given by the caller. Only files with such a name are copies; every other file of the
//! folder is left alone.

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::backup::Backup;
use rusqlite::{Connection, OpenFlags};

use crate::upgrade::{restore as copy_over, sql_error, validate_integrity};
use crate::{Pool, StoreError};

const PREFIX: &str = "list-";
const SUFFIX: &str = ".db";
const PAUSE: Duration = Duration::from_millis(50);
/// The copy is read in one piece, so it shows one moment of the list.
const ALL_PAGES: i32 = i32::MAX;

/// One copy of the download list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saved {
    /// The name of the file without `.db`.
    pub id: String,
    /// When it was made, in milliseconds since 1970 in UTC.
    pub created_at: i64,
    /// The size of the file.
    pub bytes: u64,
    /// Made by the clock, not by the user.
    pub automatic: bool,
}

impl Saved {
    /// The file of this copy in `folder`.
    #[must_use]
    pub fn path(&self, folder: &Path) -> PathBuf {
        folder.join(format!("{}{SUFFIX}", self.id))
    }
}

/// The error of the disk: a full disk is `disk.full`, anything else `store.failed`.
#[must_use]
pub fn io_error(error: io::Error) -> StoreError {
    if error.kind() == io::ErrorKind::StorageFull {
        StoreError::Full
    } else {
        sql_error(error)
    }
}

fn file_name(created_at: i64, automatic: bool) -> String {
    let kind = if automatic { 'a' } else { 'm' };
    format!("{PREFIX}{created_at}-{kind}{SUFFIX}")
}

/// Time and kind of a copy from the name of its file; `None` when the name is no copy.
fn parse(name: &str) -> Option<(i64, bool)> {
    let stem = name.strip_suffix(SUFFIX)?.strip_prefix(PREFIX)?;
    let (time, kind) = stem.split_once('-')?;
    let automatic = match kind {
        "a" => true,
        "m" => false,
        _ => return None,
    };
    Some((time.parse().ok()?, automatic))
}

fn saved(entry: &std::fs::DirEntry) -> Option<Saved> {
    let name = entry.file_name().to_string_lossy().into_owned();
    let (created_at, automatic) = parse(&name)?;
    Some(Saved {
        id: name.trim_end_matches(SUFFIX).to_owned(),
        created_at,
        bytes: entry.metadata().map_or(0, |data| data.len()),
        automatic,
    })
}

/// The copies in `folder`, the newest first. A folder that is not there has none.
///
/// # Errors
/// [`StoreError::Sql`] when the folder cannot be read.
pub fn list(folder: &Path) -> Result<Vec<Saved>, StoreError> {
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(io_error(error)),
    };
    let mut all: Vec<Saved> = entries.flatten().filter_map(|e| saved(&e)).collect();
    all.sort_by(|a, b| (b.created_at, &b.id).cmp(&(a.created_at, &a.id)));
    Ok(all)
}

/// The copy with this id; `None` when there is none.
///
/// # Errors
/// [`StoreError::Sql`] when the folder cannot be read.
pub fn find(folder: &Path, id: &str) -> Result<Option<Saved>, StoreError> {
    Ok(list(folder)?.into_iter().find(|saved| saved.id == id))
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
        })
}

/// A name that is not taken: the next millisecond when two copies are made at the same time.
fn free_name(folder: &Path, mut time: i64, automatic: bool) -> (i64, PathBuf) {
    loop {
        let path = folder.join(file_name(time, automatic));
        if !path.exists() {
            return (time, path);
        }
        time += 1;
    }
}

fn integrity(connection: &Connection) -> Result<(), StoreError> {
    let answer: String = connection.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
    validate_integrity(answer)
}

fn write_copy(source: &Connection, part: &Path) -> Result<(), StoreError> {
    let mut target = Connection::open(part)?;
    Backup::new(source, &mut target)?.run_to_completion(ALL_PAGES, PAUSE, None)?;
    integrity(&target)
}

/// The copy is written under a name that is no copy, checked, and only then renamed; what fails
/// leaves no file.
fn place(source: &Connection, part: &Path, path: &Path) -> Result<(), StoreError> {
    let done =
        write_copy(source, part).and_then(|()| std::fs::rename(part, path).map_err(io_error));
    if done.is_err() {
        let _ = std::fs::remove_file(part);
    }
    done
}

fn copy_from(source: &Connection, folder: &Path, automatic: bool) -> Result<Saved, StoreError> {
    std::fs::create_dir_all(folder).map_err(io_error)?;
    let (created_at, path) = free_name(folder, now_ms(), automatic);
    place(source, &path.with_extension("part"), &path)?;
    let bytes = std::fs::metadata(&path).map_or(0, |data| data.len());
    let id = file_name(created_at, automatic)
        .trim_end_matches(SUFFIX)
        .to_owned();
    Ok(Saved {
        id,
        created_at,
        bytes,
        automatic,
    })
}

fn trim(folder: &Path, keep: usize) -> Result<(), StoreError> {
    for old in list(folder)?.into_iter().skip(keep) {
        std::fs::remove_file(old.path(folder)).map_err(io_error)?;
    }
    Ok(())
}

/// Copies the list into `folder`, checks the copy and deletes the oldest copies above `keep`.
///
/// # Errors
/// [`StoreError::Full`] when the disk is full; any other failure is [`StoreError::Sql`] or the
/// error of SQLite. A copy that does not pass `integrity_check` is deleted.
pub async fn copy(
    pool: &Pool,
    folder: &Path,
    keep: usize,
    automatic: bool,
) -> Result<Saved, StoreError> {
    let target = folder.to_path_buf();
    let made = pool
        .read(move |source| copy_from(source, &target, automatic))
        .await?;
    trim(folder, keep)?;
    Ok(made)
}

/// An automatic [`copy`]; the file of the new copy.
///
/// # Errors
/// See [`copy`].
pub async fn snapshot(pool: &Pool, folder: &Path, keep: usize) -> Result<PathBuf, StoreError> {
    let made = copy(pool, folder, keep, true).await?;
    Ok(made.path(folder))
}

/// Checks the whole database that the pool uses.
///
/// # Errors
/// [`StoreError::Damaged`] when `integrity_check` finds a fault.
pub async fn verify(pool: &Pool) -> Result<(), StoreError> {
    pool.read(|connection| integrity(connection)).await
}

/// Checks a database file without changing it.
///
/// # Errors
/// [`StoreError::Damaged`] when the file is not a good database, [`StoreError::Sql`] when it
/// cannot be opened.
pub fn verify_file(path: &Path) -> Result<(), StoreError> {
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    integrity(&Connection::open_with_flags(path, flags)?)
}

/// Puts the content of a good copy into the database that the pool uses; the pool stays usable.
///
/// # Errors
/// The error of [`verify_file`] when the copy is not good; the pool is not changed then.
pub async fn restore(pool: &Pool, file: &Path) -> Result<(), StoreError> {
    let file = file.to_path_buf();
    pool.exclusive(move |writer| {
        verify_file(&file)?;
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let source = Connection::open_with_flags(&file, flags)?;
        Backup::new(&source, writer)?.run_to_completion(ALL_PAGES, PAUSE, None)?;
        Ok(())
    })
    .await
}

/// Replaces a database that cannot be opened by a good copy. The old file stays beside it as
/// `<name>.damaged`.
///
/// # Errors
/// The error of [`verify_file`] when the copy is not good; nothing is changed then.
pub fn restore_file(database: &Path, file: &Path) -> Result<(), StoreError> {
    verify_file(file)?;
    let mut aside = database.as_os_str().to_owned();
    aside.push(".damaged");
    let _ = std::fs::remove_file(&aside);
    let _ = std::fs::rename(database, &aside);
    copy_over(database, file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_taken_name_moves_to_the_next_millisecond() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(file_name(7, true)), "x").unwrap();
        let (time, path) = free_name(dir.path(), 7, true);
        assert_eq!((time, path), (8, dir.path().join(file_name(8, true))));
        assert_eq!(free_name(dir.path(), 7, false).0, 7);
    }

    #[test]
    fn a_copy_that_cannot_be_written_leaves_no_file() {
        let dir = tempfile::tempdir().unwrap();
        let source = Connection::open_in_memory().unwrap();
        let part = dir.path().join("x.part");
        std::fs::create_dir(&part).unwrap();
        assert!(place(&source, &part, &dir.path().join("x.db")).is_err());
        assert!(!dir.path().join("x.db").exists());
        let loose = dir.path().join("y.part");
        std::fs::write(&loose, "").unwrap();
        let target = dir.path().join("missing").join("y.db");
        assert!(place(&source, &loose, &target).is_err());
        assert!(!loose.exists());
    }
}
