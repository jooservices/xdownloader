//! The fake computer for tests: it records requests and does nothing.
use crate::{Call, Os, PowerAction};
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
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
