//! The search of the browser the user already has.
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

/// The names searched in `PATH`, in this order (Linux).
pub(crate) const NAMES: [&str; 6] = [
    "google-chrome",
    "google-chrome-stable",
    "chromium",
    "chromium-browser",
    "microsoft-edge",
    "microsoft-edge-stable",
];

/// The environment variable that only tests use: the path of the browser to run.
pub(crate) const TEST_OVERRIDE: &str = "XD_TEST_BROWSER";

/// Where a browser may be: what the search reads from the computer.
#[derive(Clone, Debug, Default)]
pub(crate) struct Places {
    /// The value of `XD_TEST_BROWSER`.
    pub(crate) test_override: Option<OsString>,
    /// The value of `PATH`.
    pub(crate) path: Option<OsString>,
    /// The fixed places of Windows, in the order of the search.
    pub(crate) fixed: Vec<PathBuf>,
}

impl Places {
    /// The places of this computer.
    pub(crate) fn of_this_computer() -> Self {
        Self {
            test_override: std::env::var_os(TEST_OVERRIDE),
            path: std::env::var_os("PATH"),
            fixed: if cfg!(windows) {
                windows_places_of_this_computer()
            } else {
                Vec::new()
            },
        }
    }
}

fn windows_places(
    files: Option<&Path>,
    files_x86: Option<&Path>,
    local: Option<&Path>,
) -> Vec<PathBuf> {
    let chrome = Path::new("Google/Chrome/Application/chrome.exe");
    let edge = Path::new("Microsoft/Edge/Application/msedge.exe");
    [
        files.map(|dir| dir.join(chrome)),
        files_x86.map(|dir| dir.join(chrome)),
        files_x86.map(|dir| dir.join(edge)),
        files.map(|dir| dir.join(edge)),
        local.map(|dir| dir.join(chrome)),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn windows_places_of_this_computer() -> Vec<PathBuf> {
    let var = |name: &str| std::env::var_os(name).map(PathBuf::from);
    windows_places(
        var("ProgramFiles").as_deref(),
        var("ProgramFiles(x86)").as_deref(),
        var("LOCALAPPDATA").as_deref(),
    )
}

/// Whether `path` is a file that the system may run.
pub(crate) fn executable(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|meta| meta.is_file() && runnable(&meta, path))
}

#[cfg(unix)]
fn runnable(meta: &fs::Metadata, _path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn runnable(_meta: &fs::Metadata, path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
}

/// The browser to run: the setting when it is set (and then nothing else), else the override of
/// the tests, else the first that exists of the fixed places of Windows and of the names in `PATH`.
pub(crate) fn locate(setting: Option<&Path>, places: &Places) -> Option<PathBuf> {
    if let Some(path) = setting {
        return executable(path).then(|| path.to_path_buf());
    }
    if let Some(path) = &places.test_override {
        return Some(PathBuf::from(path)).filter(|path| executable(path));
    }
    places
        .fixed
        .iter()
        .find(|path| executable(path))
        .cloned()
        .or_else(|| in_path(places.path.as_deref()?))
}

fn in_path(path: &std::ffi::OsStr) -> Option<PathBuf> {
    let folders: Vec<PathBuf> = std::env::split_paths(path).collect();
    NAMES.iter().find_map(|name| {
        folders
            .iter()
            .map(|folder| folder.join(name))
            .find(|candidate| executable(candidate))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn program(folder: &Path, name: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = folder.join(name);
        fs::write(&path, b"#!/bin/true\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[cfg(not(unix))]
    fn program(folder: &Path, name: &str) -> PathBuf {
        let path = folder.join(format!("{name}.exe"));
        fs::write(&path, b"MZ").unwrap();
        path
    }

    fn text(folder: &Path, name: &str) -> PathBuf {
        let path = folder.join(name);
        fs::write(&path, b"text").unwrap();
        path
    }

    fn names_in(path: &Path) -> Places {
        Places {
            path: Some(path.as_os_str().to_owned()),
            ..Places::default()
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_first_name_in_the_order_of_the_design_wins() {
        let folder = tempfile::tempdir().unwrap();
        program(folder.path(), "microsoft-edge");
        let chromium = program(folder.path(), "chromium");
        program(folder.path(), "chromium-browser");
        assert_eq!(locate(None, &names_in(folder.path())), Some(chromium));
    }

    #[cfg(unix)]
    #[test]
    fn the_folders_of_the_path_are_searched_in_order_for_each_name() {
        let (first, second) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        program(first.path(), "chromium");
        let chrome = program(second.path(), "google-chrome");
        let joined = std::env::join_paths([first.path(), second.path()]).unwrap();
        let places = Places {
            path: Some(joined),
            ..Places::default()
        };
        assert_eq!(locate(None, &places), Some(chrome));
    }

    #[test]
    fn an_empty_path_and_no_setting_find_nothing() {
        assert_eq!(locate(None, &Places::default()), None);
        assert_eq!(locate(None, &names_in(Path::new(""))), None);
    }

    #[test]
    fn the_setting_is_used_alone_a_folder_or_a_text_file_is_no_browser() {
        let folder = tempfile::tempdir().unwrap();
        let chrome = program(folder.path(), "chromium");
        let places = names_in(folder.path());
        assert_eq!(locate(Some(&chrome), &places), Some(chrome.clone()));
        assert_eq!(locate(Some(folder.path()), &places), None);
        assert_eq!(
            locate(Some(&text(folder.path(), "notes.txt")), &places),
            None
        );
        assert_eq!(locate(Some(&folder.path().join("missing")), &places), None);
    }

    #[test]
    fn the_override_of_the_tests_comes_before_the_path_and_must_run() {
        let folder = tempfile::tempdir().unwrap();
        let chrome = program(folder.path(), "chromium");
        let other = tempfile::tempdir().unwrap();
        program(other.path(), "google-chrome");
        let mut places = names_in(other.path());
        places.test_override = Some(chrome.clone().into_os_string());
        assert_eq!(locate(None, &places), Some(chrome));
        places.test_override = Some(text(folder.path(), "notes.txt").into_os_string());
        assert_eq!(locate(None, &places), None);
    }

    #[test]
    fn the_fixed_places_of_windows_come_before_the_path() {
        let folder = tempfile::tempdir().unwrap();
        let edge = program(folder.path(), "msedge");
        let other = tempfile::tempdir().unwrap();
        program(other.path(), "google-chrome");
        let mut places = names_in(other.path());
        places.fixed = vec![folder.path().join("missing"), edge.clone()];
        assert_eq!(locate(None, &places), Some(edge));
    }

    #[test]
    fn the_places_of_this_computer_read_the_environment() {
        let places = Places::of_this_computer();
        assert_eq!(places.path, std::env::var_os("PATH"));
        assert_eq!(places.test_override, std::env::var_os(TEST_OVERRIDE));
        assert_eq!(places.fixed.is_empty(), !cfg!(windows));
    }

    #[test]
    fn the_windows_places_follow_the_order_of_the_design() {
        let places = windows_places(
            Some(Path::new("PF")),
            Some(Path::new("PF86")),
            Some(Path::new("LOCAL")),
        );
        assert_eq!(
            places,
            [
                "PF/Google/Chrome/Application/chrome.exe",
                "PF86/Google/Chrome/Application/chrome.exe",
                "PF86/Microsoft/Edge/Application/msedge.exe",
                "PF/Microsoft/Edge/Application/msedge.exe",
                "LOCAL/Google/Chrome/Application/chrome.exe",
            ]
            .map(PathBuf::from)
        );
        assert!(windows_places(None, None, None).is_empty());
        assert_eq!(
            windows_places(None, None, Some(Path::new("LOCAL"))).len(),
            1
        );
    }

    #[test]
    fn the_windows_places_of_this_computer_exist_only_where_the_variables_do() {
        let places = windows_places_of_this_computer();
        assert_eq!(
            places.is_empty(),
            std::env::var_os("LOCALAPPDATA").is_none()
                && std::env::var_os("ProgramFiles").is_none()
                && std::env::var_os("ProgramFiles(x86)").is_none()
        );
    }
}
