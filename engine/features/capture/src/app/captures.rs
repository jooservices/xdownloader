//! The use cases of a click: offer it, look at it, drop it.
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};

use xd_core::control::{ControlError, Downloads, Events, Failure, New, State as Download};
use xd_core::files::Removal;
use xd_store_kit::{Pool, StoreError};

use crate::app::challenge::Challenges;
use crate::app::fallback::{self, Failed};
use crate::domain::capture::{Capture, State};
use crate::domain::fallback::plain_request;
use crate::domain::input::proxy_refusal;
use crate::store::{self, Claim, RetryData};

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
    mut new: New,
) -> Result<Capture, Offer> {
    if let Some(reason) = proxy_refusal(&new.request) {
        let made = Capture {
            id,
            state: State::Refused,
            download_id: None,
            reason: Some(reason.to_owned()),
        };
        store::save_started(pool, &made, None).await?;
        return refusal(made);
    }
    let retry = RetryData::from_new(&new);
    new.request = plain_request(new.request);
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
    let saved_retry = (made.state == State::Waiting).then_some(&retry);
    store::save_started(pool, &made, saved_retry).await?;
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
    events: &Events,
    challenges: &dyn Challenges,
    mut capture: Capture,
) -> Result<Capture, StoreError> {
    loop {
        let Some(id) = capture.download_id.clone() else {
            return Ok(capture);
        };
        let Some(found) = downloads.get(&id).await else {
            return Ok(Capture {
                state: State::Refused,
                reason: Some("download.missing".to_owned()),
                ..capture
            });
        };
        if found.done > 0 || found.state == Download::Completed {
            capture.state = State::Receiving;
            store::save(pool, &capture).await?;
            return Ok(capture);
        }
        if found.state != Download::Failed {
            return Ok(capture);
        }
        let failure = found
            .failure
            .clone()
            .unwrap_or_else(|| Failure::new("download.failed"));
        let failed = Failed {
            id: &id,
            failure: &failure,
            request: &found.request,
        };
        let next = fallback::step(pool, downloads, events, challenges, capture, failed).await?;
        let retried = next.state == State::Waiting && next.download_id.as_deref() != Some(&id);
        if !retried {
            return Ok(next);
        }
        capture = next;
    }
}

/// The capture and how far its download is; `None` for an unknown id. Receiving is final.
///
/// # Errors
/// The error of the store.
pub async fn look(
    pool: &Pool,
    downloads: &dyn Downloads,
    events: &Events,
    challenges: &dyn Challenges,
    id: &str,
) -> Result<Option<Capture>, StoreError> {
    match store::find(pool, id).await? {
        Some(capture) if capture.state == State::Waiting => {
            follow(pool, downloads, events, challenges, capture)
                .await
                .map(Some)
        }
        other => Ok(other),
    }
}

async fn is_confirmed(
    pool: &Pool,
    downloads: &dyn Downloads,
    capture: &Capture,
) -> Result<bool, StoreError> {
    if capture.state == State::Receiving {
        return Ok(true);
    }
    let Some(id) = &capture.download_id else {
        return Ok(false);
    };
    let Some(found) = downloads.get(id).await else {
        return Ok(false);
    };
    if found.done > 0 || found.state == Download::Completed {
        let confirmed = Capture {
            state: State::Receiving,
            ..capture.clone()
        };
        store::save(pool, &confirmed).await?;
        return Ok(true);
    }
    Ok(false)
}

/// Drops a capture that has no data yet, and its download. `Ok(false)` for an unknown id.
///
/// Deletion is conditioned on the observed download association; if a fallback retry attaches a
/// new download concurrently, the capture is re-read so the new download is confirmed or removed.
///
/// # Errors
/// [`Dropped::Confirmed`] after the state receiving, or the error of the store.
pub async fn drop_capture(
    pool: &Pool,
    downloads: &dyn Downloads,
    id: &str,
) -> Result<bool, Dropped> {
    loop {
        let Some(capture) = store::find(pool, id).await? else {
            return Ok(false);
        };
        if is_confirmed(pool, downloads, &capture).await? {
            return Err(Dropped::Confirmed);
        }
        if let Some(download) = &capture.download_id {
            match downloads
                .remove(download, Some(Removal::Delete), None)
                .await
            {
                // A download that is already gone is what is wanted.
                Ok(()) | Err(ControlError::NotFound) => {}
                Err(error) => return Err(Dropped::Control(error)),
            }
        }
        if store::remove_if(pool, id, capture.download_id.as_deref()).await? {
            return Ok(true);
        }
    }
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
