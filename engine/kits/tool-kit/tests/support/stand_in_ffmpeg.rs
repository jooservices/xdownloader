//! Stands in for ffmpeg in the tests of the tool kit. It works the same on every OS.
//!
//! `-version` prints the version that tools.toml has for ffmpeg, read from the file itself and not
//! through the kit, so a test can compare the two. Whatever the arguments are, a file
//! `<own path>.ran` is written first, so a test can see that the program was started.
//!
//! The program uses nothing but `std`: it is copied and hashed by every test, and it must stay small.
use std::ffi::OsString;

const TOOLS_TOML: &str = include_str!("../../tools.toml");

/// The first `version = "..."` after `name = "ffmpeg"`.
fn version_of_tools_toml() -> &'static str {
    TOOLS_TOML
        .lines()
        .skip_while(|line| *line != "name = \"ffmpeg\"")
        .find_map(|line| line.strip_prefix("version = \"")?.strip_suffix('"'))
        .unwrap_or_default()
}

fn mark_path() -> OsString {
    let mut path = std::env::current_exe().expect("own path").into_os_string();
    path.push(".ran");
    path
}

fn main() {
    std::fs::write(mark_path(), b"ran").expect("write the mark");
    if std::env::args().nth(1).as_deref() == Some("-version") {
        println!(
            "ffmpeg version {} Copyright (c) the tests of xDownloader",
            version_of_tools_toml()
        );
    }
}
