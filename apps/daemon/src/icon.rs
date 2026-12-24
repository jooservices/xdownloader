//! The icon of xDownloader: starts the engine when it is not running and opens the Web UI.
//! On Windows it has no console window; it prints nothing, a failure opens a page instead.
#![cfg_attr(windows, windows_subsystem = "windows")]
#[path = "launch.rs"]
mod launch;

use std::process::ExitCode;

use xd_runtime::{Host, home_dir};

fn main() -> ExitCode {
    let quiet = std::env::args().any(|word| word == "--no-browser");
    let home = home_dir(Host::current(), &|name| std::env::var(name).ok());
    let result = if quiet {
        launch::start_quietly(&home)
    } else {
        launch::open_or_start(&home)
    };
    match result {
        Ok(_) => ExitCode::SUCCESS,
        Err(error) => {
            launch::show_failure(&home, &error, !quiet);
            ExitCode::FAILURE
        }
    }
}
