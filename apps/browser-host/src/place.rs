//! Where the files of the engine and the registrations of the host are.
use std::path::PathBuf;

/// The system the host runs on; the folders differ.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Host {
    /// Linux and other Unix systems.
    Linux,
    /// macOS.
    Mac,
    /// Windows.
    Windows,
}

#[cfg(windows)]
const CURRENT: Host = Host::Windows;
#[cfg(target_os = "macos")]
const CURRENT: Host = Host::Mac;
#[cfg(not(any(windows, target_os = "macos")))]
const CURRENT: Host = Host::Linux;

impl Host {
    /// The system of this process.
    #[must_use]
    pub const fn current() -> Self {
        CURRENT
    }

    /// The variable that holds the folder of the user.
    const fn user_variable(self) -> &'static str {
        match self {
            Self::Windows => "USERPROFILE",
            Self::Linux | Self::Mac => "HOME",
        }
    }
}

/// Reads an environment value; `None` when it is missing.
pub type Env<'a> = &'a dyn Fn(&str) -> Option<String>;

fn variable(env: Env<'_>, name: &str) -> Option<PathBuf> {
    env(name).filter(|text| !text.is_empty()).map(PathBuf::from)
}

/// The folder of the user; empty when the system does not say.
#[must_use]
pub fn user_home(host: Host, env: Env<'_>) -> PathBuf {
    variable(env, host.user_variable()).unwrap_or_default()
}

/// The home folder of the engine: `XDOWNLOADER_HOME` when it is set, else the usual place of the
/// system (`engine.json` and `engine.key` are in it).
#[must_use]
pub fn home_dir(host: Host, env: Env<'_>) -> PathBuf {
    let user = user_home(host, env);
    let usual = match host {
        Host::Linux => user.join(".local/share/xdownloader"),
        Host::Mac => user.join("Library/Application Support/xDownloader"),
        Host::Windows => {
            let local = variable(env, "LOCALAPPDATA");
            local
                .unwrap_or_else(|| user.join("AppData/Local"))
                .join("xDownloader")
        }
    };
    variable(env, "XDOWNLOADER_HOME").unwrap_or(usual)
}

/// A path as text with `/` between the parts, on every system.
#[must_use]
pub fn show(path: &std::path::Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, v)| (*v).to_owned())
        }
    }

    #[test]
    fn the_own_folder_wins_and_an_empty_one_does_not() {
        let own = env(&[("XDOWNLOADER_HOME", "/data/x"), ("HOME", "/home/a")]);
        assert_eq!(home_dir(Host::Linux, &own), PathBuf::from("/data/x"));
        let empty = env(&[("XDOWNLOADER_HOME", ""), ("HOME", "/home/a")]);
        assert_eq!(
            show(&home_dir(Host::Linux, &empty)),
            "/home/a/.local/share/xdownloader"
        );
    }

    #[test]
    fn every_system_has_its_folder() {
        let mac = env(&[("HOME", "/Users/a")]);
        assert_eq!(
            show(&home_dir(Host::Mac, &mac)),
            "/Users/a/Library/Application Support/xDownloader"
        );
        let win = env(&[("LOCALAPPDATA", "C:\\L"), ("USERPROFILE", "C:\\U")]);
        assert_eq!(show(&home_dir(Host::Windows, &win)), "C:/L/xDownloader");
        let no_local = env(&[("USERPROFILE", "C:\\U")]);
        assert_eq!(
            show(&home_dir(Host::Windows, &no_local)),
            "C:/U/AppData/Local/xDownloader"
        );
        assert_eq!(user_home(Host::Linux, &env(&[])), PathBuf::new());
    }

    #[test]
    fn the_current_system_is_the_one_that_runs_the_test() {
        let host = Host::current();
        assert_eq!(host == Host::Windows, cfg!(windows));
        assert_eq!(host == Host::Mac, cfg!(target_os = "macos"));
    }
}
