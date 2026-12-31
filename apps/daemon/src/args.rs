//! The words after `xdownloader`.
use std::net::SocketAddr;
use std::path::PathBuf;

/// What the user asked for.
#[derive(Debug, PartialEq, Eq)]
pub struct Args {
    /// `--no-browser`: do not open the Web UI.
    pub no_browser: bool,
    /// `--port N`: the first port to try.
    pub port: u16,
    /// `--home DIR`: the home folder instead of the default.
    pub home: Option<PathBuf>,
    /// `--web-dir DIR`: the output of `npm run build` of the Web UI, served at `/`.
    pub web_dir: Option<PathBuf>,
    /// `--listen ADDRESS:PORT`: exactly this address instead of `127.0.0.1` and a free port.
    pub listen: Option<SocketAddr>,
    /// `--allow-remote`: an address that other devices can reach is allowed.
    pub allow_remote: bool,
}

const USAGE: &str = "usage: xdownloader [--no-browser] [--port N | --listen ADDRESS:PORT \
[--allow-remote]] [--web-dir DIR] [--home DIR]";

/// Reads the words; the error is the text to print.
pub fn parse(words: &[String]) -> Result<Args, String> {
    let mut args = Args {
        no_browser: false,
        port: 17480,
        home: None,
        web_dir: None,
        listen: None,
        allow_remote: false,
    };
    let mut ported = false;
    let mut words = words.iter();
    while let Some(word) = words.next() {
        match word.as_str() {
            "--no-browser" => args.no_browser = true,
            "--port" => {
                args.port = number(words.next())?;
                ported = true;
            }
            "--home" => args.home = Some(folder("--home", words.next())?),
            "--web-dir" => args.web_dir = Some(folder("--web-dir", words.next())?),
            "--listen" => args.listen = Some(address(words.next())?),
            "--allow-remote" => args.allow_remote = true,
            other => return Err(format!("unknown word {other}\n{USAGE}")),
        }
    }
    check(args, ported)
}

/// `--port` and `--listen` both name the port: only one may be given.
fn check(args: Args, ported: bool) -> Result<Args, String> {
    if ported && args.listen.is_some() {
        return Err(format!(
            "--port and --listen cannot be used together\n{USAGE}"
        ));
    }
    Ok(args)
}

fn number(word: Option<&String>) -> Result<u16, String> {
    word.and_then(|w| w.parse().ok())
        .filter(|port| *port > 0)
        .ok_or_else(|| format!("--port needs a number from 1 to 65535\n{USAGE}"))
}

fn folder(name: &str, word: Option<&String>) -> Result<PathBuf, String> {
    word.map(PathBuf::from)
        .ok_or_else(|| format!("{name} needs a folder\n{USAGE}"))
}

fn address(word: Option<&String>) -> Result<SocketAddr, String> {
    word.and_then(|w| w.parse().ok())
        .ok_or_else(|| format!("--listen needs an address like 127.0.0.1:17480\n{USAGE}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(all: &[&str]) -> Vec<String> {
        all.iter().map(|w| (*w).to_string()).collect()
    }

    #[test]
    fn the_defaults() {
        let args = parse(&[]).unwrap();
        assert_eq!(
            (args.no_browser, args.port, args.home),
            (false, 17480, None)
        );
        assert_eq!(
            (args.web_dir, args.listen, args.allow_remote),
            (None, None, false)
        );
    }

    #[test]
    fn every_word() {
        let args = parse(&words(&["--no-browser", "--port", "17485", "--home", "h"])).unwrap();
        assert!(args.no_browser);
        assert_eq!(args.port, 17485);
        assert_eq!(args.home, Some(PathBuf::from("h")));
    }

    #[test]
    fn a_staging_run_names_the_page_and_the_address() {
        let all = [
            "--web-dir",
            "dist",
            "--listen",
            "0.0.0.0:17500",
            "--allow-remote",
        ];
        let args = parse(&words(&all)).unwrap();
        assert_eq!(args.web_dir, Some(PathBuf::from("dist")));
        assert_eq!(args.listen, Some("0.0.0.0:17500".parse().unwrap()));
        assert!(args.allow_remote);
        let local = parse(&words(&["--listen", "[::1]:17500"])).unwrap();
        assert_eq!(local.listen, Some("[::1]:17500".parse().unwrap()));
        assert!(!local.allow_remote);
        let ephemeral = parse(&words(&["--listen", "127.0.0.1:0"])).unwrap();
        assert_eq!(ephemeral.listen, Some("127.0.0.1:0".parse().unwrap()));
        assert!(!ephemeral.allow_remote);
    }

    #[test]
    fn mistakes_are_explained() {
        for bad in [
            &["--port"][..],
            &["--port", "x"],
            &["--port", "0"],
            &["--port", "70000"],
            &["--home"],
            &["--web-dir"],
            &["--listen"],
            &["--listen", "17500"],
            &["--listen", "127.0.0.1:17500", "--port", "17481"],
            &["--port", "17481", "--listen", "127.0.0.1:17500"],
            &["--what"],
        ] {
            let text = parse(&words(bad)).unwrap_err();
            assert!(text.contains("usage: xdownloader"), "{bad:?}");
        }
    }
}
