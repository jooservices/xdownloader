//! Automatic 403 fallback inside the engine: retries a refused capture until one way succeeds or
//! hands it back to the browser via `capture.return`.
use std::future::Future;
use std::sync::Arc;

use xd_core::control::{Desired, Downloads, Event, Events, Failure, Stop};
use xd_core::files::Removal;
use xd_core::source::Request;
use xd_store_kit::{Pool, StoreError};

use crate::app::captures;
use crate::app::challenge::Challenges;
use crate::domain::capture::{Capture, State};
use crate::domain::challenge::{HUMAN_CHECK, held_event, look_wanted};
use crate::domain::fallback::{REFUSED, Try, after, return_event};
use crate::store::{self, RetryData};

/// The source `http` has a connection that sends the handshake of a browser, so the way
/// `BrowserLike` is tried after the full headers. It is a best effort and not a promise.
pub const CAN_BE_LIKE_A_BROWSER: bool = true;

fn refused(capture: Capture, failure: &Failure) -> Capture {
    Capture {
        state: State::Refused,
        reason: Some(failure.code.clone()),
        ..capture
    }
}

/// Stops and best-effort removes a newly created retry download that could not be attached.
async fn stop_unattached(downloads: &dyn Downloads, id: &str) {
    let _ = downloads.set(id, Desired::Paused, None).await;
    let _ = downloads.remove(id, Some(Removal::Delete), None).await;
}

struct RetryPlan {
    capture: Capture,
    old_download_id: String,
    prev_tried: Vec<Try>,
    way: Try,
    retry: RetryData,
}

/// The download of a capture that failed, and what it asked.
pub(crate) struct Failed<'a> {
    pub(crate) id: &'a str,
    pub(crate) failure: &'a Failure,
    pub(crate) request: &'a Request,
}

/// Holds the failed download for a person to pass the check; `None` when the core would not.
async fn hold_for_check(
    pool: &Pool,
    downloads: &dyn Downloads,
    events: &Events,
    capture: &Capture,
    download_id: &str,
) -> Result<Option<Capture>, StoreError> {
    // A failed download ignores a hold, so the core starts it again and holds it in one step.
    let held = downloads
        .hold_failed(download_id, Failure::new(HUMAN_CHECK))
        .await;
    if held.is_err() {
        return Ok(None);
    }
    let event = held_event(&capture.id, download_id);
    if store::finish_hold(pool, &capture.id, download_id, &event).await? {
        let _ = events.0.send(event);
        return Ok(Some(Capture {
            state: State::Receiving,
            reason: Some(HUMAN_CHECK.to_owned()),
            ..capture.clone()
        }));
    }
    Ok(Some(
        store::find(pool, &capture.id)
            .await?
            .unwrap_or_else(|| capture.clone()),
    ))
}

/// Advances a waiting capture whose download failed and has no saved bytes.
pub(crate) async fn step(
    pool: &Pool,
    downloads: &dyn Downloads,
    events: &Events,
    challenges: &dyn Challenges,
    capture: Capture,
    failed: Failed<'_>,
) -> Result<Capture, StoreError> {
    let Failed {
        id: download_id,
        failure,
        request,
    } = failed;
    let Some(state) = store::fallback_state(pool, &capture.id).await? else {
        return Ok(refused(capture, failure));
    };
    if state.pending.is_some() {
        return Ok(capture);
    }
    let Some(retry) = state.retry else {
        return Ok(refused(capture, failure));
    };
    let next = after(&state.tried, failure, CAN_BE_LIKE_A_BROWSER);
    if look_wanted(failure, next)
        && challenges.present(request).await
        && let Some(held) = hold_for_check(pool, downloads, events, &capture, download_id).await?
    {
        return Ok(held);
    }
    let Some(way) = next else {
        store::clear_retry(pool, &capture.id).await?;
        return Ok(refused(capture, failure));
    };
    if way == Try::Browser {
        let mut tried = state.tried;
        tried.push(way);
        return finish_browser(pool, events, capture, download_id, &tried, &retry.link).await;
    }
    let plan = RetryPlan {
        capture,
        old_download_id: download_id.to_owned(),
        prev_tried: state.tried,
        way,
        retry,
    };
    retry_download(pool, downloads, plan).await
}

async fn finish_browser(
    pool: &Pool,
    events: &Events,
    capture: Capture,
    download_id: &str,
    tried: &[Try],
    link: &str,
) -> Result<Capture, StoreError> {
    let event = return_event(&capture.id, link, tried);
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
    plan: RetryPlan,
) -> Result<Capture, StoreError> {
    let RetryPlan {
        capture,
        old_download_id,
        mut prev_tried,
        way,
        retry,
    } = plan;
    if !store::begin_retry(pool, &capture.id, &old_download_id, &prev_tried, way).await? {
        return Ok(store::find(pool, &capture.id).await?.unwrap_or(capture));
    }
    // Best-effort cleanup of the old failed download; runtime remove is not wired yet.
    let _ = downloads
        .remove(&old_download_id, Some(Removal::Delete), None)
        .await;
    let next = retry.into_full_new(way)?;
    prev_tried.push(way);
    match downloads.add(next).await {
        Ok(new_id) => {
            attach_or_stop(
                pool,
                downloads,
                capture,
                &old_download_id,
                new_id,
                &prev_tried,
            )
            .await
        }
        Err(error) => {
            let code = error.code().to_owned();
            store::refuse_pending(pool, &capture.id, &old_download_id, &code).await?;
            Ok(Capture {
                state: State::Refused,
                download_id: None,
                reason: Some(code),
                ..capture
            })
        }
    }
}

async fn attach_or_stop(
    pool: &Pool,
    downloads: &dyn Downloads,
    capture: Capture,
    old_download_id: &str,
    new_id: String,
    tried: &[Try],
) -> Result<Capture, StoreError> {
    match store::attach_download(pool, &capture.id, old_download_id, &new_id, tried).await {
        Ok(true) => Ok(Capture {
            state: State::Waiting,
            download_id: Some(new_id),
            reason: None,
            ..capture
        }),
        Ok(false) => {
            stop_unattached(downloads, &new_id).await;
            Ok(store::find(pool, &capture.id).await?.unwrap_or(capture))
        }
        Err(error) => {
            stop_unattached(downloads, &new_id).await;
            store::refuse_pending(pool, &capture.id, old_download_id, error.code()).await?;
            Ok(Capture {
                state: State::Refused,
                download_id: None,
                reason: Some(error.code().to_owned()),
                ..capture
            })
        }
    }
}

/// Applies the same progress/completion/fallback checks as `look` for the waiting capture owning
/// `download_id`. A download with saved bytes or completion is confirmed `receiving` and never
/// retried or returned to the browser.
///
/// # Errors
/// The error of the store.
pub async fn on_download(
    pool: &Pool,
    downloads: &dyn Downloads,
    events: &Events,
    challenges: &dyn Challenges,
    download_id: &str,
) -> Result<(), StoreError> {
    let Some(capture) = store::find_by_download(pool, download_id).await? else {
        return Ok(());
    };
    let _ = captures::look(pool, downloads, events, challenges, &capture.id).await?;
    Ok(())
}

/// Checks every waiting capture against its download (used on startup and after channel lag).
///
/// # Errors
/// The error of the store.
pub async fn reconcile_waiting(
    pool: &Pool,
    downloads: &dyn Downloads,
    events: &Events,
    challenges: &dyn Challenges,
) -> Result<(), StoreError> {
    for id in store::waiting_ids(pool).await? {
        let _ = captures::look(pool, downloads, events, challenges, &id).await?;
    }
    Ok(())
}

async fn recover_and_reconcile(
    pool: &Pool,
    downloads: &dyn Downloads,
    events: &Events,
    challenges: &dyn Challenges,
) -> Result<(), StoreError> {
    store::clear_pending(pool).await?;
    reconcile_waiting(pool, downloads, events, challenges).await
}

fn event_download_id(event: &Event) -> Option<&str> {
    match event {
        Event::Failed { id, .. } | Event::Completed { id } | Event::Changed { id, .. } => {
            Some(id.as_str())
        }
        Event::Removed { .. } | Event::Module { .. } => None,
    }
}

/// Subscribes synchronously to `events` so no subsequent event is missed, then recovers any
/// interrupted retries, reconciles waiting captures, and follows download events until `stop`.
pub fn watch(
    pool: Pool,
    downloads: Arc<dyn Downloads>,
    events: Events,
    mut stop: Stop,
    challenges: Arc<dyn Challenges>,
) -> impl Future<Output = ()> + Send {
    let mut rx = events.0.subscribe();
    async move {
        let _ =
            recover_and_reconcile(&pool, downloads.as_ref(), &events, challenges.as_ref()).await;
        loop {
            let received = tokio::select! {
                () = stop.wait() => return,
                received = rx.recv() => received,
            };
            match received {
                Ok(event) => {
                    if let Some(id) = event_download_id(&event) {
                        let _ = on_download(
                            &pool,
                            downloads.as_ref(),
                            &events,
                            challenges.as_ref(),
                            id,
                        )
                        .await;
                    }
                }
                Err(_) => {
                    let _ =
                        reconcile_waiting(&pool, downloads.as_ref(), &events, challenges.as_ref())
                            .await;
                }
            }
        }
    }
}
