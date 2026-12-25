//! Where Snap and Flatpak browsers read the native-messaging manifest, and what to do when the
//! sandbox cannot start the host. The other way is a key of kind extension on the local API.
//! Pasting that key is the extension's job. This check does not start the engine.
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// The code when a sandbox forbids native messaging.
pub const SANDBOX: &str = "host.sandbox";
/// The local API the extension calls with the pasted key. The usual port; `engine.json` may name
/// the next free one.
pub const OTHER_URL: &str = "http://127.0.0.1:17480";
/// The scheme of `Authorization` for that key.
pub const AUTHORIZATION: &str = "Bearer";
/// The kind of key the user creates for this way (V56).
pub const KEY_KIND: &str = "extension";

struct Place {
    browser: &'static str,
    relative: &'static str,
}

/// Ordinary folders, then `~/snap`, then `~/.var/app`. Chromium's snap uses `current` because that
/// snap's home is the revision; Firefox's snap reads `common`.
const PLACES: [Place; 10] = [
    Place {
        browser: "chrome",
        relative: ".config/google-chrome/NativeMessagingHosts",
    },
    Place {
        browser: "chromium",
        relative: ".config/chromium/NativeMessagingHosts",
    },
    Place {
        browser: "edge",
        relative: ".config/microsoft-edge/NativeMessagingHosts",
    },
    Place {
        browser: "firefox",
        relative: ".mozilla/native-messaging-hosts",
    },
    Place {
        browser: "firefox",
        relative: "snap/firefox/common/.mozilla/native-messaging-hosts",
    },
    Place {
        browser: "chromium",
        relative: "snap/chromium/current/.config/chromium/NativeMessagingHosts",
    },
    Place {
        browser: "chrome",
        relative: ".var/app/com.google.Chrome/config/google-chrome/NativeMessagingHosts",
    },
    Place {
        browser: "chromium",
        relative: ".var/app/org.chromium.Chromium/config/chromium/NativeMessagingHosts",
    },
    Place {
        browser: "edge",
        relative: ".var/app/com.microsoft.Edge/config/microsoft-edge/NativeMessagingHosts",
    },
    Place {
        browser: "firefox",
        relative: ".var/app/org.mozilla.firefox/.mozilla/native-messaging-hosts",
    },
];

/// Which folder must already exist before that manifest may be written. `current` is its own
/// check so register never creates the symlink snapd owns.
#[derive(Clone, Copy)]
enum Gate {
    Always,
    Snap(&'static str),
    SnapCurrent(&'static str),
    Flatpak(&'static str),
}

const GATES: [Gate; 10] = [
    Gate::Always,
    Gate::Always,
    Gate::Always,
    Gate::Always,
    Gate::Snap("firefox"),
    Gate::SnapCurrent("chromium"),
    Gate::Flatpak("com.google.Chrome"),
    Gate::Flatpak("org.chromium.Chromium"),
    Gate::Flatpak("com.microsoft.Edge"),
    Gate::Flatpak("org.mozilla.firefox"),
];

const _: () = assert!(PLACES.len() == GATES.len());

/// Snap package, then the browser name the probe reports.
const SNAPS: [&str; 2] = ["firefox", "chromium"];

/// Flatpak id, then the browser name. A profile is `data` or `config` under the id.
const FLATPAKS: [(&str, &str); 4] = [
    ("org.mozilla.firefox", "firefox"),
    ("org.chromium.Chromium", "chromium"),
    ("com.google.Chrome", "chrome"),
    ("com.microsoft.Edge", "edge"),
];

/// How the browser was installed. Snap and Flatpak are confined.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A browser that may start programs.
    Ordinary,
    /// A browser from Snap.
    Snap,
    /// A browser from Flatpak.
    Flatpak,
}

/// One browser the probe looked at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Confined {
    /// `chrome`, `chromium`, `edge` or `firefox`.
    pub browser: String,
    /// How it was installed.
    pub kind: Kind,
    /// The probe: this sandbox can start the host program.
    pub may_start: bool,
}

/// The exact limit, and the other way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limit {
    /// `host.sandbox`.
    pub code: &'static str,
    /// `http://127.0.0.1:17480`.
    pub url: &'static str,
    /// `Bearer`.
    pub authorization: &'static str,
    /// `extension`.
    pub key_kind: &'static str,
    /// Always false: this way does not start the engine.
    pub starts_engine: bool,
}

/// The registration works, or the sandbox limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The host can be started.
    Connected,
    /// Native messaging is forbidden.
    Limited(Limit),
}

/// Browser and folder: ordinary, `~/snap` and `~/.var/app`, below `home` (the folder of the user).
#[must_use]
pub fn manifest_dirs(home: &Path) -> Vec<(String, PathBuf)> {
    PLACES
        .iter()
        .map(|place| (place.browser.to_owned(), home.join(place.relative)))
        .collect()
}

fn present(home: &Path, gate: Gate) -> bool {
    match gate {
        Gate::Always => true,
        Gate::Snap(_) | Gate::SnapCurrent(_) | Gate::Flatpak(_) if home.as_os_str().is_empty() => {
            false
        }
        Gate::Snap(name) => home.join("snap").join(name).exists(),
        Gate::SnapCurrent(name) => home.join("snap").join(name).join("current").exists(),
        Gate::Flatpak(id) => home.join(".var").join("app").join(id).exists(),
    }
}

/// The manifests register may write. A Snap or Flatpak folder is included only when that sandbox
/// is already installed, so register does not create `~/snap` or `~/.var/app`.
#[must_use]
pub(crate) fn writable_dirs(home: &Path) -> Vec<(String, PathBuf)> {
    manifest_dirs(home)
        .into_iter()
        .zip(GATES)
        .filter(|(_, gate)| present(home, *gate))
        .map(|(place, _)| place)
        .collect()
}

/// The limit a confined browser shows, with the key the user can paste.
#[must_use]
pub const fn limit() -> Limit {
    Limit {
        code: SANDBOX,
        url: OTHER_URL,
        authorization: AUTHORIZATION,
        key_kind: KEY_KIND,
        starts_engine: false,
    }
}

fn blocks(browser: &Confined) -> bool {
    match browser.kind {
        Kind::Ordinary => false,
        Kind::Snap | Kind::Flatpak => !browser.may_start,
    }
}

/// Connected when every confined browser can start the host. An ordinary browser does not block.
/// No browser is connected: there is nothing confined to refuse.
#[must_use]
pub fn judge(browsers: &[Confined]) -> Outcome {
    if browsers.iter().any(blocks) {
        Outcome::Limited(limit())
    } else {
        Outcome::Connected
    }
}

/// The words the check prints: the code, the key to create, and that the engine stays stopped.
#[must_use]
pub fn explain(found: &Limit) -> String {
    format!(
        "{}\nother way: create a key of kind {} and paste it\nthe extension calls {} with Authorization: {}\nthe engine cannot be started this way",
        found.code, found.key_kind, found.url, found.authorization
    )
}

/// True when `exe` is strictly inside `root` (a file that is the root itself is outside).
fn inside(exe: &Path, root: &Path) -> bool {
    let mut dir = exe.parent();
    while let Some(path) = dir {
        if path == root {
            return true;
        }
        dir = path.parent();
    }
    false
}

fn confined(browser: &str, kind: Kind, may_start: bool) -> Confined {
    Confined {
        browser: browser.to_owned(),
        kind,
        may_start,
    }
}

fn snaps(home: &Path, exe: &Path, found: &mut Vec<Confined>) {
    for name in SNAPS {
        let root = home.join("snap").join(name);
        if root.join("current").exists() {
            found.push(confined(name, Kind::Snap, inside(exe, &root)));
        }
    }
}

fn flatpaks(home: &Path, exe: &Path, found: &mut Vec<Confined>) {
    for (id, name) in FLATPAKS {
        let root = home.join(".var").join("app").join(id);
        if root.join("data").is_dir() || root.join("config").is_dir() {
            found.push(confined(name, Kind::Flatpak, inside(exe, &root)));
        }
    }
}

/// Installed Snap and Flatpak browsers on `home`, and whether `exe` lies inside each sandbox.
/// An empty home is nobody's home: it does not look at `/snap`.
#[must_use]
pub fn probe(home: &Path, exe: &Path) -> Vec<Confined> {
    let mut found = Vec::new();
    if !home.as_os_str().is_empty() {
        snaps(home, exe, &mut found);
        flatpaks(home, exe, &mut found);
    }
    found
}

fn finish(outcome: Outcome) -> ExitCode {
    match outcome {
        Outcome::Connected => {
            println!("ok");
            ExitCode::SUCCESS
        }
        Outcome::Limited(found) => {
            println!("{}", explain(&found));
            ExitCode::FAILURE
        }
    }
}

/// No flag probes `home` with `exe`. `--allow` and `--forbid` override that probe.
pub fn sandbox_command(args: &[String], home: &Path, exe: &Path) -> ExitCode {
    match args.first().map(String::as_str) {
        Some("--allow") => finish(Outcome::Connected),
        Some("--forbid") => finish(Outcome::Limited(limit())),
        None => finish(judge(&probe(home, exe))),
        Some(_) => {
            eprintln!("sandbox needs --allow or --forbid");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_three_families_are_ordinary_snap_and_flatpak() {
        let dirs = manifest_dirs(Path::new("/u"));
        assert_eq!(dirs.len(), PLACES.len());
        assert_eq!(dirs[0].0, "chrome");
        assert_eq!(
            crate::place::show(&dirs[0].1),
            "/u/.config/google-chrome/NativeMessagingHosts"
        );
        assert_eq!(
            crate::place::show(&dirs[4].1),
            "/u/snap/firefox/common/.mozilla/native-messaging-hosts"
        );
        assert_eq!(
            crate::place::show(&dirs[5].1),
            "/u/snap/chromium/current/.config/chromium/NativeMessagingHosts"
        );
        assert!(crate::place::show(&dirs[9].1).contains("/.var/app/org.mozilla.firefox/"));
        let relative = manifest_dirs(Path::new(""));
        assert!(
            crate::place::show(&relative[4].1).starts_with("snap/"),
            "a relative home stays a relative snap folder"
        );
    }

    fn one(kind: Kind, may_start: bool) -> Confined {
        Confined {
            browser: "firefox".to_owned(),
            kind,
            may_start,
        }
    }

    #[test]
    fn an_ordinary_browser_does_not_block_and_an_empty_list_is_connected() {
        assert_eq!(judge(&[]), Outcome::Connected);
        assert_eq!(judge(&[one(Kind::Ordinary, false)]), Outcome::Connected);
        assert_eq!(judge(&[one(Kind::Snap, true)]), Outcome::Connected);
        assert_eq!(judge(&[one(Kind::Flatpak, true)]), Outcome::Connected);
    }

    #[test]
    fn the_command_allows_forbids_or_asks_for_the_word() {
        let home = Path::new("");
        let exe = Path::new("/bin/xdownloader-host");
        assert_eq!(
            sandbox_command(&["--allow".into()], home, exe),
            ExitCode::SUCCESS
        );
        assert_eq!(
            sandbox_command(&["--forbid".into()], home, exe),
            ExitCode::FAILURE
        );
        assert_eq!(
            sandbox_command(&["--no".into()], home, exe),
            ExitCode::FAILURE
        );
        assert_eq!(sandbox_command(&[], home, exe), ExitCode::SUCCESS);
    }

    fn temp() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn no_sandbox_is_ok() {
        let dir = temp();
        let exe = dir.path().join("host");
        assert!(probe(dir.path(), &exe).is_empty());
        assert_eq!(judge(&probe(dir.path(), &exe)), Outcome::Connected);
        assert_eq!(sandbox_command(&[], dir.path(), &exe), ExitCode::SUCCESS);
    }

    #[test]
    fn snap_firefox_outside_the_root_is_host_sandbox() {
        let dir = temp();
        std::fs::create_dir_all(dir.path().join("snap/firefox/current")).unwrap();
        let exe = dir.path().join("host");
        let found = probe(dir.path(), &exe);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].browser, "firefox");
        assert!(!found[0].may_start);
        assert_eq!(judge(&found), Outcome::Limited(limit()));
        assert!(explain(&limit()).contains("host.sandbox"));
        assert_eq!(sandbox_command(&[], dir.path(), &exe), ExitCode::FAILURE);
    }

    #[test]
    fn an_exe_inside_the_snap_root_is_ok() {
        let dir = temp();
        let root = dir.path().join("snap/firefox");
        std::fs::create_dir_all(root.join("current")).unwrap();
        let exe = root.join("current").join("xdownloader-host");
        let found = probe(dir.path(), &exe);
        assert_eq!(found.len(), 1);
        assert!(found[0].may_start);
        assert_eq!(judge(&found), Outcome::Connected);
        assert_eq!(sandbox_command(&[], dir.path(), &exe), ExitCode::SUCCESS);
    }

    #[test]
    fn a_flatpak_outside_the_root_is_host_sandbox() {
        let dir = temp();
        std::fs::create_dir_all(dir.path().join(".var/app/org.mozilla.firefox/config")).unwrap();
        let exe = dir.path().join("host");
        let found = probe(dir.path(), &exe);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].kind, Kind::Flatpak);
        assert!(!found[0].may_start);
        assert_eq!(judge(&found), Outcome::Limited(limit()));
        assert_eq!(sandbox_command(&[], dir.path(), &exe), ExitCode::FAILURE);
    }

    #[test]
    fn an_exe_inside_the_flatpak_root_is_ok() {
        let dir = temp();
        let root = dir.path().join(".var/app/com.google.Chrome");
        std::fs::create_dir_all(root.join("data")).unwrap();
        let exe = root.join("data").join("xdownloader-host");
        let found = probe(dir.path(), &exe);
        assert_eq!(found.len(), 1);
        assert!(found[0].may_start);
        assert_eq!(found[0].browser, "chrome");
        assert_eq!(judge(&found), Outcome::Connected);
        assert_eq!(sandbox_command(&[], dir.path(), &exe), ExitCode::SUCCESS);
    }

    #[test]
    fn an_empty_home_does_not_read_the_system_snap() {
        let exe = Path::new("/usr/bin/xdownloader-host");
        assert!(probe(Path::new(""), exe).is_empty());
        assert_eq!(judge(&probe(Path::new(""), exe)), Outcome::Connected);
        let dirs = writable_dirs(Path::new(""));
        assert_eq!(dirs.len(), 4);
        assert!(dirs.iter().all(|(_, folder)| {
            let text = crate::place::show(folder);
            !text.starts_with("/snap") && !text.starts_with("/.var")
        }));
    }
}
