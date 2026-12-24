//! Files below allowed folders only.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, PoisonError, RwLock};

use async_trait::async_trait;
use bytes::Bytes;
use fs4::FileExt;
use xd_core::control::Failure;
use xd_core::files::{FileHandle, Files, OnExisting, Place, Removal};

mod publish;
#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix as os;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as os;

/// File access restricted to the configured roots.
pub struct DiskFiles {
    roots: RwLock<BTreeMap<String, PathBuf>>,
}

impl DiskFiles {
    /// Creates a file service with named allowed folders.
    pub fn new(roots: BTreeMap<String, PathBuf>) -> Self {
        Self {
            roots: RwLock::new(roots),
        }
    }

    /// Resolves a place and refuses paths or links outside its configured root.
    pub fn real_path(&self, at: &Place) -> Result<PathBuf, Failure> {
        let real_root = fs::canonicalize(self.root_path(&at.root)?).map_err(io_failure)?;
        let (folder, name) = split_place(&at.path)?;
        let real_folder = fs::canonicalize(real_root.join(folder)).map_err(io_failure)?;
        ensure_inside(&real_root, &real_folder)?;
        let path = real_folder.join(name);
        if fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.is_symlink()) {
            let target = fs::canonicalize(&path).map_err(|_| outside())?;
            ensure_inside(&real_root, &target)?;
        }
        Ok(path)
    }

    fn root_path(&self, root: &str) -> Result<PathBuf, Failure> {
        let roots = self.roots.read().unwrap_or_else(PoisonError::into_inner);
        roots
            .get(root)
            .cloned()
            .ok_or_else(|| Failure::new("disk.folder_missing"))
    }
}

#[async_trait]
impl Files for DiskFiles {
    async fn create(&self, at: &Place, size: Option<u64>) -> Result<Box<dyn FileHandle>, Failure> {
        let path = self.real_path(at)?;
        let size = size.unwrap_or(0);
        let missing = size.saturating_sub(free_space(&path));
        if missing > 0 {
            return Err(full(missing));
        }
        let mut options = OpenOptions::new();
        options.read(true).write(true).create_new(true);
        let file = open_file(&mut options, &path)?;
        reserve(&file, size)?;
        Ok(handle(file, path))
    }

    async fn open(&self, at: &Place) -> Result<Box<dyn FileHandle>, Failure> {
        let path = self.real_path(at)?;
        let mut options = OpenOptions::new();
        options.read(true).write(true);
        let file = open_file(&mut options, &path)?;
        Ok(handle(file, path))
    }

    async fn publish(&self, from: &Place, to: &Place, rule: OnExisting) -> Result<Place, Failure> {
        publish::publish(self, from, to, rule)
    }

    async fn remove(&self, at: &Place, how: Removal) -> Result<(), Failure> {
        let path = self.real_path(at)?;
        match how {
            Removal::Delete => fs::remove_file(&path).map_err(io_failure),
            Removal::Trash => publish::recycle(&path),
        }
    }

    async fn free(&self, root: &str) -> Result<u64, Failure> {
        let path = self.root_path(root)?;
        if !path.is_dir() {
            return Err(Failure::new("disk.folder_missing"));
        }
        fs4::available_space(path).map_err(io_failure)
    }
}

struct DiskHandle {
    file: Mutex<File>,
    path: PathBuf,
}

fn handle(file: File, path: PathBuf) -> Box<dyn FileHandle> {
    Box::new(DiskHandle {
        file: Mutex::new(file),
        path,
    })
}

#[async_trait]
impl FileHandle for DiskHandle {
    async fn write_at(&self, offset: u64, data: Bytes) -> Result<(), Failure> {
        let mut file = self.file.lock().unwrap_or_else(PoisonError::into_inner);
        file.seek(SeekFrom::Start(offset))
            .and_then(|_| file.write_all(&data))
            .map_err(|error| write_failure(&error, data.len() as u64, &self.path))
    }

    async fn read_at(&self, offset: u64, len: u32) -> Result<Bytes, Failure> {
        let mut file = self.file.lock().unwrap_or_else(PoisonError::into_inner);
        let mut bytes = Vec::new();
        file.seek(SeekFrom::Start(offset))
            .and_then(|_| {
                Read::by_ref(&mut *file)
                    .take(u64::from(len))
                    .read_to_end(&mut bytes)
            })
            .map_err(io_failure)?;
        Ok(Bytes::from(bytes))
    }

    async fn sync(&self) -> Result<(), Failure> {
        let file = self.file.lock().unwrap_or_else(PoisonError::into_inner);
        file.sync_all().map_err(io_failure)
    }
}

fn open_file(options: &mut OpenOptions, path: &Path) -> Result<File, Failure> {
    os::share(options);
    options.open(path).map_err(io_failure)
}

/// Reserves the announced size on the disk so a full disk shows up before the first byte.
fn reserve(file: &File, size: u64) -> Result<(), Failure> {
    file.allocate(size).map_err(io_failure)
}

fn free_space(path: &Path) -> u64 {
    let folder = path.parent().unwrap_or(path);
    fs4::available_space(folder)
        .ok()
        .filter(|_| folder.is_dir())
        .unwrap_or(0)
}

fn write_failure(error: &io::Error, len: u64, path: &Path) -> Failure {
    failure_with(error, len.saturating_sub(free_space(path)))
}

fn outside() -> Failure {
    Failure::new("disk.outside")
}

fn full(missing: u64) -> Failure {
    Failure::new("disk.full").with("missing_bytes", missing.max(1))
}

/// Splits a place path into its folder and its file name; only plain names are accepted.
fn split_place(value: &str) -> Result<(PathBuf, OsString), Failure> {
    if value.contains('\\') {
        return Err(outside());
    }
    let mut parts = Vec::new();
    for component in Path::new(value).components() {
        match component {
            Component::Normal(part) => parts.push(part.to_owned()),
            Component::CurDir => {}
            _ => return Err(outside()),
        }
    }
    let name = parts.pop().ok_or_else(outside)?;
    Ok((parts.iter().collect(), name))
}

fn ensure_inside(root: &Path, path: &Path) -> Result<(), Failure> {
    if path.starts_with(root) {
        Ok(())
    } else {
        Err(outside())
    }
}

/// Translates a system error to a stable code; `missing` is used when the disk is full.
fn failure_with(error: &io::Error, missing: u64) -> Failure {
    match error.kind() {
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => full(missing),
        io::ErrorKind::NotFound => Failure::new("disk.folder_missing"),
        io::ErrorKind::AlreadyExists => Failure::new("file.exists"),
        _ => Failure::new("disk.denied"),
    }
}

fn io_failure(error: io::Error) -> Failure {
    failure_with(&error, 1)
}

#[cfg(test)]
mod tests;
