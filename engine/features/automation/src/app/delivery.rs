//! Sending the stored events to the webhooks, again and again until one answers 2xx.

use std::sync::Arc;
use std::time::Duration;

use axum::http::Request;
use bytes::Bytes;
use serde_json::json;
use time::OffsetDateTime;
use tokio::time::{sleep, timeout};
use xd_core::control::{Event, Failure, Secret, SecretError, Secrets, Stop};
use xd_core::lane::Lanes;
use xd_core::source::{Purpose, SourceError};
use xd_net_kit::Client;
use xd_store_kit::{Pool, StoreError, StoredEvent, listen, stored_events};

use super::webhook::{payload, signature, wait_after};
use crate::store::{self, Due, Tried};

/// The name of the listener of the outbox.
const LISTENER: &str = "automation.webhooks";

/// How long the receiver has to answer.
const ANSWER_TIME: Duration = Duration::from_secs(10);

/// How often the list of waiting messages is looked at.
const POLL: Duration = Duration::from_millis(500);

/// The module event that tells that the last try failed.
pub const FAILED: &str = "automation.webhook_failed";

/// What a try needs besides the database: the secrets, the lanes and the client.
pub struct Sender {
    secrets: Arc<dyn Secrets>,
    lanes: Arc<dyn Lanes>,
    client: Client,
}

/// The seconds and the milliseconds since 1970.
pub(crate) fn clock() -> (i64, i64) {
    let time = OffsetDateTime::now_utc();
    (
        time.unix_timestamp(),
        i64::try_from(time.unix_timestamp_nanos() / 1_000_000).unwrap_or(0),
    )
}

fn unreachable() -> Failure {
    Failure::new("source.unreachable")
}

fn secret_failure(error: SecretError) -> Failure {
    Failure::new(match error {
        SecretError::Locked => "secrets.locked",
        SecretError::Missing => "secrets.missing",
        SecretError::Denied => "secrets.denied",
    })
}

fn source_failure(error: SourceError) -> Failure {
    match error {
        SourceError::Permanent(failure) => failure,
        SourceError::Transient { .. } | SourceError::Changed | SourceError::AuthRequired => {
            unreachable()
        }
    }
}

fn request(
    url: &str,
    number: i64,
    at: i64,
    sign: &str,
    body: Vec<u8>,
) -> Result<Request<Bytes>, axum::http::Error> {
    Request::post(url)
        .header("Content-Type", "application/json")
        .header("X-XDL-Event", number)
        .header("X-XDL-Time", at)
        .header("X-XDL-Signature", sign)
        .body(Bytes::from(body))
}

impl Sender {
    #[must_use]
    pub fn new(secrets: Arc<dyn Secrets>, lanes: Arc<dyn Lanes>, client: Client) -> Self {
        Self {
            secrets,
            lanes,
            client,
        }
    }

    pub(crate) async fn forget(&self, reference: &str) {
        let _ = self.secrets.remove(reference).await;
    }

    pub(crate) async fn keep(&self, name: &str, value: String) -> Result<String, Failure> {
        self.secrets
            .put(name, Secret(value))
            .await
            .map_err(secret_failure)
    }

    /// One POST of the message. The status of the answer, or why there was none.
    pub(crate) async fn post(
        &self,
        url: &str,
        secret_ref: &str,
        number: i64,
        body: Vec<u8>,
        at: i64,
    ) -> Result<u16, Failure> {
        let secret = self
            .secrets
            .open(secret_ref)
            .await
            .map_err(secret_failure)?;
        let lane = self
            .lanes
            .allowed()
            .into_iter()
            .next()
            .ok_or_else(|| Failure::new("lane.none"))?;
        let sign = format!("sha256={}", signature(&secret, at, &body));
        let mut request = request(url, number, at, &sign, body)
            .map_err(|_| source_failure(xd_net_kit::bad_link()))?;
        request.extensions_mut().insert(Purpose::User);
        let sent = timeout(ANSWER_TIME, self.client.send(&*lane, request)).await;
        let answer = sent.map_err(|_| unreachable())?.map_err(source_failure)?;
        Ok(answer.status().as_u16())
    }
}

/// Tells what became of one try.
fn tried(due: &Due, answer: &Result<u16, Failure>, at: i64) -> Tried {
    let tries = due.tries + 1;
    let status = answer.as_ref().ok().map(|status| i64::from(*status));
    let done = matches!(answer, Ok(200..=299));
    let wait = wait_after(u32::try_from(tries).unwrap_or(u32::MAX));
    let next_at = if done {
        None
    } else {
        wait.map(|seconds| at + seconds)
    };
    let tell = (!done && wait.is_none()).then(|| ended(due, status));
    Tried {
        webhook: due.hook.id.clone(),
        event_id: due.event_id,
        tries,
        next_at,
        status,
        tell,
    }
}

/// The event that tells that the last try failed.
fn ended(due: &Due, status: Option<i64>) -> Event {
    Event::Module {
        name: FAILED.to_owned(),
        version: 1,
        subject: due.hook.id.clone(),
        data: json!({ "event_id": due.event_id, "status": status.or(due.hook.last_status) }),
    }
}

/// A message whose event is gone from the outbox cannot be sent: it is dropped.
fn dropped(due: &Due) -> Tried {
    Tried {
        webhook: due.hook.id.clone(),
        event_id: due.event_id,
        tries: due.tries,
        next_at: None,
        status: None,
        tell: None,
    }
}

async fn attempt(sender: &Sender, due: &Due, stored: &StoredEvent, at: i64) -> Tried {
    let body = payload(stored.id, stored.at, &stored.event);
    let answer = sender
        .post(&due.hook.url, &due.secret_ref, stored.id, body, at)
        .await;
    tried(due, &answer, at)
}

/// Sends every message whose time has come (`now` in seconds) once, and writes down the result.
/// Gives how many were tried.
///
/// # Errors
/// The error of the store.
pub async fn deliver_due(pool: &Pool, sender: &Sender, now: i64) -> Result<usize, StoreError> {
    let waiting = store::due(pool, now).await?;
    if waiting.is_empty() {
        return Ok(0);
    }
    let events = stored_events(pool).await?;
    for due in &waiting {
        let found = events.iter().find(|stored| stored.id == due.event_id);
        let result = match found {
            Some(stored) => attempt(sender, due, stored, now).await,
            None => dropped(due),
        };
        store::record(pool, result).await?;
    }
    Ok(waiting.len())
}

/// Puts a stored event on the list of the webhooks that ask for it.
///
/// # Errors
/// The error of the store.
pub async fn enqueue(pool: &Pool, stored: StoredEvent) -> Result<(), StoreError> {
    store::enqueue(pool, &stored).await
}

async fn deliver_loop(pool: &Pool, sender: &Sender, mut stop: Stop) {
    while !*stop.0.borrow() {
        // A store that fails is asked again at the next look.
        let _ = deliver_due(pool, sender, clock().0).await;
        tokio::select! {
            () = sleep(POLL) => {}
            () = stop.wait() => {}
        }
    }
}

/// Listens to the stored events and sends them until `stop`.
pub async fn run(pool: Pool, sender: Arc<Sender>, stop: Stop) {
    let queue = pool.clone();
    let handle = async move |stored: StoredEvent| enqueue(&queue, stored).await;
    tokio::join!(
        listen(pool.clone(), LISTENER, handle, stop.clone()),
        deliver_loop(&pool, &sender, stop),
    );
}
