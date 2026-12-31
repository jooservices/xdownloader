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
    context
        .delete(&origin)
        .map_err(|error| refused(&origin, &error))?;
    new_name(&before, names(&bin)?, &origin).ok_or_else(|| Failure::new("disk.failed"))
}

/// The system words of `NSFileManager` follow the language of the user, so a folder that cannot be
/// written is found by its permissions, not by the text of the error.
fn refused(origin: &Path, error: &trash::Error) -> Failure {
    let locked = origin
        .parent()
        .and_then(|parent| fs::metadata(parent).ok())
        .is_some_and(|meta| meta.permissions().readonly());
    if locked {
        Failure::new("disk.denied")
    } else {
        super::failure_of(error)
    }
}

/// The entry the bin gained for `origin`. The system writes its own `.DS_Store` into the bin,
/// which is not the file.
fn new_name(before: &[String], after: Vec<String>, origin: &Path) -> Option<String> {
    let own = origin.file_name().and_then(|name| name.to_str());
    after
        .into_iter()
        .find(|name| !before.contains(name) && (name != ".DS_Store" || own == Some(name)))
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

#[cfg(test)]
mod tests {
    use super::*;

    fn list(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn the_ds_store_of_the_system_is_not_the_trashed_file() {
        let before = list(&["old.bin"]);
        let after = list(&[".DS_Store", "old.bin", "a.bin"]);
        let found = new_name(&before, after, Path::new("/x/a.bin"));
        assert_eq!(found.as_deref(), Some("a.bin"));
    }

    #[test]
    fn a_file_called_ds_store_is_found_and_nothing_new_is_none() {
        let after = list(&[".DS_Store"]);
        let found = new_name(&[], after.clone(), Path::new("/x/.DS_Store"));
        assert_eq!(found.as_deref(), Some(".DS_Store"));
        assert_eq!(new_name(&[], after, Path::new("/x/a.bin")), None);
        assert_eq!(
            new_name(&list(&["a.bin"]), list(&["a.bin"]), Path::new("/x/a.bin")),
            None
        );
    }

    #[test]
    fn a_folder_without_write_is_denied_and_another_error_keeps_its_code() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("xd-mac-refused-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("dir");
        let file = dir.join("a.bin");
        let error = trash::Error::Unknown {
            description: "x".into(),
        };
        assert_eq!(refused(&file, &error).code, "disk.failed");
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).expect("lock");
        assert_eq!(refused(&file, &error).code, "disk.denied");
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).expect("unlock");
        assert_eq!(refused(Path::new("a.bin"), &error).code, "disk.failed");
        let _ = fs::remove_dir_all(&dir);
    }
}
