//! Where Snap and Flatpak browsers read the native-messaging manifest, and what to do when the
//! sandbox cannot start the host. The other way is a key of kind extension on the local API.
//! That call does not start the engine: the user starts it, then pastes the key.
use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use serde_json::json;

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

/// `sandbox --allow` prints `ok`. `sandbox --forbid` prints the limit and fails.
pub fn sandbox_command(args: &[String]) -> ExitCode {
    match args.first().map(String::as_str) {
        Some("--allow") => {
            println!("ok");
            ExitCode::SUCCESS
        }
        Some("--forbid") => {
            println!("{}", explain(&limit()));
            ExitCode::FAILURE
        }
        _ => {
            eprintln!("sandbox needs --allow or --forbid");
            ExitCode::FAILURE
        }
    }
}

fn missed() -> io::Error {
    io::Error::other("the engine did not answer")
}

fn unreadable() -> io::Error {
    io::Error::other("the answer had no status")
}

fn is_zip(link: &str) -> bool {
    link.to_ascii_lowercase().ends_with(".zip")
}

fn file_name(link: &str) -> &str {
    match link.rfind('/') {
        Some(cut) => &link[cut + 1..],
        None => link,
    }
}

/// The body of `POST /captures`. The page is the link: this way is used when only the file is known.
fn prepare(key: &str, link: &str) -> io::Result<String> {
    if key.is_empty() {
        return Err(io::Error::other("a key is required"));
    }
    if !is_zip(link) {
        return Err(io::Error::other("only a zip is caught this way"));
    }
    Ok(json!({
        "link": link,
        "method": "GET",
        "page": link,
        "headers": [],
        "size": null,
        "name": file_name(link),
        "private": false
    })
    .to_string())
}

fn parse_status(text: &str) -> io::Result<u16> {
    match text.split_whitespace().nth(1) {
        Some(code) => code.parse().map_err(|_| unreadable()),
        None => Err(unreadable()),
    }
}

fn post(port: u16, key: &str, body: &str) -> io::Result<u16> {
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = match TcpStream::connect_timeout(&address, Duration::from_secs(3)) {
        Ok(stream) => stream,
        Err(_) => return Err(missed()),
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
    let head = format!(
        "POST /api/v1/captures HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {key}\r\nContent-Type: application/json\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n",
        len = body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body.as_bytes());
    let _ = stream.shutdown(Shutdown::Write);
    let mut buffer = String::new();
    let _ = stream.read_to_string(&mut buffer);
    parse_status(&buffer)
}

/// Catches one ZIP on an engine that is already listening. The engine is not started.
///
/// # Errors
/// A missing key, a link that is not a zip, an engine that does not answer, or a refusal.
pub fn catch_zip(port: u16, key: &str, link: &str) -> io::Result<u16> {
    let body = prepare(key, link)?;
    let status = post(port, key, &body)?;
    if (200..300).contains(&status) {
        Ok(status)
    } else {
        Err(io::Error::other("the capture was refused"))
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
        assert_eq!(sandbox_command(&["--allow".into()]), ExitCode::SUCCESS);
        assert_eq!(sandbox_command(&["--forbid".into()]), ExitCode::FAILURE);
        assert_eq!(sandbox_command(&[]), ExitCode::FAILURE);
        assert_eq!(sandbox_command(&["--no".into()]), ExitCode::FAILURE);
    }

    #[test]
    fn a_name_without_a_slash_is_the_whole_link() {
        assert_eq!(file_name("a.zip"), "a.zip");
        assert_eq!(file_name("https://files.example/a.zip"), "a.zip");
    }

    #[test]
    fn a_key_and_a_zip_are_required_and_a_bad_answer_is_refused() {
        assert!(catch_zip(1, "", "a.zip").is_err());
        assert!(catch_zip(1, "k", "a.txt").is_err());
        let body = prepare("k", "A.ZIP").unwrap();
        assert!(body.contains("\"name\":\"A.ZIP\""));
        assert!(parse_status("").is_err());
        assert!(parse_status("HTTP/1.1").is_err());
        assert!(parse_status("HTTP/1.1 nope").is_err());
        assert_eq!(parse_status("HTTP/1.1 201 Created").unwrap(), 201);
    }

    #[test]
    fn a_stopped_engine_is_not_started() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let error = catch_zip(port, "k", "a.zip").unwrap_err();
        assert_eq!(error.to_string(), "the engine did not answer");
    }
}
