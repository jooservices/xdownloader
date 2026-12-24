//! Fake server, network shaping and shared test suites.

pub mod lane_suite;
pub mod markers;
pub mod network;
pub mod server;
pub mod source_suite;
pub mod step_suite;
pub mod store_suite;
mod suite;

pub use lane_suite::lane_suite;
pub use markers::{assert_absent, assert_text_absent};
pub use network::{Shape, ShapedLane, TcpLane};
pub use server::{Act, FakeServer, SeenRequest};
pub use source_suite::source_suite;
pub use step_suite::{Fixture, step_suite};
pub use store_suite::{DownloadStore, store_suite};
