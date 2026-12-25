//! Move a file into the recycle bin and put it back, on Linux and Windows.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

use xd_core::control::Failure;

pub(super) fn commit(path: &Path) -> Result<String, Failure> {
    commit_with(path, list_items, list_items)
}

fn commit_with(
    path: &Path,
    before_list: fn() -> Result<Vec<trash::TrashItem>, trash::Error>,
    after_list: fn() -> Result<Vec<trash::TrashItem>, trash::Error>,
) -> Result<String, Failure> {
    let origin = fs::canonicalize(path)
        .map(|full| plain(&full))
        .map_err(|_| Failure::new("disk.denied"))?;
    let before = ids_for(&origin, before_list)?;
    delete_path(&origin).map_err(|error| super::failure_of(&error))?;
    fresh_id(ids_for(&origin, after_list)?, &before)
}

/// The path without the `\\?\` prefix Windows adds when it canonicalizes: the recycle bin lists
/// the original place of a file without it, so only the plain form can be compared.
fn plain(full: &Path) -> PathBuf {
    let text = full.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => full.to_path_buf(),
    }
}

pub(super) fn put_back(from: &Path, id: &str) -> Result<(), Failure> {
    put_back_with(from, id, list_items)
}

fn put_back_with(
    _from: &Path,
    id: &str,
    list: fn() -> Result<Vec<trash::TrashItem>, trash::Error>,
) -> Result<(), Failure> {
    let item = read_items(list)?
        .into_iter()
        .find(|item| same_id(&item.id, id))
        .ok_or_else(|| Failure::new("disk.folder_missing"))?;
    restore_all(vec![item]).map_err(|error| super::failure_of(&error))
}

fn ids_for(
    origin: &Path,
    list: fn() -> Result<Vec<trash::TrashItem>, trash::Error>,
) -> Result<Vec<String>, Failure> {
    Ok(names_at(origin, &read_items(list)?))
}

fn fresh_id(ids: Vec<String>, before: &[String]) -> Result<String, Failure> {
    ids.into_iter()
        .find(|id| !before.contains(id))
        .ok_or_else(|| Failure::new("disk.failed"))
}

fn names_at(origin: &Path, items: &[trash::TrashItem]) -> Vec<String> {
    items
        .iter()
        .filter(|item| item.original_path() == origin)
        .filter_map(|item| item.id.to_str().map(str::to_owned))
        .collect()
}

fn same_id(id: &OsStr, wanted: &str) -> bool {
    id.to_str() == Some(wanted)
}

fn read_items(
    list: fn() -> Result<Vec<trash::TrashItem>, trash::Error>,
) -> Result<Vec<trash::TrashItem>, Failure> {
    list().map_err(|error| super::failure_of(&error))
}

fn list_items() -> Result<Vec<trash::TrashItem>, trash::Error> {
    trash::os_limited::list()
}

fn delete_path(path: &Path) -> Result<(), trash::Error> {
    trash::delete(path)
}

fn restore_all(items: Vec<trash::TrashItem>) -> Result<(), trash::Error> {
    trash::os_limited::restore_all(items)
}

#[cfg(test)]
mod tests {
    use std::ffi::{OsStr, OsString};
    use std::fs;
    use std::path::Path;

    use super::plain;
    use super::{
        commit, commit_with, fresh_id, ids_for, list_items, names_at, put_back, put_back_with,
        read_items, same_id,
    };

    fn broken() -> Result<Vec<trash::TrashItem>, trash::Error> {
        Err(trash::Error::Unknown {
            description: "list failed".into(),
        })
    }

    fn empty() -> Result<Vec<trash::TrashItem>, trash::Error> {
        Ok(Vec::new())
    }

    fn item(id: OsString, parent: &Path, name: &str) -> trash::TrashItem {
        trash::TrashItem {
            id,
            name: name.into(),
            original_parent: parent.to_path_buf(),
            time_deleted: 0,
        }
    }

    #[cfg(unix)]
    fn bad_id() -> OsString {
        use std::os::unix::ffi::OsStringExt;
        OsString::from_vec(vec![0xff])
    }

    #[cfg(windows)]
    fn bad_id() -> OsString {
        use std::os::windows::ffi::OsStringExt;
        OsString::from_wide(&[0xD800])
    }

    #[test]
    fn only_a_new_utf8_id_of_this_file_is_kept() {
        let origin = Path::new("/tmp/a.bin");
        let parent = Path::new("/tmp");
        let items = [
            item("old".into(), parent, "a.bin"),
            item(bad_id(), parent, "a.bin"),
            item("other".into(), Path::new("/var"), "a.bin"),
        ];
        assert_eq!(names_at(origin, &items), vec!["old".to_string()]);
        assert_eq!(
            fresh_id(vec!["old".into(), "new".into()], &["old".into()]).expect("new"),
            "new"
        );
        assert_eq!(
            fresh_id(vec!["old".into()], &["old".into()])
                .expect_err("none")
                .code,
            "disk.failed"
        );
        assert!(!same_id(OsStr::new("old"), "new"));
        assert!(same_id(OsStr::new("new"), "new"));
        assert!(!same_id(&bad_id(), "new"));
        let kept_items = kept(origin, items.to_vec());
        assert_eq!(kept_items.len(), 2);
        purge_origin(origin, broken());
        purge_origin(origin, Ok(Vec::new()));
    }

    #[test]
    fn the_prefix_of_a_canonical_windows_path_is_dropped() {
        assert_eq!(
            plain(Path::new(r"\\?\D:\a\b.bin")),
            Path::new(r"D:\a\b.bin")
        );
        let share = Path::new(r"\\?\UNC\host\share\b.bin");
        assert_eq!(plain(share), share);
        assert_eq!(plain(Path::new("/tmp/b.bin")), Path::new("/tmp/b.bin"));
    }

    #[test]
    fn a_list_that_fails_is_the_code_of_that_failure() {
        let error = read_items(broken).expect_err("list");
        assert_eq!(error.code, "disk.failed");
        let again = ids_for(Path::new("/tmp/a.bin"), broken).expect_err("ids");
        assert_eq!(again.code, "disk.failed");
        let missing = put_back_with(Path::new("a.bin"), "gone", broken).expect_err("read");
        assert_eq!(missing.code, "disk.failed");
        let unknown = put_back_with(Path::new("a.bin"), "gone", empty).expect_err("id");
        assert_eq!(unknown.code, "disk.folder_missing");
    }

    #[test]
    fn a_missing_file_and_an_unknown_id_are_refused() {
        let missing = commit(Path::new("/xd-trash-no-such-file")).expect_err("missing");
        assert_eq!(missing.code, "disk.denied");
        let unknown = put_back(Path::new("a.bin"), "xd-trash-no-such-id").expect_err("id");
        assert_eq!(unknown.code, "disk.folder_missing");
    }

    #[test]
    fn a_failed_list_does_not_move_the_file_and_a_later_one_is_reported() {
        let folder = std::env::temp_dir().join(format!("xd-listed-list-{}", std::process::id()));
        fs::create_dir_all(&folder).expect("folder");
        let path = folder.join("a.bin");
        fs::write(&path, b"stay").expect("file");
        let early = commit_with(&path, broken, list_items).expect_err("before");
        assert_eq!(early.code, "disk.failed");
        assert_eq!(fs::read(&path).expect("stays"), b"stay");
        let late = commit_with(&path, empty, broken).expect_err("after");
        assert_eq!(late.code, "disk.failed");
        assert!(!path.exists());
        purge_origin(&path, list_items());
        let _ = fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_file_comes_back_with_the_same_bytes() {
        let folder = std::env::temp_dir().join(format!("xd-listed-{}", std::process::id()));
        fs::create_dir_all(&folder).expect("folder");
        let path = folder.join("a.bin");
        fs::write(&path, b"same").expect("file");
        let id = commit(&path).expect("trash");
        assert!(!path.exists());
        put_back(&path, &id).expect("back");
        assert_eq!(fs::read(&path).expect("bytes"), b"same");
        let _ = fs::remove_dir_all(&folder);
    }

    #[cfg(unix)]
    #[test]
    fn a_directory_without_write_keeps_the_file() {
        let folder = std::env::temp_dir().join(format!("xd-listed-lock-{}", std::process::id()));
        fs::create_dir_all(&folder).expect("folder");
        let path = folder.join("a.bin");
        fs::write(&path, b"stay").expect("file");
        let _reset = Reset(&folder);
        set_mode(&folder, 0o555);
        let error = commit(&path).expect_err("locked");
        assert_eq!(fs::read(&path).expect("stays"), b"stay");
        assert_eq!(error.code, "disk.denied");
        set_mode(Path::new("xd-listed-missing-folder"), 0o755);
    }

    #[cfg(unix)]
    struct Reset<'a>(&'a Path);

    #[cfg(unix)]
    impl Drop for Reset<'_> {
        fn drop(&mut self) {
            set_mode(self.0, 0o755);
        }
    }

    fn kept(origin: &Path, items: Vec<trash::TrashItem>) -> Vec<trash::TrashItem> {
        items
            .into_iter()
            .filter(|item| item.original_path() == origin)
            .collect()
    }

    fn purge_origin(origin: &Path, listed: Result<Vec<trash::TrashItem>, trash::Error>) {
        if let Ok(items) = listed {
            let _ = trash::os_limited::purge_all(kept(origin, items));
        }
    }

    #[cfg(unix)]
    fn set_mode(path: &Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        let Ok(meta) = fs::metadata(path) else {
            return;
        };
        let mut perms = meta.permissions();
        perms.set_mode(mode);
        let _ = fs::set_permissions(path, perms);
    }

    #[test]
    fn restoring_onto_a_new_file_is_file_exists() {
        let folder = std::env::temp_dir().join(format!("xd-listed-hit-{}", std::process::id()));
        fs::create_dir_all(&folder).expect("folder");
        let path = folder.join("a.bin");
        fs::write(&path, b"old").expect("file");
        let id = commit(&path).expect("trash");
        fs::write(&path, b"new").expect("taken");
        let error = put_back(&path, &id).expect_err("collision");
        assert_eq!(error.code, "file.exists");
        assert_eq!(fs::read(&path).expect("new stays"), b"new");
        purge_origin(&path, list_items());
        let _ = fs::remove_dir_all(&folder);
    }

    #[test]
    fn the_root_is_not_moved() {
        let root = root_path();
        let error = commit(root).expect_err("root");
        assert_eq!(error.code, "disk.failed");
        assert!(root.exists());
    }

    #[cfg(windows)]
    fn root_path() -> &'static Path {
        Path::new(r"C:\")
    }

    #[cfg(not(windows))]
    fn root_path() -> &'static Path {
        Path::new("/")
    }
}
