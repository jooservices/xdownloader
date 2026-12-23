//! The fake notifier for tests: it keeps what was sent.
use crate::{Notice, Notifier, NotifyError};
use async_trait::async_trait;
use std::sync::Mutex;

/// Keeps every notice it is given.
#[derive(Default)]
pub struct FakeNotifier {
    /// Notices in order.
    pub sent: Mutex<Vec<Notice>>,
}

#[async_trait]
impl Notifier for FakeNotifier {
    async fn send(&self, notice: &Notice) -> Result<(), NotifyError> {
        self.sent.lock().unwrap().push(notice.clone());
        Ok(())
    }
}
