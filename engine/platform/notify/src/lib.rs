//! Notifications: on this computer, and to the phone through Telegram, Slack and e-mail.
//!
//! Features send a [`Notice`] through [`Notifier`]; a test uses [`fake::FakeNotifier`].
//! [`SystemNotifier`] shows it with the notification service of the computer.
use async_trait::async_trait;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

mod email;
pub mod fake;
mod link;
mod native;
mod outcome;
mod slack;
mod smtp;
mod telegram;
mod web;

pub use email::Email;
pub use link::{Link, Secure};
pub use slack::Slack;
pub use telegram::Telegram;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
use linux as host;
#[cfg(target_os = "macos")]
use macos as host;
#[cfg(windows)]
use windows as host;

/// A message for the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    /// Short headline.
    pub title: String,
    /// The text.
    pub body: String,
    /// The download it is about, if any.
    pub download: Option<String>,
}

/// Why a notice was not shown. `detail` is what the service said, without secrets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotifyError {
    /// The user or the system blocks notices (`notify.blocked`).
    Blocked {
        /// What the service said.
        detail: Option<String>,
    },
    /// No service to show notices (`notify.unavailable`).
    Unavailable {
        /// What the service said.
        detail: Option<String>,
    },
}

impl NotifyError {
    /// The stable code of the error.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Blocked { .. } => "notify.blocked",
            Self::Unavailable { .. } => "notify.unavailable",
        }
    }

    /// What the service said, if it said anything.
    pub fn detail(&self) -> Option<&str> {
        match self {
            Self::Blocked { detail } | Self::Unavailable { detail } => detail.as_deref(),
        }
    }
}

/// Shows notices to the user.
#[async_trait]
pub trait Notifier: Send + Sync {
    /// Shows one notice.
    async fn send(&self, notice: &Notice) -> Result<(), NotifyError>;
}

struct Empty;

#[async_trait]
impl Notifier for Empty {
    async fn send(&self, _notice: &Notice) -> Result<(), NotifyError> {
        Err(NotifyError::Unavailable { detail: None })
    }
}

/// The notifier of the system; still empty, it answers `notify.unavailable`.
pub fn system() -> Box<dyn Notifier> {
    Box::new(Empty)
}

/// What the user is told, as the part that talks to the system needs it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Toast {
    pub(crate) title: String,
    pub(crate) body: String,
    /// Play a sound with it.
    pub(crate) sound: bool,
}

/// What a click does; it runs on the thread that waits for the click.
pub(crate) type Click = Box<dyn FnOnce() + Send>;

/// The part that talks to the system: the real one is in `native.rs`, a test brings its own.
pub(crate) trait Backend: Send + Sync {
    /// Shows the toast and returns when the system has it. `on_click` runs later, from another thread, if the user clicks it.
    fn show(&self, toast: &Toast, on_click: Option<Click>) -> Result<(), NotifyError>;
}

/// What a click does, as the caller gave it: it gets the id of the download.
type Open = Arc<dyn Fn(&str) + Send + Sync>;

/// How long `send` waits for the system; a service that hangs must not hold the caller.
const LIMIT: Duration = Duration::from_secs(10);

/// Shows notices with the notification service of the computer: a toast on Windows, the notification centre on macOS and the
/// freedesktop service on Linux.
///
/// A click on a notice about a download calls the handler of [`SystemNotifier::on_click`] with the id of the download.
/// macOS shows the notice without a click, see `macos.rs`.
pub struct SystemNotifier {
    /// Play a sound with every notice: the setting `notify.sound`. It may change while the engine runs.
    pub sound: AtomicBool,
    click: Option<Open>,
    backend: Arc<dyn Backend>,
    limit: Duration,
}

impl SystemNotifier {
    /// A notifier without sound and without a click.
    pub fn new() -> Self {
        Self::over(Arc::new(native::Native))
    }

    fn over(backend: Arc<dyn Backend>) -> Self {
        Self {
            sound: AtomicBool::new(false),
            click: None,
            backend,
            limit: LIMIT,
        }
    }

    /// What a click does: `open` gets the id of the download the notice is about. It runs on a thread of its own.
    pub fn on_click(mut self, open: impl Fn(&str) + Send + Sync + 'static) -> Self {
        self.click = Some(Arc::new(open));
        self
    }

    /// The click of one notice: needs a handler and a download.
    fn click_for(&self, notice: &Notice) -> Option<Click> {
        let id = notice.download.clone()?;
        let open = Arc::clone(self.click.as_ref()?);
        Some(Box::new(move || open(&id)))
    }
}

impl Default for SystemNotifier {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Notifier for SystemNotifier {
    async fn send(&self, notice: &Notice) -> Result<(), NotifyError> {
        let toast = Toast {
            title: notice.title.clone(),
            body: notice.body.clone(),
            sound: self.sound.load(Ordering::SeqCst),
        };
        let on_click = self.click_for(notice);
        let backend = Arc::clone(&self.backend);
        // The calls of the system block (D-Bus, COM), so they run on a thread made for it.
        let shown = tokio::task::spawn_blocking(move || backend.show(&toast, on_click));
        match tokio::time::timeout(self.limit, shown).await {
            Ok(Ok(answer)) => answer,
            _ => Err(NotifyError::Unavailable { detail: None }),
        }
    }
}

#[cfg(test)]
mod tests;
