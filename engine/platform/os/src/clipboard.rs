//! System clipboard reading, failing soft when no desktop session is available.
use async_trait::async_trait;

/// Reads plain text from the clipboard.
///
/// Clipboard content is private: implementations must never log or persist it and must return
/// `None` when the clipboard is empty, holds non-text data, or cannot be opened (such as on a
/// headless server).
#[async_trait]
pub trait Clipboard: Send + Sync {
    /// Returns the current UTF-8 text on the clipboard, or `None` when unavailable.
    async fn text(&self) -> Option<String>;
}

/// System clipboard adapter backed by `arboard`.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClipboard;

fn read_text() -> Option<String> {
    let mut clipboard = arboard::Clipboard::new().ok()?;
    clipboard.get_text().ok()
}

#[async_trait]
impl Clipboard for SystemClipboard {
    async fn text(&self) -> Option<String> {
        tokio::task::spawn_blocking(read_text).await.ok().flatten()
    }
}

/// Returns the clipboard adapter for this operating system.
#[must_use]
pub fn system() -> Box<dyn Clipboard> {
    Box::new(SystemClipboard)
}
