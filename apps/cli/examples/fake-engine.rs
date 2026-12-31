//! A stand-in for the engine program, for the tests of the command line.
//!
//! The real engine does not run downloads yet, so this one answers the Downloads API from memory:
//! every file has 5 MB and grows by 2 MB each time it is read; a link with `missing` in it fails
//! with `source.missing`; a link with `invalid` is refused with `link.invalid`; a link with `forbidden` is refused with `access.denied` (403). It ends when the
//! file `stop` appears in its home folder. `GET /__log` lists every request it has seen.
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use tokio::net::TcpListener;

const KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const SIZE: u64 = 5_000_000;
const STEP: u64 = 2_000_000;
const API: &str = "/api/v1";

struct State {
    items: Vec<Value>,
    log: Vec<String>,
    root: String,
    root_default: bool,
    main_queue: bool,
    /// While this file exists, every answer has a shape that no client expects.
    broken: PathBuf,
    /// While this file exists, the engine hangs up on every request but the one for `/health`.
    cut: PathBuf,
}

type Shared = Arc<Mutex<State>>;

fn problem(status: u16, code: &str) -> (u16, Vec<(&'static str, String)>, Value) {
    let body = json!({"type": "about:blank", "status": status, "code": code, "values": {}, "request_id": "r"});
    (status, vec![], body)
}

fn etag(item: &Value) -> Vec<(&'static str, String)> {
    vec![("etag", format!("\"{}\"", item["revision"]))]
}

fn find(state: &State, id: &str) -> Option<usize> {
    state.items.iter().position(|item| item["id"] == id)
}

fn add(state: &mut State, body: &Value) -> (u16, Vec<(&'static str, String)>, Value) {
    let url = body["url"].as_str().unwrap_or_default();
    if url.contains("invalid") {
        return problem(422, "link.invalid");
    }
    if url.contains("forbidden") {
        return problem(403, "access.denied");
    }
    let id = format!("d{}", state.items.len() + 1);
    let name = body["target"]["name"]
        .as_str()
        .filter(|name| !name.is_empty())
        .map_or_else(|| url.rsplit('/').next().unwrap_or_default(), |name| name);
    let desired_state = body["desired_state"].as_str().unwrap_or("running");
    let item = json!({
        "id": id, "name": name, "url": url,
        "target": body["target"], "plan": body["plan"], "extras": body["extras"],
        "on_duplicate": body["on_duplicate"], "state": desired_state, "desired_state": desired_state,
        "done": 0, "size": SIZE, "failure": null, "revision": 1,
    });
    state.items.push(item.clone());
    (201, etag(&item), item)
}

fn read(state: &mut State, index: usize) -> (u16, Vec<(&'static str, String)>, Value) {
    let item = &mut state.items[index];
    if item["url"].as_str().unwrap_or_default().contains("missing")
        || item["url"].as_str().unwrap_or_default().contains("nocode")
    {
        item["state"] = json!("failed");
        let code = json!({"code": "source.missing", "values": {}});
        item["failure"] = if item["url"].as_str().unwrap_or_default().contains("nocode") {
            Value::Null
        } else {
            code
        };
    } else if item["state"] == "running"
        && !item["url"].as_str().unwrap_or_default().contains("slow")
    {
        let done = (item["done"].as_u64().unwrap_or(0) + STEP).min(SIZE);
        item["done"] = json!(done);
        if done == SIZE {
            item["state"] = json!("completed");
        }
    }
    (200, etag(item), item.clone())
}

fn list(state: &State, query: &str) -> (u16, Vec<(&'static str, String)>, Value) {
    let from: usize = query
        .split('&')
        .find_map(|pair| pair.strip_prefix("cursor="))
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    let items: Vec<&Value> = state.items.iter().skip(from).take(2).collect();
    let next = (from + 2 < state.items.len()).then(|| (from + 2).to_string());
    let body = json!({"items": items, "next": next, "total": state.items.len()});
    (200, vec![], body)
}

fn change(
    state: &mut State,
    index: usize,
    body: &Value,
) -> (u16, Vec<(&'static str, String)>, Value) {
    let item = &mut state.items[index];
    let wish = body["desired_state"].as_str().unwrap_or("running");
    item["desired_state"] = json!(wish);
    item["state"] = json!(if wish == "paused" {
        "paused"
    } else {
        "running"
    });
    (200, etag(item), item.clone())
}

fn remove(
    state: &mut State,
    index: usize,
    match_header: &str,
) -> (u16, Vec<(&'static str, String)>, Value) {
    if match_header.is_empty() {
        return problem(428, "revision.missing");
    }
    state.items.remove(index);
    (204, vec![], Value::Null)
}

fn one(state: &mut State, request: &Parsed, id: &str) -> (u16, Vec<(&'static str, String)>, Value) {
    let Some(index) = find(state, id) else {
        return problem(404, "download.missing");
    };
    match request.method.as_str() {
        "PATCH" => change(state, index, &request.body),
        "DELETE" => remove(state, index, &request.if_match),
        _ => read(state, index),
    }
}

fn reversal(route: &str) -> bool {
    let Some(rest) = route.strip_prefix("/operations/") else {
        return false;
    };
    let Some(id) = rest.strip_suffix("/reversals") else {
        return false;
    };
    !id.is_empty() && !id.contains('/')
}

/// A rename plan the command line can print. `rows` follows the ids in the body.
fn renamed(id: &str, body: &Value) -> (u16, Vec<(&'static str, String)>, Value) {
    let rows = body["ids"].as_array().map_or(1, Vec::len).max(1);
    let plan: Vec<_> = (0..rows)
        .map(|index| {
            json!({"from": format!("old-{index}.bin"), "to": format!("new-{index}.bin"), "conflict": false})
        })
        .collect();
    let results: Vec<_> = (0..rows)
        .map(|index| json!({"id": format!("dl_{index}"), "ok": true, "problem": null}))
        .collect();
    (
        202,
        vec![],
        json!({"id": id, "state": "done", "total": rows, "results": results, "undo_until": null, "plan": plan}),
    )
}

/// Every route that the stand-in does not know says what it was asked, so a test can read it.
/// `/events` is a stream that ends after two events; `/modules/*/settings` has a revision.
fn echo(request: &Parsed, route: &str) -> (u16, Vec<(&'static str, String)>, Value) {
    if route == "/events" {
        let events = format!(
            "id: 1\nevent: event\ndata: {}\n\nid: 2\nevent: event\ndata: {}\n\n",
            request.query, request.last_event
        );
        return (200, vec![], Value::String(events));
    }
    if route.ends_with("/openings") || request.method == "DELETE" {
        return (204, vec![], Value::Null);
    }
    let seen = json!({
        "method": request.method, "route": route, "query": request.query,
        "body": request.body, "if_match": request.if_match,
    });
    let tag = route
        .ends_with("/settings")
        .then(|| ("etag", "\"7\"".to_owned()));
    (200, tag.into_iter().collect(), seen)
}

struct Parsed {
    method: String,
    path: String,
    query: String,
    key: String,
    if_match: String,
    idempotency: String,
    last_event: String,
    body: Value,
}

fn answer(state: &mut State, request: &Parsed) -> (u16, Vec<(&'static str, String)>, Value) {
    state.log.push(format!(
        "{} {}?{} {}",
        request.method, request.path, request.query, request.idempotency
    ));
    let Some(route) = request.path.strip_prefix(API) else {
        return (200, vec![], json!(state.log));
    };
    if route == "/health" {
        return (200, vec![], json!({"status": "ready", "version": "0"}));
    }
    if request.key != format!("Bearer {KEY}") {
        return problem(401, "access.no_key");
    }
    // The file `broken` holds the shape of the answers: `page` is no page at all, anything else is a
    // page whose downloads are no downloads.
    if let Ok(shape) = std::fs::read_to_string(&state.broken) {
        let body = if shape == "page" {
            json!({"items": 5})
        } else {
            json!({"items": [5], "next": null})
        };
        return (200, vec![], body);
    }
    match (request.method.as_str(), route) {
        ("GET", "/storage/roots") => {
            let root = json!({"id": "r1", "path": state.root, "free_bytes": 1, "total_bytes": 2, "writable": true, "default": state.root_default});
            (200, vec![], json!([root]))
        }
        ("GET", "/queues") => {
            let queues = if state.main_queue {
                json!([{"id": "main", "revision": 1}])
            } else {
                json!([])
            };
            (200, vec![], queues)
        }
        ("GET", "/downloads") => list(state, &request.query),
        ("POST", "/downloads") => add(state, &request.body),
        ("POST", "/operations") => renamed("op_RENAME", &request.body),
        ("POST", other) if reversal(other) => renamed("op_UNDO", &json!({"ids": ["a", "b"]})),
        (_, other) => match other.strip_prefix("/downloads/") {
            Some(id) if !id.contains('/') => one(state, request, id),
            _ => echo(request, route),
        },
    }
}

async fn parse(request: Request<Incoming>) -> Parsed {
    let header = |name: &str| {
        let value = request.headers().get(name);
        value
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_owned()
    };
    let (key, if_match, idempotency) = (
        header("authorization"),
        header("if-match"),
        header("idempotency-key"),
    );
    let last_event = header("last-event-id");
    let (method, uri) = (request.method().to_string(), request.uri().clone());
    let bytes = request
        .into_body()
        .collect()
        .await
        .map(|b| b.to_bytes())
        .unwrap_or_default();
    Parsed {
        method,
        path: uri.path().to_owned(),
        query: uri.query().unwrap_or_default().to_owned(),
        key,
        if_match,
        idempotency,
        last_event,
        body: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    }
}

async fn serve(
    state: Shared,
    request: Request<Incoming>,
) -> Result<Response<Full<Bytes>>, std::io::Error> {
    let parsed = parse(request).await;
    // While the file `cut` exists the engine hangs up on every request but the one for `/health`.
    if state
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .cut
        .exists()
        && !parsed.path.ends_with("/health")
    {
        return Err(std::io::ErrorKind::ConnectionAborted.into());
    }
    let (status, headers, body) = answer(
        &mut state.lock().unwrap_or_else(PoisonError::into_inner),
        &parsed,
    );
    let mut response = Response::builder().status(status);
    for (name, value) in headers {
        response = response.header(name, value);
    }
    let text = match &body {
        Value::Null => String::new(),
        Value::String(stream) => stream.clone(),
        other => other.to_string(),
    };
    Ok(response
        .body(Full::new(Bytes::from(text)))
        .expect("a response"))
}

fn home(words: &[String]) -> PathBuf {
    let at = words
        .iter()
        .position(|w| w == "--home")
        .expect("--home DIR");
    PathBuf::from(&words[at + 1])
}

fn shown(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

#[tokio::main]
async fn main() {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let home = home(&words);
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let port = listener.local_addr().expect("an address").port();
    let state: Shared = Arc::new(Mutex::new(State {
        root: std::env::var("XDL_TEST_ROOT").unwrap_or_else(|_| shown(&home.join("downloads"))),
        root_default: std::env::var("XDL_TEST_DEFAULT_ROOT")
            .map(|value| value != "false")
            .unwrap_or(true),
        main_queue: std::env::var("XDL_TEST_MAIN_QUEUE")
            .map(|value| value != "false")
            .unwrap_or(true),
        broken: home.join("broken"),
        cut: home.join("cut"),
        items: Vec::new(),
        log: Vec::new(),
    }));
    std::fs::write(home.join("engine.key"), KEY).expect("the key");
    let file = json!({"port": port, "pid": std::process::id(), "version": "0"});
    std::fs::write(home.join("engine.json"), file.to_string()).expect("engine.json");
    while !home.join("stop").exists() {
        let accepted = tokio::time::timeout(Duration::from_millis(50), listener.accept()).await;
        if let Ok(Ok((stream, _))) = accepted {
            let state = state.clone();
            let service = service_fn(move |request| serve(state.clone(), request));
            tokio::spawn(
                hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(stream), service),
            );
        }
    }
    let _ = std::fs::remove_file(home.join("engine.json"));
}
