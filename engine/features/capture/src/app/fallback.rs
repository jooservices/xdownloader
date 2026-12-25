//! Automatic 403 fallback inside the engine: retries a refused capture until one way succeeds or
//! hands it back to the browser via `capture.return`.
use std::sync::Arc;

use xd_core::control::{Downloads, Event, Events, Failure, Stop};
use xd_core::files::Removal;
use xd_store_kit::{Pool, StoreError};

use crate::app::captures;
use crate::domain::capture::{Capture, State};
use crate::domain::fallback::{REFUSED, Try, after, return_event};
use crate::store::{self, RetryData};

/// XDWL-156 (connect like a browser) is not implemented yet; flipping this enables `BrowserLike`.
pub const CAN_BE_LIKE_A_BROWSER: bool = false;

fn refused(capture: Capture, failure: &Failure) -> Capture {
    Capture {
        state: State::Refused,
        reason: Some(failure.code.clone()),
        ..capture
    }
}

/// Advances a waiting capture whose current `download_id` failed with `failure`.
pub(crate) async fn step(
    pool: &Pool,
    downloads: &dyn Downloads,
    events: &Events,
    capture: Capture,
    download_id: &str,
    failure: &Failure,
) -> Result<Capture, StoreError> {
    let Some(state) = store::fallback_state(pool, &capture.id).await? else {
        return Ok(refused(capture, failure));
    };
    let Some(retry) = state.retry else {
        return Ok(refused(capture, failure));
    };
    let Some(way) = after(&state.tried, failure, CAN_BE_LIKE_A_BROWSER) else {
        return Ok(refused(capture, failure));
    };
    let mut tried = state.tried;
    tried.push(way);
    if way == Try::Browser {
        return finish_browser(pool, events, capture, download_id, &tried, &retry.link).await;
    }
    retry_download(pool, downloads, capture, download_id, &tried, retry).await
}

async fn finish_browser(
    pool: &Pool,
    events: &Events,
    capture: Capture,
    download_id: &str,
    tried: &[Try],
    link: &str,
) -> Result<Capture, StoreError> {
    let event = return_event(&capture.id, link);
    if store::finish_return(pool, &capture.id, download_id, REFUSED, tried, &event).await? {
        let _ = events.0.send(event);
        return Ok(Capture {
            state: State::Refused,
            reason: Some(REFUSED.to_owned()),
            ..capture
        });
    }
    Ok(store::find(pool, &capture.id).await?.unwrap_or(capture))
}

async fn retry_download(
    pool: &Pool,
    downloads: &dyn Downloads,
    capture: Capture,
    old_download_id: &str,
    tried: &[Try],
    retry: RetryData,
) -> Result<Capture, StoreError> {
    if !store::begin_retry(pool, &capture.id, old_download_id, tried).await? {
        return Ok(store::find(pool, &capture.id).await?.unwrap_or(capture));
    }
    // Best-effort cleanup of the failed download; some runtimes do not wire remove yet.
    let _ = downloads
        .remove(old_download_id, Some(Removal::Delete), None)
        .await;
    let next = retry.into_full_new()?;
    match downloads.add(next).await {
        Ok(new_id) => attach_or_drop(pool, downloads, capture, new_id).await,
        Err(error) => {
            let code = error.code().to_owned();
            store::refuse_pending(pool, &capture.id, &code).await?;
            Ok(Capture {
                state: State::Refused,
                download_id: None,
                reason: Some(code),
                ..capture
            })
        }
    }
}

async fn attach_or_drop(
    pool: &Pool,
    downloads: &dyn Downloads,
    capture: Capture,
    new_id: String,
) -> Result<Capture, StoreError> {
    if store::attach_download(pool, &capture.id, &new_id).await? {
        return Ok(Capture {
            state: State::Waiting,
            download_id: Some(new_id),
            reason: None,
            ..capture
        });
    }
    // The capture was dropped while the retry download was being created.
    let _ = downloads.remove(&new_id, Some(Removal::Delete), None).await;
    Ok(capture)
}

/// Handles one `Event::Failed` for `download_id` when a waiting capture owns it.
///
/// # Errors
/// The error of the store.
pub async fn on_failed(
    pool: &Pool,
    downloads: &dyn Downloads,
    events: &Events,
    download_id: &str,
    failure: &Failure,
) -> Result<(), StoreError> {
    let Some(capture) = store::find_by_download(pool, download_id).await? else {
        return Ok(());
    };
    let next = step(pool, downloads, events, capture, download_id, failure).await?;
    if next.state == State::Waiting {
        let _ = captures::look(pool, downloads, events, &next.id).await?;
    }
    Ok(())
}

/// Checks every waiting capture against its download (used after a lagged broadcast channel).
///
/// # Errors
/// The error of the store.
pub async fn reconcile_waiting(
    pool: &Pool,
    downloads: &dyn Downloads,
    events: &Events,
) -> Result<(), StoreError> {
    for id in store::waiting_ids(pool).await? {
        let _ = captures::look(pool, downloads, events, &id).await?;
    }
    Ok(())
}

/// Listens for failed downloads on `events` and runs the 403 fallback ladder until `stop` fires.
pub async fn watch(pool: Pool, downloads: Arc<dyn Downloads>, events: Events, mut stop: Stop) {
    let mut rx = events.0.subscribe();
    loop {
        let received = tokio::select! {
            () = stop.wait() => return,
            received = rx.recv() => received,
        };
        match received {
            Ok(Event::Failed { id, failure }) => {
                let _ = on_failed(&pool, downloads.as_ref(), &events, &id, &failure).await;
            }
            Ok(_) => {}
            Err(_) => {
                let _ = reconcile_waiting(&pool, downloads.as_ref(), &events).await;
            }
        }
    }
}
