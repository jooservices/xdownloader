//! Contracts of the xDownloader engine, version 4. Modules depend on this crate and never on each other.
#![deny(missing_docs)]
pub mod admission;
pub mod control;
pub mod dedupe;
pub mod files;
/// Remembers connection caps reported by remote hosts.
pub mod hosts;
pub mod lane;
pub mod module;
pub mod names;
pub mod planner;
pub mod prefetch;
pub mod resume;
pub mod source;
pub mod step;
pub mod supervisor;
pub mod transition;
/// Chooses a connection count from measured transfer speeds.
pub mod tuner;
pub mod worker;
pub mod writer;

#[cfg(test)]
mod harness {
    use crate as xd_core;
    include!("../tests/common/drive_body.rs");
}
