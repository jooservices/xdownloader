//! Linux: the notification service of the desktop, spoken to over D-Bus (freedesktop.org Desktop Notifications).
use crate::{Click, Toast};
use notify_rust::{Hint, Notification};

/// The bus says no, for example to a program in a sandbox that has no right to talk to the service.
/// A service that is merely off or away is `notify.unavailable`.
pub(crate) const BLOCKED: &[&str] = &["org.freedesktop.DBus.Error.AccessDenied"];

/// The name of the sound for a job that is done, in the sound theme of the desktop.
const SOUND: &str = "complete";

/// The notice for this system. A click on a notice comes back as the action `default`, so a notice that wants one has to offer it.
pub(crate) fn build(toast: &Toast, clickable: bool) -> Notification {
    let mut notification = Notification::new();
    notification.summary(&toast.title).body(&toast.body);
    if clickable {
        notification.action("default", "default");
    }
    if toast.sound {
        notification.sound_name(SOUND);
    } else {
        notification.hint(Hint::SuppressSound(true));
    }
    notification
}

/// The click that this system can wait for: all of them.
pub(crate) fn clicks(on_click: Option<Click>) -> Option<Click> {
    on_click
}
