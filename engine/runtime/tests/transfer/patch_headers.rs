//! XDWL-528: PATCH /downloads/{id} updates request headers on held/paused downloads and resumes
//! them, while refusing headers on running or completed downloads.
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use serde_json::{Value, json};
use tokio::net::TcpListener;

use crate::rig::{Ending, Engine, Plan, Script, Setup};

type GateRule = Arc<dyn Fn(&HeaderMap) -> Response + Send + Sync>;

struct GateServer {
    port: u16,
    seen: Arc<Mutex<Vec<HeaderMap>>>,
    task: tokio::task::JoinHandle<()>,
}

impl GateServer {
    async fn start(rule: GateRule) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_ref = Arc::clone(&seen);
        let app = Router::new().fallback(any(move |headers: HeaderMap| {
            let rule = Arc::clone(&rule);
            let seen_ref = Arc::clone(&seen_ref);
            async move {
                seen_ref.lock().unwrap().push(headers.clone());
                rule(&headers)
            }
        }));
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Self { port, seen, task }
    }

    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    fn has_cookie(&self, expected: &str) -> bool {
        self.seen.lock().unwrap().iter().any(|headers| {
            headers
                .get(header::COOKIE)
                .and_then(|value| value.to_str().ok())
                == Some(expected)
        })
    }
}

impl Drop for GateServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn serve_file(headers: &HeaderMap, payload: &[u8]) -> Response {
    let total = payload.len();
    if let Some(span) = headers
        .get(header::RANGE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("bytes="))
        && let Some((a, b)) = span.split_once('-')
        && let (Ok(start), Ok(end)) = (a.parse::<usize>(), b.parse::<usize>())
    {
        let last = end.min(total.saturating_sub(1));
        let slice = payload[start..=last].to_vec();
        let content_range = format!("bytes {start}-{last}/{total}");
        return (
            StatusCode::PARTIAL_CONTENT,
            [
                (header::ACCEPT_RANGES, "bytes".to_owned()),
                (header::CONTENT_RANGE, content_range),
            ],
            slice,
        )
            .into_response();
    }
    (
        StatusCode::OK,
        [(header::ACCEPT_RANGES, "bytes")],
        payload.to_vec(),
    )
        .into_response()
}

fn challenge_reply() -> Response {
    (
        StatusCode::FORBIDDEN,
        [("cf-mitigated", "challenge")],
        "check",
    )
        .into_response()
}

fn cookie_matches(headers: &HeaderMap, expected: &str) -> bool {
    headers
        .get(header::COOKIE)
        .and_then(|value| value.to_str().ok())
        == Some(expected)
}

async fn patch_with_etag(engine: &Engine, id: &str, body: &Value) -> (u16, Value) {
    let revision = engine.item(id).await["revision"].as_u64().unwrap();
    let tag = format!("If-Match: \"{revision}\"\r\n");
    engine
        .call_with("PATCH", &format!("/downloads/{id}"), Some(body), &tag)
        .await
}

async fn wait_held_download(engine: &Engine, capture_id: &str) -> String {
    for _ in 0..500 {
        let (status, capture) = engine
            .call("GET", &format!("/captures/{capture_id}"), None)
            .await;
        if status == 200
            && capture["state"] == "receiving"
            && capture["reason"] == "source.human_check"
            && let Some(download_id) = capture["download_id"].as_str()
        {
            let item = engine.until(download_id, "held").await;
            assert_eq!(item["hold"]["code"], "source.human_check", "{item}");
            return download_id.to_owned();
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("capture did not hold download for human check");
}

async fn stored_request_json(dir: &Path, id: &str) -> String {
    let db = dir.join("home").join("engine.db");
    let pool = xd_store_kit::open(&db).await.unwrap();
    let id = id.to_owned();
    pool.read(move |conn| {
        Ok(conn.query_row(
            "SELECT request_json FROM core_download WHERE id = ?1",
            rusqlite::params![id],
            |row| row.get::<_, String>(0),
        )?)
    })
    .await
    .unwrap()
}

// AC1
#[tokio::test]
async fn patch_headers_releases_human_check_hold_and_completes_ac1() {
    let payload: Vec<u8> = (0_u32..4096).map(|i| (i % 251) as u8).collect();
    let expected = payload.clone();
    let server = GateServer::start(Arc::new(move |headers| {
        if cookie_matches(headers, "clearance=ok") {
            serve_file(headers, &payload)
        } else {
            challenge_reply()
        }
    }))
    .await;

    let engine = Engine::with(&Script::new(Plan::file(0)), Setup::RealHttp).await;
    let capture_body = json!({
        "link": server.url("/guarded.bin"),
        "method": "GET",
        "page": "https://site.test/page",
        "headers": [{"name": "User-Agent", "value": "Browser/1"}],
        "name": "guarded.bin",
        "private": false
    });
    let (status, capture) = engine.call("POST", "/captures", Some(&capture_body)).await;
    assert_eq!(status, 201, "{capture}");
    let capture_id = capture["id"].as_str().unwrap().to_owned();

    let download_id = wait_held_download(&engine, &capture_id).await;

    let patch = json!({
        "headers": [
            {"name": "Cookie", "value": "clearance=ok"},
            {"name": "Authorization", "value": "Bearer secret-tok"},
            {"name": "X-Custom", "value": "keep-me"}
        ]
    });
    let (status, patched) = patch_with_etag(&engine, &download_id, &patch).await;
    assert_eq!(status, 200, "{patched}");
    assert!(
        !patched.to_string().contains("clearance=ok"),
        "cookie must stay hidden from views: {patched}"
    );
    assert!(
        !patched.to_string().contains("secret-tok"),
        "authorization must stay hidden from views: {patched}"
    );
    assert_eq!(
        patched["extras"]["headers"],
        json!([{"name": "X-Custom", "value": "keep-me"}])
    );

    let done = engine.until(&download_id, "completed").await;
    assert_eq!(done["hold"], Value::Null, "{done}");
    assert_eq!(done["done"].as_u64(), Some(expected.len() as u64));
    assert_eq!(engine.saved("guarded.bin"), expected);
    assert!(server.has_cookie("clearance=ok"));

    let dir = engine.end().await;
    let stored = stored_request_json(dir.path(), &download_id).await;
    assert!(
        !stored.contains("clearance=ok"),
        "cookie must be stripped on completion"
    );
    assert!(
        !stored.contains("secret-tok"),
        "authorization must be stripped on completion"
    );
    assert!(
        stored.contains("keep-me"),
        "non-secret headers stay stored: {stored}"
    );
}

// AC2
#[tokio::test]
async fn patch_headers_on_completed_download_is_refused_and_changes_nothing_ac2() {
    let payload: Vec<u8> = (0_u32..512).map(|i| (i % 251) as u8).collect();
    let expected = payload.clone();
    let server = GateServer::start(Arc::new(move |headers| serve_file(headers, &payload))).await;

    let engine = Engine::with(&Script::new(Plan::file(0)), Setup::RealHttp).await;
    let body = json!({
        "url": server.url("/done.bin"),
        "desired_state": "running",
        "headers": [{"name": "X-Orig", "value": "v1"}]
    });
    let (status, created) = engine.call("POST", "/downloads", Some(&body)).await;
    assert_eq!(status, 201, "{created}");
    let id = created["id"].as_str().unwrap().to_owned();

    let before = engine.until(&id, "completed").await;
    assert_eq!(engine.saved("done.bin"), expected);

    let change = json!({
        "headers": [{"name": "Cookie", "value": "late=1"}],
        "group": "grp_should_not_apply"
    });
    let (status, problem) = patch_with_etag(&engine, &id, &change).await;
    assert_eq!(status, 403, "{problem}");
    assert_eq!(problem["code"], "gate.denied");
    assert_eq!(problem["values"]["code"], "download.completed");

    let after = engine.item(&id).await;
    assert_eq!(after["state"], "completed");
    assert_eq!(after["revision"], before["revision"]);
    assert_eq!(after["group"], Value::Null);
    assert_eq!(
        after["extras"]["headers"],
        json!([{"name": "X-Orig", "value": "v1"}])
    );

    let dir = engine.end().await;
    let stored = stored_request_json(dir.path(), &id).await;
    assert!(!stored.contains("late=1"), "headers must not change");
}

#[tokio::test]
async fn patch_headers_on_paused_download_stores_headers_and_resumes() {
    let payload: Vec<u8> = (0_u32..1024).map(|i| ((i + 3) % 251) as u8).collect();
    let expected = payload.clone();
    let server = GateServer::start(Arc::new(move |headers| {
        if cookie_matches(headers, "resumed=1") {
            serve_file(headers, &payload)
        } else {
            StatusCode::FORBIDDEN.into_response()
        }
    }))
    .await;

    let engine = Engine::with(&Script::new(Plan::file(0)), Setup::RealHttp).await;
    let body = json!({
        "url": server.url("/paused.bin"),
        "desired_state": "paused"
    });
    let (status, created) = engine.call("POST", "/downloads", Some(&body)).await;
    assert_eq!(status, 201, "{created}");
    let id = created["id"].as_str().unwrap().to_owned();
    assert_eq!(created["state"], "paused");

    let (status, patched) = patch_with_etag(
        &engine,
        &id,
        &json!({"headers": [{"name": "Cookie", "value": "resumed=1"}]}),
    )
    .await;
    assert_eq!(status, 200, "{patched}");
    assert!(!patched.to_string().contains("resumed=1"));

    engine.until(&id, "completed").await;
    assert_eq!(engine.saved("paused.bin"), expected);
    engine.end().await;
}

#[tokio::test]
async fn patch_headers_on_running_and_queued_download_is_refused_with_download_running() {
    let mut plan = Plan::file(1000);
    plan.after = Some((10, Ending::Hang));
    let engine = Engine::start(&Script::new(plan)).await;

    let (status, q) = engine
        .call(
            "POST",
            "/queues",
            Some(&json!({
                "name": "One",
                "files_at_once": 1,
                "per_site": null,
                "bytes_per_sec": null,
                "paused": false
            })),
        )
        .await;
    assert_eq!(status, 201, "{q}");
    let queue_id = q["id"].as_str().unwrap().to_owned();

    let add_in = |link: &str| {
        json!({
            "url": link,
            "desired_state": "running",
            "plan": { "queue": queue_id }
        })
    };
    let (_, first) = engine
        .call("POST", "/downloads", Some(&add_in("fake://host/1.bin")))
        .await;
    let running_id = first["id"].as_str().unwrap().to_owned();
    let (_, second) = engine
        .call("POST", "/downloads", Some(&add_in("fake://host/2.bin")))
        .await;
    let queued_id = second["id"].as_str().unwrap().to_owned();

    engine.until(&running_id, "running").await;
    assert_eq!(engine.item(&queued_id).await["state"], "queued");

    for id in [&running_id, &queued_id] {
        let before = engine.item(id).await;
        let (status, problem) = patch_with_etag(
            &engine,
            id,
            &json!({
                "headers": [{"name": "Cookie", "value": "nope=1"}],
                "group": "grp_no"
            }),
        )
        .await;
        assert_eq!(status, 403, "{problem}");
        assert_eq!(problem["code"], "gate.denied");
        assert_eq!(problem["values"]["code"], "download.running");
        let after = engine.item(id).await;
        assert_eq!(after["revision"], before["revision"]);
        assert_eq!(after["group"], Value::Null);
    }

    engine.end().await;
}
