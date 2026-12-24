//! Where the entries of an archive are written, and nowhere else.
use crate::fault::Fault;
use crate::limits::Budget;
use crate::safe::safe;
use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use xd_core::control::Stop;

/// The folder an archive is unpacked to. It knows what it wrote, so it can take it back.
pub(crate) struct Sink {
    dest: PathBuf,
    budget: Budget,
    stop: Stop,
    before: BTreeSet<PathBuf>,
    dirs: BTreeSet<PathBuf>,
    files: Vec<PathBuf>,
    skipped: Vec<String>,
}

/// What was written.
pub(crate) struct Done {
    pub(crate) files: Vec<PathBuf>,
    pub(crate) skipped: Vec<String>,
}

fn disk<T>(_: T) -> Fault {
    Fault::Disk
}

/// The entries of a folder, sorted by name, with how each one is.
fn list(dir: &Path) -> Vec<(PathBuf, fs::FileType)> {
    let mut found: Vec<_> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_type().map(|kind| (entry.path(), kind)).ok())
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
}

/// Everything below `dir`, a folder before what is in it.
fn walk(dir: &Path, out: &mut Vec<(PathBuf, fs::FileType)>) {
    for (path, kind) in list(dir) {
        let into = kind.is_dir().then(|| path.clone());
        out.push((path, kind));
        if let Some(into) = into {
            walk(&into, out);
        }
    }
}

impl Sink {
    pub(crate) fn new(dest: PathBuf, budget: Budget, stop: Stop) -> Self {
        Self {
            dest,
            budget,
            stop,
            before: BTreeSet::new(),
            dirs: BTreeSet::new(),
            files: Vec::new(),
            skipped: Vec::new(),
        }
    }

    /// Makes the folder and notes what is in it already, so that is never taken back.
    pub(crate) fn prepare(&mut self) -> Result<(), Fault> {
        fs::create_dir_all(&self.dest).map_err(disk)?;
        self.dirs.insert(self.dest.clone());
        let mut found = Vec::new();
        walk(&self.dest, &mut found);
        self.before = found.into_iter().map(|(path, _)| path).collect();
        Ok(())
    }

    /// What was written, once the unpacking is over.
    pub(crate) fn done(self) -> Done {
        Done {
            files: self.files,
            skipped: self.skipped,
        }
    }

    /// Writes one entry. A name that does not pass [`safe`] is noted and left out.
    pub(crate) fn put(&mut self, name: &str, dir: bool, data: &mut dyn Read) -> Result<(), Fault> {
        self.budget.entry()?;
        let Some(relative) = safe(name) else {
            self.skipped.push(name.to_owned());
            return Ok(());
        };
        let path = self.dest.join(relative);
        if dir {
            return self.make_dir(&path);
        }
        let parent = path.parent().map(Path::to_path_buf).unwrap_or_default();
        self.make_dir(&parent)?;
        self.make_file(path, data)
    }

    /// Makes a folder and notes it and every folder above it that is inside the destination.
    fn make_dir(&mut self, path: &Path) -> Result<(), Fault> {
        fs::create_dir_all(path).map_err(disk)?;
        let inside = path.ancestors().take_while(|folder| *folder != self.dest);
        self.dirs.extend(inside.map(Path::to_path_buf));
        Ok(())
    }

    fn make_file(&mut self, path: PathBuf, data: &mut dyn Read) -> Result<(), Fault> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(disk)?;
        self.files.push(path);
        self.copy(data, &mut file)
    }

    /// Copies the data. A failure of the reading (damaged data, a limit, the stop) is told by the reader;
    /// any other failure is the writing.
    fn copy(&mut self, data: &mut dyn Read, file: &mut File) -> Result<(), Fault> {
        let mut counted = Counted {
            data,
            budget: &mut self.budget,
            stop: &self.stop,
            fault: None,
        };
        io::copy(&mut counted, file)
            .map(drop)
            .map_err(|_| counted.fault.take().unwrap_or(Fault::Disk))
    }

    /// Takes in what a program of others wrote below the destination, and counts it. A link is removed;
    /// everything else is noted first, so it can be taken back when a limit is passed.
    pub(crate) fn adopt(&mut self) -> Result<(), Fault> {
        let mut found = Vec::new();
        walk(&self.dest, &mut found);
        let mut sizes = Vec::new();
        for (path, kind) in found
            .into_iter()
            .filter(|(path, _)| !self.before.contains(path))
        {
            if kind.is_symlink() {
                let _ = fs::remove_file(&path);
            } else if kind.is_dir() {
                self.dirs.insert(path);
            } else {
                sizes.push(fs::metadata(&path).map_or(0, |meta| meta.len()));
                self.files.push(path);
            }
        }
        for size in sizes {
            self.budget.entry()?;
            self.budget.bytes(size)?;
        }
        Ok(())
    }

    /// Takes back what was written: the files, then the folders that are empty again.
    pub(crate) fn undo(&mut self) {
        for file in self.files.drain(..) {
            let _ = fs::remove_file(file);
        }
        for dir in std::mem::take(&mut self.dirs).into_iter().rev() {
            let _ = fs::remove_dir(dir);
        }
    }
}

/// Reads the data of an entry and says no when the engine stops or a limit is passed.
struct Counted<'a> {
    data: &'a mut dyn Read,
    budget: &'a mut Budget,
    stop: &'a Stop,
    fault: Option<Fault>,
}

impl Counted<'_> {
    fn next(&mut self, buf: &mut [u8]) -> Result<usize, Fault> {
        if *self.stop.0.borrow() {
            return Err(Fault::Stopped);
        }
        let read = self.data.read(buf).map_err(|_| Fault::Data)?;
        self.budget.bytes(read as u64)?;
        Ok(read)
    }
}

impl Read for Counted<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.next(buf).map_err(|fault| {
            self.fault = Some(fault);
            io::Error::other("entry refused")
        })
    }
}
