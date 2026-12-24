//! Fake server, network shaping and shared test suites.

pub mod markers;
pub mod network;
pub mod server;

pub use markers::{assert_absent, assert_text_absent};
pub use network::{Shape, ShapedLane};
pub use server::{Act, FakeServer, SeenRequest};
