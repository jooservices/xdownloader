//! The fake computer for tests: it records requests and does nothing.
use crate::clipboard::Clipboard;
use crate::{Call, Os, PowerAction, Processes};
use async_trait::async_trait;
use std::collections::VecDeque;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use xd_core::control::Failure;

/// Records every request; with `refuse` set it answers `os.refused` and records nothing.
#[derive(Default)]
pub struct FakeOs {
    /// Requests in order.
    pub calls: Mutex<Vec<Call>>,
    /// Refuse every request.
    pub refuse: AtomicBool,
    /// Answer of `battery_percent`.
    pub battery: Mutex<Option<u8>>,
    /// Answer of `metered`.
    pub is_metered: Mutex<Option<bool>>,
    /// Answer of `full_screen`.
    pub is_full_screen: AtomicBool,
}

impl FakeOs {
    fn record(&self, call: Call) -> Result<(), Failure> {
        if self.refuse.load(Ordering::SeqCst) {
            return Err(Failure::new("os.refused"));
        }
        self.calls.lock().unwrap().push(call);
        Ok(())
    }
}

impl Os for FakeOs {
    fn open(&self, path: &Path) -> Result<(), Failure> {
        self.record(Call::Open(path.into()))
    }
    fn show_in_folder(&self, path: &Path) -> Result<(), Failure> {
        self.record(Call::ShowInFolder(path.into()))
    }
    fn battery_percent(&self) -> Option<u8> {
        *self.battery.lock().unwrap()
    }
    fn power(&self, action: PowerAction) -> Result<(), Failure> {
        self.record(Call::Power(action))
    }
    fn stay_awake(&self) -> Result<Box<dyn Send>, Failure> {
        self.record(Call::StayAwake)?;
        Ok(Box::new(()))
    }
    fn wake_at(&self, unix_ms: i64) -> Result<(), Failure> {
        self.record(Call::WakeAt(unix_ms))
    }
    fn metered(&self) -> Option<bool> {
        *self.is_metered.lock().unwrap()
    }
    fn full_screen(&self) -> bool {
        self.is_full_screen.load(Ordering::SeqCst)
    }
}

/// Fake clipboard for tests: returns whatever text the test puts in it and counts reads.
#[derive(Default)]
pub struct FakeClipboard {
    /// Text returned by the next [`Clipboard::text`] call.
    pub content: Mutex<Option<String>>,
    /// Number of times [`Clipboard::text`] was called.
    pub reads: AtomicUsize,
}

impl FakeClipboard {
    /// Creates a fake clipboard holding `text`.
    #[must_use]
    pub fn with_text(text: impl Into<String>) -> Self {
        Self {
            content: Mutex::new(Some(text.into())),
            reads: AtomicUsize::new(0),
        }
    }

    /// Replaces the current clipboard text (`None` simulates an empty or unavailable clipboard).
    pub fn set(&self, text: Option<String>) {
        *self.content.lock().unwrap() = text;
    }

    /// Returns how many times [`Clipboard::text`] has been called.
    #[must_use]
    pub fn reads(&self) -> usize {
        self.reads.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl Clipboard for FakeClipboard {
    async fn text(&self) -> Option<String> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        self.content.lock().unwrap().clone()
    }
}

/// Fake process table for tests: answers the memory numbers the test puts in it, one for each
/// question, and records the trees it is told to kill.
#[derive(Default)]
pub struct FakeProcesses {
    /// Answers of `tree_memory_mib`, first in first out; when they are used up it answers `None`.
    pub memory: Mutex<VecDeque<Option<u64>>>,
    /// The roots of the trees that were killed, in order.
    pub killed: Mutex<Vec<u32>>,
}

impl FakeProcesses {
    /// A table that answers `answers` in order.
    #[must_use]
    pub fn answering(answers: impl IntoIterator<Item = Option<u64>>) -> Self {
        Self {
            memory: Mutex::new(answers.into_iter().collect()),
            killed: Mutex::new(Vec::new()),
        }
    }
}

impl Processes for FakeProcesses {
    fn tree_memory_mib(&self, _pid: u32) -> Option<u64> {
        self.memory.lock().unwrap().pop_front().flatten()
    }
    fn kill_tree(&self, pid: u32) -> std::io::Result<()> {
        self.killed.lock().unwrap().push(pid);
        Ok(())
    }
}
