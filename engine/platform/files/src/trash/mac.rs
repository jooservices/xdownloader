//! Move a file into the macOS Trash and put it back. The bin is `~/.Trash`.

use std::fs::{self, File};
use std::path::{Component, Path, PathBuf};

use trash::TrashContext;
use trash::macos::{DeleteMethod, TrashContextExtMacos};
use xd_core::control::Failure;

pub(super) fn commit(path: &Path) -> Result<String, Failure> {
    let origin = fs::canonicalize(path).map_err(|_| Failure::new("disk.denied"))?;
    let bin = trash_dir()?;
    let _alone = lock(&bin)?;
    let before = names(&bin)?;
    let mut context = TrashContext::default();
    context.set_delete_method(DeleteMethod::NsFileManager);
    context.delete(&origin).map_err(|error| {
        eprintln!("XDWL-515 diagnostic delete: {error:?}");
        refused(&origin, &error)
    })?;
    let after = names(&bin)?;
    eprintln!("XDWL-515 diagnostic bin: {origin:?} before={before:?} after={after:?}");
    new_name(&before, after, &origin).ok_or_else(|| Failure::new("disk.failed"))
}

/// One file at a time goes into the bin: the new entry is found by what the bin gained, so two
/// moves at once, in this program or in another, would take each other's entry. The lock ends
/// when the handle is dropped.
fn lock(bin: &Path) -> Result<File, Failure> {
    File::open(bin)
        .and_then(|dir| dir.lock().map(|()| dir))
        .map_err(crate::io_failure)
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
    fn a_bin_that_cannot_be_opened_is_a_code_of_the_system() {
        let missing = std::env::temp_dir().join(format!("xd-mac-nobin-{}", std::process::id()));
        assert_eq!(
            lock(&missing).expect_err("missing").code,
            "disk.folder_missing"
        );
        assert!(lock(&std::env::temp_dir()).is_ok());
    }

    #[test]
    fn files_of_one_name_moved_at_once_each_come_back_to_their_own_place() {
        let root = std::env::temp_dir().join(format!("xd-mac-race-{}", std::process::id()));
        let moves: Vec<_> = (0..4)
            .map(|index| {
                let dir = root.join(index.to_string());
                std::thread::spawn(move || {
                    fs::create_dir_all(&dir).expect("dir");
                    let file = dir.join("same.bin");
                    fs::write(&file, index.to_string()).expect("file");
                    let id = commit(&file).expect("trash");
                    put_back(&file, &id).expect("back");
                    fs::read_to_string(&file).expect("bytes") == index.to_string()
                })
            })
            .collect();
        for one in moves {
            assert!(one.join().expect("thread"));
        }
        let _ = fs::remove_dir_all(&root);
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
