//! Files chosen from a page download with the page and the headers it was found with (XDWL-531).
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

use crate::rig::{Engine, Plan, Script, Setup};

const COOKIE: &str = "sid=hunter2";
const HTML: &str = r#"<html><head><title>Files</title></head><body>
<a href="/one.bin">one</a><a href="/two.bin">two</a></body></html>"#;

/// A server whose files need the cookie and the page as referrer, as many real sites do.
struct NeedyServer {
    url: String,
    refused: Arc<Mutex<usize>>,
    task: JoinHandle<()>,
}

fn reply_for(path: &str, head: &str, page: &str) -> (u16, Vec<u8>) {
    if path == "/page" {
        return (200, HTML.as_bytes().to_vec());
    }
    let lower = head.to_ascii_lowercase();
    let cookie = lower.contains(&format!("cookie: {COOKIE}"));
    let referer = lower.contains(&format!("referer: {}", page.to_ascii_lowercase()));
    if cookie && referer {
        (200, vec![b'x'; 16])
    } else {
        (403, Vec::new())
    }
}

impl NeedyServer {
    async fn start() -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let refused = Arc::new(Mutex::new(0));
        let (page, count) = (format!("{url}/page"), Arc::clone(&refused));
        let task = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let (page, count) = (page.clone(), Arc::clone(&count));
                tokio::spawn(async move {
                    let mut raw = Vec::new();
                    let mut buf = [0_u8; 1024];
                    while !raw.windows(4).any(|w| w == b"\r\n\r\n") {
                        match stream.read(&mut buf).await {
                            Ok(n) if n > 0 => raw.extend_from_slice(&buf[..n]),
                            _ => return,
                        }
                    }
                    let head = String::from_utf8_lossy(&raw).into_owned();
                    let mut line = head.lines().next().unwrap_or_default().split(' ');
                    let (method, path) = (line.next().unwrap_or(""), line.next().unwrap_or(""));
                    let (status, body) = reply_for(path, &head, &page);
                    if status == 403 && method == "GET" {
                        *count.lock().unwrap() += 1;
                    }
                    let kind = if path == "/page" {
                        "text/html"
                    } else {
                        "application/octet-stream"
                    };
                    let top = format!(
                        "HTTP/1.1 {status} X\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(top.as_bytes()).await;
                    if method != "HEAD" {
                        let _ = stream.write_all(&body).await;
                    }
                    let _ = stream.shutdown().await;
                });
            }
        });
        Self { url, refused, task }
    }
}

impl Drop for NeedyServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn resolved(engine: &Engine, body: &Value) -> Value {
    let (status, started) = engine.call("POST", "/resolutions", Some(body)).await;
    assert_eq!(status, 202, "{started}");
    let id = started["id"].as_str().unwrap().to_owned();
    for _ in 0..500 {
        let (status, now) = engine
            .call("GET", &format!("/resolutions/{id}"), None)
            .await;
        assert_eq!(status, 200, "{now}");
        if now["state"] != "running" {
            return now;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("resolution {id} did not finish");
}

#[tokio::test]
async fn two_files_chosen_from_a_page_download_with_its_cookie_ac1_ac2() {
    let server = NeedyServer::start().await;
    let engine = Engine::with(&Script::new(Plan::file(1)), Setup::RealHttp).await;
    let page = format!("{}/page", server.url);
    let body = json!({
        "links": [page],
        "headers": [{ "name": "Cookie", "value": COOKIE }],
    });
    let done = resolved(&engine, &body).await;
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(done["page_url"], page);
    let text = done.to_string();
    assert!(
        !text.contains("hunter2") && !text.to_lowercase().contains("cookie"),
        "{text}"
    );

    let links: Vec<Value> = done["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| json!({ "url": item["link"], "resolution": done["id"] }))
        .collect();
    assert_eq!(links.len(), 2, "{done}");
    let (status, op) = engine
        .call(
            "POST",
            "/operations",
            Some(&json!({ "action": "add", "links": links })),
        )
        .await;
    assert_eq!(status, 202, "{op}");
    for row in op["results"].as_array().unwrap() {
        let id = row["id"].as_str().expect("download id");
        let item = engine.until(id, "completed").await;
        assert_eq!(item["page_url"], page, "{item}");
        assert!(!item.to_string().contains("hunter2"), "{item}");
    }
    assert_eq!(*server.refused.lock().unwrap(), 0);
    engine.end().await;
}

#[tokio::test]
async fn without_a_resolution_the_same_files_are_refused() {
    let server = NeedyServer::start().await;
    let engine = Engine::with(&Script::new(Plan::file(1)), Setup::RealHttp).await;
    let links = [json!({ "url": format!("{}/one.bin", server.url) })];
    let (status, op) = engine
        .call(
            "POST",
            "/operations",
            Some(&json!({ "action": "add", "links": links })),
        )
        .await;
    assert_eq!(status, 202, "{op}");
    let id = op["results"][0]["id"]
        .as_str()
        .expect("download id")
        .to_owned();
    engine.until(&id, "failed").await;
    engine.end().await;
}

#[tokio::test]
async fn what_the_client_sends_itself_stays_and_an_unknown_resolution_adds_nothing() {
    let server = NeedyServer::start().await;
    let engine = Engine::with(&Script::new(Plan::file(1)), Setup::RealHttp).await;
    let page = format!("{}/page", server.url);
    let done = resolved(
        &engine,
        &json!({ "links": [page], "headers": [{ "name": "Cookie", "value": "sid=other" }] }),
    )
    .await;
    let own = json!([
        { "name": "cookie", "value": COOKIE },
        { "name": "Referer", "value": page },
    ]);
    let links = [
        json!({ "url": format!("{}/one.bin", server.url), "resolution": done["id"],
                "headers": own, "page_url": page }),
        json!({ "url": format!("{}/two.bin", server.url), "resolution": "res_unknown",
                "headers": own, "page_url": page }),
    ];
    let (status, op) = engine
        .call(
            "POST",
            "/operations",
            Some(&json!({ "action": "add", "links": links })),
        )
        .await;
    assert_eq!(status, 202, "{op}");
    for row in op["results"].as_array().unwrap() {
        engine.until(row["id"].as_str().unwrap(), "completed").await;
    }
    engine.end().await;
}
