//! Virus scan of finished files with the program of the computer: Microsoft Defender on Windows, ClamAV elsewhere.
//!
//! The scan is off by default. A file is never deleted or moved by this crate; a virus is reported as `scan.infected`
//! with its name, and the user decides what happens to the file. Without a scanner the result is `none`, never `clean`.
//!
//! Wired by later tickets: the setting `scan` of the library (through [`ScanSettings`]), the stored scan result and the
//! log of the download (through [`ScanSink`]), and the refusal of the opening with `scan.infected` unless `accept_risk`.
use async_trait::async_trait;
use std::path::Path;
use xd_core::{control::Stop, step::StepError};

mod clam;
mod defender;
mod probe;
pub mod run;
mod step;
#[cfg(test)]
mod testing;

pub use step::{Mode, ScanSettings, ScanSink, ScanState, ScanStep};

/// What a scanner found in one file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Finding {
    /// Nothing found.
    Clean,
    /// A virus.
    Infected {
        /// Name the scanner gives it.
        name: String,
    },
    /// No scanner program exists on this computer.
    NoScanner,
}

/// A virus scanner of the computer.
#[async_trait]
pub trait Scanner: Send + Sync {
    /// Looks at one file. It ends at the stop or after ten minutes, and never deletes the file.
    async fn scan(&self, file: &Path, stop: Stop) -> Result<Finding, StepError>;
}

/// Microsoft Defender: `MpCmdRun.exe -Scan -ScanType 3`.
pub struct Defender;
/// ClamAV: `clamdscan`, else `clamscan`.
pub struct ClamAv;

#[async_trait]
impl Scanner for Defender {
    async fn scan(&self, file: &Path, stop: Stop) -> Result<Finding, StepError> {
        let programs = defender::programs(std::env::var_os("ProgramFiles"));
        defender::scan(&run::SystemRunner::default(), &programs, file, stop).await
    }
}

#[async_trait]
impl Scanner for ClamAv {
    async fn scan(&self, file: &Path, stop: Stop) -> Result<Finding, StepError> {
        clam::scan(&run::SystemRunner::default(), file, stop).await
    }
}
