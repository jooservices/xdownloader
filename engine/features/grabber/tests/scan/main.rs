//! The scans of the crate with a real browser (`XD_TEST_BROWSER`, or the Chrome or Edge of the
//! system) and with the fake browser. A test never skips because a browser is missing: it fails.
mod fakes;
mod find;
mod helpers;
mod real;
mod site;
