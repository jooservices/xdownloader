//! The background check of the finished files: which ones are gone, and which entries are old
//! enough to leave the list. The files are never touched; only the list changes.

use std::sync::Arc;

use xd_core::control::{Downloads, Query, State};
use xd_feature_library::{Tidy, TidyRecord, expired};
use xd_store_kit::StoreError;

use crate::commands::now_ms;

/// The most that one page of the core holds.
const PAGE: u16 = 500;

/// Checks every finished download, then takes the old entries out of the list and leaves their
/// files on the disk. Returns how many entries left.
///
/// # Errors
/// The error of the store.
pub async fn run(tidy: &Tidy, downloads: &dyn Downloads, now: i64) -> Result<usize, StoreError> {
    let mut seen: Vec<TidyRecord> = Vec::new();
    let mut after = None;
    loop {
        let page = downloads
            .list(Query {
                states: vec![State::Completed],
                after: after.take(),
                limit: PAGE,
                ..Query::default()
            })
            .await;
        seen.extend(tidy.check(&page.items, now).await?);
        match page.next {
            Some(next) => after = Some(next),
            None => break,
        }
    }
    let mut left = 0;
    for id in expired(&seen, tidy.days(), now) {
        left += usize::from(downloads.remove(&id, None, None).await.is_ok());
    }
    Ok(left)
}

/// Starts a check in the background when the last one is five minutes ago or more.
pub(crate) fn kick(tidy: &Arc<Tidy>, downloads: &Arc<dyn Downloads>) {
    let now = now_ms();
    if !tidy.due(now) {
        return;
    }
    let (tidy, downloads) = (tidy.clone(), downloads.clone());
    tokio::spawn(async move {
        // A failed check is tried again at the next one; nothing is lost.
        let _ = run(&tidy, downloads.as_ref(), now).await;
    });
}
