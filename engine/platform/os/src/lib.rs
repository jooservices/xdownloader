//! Operating system joints.
//!
//! Features call the computer through [`Os`]; a test uses [`fake::FakeOs`] so nothing real happens.
//! The adapter of each system is still empty and answers `os.unsupported`; later tickets fill it.
use std::path::{Path, PathBuf};
use xd_core::control::Failure;

pub mod clipboard;
pub mod fake;
mod tree;

pub use clipboard::Clipboard;
pub use tree::{Process, Processes, SystemProcesses, kill_tree, processes, tree_memory_mib};
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
use linux::system as system_os;
#[cfg(target_os = "macos")]
use macos::system as system_os;
#[cfg(windows)]
use windows::system as system_os;

/// A request made to the computer, as recorded by the fake.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Call {
    /// Open a file with its program.
    Open(PathBuf),
    /// Show a file in the file manager.
    ShowInFolder(PathBuf),
    /// Shut down, sleep or hibernate.
    Power(PowerAction),
    /// Keep the computer awake.
    StayAwake,
    /// Wake the computer at a time, in Unix milliseconds.
    WakeAt(i64),
}

/// What to do with the power of the computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerAction {
    /// Turn off.
    ShutDown,
    /// Sleep.
    Sleep,
    /// Hibernate.
    Hibernate,
}

/// The computer, as far as features need it.
pub trait Os: Send + Sync {
    /// Opens a file with its program.
    fn open(&self, path: &Path) -> Result<(), Failure>;
    /// Shows a file in the file manager.
    fn show_in_folder(&self, path: &Path) -> Result<(), Failure>;
    /// Charge in percent; `None` without a battery or while charging.
    fn battery_percent(&self) -> Option<u8>;
    /// Shuts down, sleeps or hibernates.
    fn power(&self, action: PowerAction) -> Result<(), Failure>;
    /// Keeps the computer awake; sleeping is allowed again when the returned value is dropped.
    fn stay_awake(&self) -> Result<Box<dyn Send>, Failure>;
    /// Wakes the computer at a time, in Unix milliseconds.
    fn wake_at(&self, unix_ms: i64) -> Result<(), Failure>;
    /// Whether the connection is metered; `None` when unknown.
    fn metered(&self) -> Option<bool>;
    /// Whether a program runs full screen.
    fn full_screen(&self) -> bool;
}

/// The adapter that does nothing yet: every action answers `os.unsupported`.
pub(crate) struct Empty;

fn unsupported() -> Failure {
    Failure::new("os.unsupported")
}

impl Os for Empty {
    fn open(&self, _path: &Path) -> Result<(), Failure> {
        Err(unsupported())
    }
    fn show_in_folder(&self, _path: &Path) -> Result<(), Failure> {
        Err(unsupported())
    }
    fn battery_percent(&self) -> Option<u8> {
        None
    }
    fn power(&self, _action: PowerAction) -> Result<(), Failure> {
        Err(unsupported())
    }
    fn stay_awake(&self) -> Result<Box<dyn Send>, Failure> {
        Err(unsupported())
    }
    fn wake_at(&self, _unix_ms: i64) -> Result<(), Failure> {
        Err(unsupported())
    }
    fn metered(&self) -> Option<bool> {
        None
    }
    fn full_screen(&self) -> bool {
        false
    }
}

/// The adapter of the system this program runs on.
pub fn system() -> Box<dyn Os> {
    system_os()
}
