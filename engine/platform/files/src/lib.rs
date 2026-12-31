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

use errors::classify;
use reserve::{RESERVE, missing_space, starts_block};
pub use space::space;
pub use trash::{Disk, move_to_bin, purge, put_back};

mod errors;
mod publish;
mod rename;
mod reserve;
mod space;
mod trash;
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

    /// Allows one more folder under `id`; an old folder with the same id is replaced.
    pub fn add_root(&self, id: &str, path: PathBuf) {
        let mut roots = self.roots.write().unwrap_or_else(PoisonError::into_inner);
        roots.insert(id.to_owned(), path);
    }

    /// Takes the folder `id` away; true when it was allowed. The files in it stay.
    pub fn remove_root(&self, id: &str) -> bool {
        let mut roots = self.roots.write().unwrap_or_else(PoisonError::into_inner);
        roots.remove(id).is_some()
    }

    /// The allowed folders: id and path, ordered by id.
    pub fn roots(&self) -> Vec<(String, PathBuf)> {
        let roots = self.roots.read().unwrap_or_else(PoisonError::into_inner);
        roots
            .iter()
            .map(|(id, path)| (id.clone(), path.clone()))
            .collect()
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

    /// Makes the folder `folder` below the allowed folder `root`, with the folders above it, when
    /// they are missing. Like every place it must stay inside the root.
    ///
    /// # Errors
    /// `disk.folder_missing` for an unknown root, `disk.outside` for a path that leaves the root,
    /// or the code of the system.
    pub fn make_folder(&self, root: &str, folder: &str) -> Result<(), Failure> {
        let real_root = fs::canonicalize(self.root_path(root)?).map_err(io_failure)?;
        // `split_place` checks the parts; the dummy name only makes the whole folder its parent.
        let probe = if folder.is_empty() {
            "_".to_owned()
        } else {
            format!("{folder}/_")
        };
        let (parts, _) = split_place(&probe)?;
        let path = real_root.join(parts);
        fs::create_dir_all(&path).map_err(io_failure)?;
        let real = fs::canonicalize(&path).map_err(io_failure)?;
        ensure_inside(&real_root, &real)
    }

    /// Deletes every file below the allowed folders whose name ends with `suffix`, for example a
    /// temporary copy that a killed move left. Links are not followed. Returns how many went.
    pub fn sweep(&self, suffix: &str) -> usize {
        let mut gone = 0;
        let mut open: Vec<PathBuf> = self.roots().into_iter().map(|(_, path)| path).collect();
        while let Some(folder) = open.pop() {
            let Ok(entries) = fs::read_dir(&folder) else {
                continue;
            };
            for entry in entries.flatten() {
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                if kind.is_dir() {
                    open.push(entry.path());
                } else if kind.is_file()
                    && entry.file_name().to_string_lossy().ends_with(suffix)
                    && fs::remove_file(entry.path()).is_ok()
                {
                    gone += 1;
                }
            }
        }
        gone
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
        if let Some(missing) = missing_space(size, free_space(&path), RESERVE) {
            return Err(full(missing));
        }
        let mut options = OpenOptions::new();
        options.read(true).write(true).create_new(true);
        let file = open_file(&mut options, &path)?;
        reserve(&file, size)?;
        Ok(handle(file, path, &at.root))
    }

    async fn open(&self, at: &Place) -> Result<Box<dyn FileHandle>, Failure> {
        let path = self.real_path(at)?;
        let mut options = OpenOptions::new();
        options.read(true).write(true);
        let file = open_file(&mut options, &path)?;
        Ok(handle(file, path, &at.root))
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

    async fn rename_finished(&self, pairs: Vec<(Place, Place)>) -> Result<(), Failure> {
        rename::apply(self, &pairs)
    }
}

struct DiskHandle {
    file: Mutex<File>,
    path: PathBuf,
    folder: String,
}

fn handle(file: File, path: PathBuf, folder: &str) -> Box<dyn FileHandle> {
    Box::new(DiskHandle {
        file: Mutex::new(file),
        path,
        folder: folder.to_owned(),
    })
}

impl DiskHandle {
    /// Refuses a write when the folder or the file is gone or cannot be written.
    fn check_place(&self) -> Result<(), Failure> {
        let folder = self.path.parent().unwrap_or(&self.path);
        for target in [folder, &self.path] {
            let metadata = fs::metadata(target).map_err(|error| self.translate(&error, None))?;
            if metadata.permissions().readonly() {
                let denied = io::Error::from(io::ErrorKind::PermissionDenied);
                return Err(self.translate(&denied, None));
            }
        }
        Ok(())
    }

    /// Refuses a write of `len` bytes that would leave less than the reserve free.
    fn check_room(&self, len: u64) -> Result<(), Failure> {
        match missing_space(len, free_space(&self.path), RESERVE) {
            Some(missing) => Err(full(missing)),
            None => Ok(()),
        }
    }

    fn translate(&self, error: &io::Error, missing: Option<u64>) -> Failure {
        classify(error, &self.folder, missing)
    }
}

#[async_trait]
impl FileHandle for DiskHandle {
    async fn write_at(&self, offset: u64, data: Bytes) -> Result<(), Failure> {
        let len = data.len() as u64;
        self.check_place()?;
        if starts_block(offset, len) {
            self.check_room(len)?;
        }
        let mut file = self.file.lock().unwrap_or_else(PoisonError::into_inner);
        file.seek(SeekFrom::Start(offset))
            .and_then(|_| file.write_all(&data))
            .map_err(|error| write_failure(&error, len, &self.path, &self.folder))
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

fn write_failure(error: &io::Error, len: u64, path: &Path, folder: &str) -> Failure {
    classify(error, folder, Some(len.saturating_sub(free_space(path))))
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

fn io_failure(error: io::Error) -> Failure {
    classify(&error, "", None)
}

#[cfg(test)]
mod tests;
