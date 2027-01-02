//! `POST /resolutions` with `javascript`, through the engine: the module of the browser, the
//! resolver that reads the rendered page, and `GET /capabilities`.
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::http::Method;
use bytes::Bytes;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::{RwLock, watch};
use xd_api_kit::{Actor, Role, Via, assemble};
use xd_core::module::{Context, Registry};
use xd_runtime::grabber::GrabberModule;
use xd_runtime::http::{Status, capture, status_routes};

use crate::common::{Answer, Rig, answer, request, rig};

/// A site with a page that builds its links by script, and files that answer `HEAD`.
async fn start_site() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            tokio::spawn(async move {
                let mut head = vec![0_u8; 4096];
                let read = stream.read(&mut head).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&head[..read]).into_owned();
                let (method, path) = {
                    let mut words = head.split(' ');
                    (
                        words.next().unwrap_or("").to_owned(),
                        words.next().unwrap_or("").to_owned(),
                    )
                };
                let (kind, body) = if path.starts_with("/files/") {
                    ("application/zip", "12345".to_owned())
                } else {
                    ("text/html", page())
                };
                let shown = if method == "HEAD" {
                    String::new()
                } else {
                    body.clone()
                };
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{shown}",
                    body.len()
                );
                let _ = stream.write_all(reply.as_bytes()).await;
                let _ = stream.shutdown().await;
            });
        }
    });
    port
}

fn page() -> String {
    "<!doctype html><html><head><title>Built by script</title></head><body><script>setTimeout(() => { for (const n of ['a', 'b', 'c']) { const a = document.createElement('a'); a.setAttribute('href', '/files/' + n + '.zip'); a.textContent = n; document.body.appendChild(a); } }, 150);</script></body></html>".to_owned()
}

/// The module of the browser started like the engine starts it, with these settings.
async fn registry(rig: &Rig, settings: Value) -> (Arc<RwLock<Registry>>, watch::Sender<Value>) {
    let (keep, receiver) = watch::channel(settings);
    let cx = Context {
        settings: receiver,
        ..rig.cx.clone()
    };
    let registry = Registry::start(vec![Arc::new(GrabberModule)], cx).await;
    (Arc::new(RwLock::new(registry)), keep)
}

async fn send(router: &Router, method: Method, uri: &str, body: Option<Value>) -> Answer {
    let mut req = request(
        method,
        uri,
        &[("content-type", "application/json")],
        body.map(|body| Bytes::from(body.to_string())),
    );
    req.extensions_mut().insert(Actor {
        user: "local".into(),
        role: Role::Member,
        via: Via::Web,
    });
    answer(router, req).await
}

async fn resolved(router: &Router, body: Value) -> Value {
    let started = send(router, Method::POST, "/api/v1/resolutions", Some(body)).await;
    assert_eq!(started.status, 202, "{}", started.body);
    let id = started.body["id"].as_str().unwrap().to_owned();
    for _ in 0..400 {
        let now = send(
            router,
            Method::GET,
            &format!("/api/v1/resolutions/{id}"),
            None,
        )
        .await;
        if now.body["state"] != "running" {
            return now.body;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the resolution did not end");
}

fn names(value: &Value) -> Vec<String> {
    value
        .as_array()
        .expect("a list")
        .iter()
        .map(|item| item.as_str().expect("a text").to_owned())
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_built_by_script_gives_its_items_when_javascript_is_asked() {
    let rig = rig().await;
    let (registry, _keep) = registry(&rig, json!({})).await;
    assert!(
        registry.read().await.failed.is_empty(),
        "{:?}",
        registry.read().await.failed
    );
    let (router, _) = assemble(
        capture(&rig.state.pool, &registry).await.unwrap(),
        rig.state.clone(),
    );
    let port = start_site().await;
    let page = format!("http://127.0.0.1:{port}/js/timer");

    let scripted = resolved(&router, json!({ "links": [page], "javascript": true })).await;
    assert_eq!(scripted["state"], "done", "{scripted}");
    let links: Vec<&str> = scripted["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["link"].as_str().unwrap())
        .collect();
    let files: Vec<String> = ["a", "b", "c"]
        .iter()
        .map(|name| format!("http://127.0.0.1:{port}/files/{name}.zip"))
        .collect();
    assert_eq!(links, files);
    assert_eq!(scripted["title"], "Built by script");

    let plain = resolved(&router, json!({ "links": [page] })).await;
    assert_eq!(plain["state"], "done");
    assert_eq!(plain["items"], json!([]));
    let off = resolved(&router, json!({ "links": [page], "javascript": false })).await;
    assert_eq!(off["items"], json!([]));

    let both = send(
        &router,
        Method::POST,
        "/api/v1/resolutions",
        Some(json!({ "links": [page], "javascript": true, "html": "<a href=\"/x\">x</a>" })),
    )
    .await;
    let values = both.problem(422, "link.invalid");
    assert_eq!(values["field"], "javascript");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_scan_is_a_failed_resolution_with_its_code() {
    let rig = rig().await;
    let (registry, _keep) = registry(&rig, json!({})).await;
    let (router, _) = assemble(
        capture(&rig.state.pool, &registry).await.unwrap(),
        rig.state.clone(),
    );
    let closed = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let found = resolved(
        &router,
        json!({ "links": [format!("http://127.0.0.1:{closed}/page")], "javascript": true }),
    )
    .await;
    assert_eq!(found["state"], "failed", "{found}");
    assert_eq!(found["failure"]["code"], "crawl.unreachable");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn with_a_browser_the_capability_is_listed_and_without_one_it_is_not() {
    let rig = rig().await;
    let (with, _keep) = registry(&rig, json!({})).await;
    assert!(with.read().await.failed.is_empty());
    let status = Arc::new(Status::new(with.clone(), &rig.home));
    let (router, _) = assemble(vec![status_routes(status)], rig.state.clone());
    let found = send(&router, Method::GET, "/api/v1/capabilities", None).await;
    assert!(names(&found.body["capabilities"]).contains(&"grabber.javascript".to_owned()));
    assert!(names(&found.body["modules"]).contains(&"grabber".to_owned()));

    // A setting that is not a browser: the module fails and the switch is hidden.
    let (without, _keep) = registry(&rig, json!({ "browser_path": "/no/such/browser" })).await;
    let failed = without.read().await.failed.clone();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].0, "grabber");
    let status = Arc::new(Status::new(without.clone(), &rig.home));
    let (router, _) = assemble(vec![status_routes(status)], rig.state.clone());
    let found = send(&router, Method::GET, "/api/v1/capabilities", None).await;
    assert!(!names(&found.body["capabilities"]).contains(&"grabber.javascript".to_owned()));

    let (router, _) = assemble(
        capture(&rig.state.pool, &without).await.unwrap(),
        rig.state.clone(),
    );
    let refused = send(
        &router,
        Method::POST,
        "/api/v1/resolutions",
        Some(json!({ "links": ["http://127.0.0.1:1/page"], "javascript": true })),
    )
    .await;
    refused.problem(409, "crawl.browser_missing");
}
