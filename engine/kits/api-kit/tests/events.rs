//! Live events and progress: `GET /api/v1/events`.
//!
//! The clock of every test that waits is paused, so two seconds of "test time" cost nothing and
//! every message arrives at the moment the code sends it.

mod common;

use std::ops::RangeInclusive;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderValue, Request, Response, StatusCode, header};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep, timeout, timeout_at};
use tower::ServiceExt;
use xd_api_kit::{Live, Progress, ProgressHub, Switch, assemble, assemble_with, compare, document};
use xd_core::control::{Event, Failure, Stop};
use xd_store_kit::Pool;

const SECOND: Duration = Duration::from_secs(1);

// ---------------------------------------------------------------- what a client reads

/// One message of the stream as a client reads it.
#[derive(Debug, Default)]
struct Sse {
    id: Option<String>,
    event: Option<String>,
    data: Option<String>,
    comment: bool,
}

impl Sse {
    /// A message from the bytes of one frame of the body.
    fn parse(bytes: &[u8]) -> Self {
        let text = std::str::from_utf8(bytes).expect("utf8");
        assert!(
            text.ends_with("\n\n"),
            "a message ends with an empty line: {text:?}"
        );
        let mut message = Self::default();
        for line in text.trim_end().lines() {
            let (name, value) = line.split_once(':').expect("a line has a colon");
            let value = value.strip_prefix(' ').unwrap_or(value).to_string();
            match name {
                "" => message.comment = true,
                "id" => message.id = Some(value),
                "event" => message.event = Some(value),
                "data" => message.data = Some(value),
                other => panic!("unknown field {other}"),
            }
        }
        message
    }

    fn json(&self) -> Value {
        serde_json::from_str(self.data.as_deref().expect("data")).expect("json")
    }

    fn is_event(&self) -> bool {
        self.event.as_deref() == Some("event")
    }

    fn is_progress(&self) -> bool {
        self.event.as_deref() == Some("progress")
    }
}

enum Next {
    Item(Sse),
    Silence,
    End,
}

struct Client(Body);

impl Client {
    async fn next(&mut self, within: Duration) -> Next {
        match timeout(within, self.0.frame()).await {
            Err(_) => Next::Silence,
            Ok(None) => Next::End,
            Ok(Some(frame)) => Next::Item(Sse::parse(
                &frame.expect("frame").into_data().expect("data"),
            )),
        }
    }

    /// Everything that arrives until the stream ends or a second goes by without a message.
    /// Comment lines are not messages.
    async fn quiet(&mut self) -> Vec<Sse> {
        let mut all = Vec::new();
        loop {
            match self.next(SECOND).await {
                Next::Item(item) if item.comment => {}
                Next::Item(item) => all.push(item),
                Next::Silence | Next::End => return all,
            }
        }
    }

    /// The messages that arrive before `deadline`, with the time of each.
    async fn until(&mut self, deadline: Instant) -> Vec<(Instant, Sse)> {
        let mut all = Vec::new();
        while let Ok(Some(frame)) = timeout_at(deadline, self.0.frame()).await {
            let message = Sse::parse(&frame.expect("frame").into_data().expect("data"));
            all.push((Instant::now(), message));
        }
        all
    }

    async fn ended(&mut self) -> bool {
        matches!(self.next(SECOND).await, Next::End)
    }
}

fn ids<'a>(items: impl IntoIterator<Item = &'a Sse>) -> Vec<String> {
    let id = |item: &Sse| item.id.clone().expect("an event has a number");
    items.into_iter().map(id).collect()
}

fn numbers(range: RangeInclusive<u64>) -> Vec<String> {
    range.map(|n| n.to_string()).collect()
}

fn events_of(items: &[Sse]) -> Vec<&Sse> {
    items.iter().filter(|item| item.is_event()).collect()
}

fn progress_of(items: &[Sse]) -> Vec<&Sse> {
    items.iter().filter(|item| item.is_progress()).collect()
}

// ---------------------------------------------------------------- the engine in a test

/// The feed on a router, with a database in a temporary folder.
struct Rig {
    _dir: TempDir,
    pool: Pool,
    hub: Arc<ProgressHub>,
    live: Live,
    router: Router,
    stop: watch::Sender<bool>,
    ending: watch::Receiver<bool>,
    task: Option<JoinHandle<()>>,
}

impl Rig {
    /// A database that is not prepared and a feed that does not run.
    async fn open() -> Self {
        let (dir, state) = common::state().await;
        let pool = state.pool.clone();
        let hub = Arc::new(ProgressHub::new());
        let live = Live::new(Arc::clone(&hub));
        let (router, _) = assemble(vec![live.routes()], state);
        let (stop, ending) = watch::channel(false);
        Self {
            _dir: dir,
            pool,
            hub,
            live,
            router,
            stop,
            ending,
            task: None,
        }
    }

    async fn prepare(&self) {
        xd_store_kit::prepare(&self.pool).await.expect("prepare");
    }

    fn run(&mut self) {
        let (live, pool) = (self.live.clone(), self.pool.clone());
        let stop = Stop(self.ending.clone());
        self.task = Some(tokio::spawn(async move { live.run(pool, stop).await }));
    }

    /// The tables are made and the feed does not run: for the tests that read the store only.
    async fn stored() -> Self {
        let rig = Self::open().await;
        rig.prepare().await;
        rig
    }

    /// What the engine does: the tables are made and the feed runs.
    async fn start() -> Self {
        let mut rig = Self::stored().await;
        rig.run();
        rig
    }

    /// The engine stops and the feed ends.
    async fn end(&mut self) {
        self.stop.send(true).expect("the feed listens");
        self.task
            .take()
            .expect("the feed runs")
            .await
            .expect("it ends");
    }

    /// The sender of the stop is gone without a word.
    async fn abandon(&mut self) {
        self.stop = watch::channel(false).0;
        self.task
            .take()
            .expect("the feed runs")
            .await
            .expect("it ends");
    }

    async fn sql(&self, text: &'static str) {
        let run = self.pool.write(move |tx| Ok(tx.execute_batch(text)?));
        run.await.expect("sql");
    }

    /// Stores an event and gives its number.
    async fn append(&self, event: Event) -> i64 {
        let write = self.pool.write(move |tx| xd_store_kit::append(tx, &event));
        write.await.expect("append")
    }

    /// Stores `count` events with one commit.
    async fn append_many(&self, count: u64) {
        let write = self.pool.write(move |tx| {
            for n in 0..count {
                xd_store_kit::append(tx, &changed("dl_many", n))?;
            }
            Ok(())
        });
        write.await.expect("append many");
    }

    async fn request(&self, request: Request<Body>) -> Response<Body> {
        self.router
            .clone()
            .oneshot(request)
            .await
            .expect("response")
    }

    async fn get(&self, query: &str, last: Option<HeaderValue>) -> Response<Body> {
        let mut request = Request::builder().uri(format!("/api/v1/events{query}"));
        if let Some(number) = last {
            request = request.header("last-event-id", number);
        }
        self.request(request.body(Body::empty()).expect("request"))
            .await
    }

    /// A client whose connection is accepted.
    async fn client(&self, query: &str, last: Option<HeaderValue>) -> Client {
        let response = self.get(query, last).await;
        assert_eq!(response.status(), StatusCode::OK);
        Client(response.into_body())
    }

    /// The answer of a connection that is refused: status and body.
    async fn refused(&self, last: Option<HeaderValue>) -> (StatusCode, Value) {
        let response = self.get("", last).await;
        let status = response.status();
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            "application/problem+json"
        );
        let bytes = response
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes();
        (status, serde_json::from_slice(&bytes).expect("json"))
    }
}

fn last(number: &str) -> Option<HeaderValue> {
    Some(HeaderValue::from_str(number).expect("header value"))
}

fn changed(id: &str, revision: u64) -> Event {
    Event::Changed {
        id: id.to_string(),
        revision,
    }
}

fn completed(id: &str) -> Event {
    Event::Completed { id: id.to_string() }
}

fn failed(id: &str) -> Event {
    Event::Failed {
        id: id.to_string(),
        failure: Failure::new("disk.full").with("missing_bytes", 5),
    }
}

fn removed(id: &str) -> Event {
    Event::Removed { id: id.to_string() }
}

fn module(name: &str) -> Event {
    Event::Module {
        name: name.to_string(),
        version: 2,
        subject: "job_1".to_string(),
        data: json!({"left": 3}),
    }
}

fn progress(download: u64, done: u64) -> Progress {
    Progress {
        id: format!("dl_{download:03}"),
        done,
        size: Some(1_000_000),
        bytes_per_sec: 10,
        left_seconds: Some(5),
    }
}

fn problem_of(status: StatusCode, code: &str, body: &Value) {
    assert_eq!(body["status"], status.as_u16());
    assert_eq!(body["code"], code);
    assert_eq!(body["type"], "about:blank");
    assert_eq!(body["values"], json!({}));
}

// ---------------------------------------------------------------- AC1: missed events

#[tokio::test(start_paused = true)]
async fn test_missed_events_arrive_once_and_in_order_ac1() {
    let rig = Rig::start().await;
    for revision in 1..=5 {
        rig.append(changed("dl_a", revision)).await;
    }
    let mut client = rig.client("", last("3")).await;
    let items = client.quiet().await;
    assert_eq!(ids(&items), ["4", "5"]);
    assert!(items.iter().all(Sse::is_event));
    assert_eq!(
        items[0].json(),
        json!({"kind": "changed", "id": "dl_a", "revision": 4})
    );
    assert_eq!(
        items[1].json(),
        json!({"kind": "changed", "id": "dl_a", "revision": 5})
    );
    // The events that happen later follow, and nothing is sent twice.
    rig.append(changed("dl_a", 6)).await;
    assert_eq!(ids(&client.quiet().await), ["6"]);
    assert!(client.quiet().await.is_empty());
}

#[tokio::test(start_paused = true)]
async fn test_an_event_that_the_feed_hands_over_late_is_not_sent_twice_ac1() {
    let mut rig = Rig::stored().await;
    for revision in 1..=5 {
        rig.append(changed("dl_a", revision)).await;
    }
    let mut client = rig.client("", last("3")).await;
    // Only now the feed hands the events 1 to 5 to everybody who listens.
    rig.run();
    assert_eq!(ids(&client.quiet().await), ["4", "5"]);
    rig.append(changed("dl_a", 6)).await;
    assert_eq!(ids(&client.quiet().await), ["6"]);
}

#[tokio::test(start_paused = true)]
async fn test_a_missed_list_longer_than_a_page_arrives_whole_and_in_order_ac1() {
    let rig = Rig::stored().await;
    rig.append_many(600).await;
    let mut client = rig.client("", last("10")).await;
    assert_eq!(ids(&client.quiet().await), numbers(11..=600));
}

#[tokio::test(start_paused = true)]
async fn test_a_client_without_a_last_event_id_gets_only_the_new_events() {
    let rig = Rig::start().await;
    for revision in 1..=3 {
        rig.append(changed("dl_a", revision)).await;
    }
    let mut first = rig.client("", None).await;
    let mut empty = rig.client("", last("")).await;
    assert!(first.quiet().await.is_empty());
    rig.append(changed("dl_a", 4)).await;
    assert_eq!(ids(&first.quiet().await), ["4"]);
    assert_eq!(ids(&empty.quiet().await), ["4"]);
}

#[tokio::test(start_paused = true)]
async fn test_a_last_event_id_beyond_the_newest_event_counts_as_the_newest() {
    let rig = Rig::start().await;
    for revision in 1..=3 {
        rig.append(changed("dl_a", revision)).await;
    }
    let mut client = rig.client("", last("99")).await;
    assert!(client.quiet().await.is_empty());
    rig.append(changed("dl_a", 4)).await;
    assert_eq!(ids(&client.quiet().await), ["4"]);
}

#[tokio::test(start_paused = true)]
async fn test_a_store_without_events_has_nothing_to_replay() {
    let rig = Rig::start().await;
    let mut client = rig.client("", last("7")).await;
    assert!(client.quiet().await.is_empty());
    assert_eq!(rig.append(completed("dl_a")).await, 1);
    assert_eq!(ids(&client.quiet().await), ["1"]);
}

#[tokio::test(start_paused = true)]
async fn test_every_kind_of_event_is_sent_with_the_fields_of_the_api() {
    let rig = Rig::start().await;
    let mut client = rig.client("", None).await;
    for event in [
        completed("dl_a"),
        failed("dl_b"),
        changed("dl_c", 7),
        removed("dl_d"),
        module("schedule.started"),
    ] {
        rig.append(event).await;
    }
    let items = client.quiet().await;
    assert_eq!(ids(&items), ["1", "2", "3", "4", "5"]);
    let sent: Vec<Value> = items.iter().map(Sse::json).collect();
    assert_eq!(
        sent,
        [
            json!({"kind": "completed", "id": "dl_a"}),
            json!({"kind": "failed", "id": "dl_b",
                   "failure": {"code": "disk.full", "values": {"missing_bytes": "5"}}}),
            json!({"kind": "changed", "id": "dl_c", "revision": 7}),
            json!({"kind": "removed", "id": "dl_d"}),
            json!({"kind": "module", "name": "schedule.started", "version": 2,
                   "subject": "job_1", "data": {"left": 3}}),
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn test_kinds_limit_the_events_that_are_sent() {
    let rig = Rig::start().await;
    for event in [
        changed("dl_a", 1),
        completed("dl_a"),
        failed("dl_b"),
        removed("dl_c"),
        module("schedule.started"),
    ] {
        rig.append(event).await;
    }
    let mut stored = rig.client("?kinds=completed,%20failed", last("1")).await;
    let mut all = rig.client("?kinds=%20,,", None).await;
    let mut none = rig.client("?kinds=", None).await;
    assert_eq!(ids(&stored.quiet().await), ["2", "3"]);
    for event in [
        changed("dl_a", 2),
        completed("dl_b"),
        module("schedule.stopped"),
        failed("dl_a"),
    ] {
        rig.append(event).await;
    }
    assert_eq!(ids(&stored.quiet().await), ["7", "9"]);
    assert_eq!(ids(&all.quiet().await), ["6", "7", "8", "9"]);
    assert_eq!(ids(&none.quiet().await), ["6", "7", "8", "9"]);
}

#[tokio::test(start_paused = true)]
async fn test_kinds_do_not_limit_the_progress() {
    let rig = Rig::start().await;
    let mut client = rig.client("?kinds=completed", None).await;
    rig.hub.put(progress(1, 10));
    rig.append(changed("dl_a", 1)).await;
    let items = client.quiet().await;
    assert_eq!(items.len(), 1);
    assert!(items[0].is_progress());
}

// ---------------------------------------------------------------- errors

#[tokio::test(start_paused = true)]
async fn test_a_last_event_id_below_the_smallest_stored_id_gets_410_events_expired() {
    let rig = Rig::start().await;
    for revision in 1..=5 {
        rig.append(changed("dl_a", revision)).await;
    }
    rig.sql("DELETE FROM kit_event WHERE id < 3").await;
    for expired in ["0", "1", "2"] {
        let (status, body) = rig.refused(last(expired)).await;
        assert_eq!(status, StatusCode::GONE, "{expired}");
        problem_of(StatusCode::GONE, "events.expired", &body);
        assert!(!body["request_id"].as_str().expect("text").is_empty());
    }
    // The smallest stored number itself can be continued.
    let mut client = rig.client("", last("3")).await;
    assert_eq!(ids(&client.quiet().await), ["4", "5"]);
}

#[tokio::test(start_paused = true)]
async fn test_a_last_event_id_that_is_no_number_gets_410_events_expired() {
    let rig = Rig::start().await;
    rig.append(changed("dl_a", 1)).await;
    let not_text = HeaderValue::from_bytes(b"\xff").expect("bytes");
    let wrong = ["abc", "-1", "1.5", "99999999999999999999", "0x10", " "]
        .map(last)
        .into_iter()
        .chain([Some(not_text)]);
    for number in wrong {
        let (status, body) = rig.refused(number.clone()).await;
        assert_eq!(status, StatusCode::GONE, "{number:?}");
        problem_of(StatusCode::GONE, "events.expired", &body);
    }
}

#[tokio::test(start_paused = true)]
async fn test_a_store_without_its_tables_answers_a_problem() {
    let rig = Rig::open().await;
    let (status, body) = rig.refused(None).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    problem_of(StatusCode::INTERNAL_SERVER_ERROR, "store.failed", &body);
}

#[tokio::test(start_paused = true)]
async fn test_a_stream_ends_when_the_store_cannot_be_read() {
    let rig = Rig::stored().await;
    for revision in 1..=3 {
        rig.append(changed("dl_a", revision)).await;
    }
    let mut client = rig.client("", last("1")).await;
    rig.sql("DROP TABLE kit_event").await;
    assert!(client.ended().await);
}

#[tokio::test(start_paused = true)]
async fn test_a_stream_ends_at_a_row_that_is_no_text() {
    let rig = Rig::stored().await;
    rig.append(changed("dl_a", 1)).await;
    rig.sql("INSERT INTO kit_event(at, json) VALUES (1, x'ff')")
        .await;
    let mut client = rig.client("", last("1")).await;
    assert!(client.ended().await);
}

#[tokio::test(start_paused = true)]
async fn test_an_event_that_cannot_be_read_is_skipped() {
    let rig = Rig::stored().await;
    rig.append(changed("dl_a", 1)).await;
    rig.sql("INSERT INTO kit_event(at, json) VALUES (1, 'nonsense')")
        .await;
    rig.sql("INSERT INTO kit_event(at, json) VALUES (1, '{\"kind\":\"unknown\"}')")
        .await;
    rig.append(changed("dl_a", 4)).await;
    let mut client = rig.client("", last("1")).await;
    assert_eq!(ids(&client.quiet().await), ["4"]);
}

// ---------------------------------------------------------------- the stream

#[tokio::test(start_paused = true)]
async fn test_the_answer_is_an_event_stream_that_nobody_keeps() {
    let rig = Rig::start().await;
    let response = rig.get("", None).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "text/event-stream"
    );
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-cache");
}

#[tokio::test(start_paused = true)]
async fn test_a_comment_line_is_sent_every_15_seconds() {
    let rig = Rig::start().await;
    let mut client = rig.client("", None).await;
    let start = Instant::now();
    assert!(matches!(
        client.next(Duration::from_secs(14)).await,
        Next::Silence
    ));
    for round in 1..=2 {
        let Next::Item(comment) = client.next(Duration::from_secs(16)).await else {
            panic!("a comment line is due");
        };
        assert!(comment.comment);
        assert!(comment.id.is_none() && comment.event.is_none() && comment.data.is_none());
        assert_eq!(start.elapsed(), Duration::from_secs(15 * round));
    }
}

#[tokio::test(start_paused = true)]
async fn test_streams_end_when_the_engine_stops() {
    let mut rig = Rig::start().await;
    let mut client = rig.client("", None).await;
    rig.end().await;
    assert!(client.ended().await);
    // A client that comes after the stop gets what is stored and then the end.
    rig.append(changed("dl_a", 1)).await;
    let mut late = rig.client("", last("1")).await;
    assert!(late.ended().await);
}

#[tokio::test(start_paused = true)]
async fn test_the_feed_ends_also_when_the_sender_of_its_stop_is_gone() {
    let mut rig = Rig::start().await;
    let mut client = rig.client("", None).await;
    rig.abandon().await;
    assert!(client.ended().await);
}

#[tokio::test(start_paused = true)]
async fn test_a_module_that_is_off_answers_404_module_off() {
    let live = Live::new(Arc::new(ProgressHub::new()));
    let (_dir, state) = common::state().await;
    xd_store_kit::prepare(&state.pool).await.expect("prepare");
    let switch = Switch::new(["events"]);
    let (router, _) = assemble_with(vec![live.routes()], state, switch.clone());
    let status = async |router: &Router| {
        let request = Request::builder()
            .uri("/api/v1/events")
            .body(Body::empty())
            .expect("request");
        router
            .clone()
            .oneshot(request)
            .await
            .expect("response")
            .status()
    };
    // The module is called `events`: its name is what the switch knows.
    assert_eq!(status(&router).await, StatusCode::OK);
    switch.set("events", false);
    assert_eq!(status(&router).await, StatusCode::NOT_FOUND);
}

// ---------------------------------------------------------------- AC2: progress

#[tokio::test(start_paused = true)]
async fn test_a_client_gets_at_most_four_progress_messages_a_second_ac2() {
    let rig = Rig::start().await;
    let mut client = rig.client("", None).await;
    let start = Instant::now();
    let hub = Arc::clone(&rig.hub);
    // 100 downloads report 50 times per second, between the ticks of the feed.
    tokio::spawn(async move {
        sleep(Duration::from_millis(5)).await;
        for round in 0..100 {
            (0..100).for_each(|download| hub.put(progress(download, round)));
            sleep(Duration::from_millis(20)).await;
        }
    });
    let got = client.until(start + Duration::from_secs(2)).await;
    assert!((7..=8).contains(&got.len()), "{} messages", got.len());
    for (at, item) in &got {
        assert!(item.is_progress() && item.id.is_none());
        let elapsed = (*at - start).as_millis();
        let newest = u64::try_from((elapsed - 5) / 20).expect("number");
        let sent = item.json();
        let sent = sent.as_array().expect("an array");
        assert_eq!(sent.len(), 100, "every download once");
        for (download, one) in sent.iter().enumerate() {
            assert_eq!(one["id"], format!("dl_{download:03}"));
            assert_eq!(one["done"], newest, "newest value at {elapsed} ms");
        }
    }
    for pair in got.windows(2) {
        assert!(pair[1].0 - pair[0].0 >= Duration::from_millis(250));
    }
}

#[tokio::test(start_paused = true)]
async fn test_progress_is_one_array_without_a_number_and_only_when_it_changed() {
    let rig = Rig::start().await;
    let mut client = rig.client("", None).await;
    rig.hub.put(Progress {
        id: "dl_a".to_string(),
        done: 10,
        size: None,
        bytes_per_sec: 0,
        left_seconds: None,
    });
    rig.hub.put(progress(2, 20));
    let items = client.quiet().await;
    assert_eq!(items.len(), 1);
    assert!(items[0].id.is_none());
    assert_eq!(items[0].event.as_deref(), Some("progress"));
    assert_eq!(
        items[0].json(),
        json!([
            {"id": "dl_002", "done": 20, "size": 1_000_000, "bytes_per_sec": 10, "left_seconds": 5},
            {"id": "dl_a", "done": 10, "size": null, "bytes_per_sec": 0, "left_seconds": null},
        ])
    );
    // Nothing changed, so nothing is sent.
    assert!(client.next(Duration::from_secs(5)).await.is_silence());
    rig.hub.put(progress(2, 30));
    let again = client.quiet().await;
    assert_eq!(again.len(), 1);
    assert_eq!(again[0].json()[0]["done"], 30);
}

#[tokio::test(start_paused = true)]
async fn test_every_client_gets_the_progress_and_one_that_left_changes_nothing() {
    let rig = Rig::start().await;
    let mut first = rig.client("", None).await;
    let mut second = rig.client("", None).await;
    let gone = rig.client("", None).await;
    drop(gone);
    rig.hub.put(progress(1, 10));
    assert_eq!(first.quiet().await.len(), 1);
    assert_eq!(second.quiet().await.len(), 1);
    drop(first);
    rig.hub.put(progress(1, 20));
    let rest = second.quiet().await;
    assert_eq!(rest.len(), 1);
    assert_eq!(rest[0].json()[0]["done"], 20);
}

// ---------------------------------------------------------------- AC3: a client that is slow

#[tokio::test(start_paused = true)]
async fn test_a_client_that_stops_reading_loses_old_progress_but_no_event_ac3() {
    let rig = Rig::start().await;
    let mut client = rig.client("", None).await;
    let mut stored = Vec::new();
    // The client does not read: 1,000 progress messages and 10 events are produced.
    sleep(Duration::from_millis(100)).await;
    for round in 0..1000 {
        rig.hub.put(progress(0, round));
        if round % 100 == 50 {
            stored.push(rig.append(changed("dl_000", round)).await.to_string());
        }
        sleep(Duration::from_millis(250)).await;
    }
    // Now it reads again.
    let items = client.quiet().await;
    assert_eq!(
        items.len(),
        256,
        "the buffer of a client holds 256 messages"
    );
    assert_eq!(ids(events_of(&items)), stored);
    let done: Vec<u64> = progress_of(&items)
        .iter()
        .map(|item| item.json()[0]["done"].as_u64().expect("number"))
        .collect();
    let newest: Vec<u64> = (754..1000).collect();
    assert_eq!(done, newest, "only the newest progress is left");
    assert_eq!(events_of(&items).len(), 10);
}

#[tokio::test(start_paused = true)]
async fn test_a_client_that_falls_behind_with_events_is_closed_and_comes_back_ac3() {
    let rig = Rig::start().await;
    let mut client = rig.client("", None).await;
    // The client does not read while 300 events are stored: its buffer holds 256 messages.
    rig.append_many(300).await;
    sleep(SECOND).await;
    let first = client.quiet().await;
    assert_eq!(ids(&first), numbers(1..=256));
    assert!(client.ended().await, "the connection is closed");
    // It comes back with its last number and gets the rest, once and in order.
    let mut again = rig.client("", last("256")).await;
    assert_eq!(ids(&again.quiet().await), numbers(257..=300));
}

#[tokio::test(start_paused = true)]
async fn test_progress_that_is_waiting_makes_room_for_an_event_when_the_buffer_is_full() {
    let rig = Rig::start().await;
    let mut client = rig.client("", None).await;
    sleep(Duration::from_millis(100)).await;
    for round in 0..255 {
        rig.hub.put(progress(0, round));
        sleep(Duration::from_millis(250)).await;
    }
    // 255 progress messages wait; 3 events do not fit without dropping the 2 oldest progress.
    rig.append_many(3).await;
    sleep(SECOND).await;
    let items = client.quiet().await;
    assert_eq!(items.len(), 256);
    assert_eq!(events_of(&items).len(), 3);
    assert_eq!(progress_of(&items).len(), 253);
    assert_eq!(progress_of(&items)[0].json()[0]["done"], 2);
}

// ---------------------------------------------------------------- the hub

#[test]
fn test_the_hub_keeps_the_newest_progress_of_every_download() {
    let hub = ProgressHub::new();
    assert!(hub.take_changed().is_empty());
    hub.put(progress(1, 10));
    hub.put(progress(2, 5));
    hub.put(progress(1, 30));
    let changed = hub.take_changed();
    assert_eq!(changed, [progress(1, 30), progress(2, 5)]);
}

#[test]
fn test_the_hub_gives_every_change_once_and_in_the_order_of_the_ids() {
    let hub = ProgressHub::default();
    hub.put(progress(3, 1));
    hub.put(progress(1, 1));
    hub.put(progress(2, 1));
    let ids: Vec<String> = hub.take_changed().into_iter().map(|p| p.id).collect();
    assert_eq!(ids, ["dl_001", "dl_002", "dl_003"]);
    assert!(hub.take_changed().is_empty());
    hub.put(progress(2, 2));
    assert_eq!(hub.take_changed(), [progress(2, 2)]);
}

#[test]
fn test_the_hub_remembers_the_speed_after_the_changes_were_taken() {
    let hub = ProgressHub::new();
    assert_eq!(hub.speed_of("dl_001"), 0);
    hub.put(progress(1, 10));
    hub.put(progress(2, 10));
    let _ = hub.take_changed();
    assert_eq!(hub.speed_of("dl_001"), 10);
    assert_eq!(hub.speed_of("dl_002"), 10);
    let mut stopped = progress(1, 20);
    stopped.bytes_per_sec = 0;
    hub.put(stopped);
    assert_eq!(hub.speed_of("dl_001"), 0);
    assert_eq!(hub.speed_of("dl_002"), 10);
}

// ---------------------------------------------------------------- the description of the API

fn description() -> Value {
    let live = Live::new(Arc::new(ProgressHub::new()));
    serde_json::to_value(document(vec![live.routes()])).expect("json")
}

#[test]
fn test_the_route_is_described_with_its_inputs_and_errors() {
    let doc = description();
    let operation = &doc["paths"]["/api/v1/events"]["get"];
    let mut parameters: Vec<(&str, &str)> = operation["parameters"]
        .as_array()
        .expect("parameters")
        .iter()
        .map(|p| {
            (
                p["in"].as_str().expect("in"),
                p["name"].as_str().expect("name"),
            )
        })
        .collect();
    parameters.sort_unstable();
    assert_eq!(
        parameters,
        [("header", "Last-Event-ID"), ("query", "kinds")]
    );
    let responses = operation["responses"].as_object().expect("responses");
    let mut statuses: Vec<&str> = responses.keys().map(String::as_str).collect();
    statuses.sort_unstable();
    assert_eq!(statuses, ["200", "410"]);
    assert_eq!(
        responses["200"]["content"]["text/event-stream"]["schema"]["type"],
        "string"
    );
    let gone = &responses["410"]["content"]["application/problem+json"]["schema"];
    assert_eq!(gone["$ref"], "#/components/schemas/Problem");
    let problem = &doc["components"]["schemas"]["Problem"];
    let mut fields: Vec<&str> = problem["properties"]
        .as_object()
        .expect("properties")
        .keys()
        .map(String::as_str)
        .collect();
    fields.sort_unstable();
    assert_eq!(fields, ["code", "request_id", "status", "type", "values"]);
    assert_eq!(problem["required"].as_array().expect("required").len(), 5);
}

#[test]
fn test_the_route_is_in_the_approved_file() {
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../api/openapi.yaml");
    let text = std::fs::read_to_string(file).expect("the approved file");
    let approved: Value = serde_yaml_ng::from_str(&text).expect("yaml");
    let code = description();
    assert!(
        code["paths"]["/api/v1/events"]["get"].is_object(),
        "the route is described"
    );
    let found = compare(&code, &approved);
    assert!(found.is_empty(), "{found:?}");
}

impl Next {
    fn is_silence(&self) -> bool {
        matches!(self, Self::Silence)
    }
}
