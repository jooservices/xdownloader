//! System notifications.
//!
//! Features send a [`Notice`] through [`Notifier`]; a test uses [`fake::FakeNotifier`].
use async_trait::async_trait;

pub mod fake;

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
