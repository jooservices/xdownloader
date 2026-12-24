//! The real system part, the same for every system: `notify-rust` shows the toast and a thread waits for the click.
//! What differs between the systems is in `linux.rs`, `macos.rs` and `windows.rs`.
use crate::{Backend, Click, NotifyError, Toast, host};
use notify_rust::{NotificationHandle, NotificationResponse};
use std::sync::atomic::{AtomicUsize, Ordering};

/// Notices that wait for a click now. Each holds a thread and a connection, so an engine that runs for weeks must not collect them.
static WAITING: AtomicUsize = AtomicUsize::new(0);

/// The notification service of the computer.
pub(crate) struct Native;

impl Backend for Native {
    fn show(&self, toast: &Toast, on_click: Option<Click>) -> Result<(), NotifyError> {
        let click = host::clicks(on_click);
        let handle = host::build(toast, click.is_some())
            .show()
            .map_err(|error| classify(&error.to_string(), host::BLOCKED))?;
        match click.and_then(|click| Slot::take(&WAITING).map(|slot| (click, slot))) {
            Some((click, slot)) => {
                std::thread::spawn(move || wait(handle, click, slot));
            }
            None => drop(handle),
        }
        Ok(())
    }
}

/// Waits until the user clicks or the system closes the notice; only a click on the notice itself runs `click`.
fn wait(handle: NotificationHandle, click: Click, slot: Slot) {
    let _ = handle.wait_for_response(|response: &NotificationResponse| {
        if response.is_default_action() {
            click();
        }
    });
    drop(slot);
}

/// One of the places for notices that wait for a click; it is free again when this is dropped.
pub(crate) struct Slot(&'static AtomicUsize);

impl Slot {
    /// How many notices may wait for a click at the same time.
    pub(crate) const MOST: usize = 16;

    pub(crate) fn take(counter: &'static AtomicUsize) -> Option<Self> {
        counter
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |taken| {
                (taken < Self::MOST).then_some(taken + 1)
            })
            .ok()
            .map(|_| Self(counter))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// What the system said as an error: `Blocked` when it carries a mark of a refusal of this system, else `Unavailable`.
/// The detail is only the code the system named: its text may repeat the notice, with the name of a file of the user.
pub(crate) fn classify(said: &str, marks: &[&str]) -> NotifyError {
    let detail = code(said);
    if marks.iter().any(|mark| said.contains(mark)) {
        NotifyError::Blocked { detail }
    } else {
        NotifyError::Unavailable { detail }
    }
}

/// The name of an error of a service (`org.freedesktop.DBus.Error.AccessDenied`) at the start of its text.
fn code(said: &str) -> Option<String> {
    let (name, _) = said.split_once(": ")?;
    let plain = name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_');
    (plain && name.contains(".Error.")).then(|| name.to_owned())
}
