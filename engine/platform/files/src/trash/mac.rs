//! Move a file into the macOS Trash and put it back. The bin is `~/.Trash`.

use std::fs;
use std::path::{Component, Path, PathBuf};

use trash::TrashContext;
use trash::macos::{DeleteMethod, TrashContextExtMacos};
use xd_core::control::Failure;

pub(super) fn commit(path: &Path) -> Result<String, Failure> {
    let origin = fs::canonicalize(path).map_err(|_| Failure::new("disk.denied"))?;
    let bin = trash_dir()?;
    let before = names(&bin)?;
    let mut context = TrashContext::default();
    context.set_delete_method(DeleteMethod::NsFileManager);
    context.delete(&origin).map_err(|error| {
        eprintln!("XDWL-515 diagnostic: {error:?}");
        super::failure_of(&error)
    })?;
    names(&bin)?
        .into_iter()
        .find(|name| !before.contains(name))
        .ok_or_else(|| Failure::new("disk.failed"))
}

pub(super) fn put_back(from: &Path, id: &str) -> Result<(), Failure> {
    let name = plain_name(id)?;
    let source = trash_dir()?.join(name);
    if !source.is_file() {
        return Err(Failure::new("disk.folder_missing"));
    }
    if from.exists() {
        return Err(Failure::new("file.exists"));
    }
    fs::rename(&source, from).map_err(crate::io_failure)
}

fn trash_dir() -> Result<PathBuf, Failure> {
    let home = std::env::var_os("HOME").ok_or_else(|| Failure::new("trash.unavailable"))?;
    let dir = PathBuf::from(home).join(".Trash");
    if dir.is_dir() {
        Ok(dir)
    } else {
        Err(Failure::new("trash.unavailable"))
    }
}

fn names(dir: &Path) -> Result<Vec<String>, Failure> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir).map_err(crate::io_failure)? {
        let entry = entry.map_err(crate::io_failure)?;
        if let Some(name) = entry.file_name().to_str() {
            found.push(name.to_owned());
        }
    }
    Ok(found)
}

fn plain_name(id: &str) -> Result<&str, Failure> {
    let path = Path::new(id);
    let single = path.components().count() == 1;
    let plain = matches!(path.components().next(), Some(Component::Normal(_)));
    if single && plain {
        Ok(id)
    } else {
        Err(Failure::new("disk.failed"))
    }
}
