//! The use cases of a click: offer it, look at it, drop it.
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};

use xd_core::control::{ControlError, Downloads, New, State as Download};
use xd_core::files::Removal;
use xd_store_kit::{Pool, StoreError};

use crate::domain::capture::{Capture, State};
use crate::store::{self, Claim};

/// The same key within this time is one capture.
pub const WINDOW_MS: i64 = 3_000;

/// Why an offer was not taken.
#[derive(Debug, PartialEq, Eq)]
pub enum Offer {
    /// The engine does not take it; the code says why.
    Refused(String),
    /// The store failed.
    Store(StoreError),
}

impl From<StoreError> for Offer {
    fn from(error: StoreError) -> Self {
        Self::Store(error)
    }
}

fn new_id() -> String {
    let part = || RandomState::new().build_hasher().finish();
    format!("cap_{:016x}{:010x}", part(), part() & 0xff_ffff_ffff)
}

async fn start(
    pool: &Pool,
    downloads: &dyn Downloads,
    id: String,
    new: New,
) -> Result<Capture, Offer> {
    let (state, download_id, reason) = match downloads.add(new).await {
        Ok(download) => (State::Waiting, Some(download), None),
        Err(error) => (State::Refused, None, Some(error.code().to_owned())),
    };
    let made = Capture {
        id,
        state,
        download_id,
        reason,
    };
    store::save(pool, &made).await?;
    refusal(made)
}

/// A refused capture is an error of the offer, every other one is the answer.
fn refusal(capture: Capture) -> Result<Capture, Offer> {
    if capture.state == State::Refused {
        return Err(Offer::Refused(capture.reason.unwrap_or_default()));
    }
    Ok(capture)
}

/// Makes a download of the click, once for the key within [`WINDOW_MS`].
///
/// # Errors
/// [`Offer::Refused`] when the core says no, also for a repeated key whose first try was refused.
pub async fn offer(
    pool: &Pool,
    downloads: &dyn Downloads,
    key: &str,
    new: New,
    now: i64,
) -> Result<Capture, Offer> {
    let id = new_id();
    match store::claim(pool, key, &id, now, now - WINDOW_MS).await? {
        Claim::Again(known) => refusal(known),
        Claim::Fresh => start(pool, downloads, id, new).await,
    }
}

/// What the download says about a capture that is still waiting.
async fn follow(
    pool: &Pool,
    downloads: &dyn Downloads,
    mut capture: Capture,
) -> Result<Capture, StoreError> {
    let Some(id) = capture.download_id.clone() else {
        return Ok(capture);
    };
    let snapshot = downloads.get(&id).await;
    match snapshot {
        None => {
            capture.state = State::Refused;
            capture.reason = Some("download.missing".to_owned());
        }
        Some(found) if found.done > 0 || found.state == Download::Completed => {
            capture.state = State::Receiving;
            store::save(pool, &capture).await?;
        }
        Some(found) if found.state == Download::Failed => {
            capture.state = State::Refused;
            capture.reason = Some(
                found
                    .failure
                    .map_or_else(|| "download.failed".to_owned(), |f| f.code),
            );
        }
        Some(_) => {}
    }
    Ok(capture)
}

/// The capture and how far its download is; `None` for an unknown id. Receiving is final.
///
/// # Errors
/// The error of the store.
pub async fn look(
    pool: &Pool,
    downloads: &dyn Downloads,
    id: &str,
) -> Result<Option<Capture>, StoreError> {
    match store::find(pool, id).await? {
        Some(capture) if capture.state == State::Waiting => {
            follow(pool, downloads, capture).await.map(Some)
        }
        other => Ok(other),
    }
}

/// Drops a capture that has no data yet, and its download. `Ok(false)` for an unknown id.
///
/// # Errors
/// [`Dropped::Confirmed`] after the state receiving, or the error of the store.
pub async fn drop_capture(
    pool: &Pool,
    downloads: &dyn Downloads,
    id: &str,
) -> Result<bool, Dropped> {
    let Some(capture) = look(pool, downloads, id).await? else {
        return Ok(false);
    };
    if capture.state == State::Receiving {
        return Err(Dropped::Confirmed);
    }
    if let Some(download) = capture.download_id {
        match downloads
            .remove(&download, Some(Removal::Delete), None)
            .await
        {
            // A download that is already gone is what is wanted.
            Ok(()) | Err(ControlError::NotFound) => {}
            Err(error) => return Err(Dropped::Control(error)),
        }
    }
    store::remove(pool, id).await?;
    Ok(true)
}

/// Why a capture was not dropped.
#[derive(Debug, PartialEq, Eq)]
pub enum Dropped {
    /// The engine owns the download now.
    Confirmed,
    /// The core could not remove the download; the capture stays.
    Control(ControlError),
    /// The store failed.
    Store(StoreError),
}

impl From<StoreError> for Dropped {
    fn from(error: StoreError) -> Self {
        Self::Store(error)
    }
}
