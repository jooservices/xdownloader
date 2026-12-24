//! Fake server, network shaping and shared test suites.

pub mod markers;
pub mod server;

pub use markers::{assert_absent, assert_text_absent};
pub use server::{Act, FakeServer, SeenRequest};
