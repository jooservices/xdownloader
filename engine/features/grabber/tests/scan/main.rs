//! The scans of the crate with a real browser (`XD_TEST_BROWSER`, or the Chrome or Edge of the
//! system) and with the fake browser. A test never skips because a browser is missing: it fails.
//! The real-browser tests run where the module runs: not on macOS, where the module does not
//! start (XDWL-366).
mod fakes;
mod find;
mod helpers;
#[cfg(not(target_os = "macos"))]
mod real;
mod site;
