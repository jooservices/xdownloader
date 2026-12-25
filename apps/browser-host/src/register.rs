//! Tells the browsers where the host is. Windows: a registry key below
//! `HKCU\Software\<browser>\NativeMessagingHosts` that names a manifest in the home folder of the
//! engine; macOS and Linux: a manifest in the folder of each browser. On Linux that includes the
//! folders Snap and Flatpak can read. Chrome, Chromium and Edge allow only the ids that are given;
//! Firefox allows only the id of our extension.
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde_json::{Value, json};

use crate::place::{Env, Host, show, user_home};

/// The name of the host.
pub const NAME: &str = "com.jooservices.xdownloader";
/// The id of our extension in Firefox (the same as in the manifest of the build).
pub const FIREFOX_ID: &str = "xdownloader@joos.vn";

struct Browser {
    name: &'static str,
    /// The folder of the manifest below the folder of the user, on macOS.
    mac: &'static str,
    /// The registry key below `HKCU`.
    windows: &'static str,
    chromium: bool,
}

const BROWSERS: [Browser; 4] = [
    Browser {
        name: "chrome",
        mac: "Library/Application Support/Google/Chrome/NativeMessagingHosts",
        windows: "Software\\Google\\Chrome\\NativeMessagingHosts",
        chromium: true,
    },
    Browser {
        name: "chromium",
        mac: "Library/Application Support/Chromium/NativeMessagingHosts",
        windows: "Software\\Chromium\\NativeMessagingHosts",
        chromium: true,
    },
    Browser {
        name: "edge",
        mac: "Library/Application Support/Microsoft Edge/NativeMessagingHosts",
        windows: "Software\\Microsoft\\Edge\\NativeMessagingHosts",
        chromium: true,
    },
    Browser {
        name: "firefox",
        mac: "Library/Application Support/Mozilla/NativeMessagingHosts",
        windows: "Software\\Mozilla\\NativeMessagingHosts",
        chromium: false,
    },
];

/// One registration: the manifest to write and, on Windows, the key that names it.
#[derive(Debug, PartialEq)]
pub struct Entry {
    pub manifest: PathBuf,
    pub value: Value,
    pub registry: Option<String>,
}

/// The manifest of one browser: only the ids that are given may start the host.
fn manifest(exe: &Path, browser: &Browser, ids: &[String]) -> Value {
    let mut value = json!({
        "name": NAME,
        "description": "xDownloader: starts the engine for the extension",
        "path": show(exe),
        "type": "stdio",
    });
    if browser.chromium {
        let origins: Vec<String> = ids
            .iter()
            .map(|id| format!("chrome-extension://{id}/"))
            .collect();
        value["allowed_origins"] = json!(origins);
    } else {
        value["allowed_extensions"] = json!([FIREFOX_ID]);
    }
    value
}

fn wanted(browser: &Browser, ids: &[String]) -> bool {
    !browser.chromium || !ids.is_empty()
}

fn file_entry(folder: &Path, exe: &Path, browser: &Browser, ids: &[String]) -> Entry {
    Entry {
        manifest: folder.join(format!("{NAME}.json")),
        value: manifest(exe, browser, ids),
        registry: None,
    }
}

/// One manifest per folder. A name that is not a browser we know is skipped.
fn listed(dirs: Vec<(String, PathBuf)>, exe: &Path, ids: &[String]) -> Vec<Entry> {
    let mut entries = Vec::new();
    for (name, folder) in dirs {
        let Some(browser) = BROWSERS.iter().find(|browser| browser.name == name) else {
            continue;
        };
        if !wanted(browser, ids) {
            continue;
        }
        entries.push(file_entry(&folder, exe, browser, ids));
    }
    entries
}

fn mac_dirs(user: &Path) -> Vec<(String, PathBuf)> {
    BROWSERS
        .iter()
        .map(|browser| (browser.name.to_owned(), user.join(browser.mac)))
        .collect()
}

fn windows_entry(home: &Path, exe: &Path, browser: &Browser, ids: &[String]) -> Entry {
    Entry {
        manifest: home
            .join("native-messaging")
            .join(format!("{}.json", browser.name)),
        value: manifest(exe, browser, ids),
        registry: Some(format!("HKCU\\{}\\{NAME}", browser.windows)),
    }
}

/// Every registration to make. A browser of the Chrome family without an id is left out: nobody
/// would be allowed. On Linux the ordinary folders are always written. A Snap or Flatpak folder
/// is written only when that sandbox is already installed.
#[must_use]
pub fn plan(host: Host, env: Env<'_>, home: &Path, exe: &Path, ids: &[String]) -> Vec<Entry> {
    let user = user_home(host, env);
    match host {
        Host::Linux => listed(crate::install::writable_dirs(&user), exe, ids),
        Host::Mac => listed(mac_dirs(&user), exe, ids),
        Host::Windows => BROWSERS
            .iter()
            .filter(|browser| wanted(browser, ids))
            .map(|browser| windows_entry(home, exe, browser, ids))
            .collect(),
    }
}

/// An id of an extension of the Chrome family: 32 letters from `a` to `p`.
#[must_use]
pub fn valid_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| (b'a'..=b'p').contains(&b))
}

/// `reg add` for a key whose default value is the path of the manifest.
#[cfg(windows)]
fn set_registry(key: &str, manifest: &Path) -> io::Result<()> {
    let status = std::process::Command::new("reg")
        .args(["add", key, "/ve", "/t", "REG_SZ", "/f", "/d"])
        .arg(manifest)
        .status()?;
    status
        .success()
        .then_some(())
        .ok_or_else(|| io::Error::other("reg add failed"))
}

/// The registry exists on Windows only.
#[cfg(not(windows))]
fn set_registry(_key: &str, _manifest: &Path) -> io::Result<()> {
    Ok(())
}

/// Writes the manifests and the registry keys.
///
/// # Errors
/// The error of the system for a folder or file that cannot be written.
pub fn apply(entries: &[Entry]) -> io::Result<()> {
    for item in entries {
        std::fs::create_dir_all(item.manifest.parent().unwrap_or(Path::new("")))?;
        std::fs::write(&item.manifest, format!("{:#}\n", item.value))?;
        if let Some(key) = &item.registry {
            set_registry(key, &item.manifest)?;
        }
    }
    Ok(())
}

/// `register ID…`: writes the registrations and prints the place of each manifest.
pub fn run(ids: &[String], host: Host, env: Env<'_>, home: &Path, exe: &Path) -> ExitCode {
    if let Some(bad) = ids.iter().find(|id| !valid_id(id)) {
        eprintln!("not an id of an extension: {bad}");
        return ExitCode::FAILURE;
    }
    let entries = plan(host, env, home, exe, ids);
    if let Err(why) = apply(&entries) {
        eprintln!("the registration failed: {why}");
        return ExitCode::FAILURE;
    }
    for item in &entries {
        println!("{}", show(&item.manifest));
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "abcdefghijklmnopabcdefghijklmnop";

    fn env(name: &str) -> Option<String> {
        (name == "HOME" || name == "USERPROFILE").then(|| "/u".to_owned())
    }

    fn ids() -> Vec<String> {
        vec![ID.to_owned()]
    }

    #[test]
    fn linux_and_mac_get_a_manifest_in_the_folder_of_each_browser() {
        let exe = Path::new("/bin/xdownloader-host");
        let linux = plan(Host::Linux, &env, Path::new("/h"), exe, &ids());
        assert_eq!(linux.len(), 4);
        assert_eq!(
            show(&linux[0].manifest),
            "/u/.config/google-chrome/NativeMessagingHosts/com.jooservices.xdownloader.json"
        );
        assert_eq!(linux[0].registry, None);
        assert_eq!(
            linux[0].value["allowed_origins"],
            json!([format!("chrome-extension://{ID}/")])
        );
        assert_eq!(linux[0].value["path"], "/bin/xdownloader-host");
        assert_eq!(linux[3].value["allowed_extensions"], json!([FIREFOX_ID]));
        assert!(linux[3].value.get("allowed_origins").is_none());
        let mac = plan(Host::Mac, &env, Path::new("/h"), exe, &ids());
        assert!(
            show(&mac[2].manifest).starts_with("/u/Library/Application Support/Microsoft Edge/")
        );
    }

    fn home_of(place: &Path) -> impl Fn(&str) -> Option<String> {
        let text = place.to_string_lossy().into_owned();
        move |name| (name == "HOME" || name == "USERPROFILE").then(|| text.clone())
    }

    #[test]
    fn a_home_without_a_sandbox_gets_only_ordinary_manifests() {
        let dir = tempfile::tempdir().unwrap();
        let at = home_of(dir.path());
        let linux = plan(Host::Linux, &at, dir.path(), Path::new("/x"), &ids());
        assert_eq!(linux.len(), 4);
        apply(&linux).unwrap();
        assert!(!dir.path().join("snap").exists());
        assert!(!dir.path().join(".var").exists());
    }

    #[test]
    fn linux_also_registers_snap_and_flatpak() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("snap/firefox")).unwrap();
        std::fs::create_dir_all(dir.path().join(".var/app/org.mozilla.firefox")).unwrap();
        let at = home_of(dir.path());
        let linux = plan(
            Host::Linux,
            &at,
            Path::new("/h"),
            Path::new("/bin/xdownloader-host"),
            &ids(),
        );
        assert_eq!(linux.len(), 6);
        assert!(linux.iter().any(|item| {
            show(&item.manifest).ends_with(
                "snap/firefox/common/.mozilla/native-messaging-hosts/com.jooservices.xdownloader.json",
            )
        }));
        assert!(
            linux
                .iter()
                .any(|item| show(&item.manifest).contains("/.var/app/org.mozilla.firefox/"))
        );
        assert!(
            linux
                .iter()
                .all(|item| !show(&item.manifest).contains("snap/chromium"))
        );
        apply(&linux).unwrap();
        assert!(
            dir.path()
                .join("snap/firefox/common/.mozilla/native-messaging-hosts")
                .join("com.jooservices.xdownloader.json")
                .is_file()
        );
        assert!(!dir.path().join("snap/chromium").exists());
    }

    #[test]
    fn chromium_snap_is_written_only_when_current_exists() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("snap/chromium")).unwrap();
        let at = home_of(dir.path());
        let without = plan(Host::Linux, &at, dir.path(), Path::new("/x"), &ids());
        assert!(
            without
                .iter()
                .all(|item| !show(&item.manifest).contains("snap/chromium"))
        );
        std::fs::create_dir_all(dir.path().join("snap/chromium/current")).unwrap();
        let with = plan(Host::Linux, &at, dir.path(), Path::new("/x"), &ids());
        assert!(
            with.iter()
                .any(|item| show(&item.manifest).contains("snap/chromium/current/"))
        );
    }

    #[test]
    fn windows_gets_keys_that_name_manifests_in_the_home_folder() {
        let exe = Path::new("C:\\p\\xdownloader-host.exe");
        let win = plan(Host::Windows, &env, Path::new("/h"), exe, &ids());
        assert_eq!(
            win[2].registry.as_deref(),
            Some(
                "HKCU\\Software\\Microsoft\\Edge\\NativeMessagingHosts\\com.jooservices.xdownloader"
            )
        );
        assert_eq!(show(&win[2].manifest), "/h/native-messaging/edge.json");
        assert_eq!(win[0].value["path"], "C:/p/xdownloader-host.exe");
    }

    #[test]
    fn without_an_id_only_firefox_is_registered() {
        let only = plan(Host::Linux, &env, Path::new("/h"), Path::new("/x"), &[]);
        assert_eq!(only.len(), 1);
        assert!(
            only.iter()
                .all(|item| show(&item.manifest).contains("mozilla"))
        );
        assert!(show(&only[0].manifest).contains(".mozilla"));
    }

    #[test]
    fn an_id_is_32_letters_from_a_to_p() {
        assert!(valid_id(ID));
        assert!(!valid_id("abc"));
        assert!(!valid_id(&"q".repeat(32)));
    }

    #[test]
    fn apply_writes_the_manifests() {
        let dir = tempfile::tempdir().unwrap();
        let place = dir.path().to_string_lossy().into_owned();
        let at = move |name: &str| (name == "HOME").then(|| place.clone());
        let entries = plan(Host::Linux, &at, dir.path(), Path::new("/x"), &ids());
        apply(&entries).unwrap();
        let written = dir
            .path()
            .join(".config/google-chrome/NativeMessagingHosts");
        let text =
            std::fs::read_to_string(written.join("com.jooservices.xdownloader.json")).unwrap();
        let read: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(read["name"], NAME);
        let blocked = tempfile::NamedTempFile::new().unwrap();
        let under_a_file = Entry {
            manifest: blocked.path().join("x/y.json"),
            value: json!({}),
            registry: None,
        };
        assert!(apply(&[under_a_file]).is_err());
        let to_a_folder = Entry {
            manifest: dir.path().to_path_buf(),
            value: json!({}),
            registry: None,
        };
        assert!(apply(&[to_a_folder]).is_err());
    }

    #[test]
    fn run_refuses_a_bad_id_and_reports_a_failure() {
        let home = Path::new("/h");
        let exe = Path::new("/x");
        assert_eq!(
            run(&["no".into()], Host::Linux, &env, home, exe),
            ExitCode::FAILURE
        );
        let blocked = tempfile::NamedTempFile::new().unwrap();
        let place = blocked.path().to_path_buf();
        let at = move |name: &str| (name == "HOME").then(|| place.to_string_lossy().into_owned());
        assert_eq!(run(&ids(), Host::Linux, &at, home, exe), ExitCode::FAILURE);
    }

    #[test]
    fn run_writes_and_succeeds() {
        let dir = tempfile::tempdir().unwrap();
        let place = dir.path().to_string_lossy().into_owned();
        let at = move |name: &str| (name == "HOME").then(|| place.clone());
        assert_eq!(
            run(&ids(), Host::Linux, &at, dir.path(), Path::new("/x")),
            ExitCode::SUCCESS
        );
        assert!(dir.path().join(".mozilla/native-messaging-hosts").is_dir());
        assert!(!dir.path().join("snap").exists());
        assert!(!dir.path().join(".var").exists());
    }

    #[test]
    fn an_unknown_browser_is_skipped() {
        let entries = listed(
            vec![("no-such".into(), PathBuf::from("/x"))],
            Path::new("/bin/host"),
            &ids(),
        );
        assert!(entries.is_empty());
    }

    #[cfg(not(windows))]
    #[test]
    fn the_registry_exists_on_windows_only() {
        assert!(set_registry("HKCU\\Software\\x", Path::new("m.json")).is_ok());
    }

    #[cfg(not(windows))]
    #[test]
    fn apply_sets_the_key_of_an_entry_that_has_one() {
        let dir = tempfile::tempdir().unwrap();
        let entry = Entry {
            manifest: dir.path().join("m.json"),
            value: json!({}),
            registry: Some("HKCU\\Software\\x".to_owned()),
        };
        apply(&[entry]).unwrap();
        assert!(dir.path().join("m.json").is_file());
    }
}
