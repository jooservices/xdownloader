//! Where the engine keeps its files.
use std::path::{Path, PathBuf};

/// The system the engine runs on; the folders differ.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Host {
    /// Linux and other Unix systems.
    Linux,
    /// macOS.
    Mac,
    /// Windows.
    Windows,
}

impl Host {
    /// The system of this process.
    #[must_use]
    #[cfg(windows)]
    pub const fn current() -> Self {
        Self::Windows
    }

    /// The system of this process.
    #[must_use]
    #[cfg(target_os = "macos")]
    pub const fn current() -> Self {
        Self::Mac
    }

    /// The system of this process.
    #[must_use]
    #[cfg(not(any(windows, target_os = "macos")))]
    pub const fn current() -> Self {
        Self::Linux
    }
}

/// Reads an environment value; `None` when it is missing.
pub type Env<'a> = &'a dyn Fn(&str) -> Option<String>;

fn value(env: Env<'_>, name: &str) -> Option<PathBuf> {
    env(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

fn user_home(host: Host, env: Env<'_>) -> PathBuf {
    let name = if host == Host::Windows {
        "USERPROFILE"
    } else {
        "HOME"
    };
    value(env, name).unwrap_or_default()
}

/// The home folder of the engine: `XDOWNLOADER_HOME`, else the folder of the system.
#[must_use]
pub fn home_dir(host: Host, env: Env<'_>) -> PathBuf {
    if let Some(own) = value(env, "XDOWNLOADER_HOME") {
        return own;
    }
    match host {
        Host::Linux => user_home(host, env).join(".local/share/xdownloader"),
        Host::Mac => user_home(host, env).join("Library/Application Support/xDownloader"),
        Host::Windows => value(env, "LOCALAPPDATA")
            .unwrap_or_else(|| user_home(host, env).join("AppData/Local"))
            .join("xDownloader"),
    }
}

/// The download folder of the system: the folder with the id `downloads` on the first start.
#[must_use]
pub fn download_dir(host: Host, env: Env<'_>) -> PathBuf {
    match (host, value(env, "XDG_DOWNLOAD_DIR")) {
        (Host::Linux, Some(dir)) => dir,
        _ => user_home(host, env).join("Downloads"),
    }
}

/// A path as text with `/` between the parts, on every system.
#[must_use]
pub fn show(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect();
        move |name| map.get(name).cloned()
    }

    #[test]
    fn the_own_variable_wins_everywhere() {
        let e = env(&[("XDOWNLOADER_HOME", "/data/x"), ("HOME", "/home/a")]);
        for host in [Host::Linux, Host::Mac, Host::Windows] {
            assert_eq!(home_dir(host, &e), PathBuf::from("/data/x"));
        }
    }

    #[test]
    fn an_empty_variable_is_missing() {
        let e = env(&[("XDOWNLOADER_HOME", ""), ("HOME", "/home/a")]);
        assert_eq!(
            show(&home_dir(Host::Linux, &e)),
            "/home/a/.local/share/xdownloader"
        );
    }

    #[test]
    fn each_system_has_its_folder() {
        let e = env(&[
            ("HOME", "/Users/a"),
            ("USERPROFILE", "C:/Users/a"),
            ("LOCALAPPDATA", "C:/Users/a/AppData/Local"),
        ]);
        assert_eq!(
            show(&home_dir(Host::Linux, &e)),
            "/Users/a/.local/share/xdownloader"
        );
        assert_eq!(
            show(&home_dir(Host::Mac, &e)),
            "/Users/a/Library/Application Support/xDownloader"
        );
        assert_eq!(
            show(&home_dir(Host::Windows, &e)),
            "C:/Users/a/AppData/Local/xDownloader"
        );
    }

    #[test]
    fn windows_without_local_app_data_uses_the_profile() {
        let e = env(&[("USERPROFILE", "C:/Users/a")]);
        assert_eq!(
            show(&home_dir(Host::Windows, &e)),
            "C:/Users/a/AppData/Local/xDownloader"
        );
    }

    #[test]
    fn the_download_folder() {
        let e = env(&[
            ("HOME", "/h"),
            ("USERPROFILE", "C:/u"),
            ("XDG_DOWNLOAD_DIR", "/d"),
        ]);
        assert_eq!(show(&download_dir(Host::Linux, &e)), "/d");
        assert_eq!(show(&download_dir(Host::Mac, &e)), "/h/Downloads");
        assert_eq!(show(&download_dir(Host::Windows, &e)), "C:/u/Downloads");
        let none = env(&[("HOME", "/h")]);
        assert_eq!(show(&download_dir(Host::Linux, &none)), "/h/Downloads");
    }

    #[test]
    fn the_current_host_matches_the_build() {
        assert_eq!(Host::current() == Host::Windows, cfg!(windows));
    }

    #[test]
    fn paths_are_shown_with_a_slash() {
        assert_eq!(show(Path::new("a\\b/c")), "a/b/c");
    }
}
