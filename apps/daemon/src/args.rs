//! The words after `xdownloader`.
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
}

const USAGE: &str = "usage: xdownloader [--no-browser] [--port N] [--home DIR]";

/// Reads the words; the error is the text to print.
pub fn parse(words: &[String]) -> Result<Args, String> {
    let mut args = Args {
        no_browser: false,
        port: 17480,
        home: None,
    };
    let mut words = words.iter();
    while let Some(word) = words.next() {
        match word.as_str() {
            "--no-browser" => args.no_browser = true,
            "--port" => args.port = number(words.next())?,
            "--home" => args.home = Some(folder(words.next())?),
            other => return Err(format!("unknown word {other}\n{USAGE}")),
        }
    }
    Ok(args)
}

fn number(word: Option<&String>) -> Result<u16, String> {
    word.and_then(|w| w.parse().ok())
        .filter(|port| *port > 0)
        .ok_or_else(|| format!("--port needs a number from 1 to 65535\n{USAGE}"))
}

fn folder(word: Option<&String>) -> Result<PathBuf, String> {
    word.map(PathBuf::from)
        .ok_or_else(|| format!("--home needs a folder\n{USAGE}"))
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
    }

    #[test]
    fn every_word() {
        let args = parse(&words(&["--no-browser", "--port", "17485", "--home", "h"])).unwrap();
        assert!(args.no_browser);
        assert_eq!(args.port, 17485);
        assert_eq!(args.home, Some(PathBuf::from("h")));
    }

    #[test]
    fn mistakes_are_explained() {
        for bad in [
            &["--port"][..],
            &["--port", "x"],
            &["--port", "0"],
            &["--port", "70000"],
            &["--home"],
            &["--what"],
        ] {
            let text = parse(&words(bad)).unwrap_err();
            assert!(text.contains("usage: xdownloader"), "{bad:?}");
        }
    }
}
