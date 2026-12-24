//! Fake server, network shaping and shared test suites.

pub mod markers;
pub mod network;
pub mod server;
pub mod step_suite;
pub mod store_suite;

pub use markers::{assert_absent, assert_text_absent};
pub use network::{Shape, ShapedLane};
pub use server::{Act, FakeServer, SeenRequest};
pub use step_suite::{Fixture, step_suite};
pub use store_suite::{DownloadStore, store_suite};
