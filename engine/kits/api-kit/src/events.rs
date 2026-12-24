//! Live events and progress: `GET /api/v1/events` as server-sent events.
//!
//! A client that was away asks with the header `Last-Event-ID` and gets the events it missed from
//! the table `kit_event`, once and in order, and then the events that happen. Beside them it gets
//! the newest progress of the downloads, at most four times a second.
//!
//! [`Live`] is the feed: a module gives its [`Routes`], the engine runs it, and the progress comes
//! from a [`ProgressHub`] that the core fills.

mod buffer;

use std::collections::{HashMap, HashSet, VecDeque};
use std::convert::Infallible;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use axum::Extension;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::sse::{Event as Frame, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use futures_util::stream::unfold;
use futures_util::{Stream, StreamExt};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use tokio::time::{MissedTickBehavior, interval};
use utoipa::IntoParams;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use xd_core::control::{Event, Stop};
use xd_store_kit::{Pool, StoreError, StoredEvent, listen};

use crate::{ApiState, Problem, Routes};
use buffer::{Mailbox, Message};

/// How often the newest progress is sent.
const PROGRESS_EVERY: Duration = Duration::from_millis(250);
/// How long a connection may be silent before it gets a comment line.
const COMMENT_EVERY: Duration = Duration::from_secs(15);
/// Missed events that are read from the table at once.
const PAGE: i64 = 256;
/// The name under which the feed follows the stored events.
const LISTENER: &str = "api-kit.events";

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // A panic of another holder poisons the lock; what it guards is still sound.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How far one download is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Progress {
    /// The download.
    pub id: String,
    /// Bytes that are done.
    pub done: u64,
    /// `None` while the size is unknown.
    pub size: Option<u64>,
    /// Speed now.
    pub bytes_per_sec: u64,
    /// `None` while it cannot be told.
    pub left_seconds: Option<u64>,
}

/// The newest progress of every download that changed since it was taken last.
///
/// The core puts what it knows as often as it likes; the feed takes it four times a second.
#[derive(Debug, Default)]
pub struct ProgressHub {
    latest: Mutex<HashMap<String, Progress>>,
    /// The speed of every download that moves; a summary reads it without taking it away.
    speeds: Mutex<HashMap<String, u64>>,
}

impl ProgressHub {
    /// An empty hub.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Keeps this as the newest progress of its download; an older one that was not taken is gone.
    pub fn put(&self, p: Progress) {
        let mut speeds = locked(&self.speeds);
        if p.bytes_per_sec == 0 {
            speeds.remove(&p.id);
        } else {
            speeds.insert(p.id.clone(), p.bytes_per_sec);
        }
        drop(speeds);
        locked(&self.latest).insert(p.id.clone(), p);
    }

    /// The last speed that was put for this download; 0 when it stands still or is unknown. Taking
    /// the changed progress does not clear it.
    #[must_use]
    pub fn speed_of(&self, id: &str) -> u64 {
        locked(&self.speeds).get(id).copied().unwrap_or(0)
    }

    /// The newest progress of every download that was put since the last call, ordered by id.
    #[must_use]
    pub fn take_changed(&self) -> Vec<Progress> {
        let mut changed: Vec<Progress> = std::mem::take(&mut *locked(&self.latest))
            .into_values()
            .collect();
        changed.sort_unstable_by(|a, b| a.id.cmp(&b.id));
        changed
    }
}

/// The clients that listen now, and whether the feed has ended.
#[derive(Default)]
struct Clients {
    list: Vec<Weak<Mailbox>>,
    closed: bool,
}

struct Shared {
    hub: Arc<ProgressHub>,
    clients: Mutex<Clients>,
}

/// The feed of live events and progress: it keeps a buffer for every client that listens and fills
/// it from the stored events and from the [`ProgressHub`].
///
/// Give [`Live::routes`] to the assembly of the API and run [`Live::run`] while the engine runs.
/// A feed runs once: after [`Live::run`] has ended, new clients get what is stored and then the end.
#[derive(Clone)]
pub struct Live(Arc<Shared>);

impl Live {
    /// A feed that sends the progress of `hub`.
    #[must_use]
    pub fn new(hub: Arc<ProgressHub>) -> Self {
        Self(Arc::new(Shared {
            hub,
            clients: Mutex::default(),
        }))
    }

    /// The route `GET /api/v1/events`, as the module `events`.
    #[must_use]
    pub fn routes(&self) -> Routes {
        Routes {
            module: "events",
            router: OpenApiRouter::new()
                .routes(routes!(get_events))
                .layer(Extension(self.clone())),
        }
    }

    /// Follows the stored events and sends the progress every 250 ms until `stop` ends, by its value
    /// or because its sender is gone; then every stream ends. The tables of the outbox must exist:
    /// call `xd_store_kit::prepare` first.
    pub async fn run(&self, pool: Pool, mut stop: Stop) {
        // `listen` looks at the value of its stop only and would never end when the sender is gone,
        // so it gets a stop that always ends by its value.
        let (end, ended) = watch::channel(false);
        let relay = async {
            stop.wait().await;
            end.send_replace(true);
        };
        let live = self.clone();
        let handle = async move |stored: StoredEvent| {
            live.deliver(&stored);
            Ok::<(), StoreError>(())
        };
        let follow = listen(pool, LISTENER, handle, Stop(ended.clone()));
        tokio::join!(relay, follow, self.tick(Stop(ended)));
        self.close();
    }

    async fn tick(&self, mut stop: Stop) {
        let mut every = interval(PROGRESS_EVERY);
        // A late tick must not be followed by quick ones: a client gets four messages a second at most.
        every.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = every.tick() => self.send_progress(),
                () = stop.wait() => return,
            }
        }
    }

    /// The buffers that exist now.
    fn mailboxes(&self) -> Vec<Arc<Mailbox>> {
        let clients = locked(&self.0.clients);
        clients.list.iter().filter_map(Weak::upgrade).collect()
    }

    fn deliver(&self, stored: &StoredEvent) {
        let kind = kind(&stored.event);
        let message = Message::event(stored.id, json(&stored.event));
        self.mailboxes()
            .iter()
            .filter(|mailbox| mailbox.wants(kind))
            .for_each(|mailbox| mailbox.push(message.clone()));
    }

    fn send_progress(&self) {
        let changed = self.0.hub.take_changed();
        if changed.is_empty() {
            return;
        }
        let message = Message::progress(json(&changed));
        for mailbox in self.mailboxes() {
            mailbox.push(message.clone());
        }
    }

    /// A buffer for a new client. Buffers of clients that left are forgotten on the way.
    fn register(&self, kinds: Option<HashSet<String>>) -> Arc<Mailbox> {
        let mailbox = Arc::new(Mailbox::new(kinds));
        let mut clients = locked(&self.0.clients);
        clients.list.retain(|client| client.strong_count() > 0);
        if clients.closed {
            mailbox.close();
        } else {
            clients.list.push(Arc::downgrade(&mailbox));
        }
        mailbox
    }

    /// The feed ends: every buffer is closed, so every stream ends.
    fn close(&self) {
        let mut clients = locked(&self.0.clients);
        clients.closed = true;
        let list = std::mem::take(&mut clients.list);
        drop(clients);
        list.iter()
            .filter_map(Weak::upgrade)
            .for_each(|mailbox| mailbox.close());
    }
}

/// The name of the kind of a stored event, as the API writes it.
fn kind(event: &Event) -> &'static str {
    match event {
        Event::Completed { .. } => "completed",
        Event::Failed { .. } => "failed",
        Event::Changed { .. } => "changed",
        Event::Removed { .. } => "removed",
        Event::Module { .. } => "module",
    }
}

/// The text that is sent as `data`; shared by every client.
fn json(value: &impl Serialize) -> Arc<str> {
    serde_json::to_string(value).unwrap_or_default().into()
}

/// What the client asks for in the query.
#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct Params {
    /// Only these kinds of events, for example `completed,failed`; progress is always sent.
    kinds: Option<String>,
}

impl Params {
    /// The kinds that are asked for; `None` when none is named, which means all of them.
    fn kinds(&self) -> Option<HashSet<String>> {
        let kinds: HashSet<String> = self
            .kinds
            .iter()
            .flat_map(|text| text.split(','))
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .collect();
        (!kinds.is_empty()).then_some(kinds)
    }
}

fn expired() -> Problem {
    Problem::new(StatusCode::GONE, "events.expired")
}

/// The number of the last event the client got. A header that is no number cannot be continued
/// from, so it is answered like a number that is too old.
fn last_event_id(headers: &HeaderMap) -> Result<Option<i64>, Problem> {
    let Some(value) = headers.get("last-event-id") else {
        return Ok(None);
    };
    let text = value.to_str().unwrap_or("-");
    if text.is_empty() {
        return Ok(None);
    }
    text.parse::<i64>()
        .ok()
        .filter(|number| *number >= 0)
        .map(Some)
        .ok_or_else(expired)
}

/// The smallest number in the table, if there is one, and the newest, or 0.
async fn bounds(pool: &Pool) -> Result<(Option<i64>, i64), StoreError> {
    pool.read(|connection| {
        connection
            .query_row(
                "SELECT MIN(id), COALESCE(MAX(id), 0) FROM kit_event",
                [],
                |row| <(Option<i64>, i64)>::try_from(row),
            )
            .map_err(StoreError::from)
    })
    .await
}

/// The number after which the table is read for a client: its own, but not beyond the newest event.
/// A number below the smallest in the table cannot be continued: events are gone.
fn start(from: Option<i64>, smallest: Option<i64>, newest: i64) -> Result<i64, Problem> {
    match from {
        Some(number) if smallest.is_some_and(|smallest| number < smallest) => Err(expired()),
        Some(number) => Ok(number.min(newest)),
        None => Ok(newest),
    }
}

/// Rows of the table after `after` up to `newest`, at most one page.
async fn read_page(pool: &Pool, after: i64, newest: i64) -> Result<Vec<(i64, String)>, StoreError> {
    pool.read(move |connection| {
        let mut statement = connection.prepare(
            "SELECT id, json FROM kit_event WHERE id > ?1 AND id <= ?2 ORDER BY id LIMIT ?3",
        )?;
        statement
            .query_map(params![after, newest, PAGE], |row| {
                <(i64, String)>::try_from(row)
            })
            .and_then(Iterator::collect)
            .map_err(StoreError::from)
    })
    .await
}

/// A row of the table as a message; `None` when it is not an event this version knows or the
/// client does not want its kind.
fn stored(id: i64, text: &str, mailbox: &Mailbox) -> Option<Message> {
    let event: Event = serde_json::from_str(text).ok()?;
    mailbox
        .wants(kind(&event))
        .then(|| Message::event(id, json(&event)))
}

/// What one connection sends: the events it missed, read page by page while the client reads,
/// and then what its buffer gets.
struct Session {
    pool: Pool,
    mailbox: Arc<Mailbox>,
    /// The rows up to this number are read.
    after: i64,
    /// The newest event that is read from the table; the later ones come into the buffer.
    newest: i64,
    page: VecDeque<Message>,
}

impl Session {
    async fn next(&mut self) -> Option<Message> {
        loop {
            if let Some(message) = self.page.pop_front() {
                return Some(message);
            }
            if self.after >= self.newest {
                return self.mailbox.next().await;
            }
            self.read().await?;
        }
    }

    /// The next page of the table. `None` when the table cannot be read: the connection ends and
    /// the client comes back with its last number.
    async fn read(&mut self) -> Option<()> {
        let rows = read_page(&self.pool, self.after, self.newest).await.ok()?;
        self.after = rows.last().map_or(self.newest, |(id, _)| *id);
        let mailbox = &self.mailbox;
        let messages = rows
            .iter()
            .filter_map(|(id, text)| stored(*id, text, mailbox));
        self.page.extend(messages);
        Some(())
    }
}

/// The messages of a session as a stream. It is fused: a body that is polled after its end answers
/// the end again and does not panic.
fn feed(session: Session) -> impl Stream<Item = Result<Frame, Infallible>> {
    unfold(session, |mut session| async move {
        let message = session.next().await?;
        Some((Ok(message.frame()), session))
    })
    .fuse()
}

/// Server-sent events. `id:` is the number of the stored event, `event:` is `event` or `progress`,
/// `data:` is Event or Progress[]. Progress has no id, at most 4 per second. After 410 the client
/// reads the list again.
#[utoipa::path(
    get,
    path = "/events",
    operation_id = "getEvents",
    tag = "events",
    params(Params, ("Last-Event-ID" = Option<String>, Header)),
    responses(
        (status = 200, description = "Done", content_type = "text/event-stream", body = String),
        (status = 410, description = "events.expired", content_type = "application/problem+json", body = Problem),
    ),
)]
async fn get_events(
    State(api): State<ApiState>,
    Extension(live): Extension<Live>,
    Query(params): Query<Params>,
    headers: HeaderMap,
) -> Result<Response, Problem> {
    let from = last_event_id(&headers)?;
    // The buffer exists before the table is read, so no event falls between the two.
    let mailbox = live.register(params.kinds());
    let (smallest, newest) = bounds(&api.pool).await?;
    let after = start(from, smallest, newest)?;
    mailbox.start_after(newest);
    let session = Session {
        pool: api.pool,
        mailbox,
        after,
        newest,
        page: VecDeque::new(),
    };
    let keep_alive = KeepAlive::new().interval(COMMENT_EVERY);
    Ok(Sse::new(feed(session))
        .keep_alive(keep_alive)
        .into_response())
}
