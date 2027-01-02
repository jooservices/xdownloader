//! `Scanner::find` with the real environment of a process that has no browser.
use crate::helpers::code;
use std::path::Path;
use std::process::Command;
use xd_feature_grabber::Scanner;

const ROLE: &str = "XD_FIND_ROLE";

/// Runs as a separate process with an empty `PATH` and no `XD_TEST_BROWSER`.
#[test]
fn helper_find_without_a_browser() {
    if std::env::var_os(ROLE).is_none() {
        return;
    }
    let found = Scanner::find(None);
    let seen: Vec<String> = [
        "PATH",
        "XD_TEST_BROWSER",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "LOCALAPPDATA",
    ]
    .iter()
    .map(|name| format!("{name}={:?}", std::env::var_os(name)))
    .collect();
    let error = found
        .as_ref()
        .err()
        .unwrap_or_else(|| panic!("a browser was found: {found:?}; {seen:?}"));
    assert_eq!(code(error).0, "crawl.browser_missing");
}

#[test]
fn no_browser_at_all_is_crawl_browser_missing() {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args([
            "--exact",
            "find::helper_find_without_a_browser",
            "--nocapture",
        ])
        .env(ROLE, "1")
        .env("PATH", "");
    if cfg!(windows) {
        // The Program Files folder of Windows cannot be hidden from a program, and a Windows
        // computer always has Chrome or Edge in it: the override that names nothing stops the
        // search before those places.
        command.env("XD_TEST_BROWSER", "no-such-browser");
    } else {
        command.env_remove("XD_TEST_BROWSER");
    }
    assert!(command.status().unwrap().success());
}

#[test]
fn a_setting_that_is_a_folder_or_not_an_executable_is_crawl_browser_missing() {
    let folder = tempfile::tempdir().unwrap();
    let text = folder.path().join("notes.txt");
    std::fs::write(&text, "not a program").unwrap();
    for path in [folder.path(), text.as_path(), Path::new("/no/such/browser")] {
        let error = Scanner::find(Some(path)).expect_err("not a browser");
        assert_eq!(
            code(&error).0,
            "crawl.browser_missing",
            "{}",
            path.display()
        );
    }
}

#[cfg(not(target_os = "macos"))]
#[test]
fn the_browser_of_the_computer_is_found_and_a_setting_with_it_is_used() {
    let found = std::env::var_os("XD_TEST_BROWSER").map(std::path::PathBuf::from);
    assert!(
        Scanner::find(None).is_ok(),
        "a browser is needed for the tests"
    );
    if let Some(path) = found {
        assert!(Scanner::find(Some(&path)).is_ok());
    }
}
