//! End-to-end integration tests for page resolutions, link checks, post-download checksum
//! verification, opening risk checks, and download groups in the running engine (XDWL-517).
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use xd_test_kit::FakeServer;

use crate::rig::{Engine, Plan, Script, Setup, content};

struct PageServer {
    url: String,
    task: JoinHandle<()>,
}

impl PageServer {
    async fn start(replies: HashMap<String, (u16, String, Vec<u8>)>) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let replies = Arc::new(replies);
        let task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let replies = Arc::clone(&replies);
                tokio::spawn(async move {
                    let mut raw = Vec::new();
                    let mut buf = [0_u8; 1024];
                    while !raw.windows(4).any(|w| w == b"\r\n\r\n") {
                        let Ok(n) = stream.read(&mut buf).await else {
                            return;
                        };
                        if n == 0 {
                            return;
                        }
                        raw.extend_from_slice(&buf[..n]);
                    }
                    let head = String::from_utf8_lossy(&raw);
                    let mut parts = head.lines().next().unwrap_or_default().split(' ');
                    let method = parts.next().unwrap_or_default();
                    let path = parts.next().unwrap_or_default();
                    let reply = replies
                        .get(path)
                        .cloned()
                        .unwrap_or_else(|| (404, "text/plain".into(), Vec::new()));
                    let header = format!(
                        "HTTP/1.1 {} OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        reply.0,
                        reply.1,
                        reply.2.len()
                    );
                    let _ = stream.write_all(header.as_bytes()).await;
                    if method != "HEAD" && !reply.2.is_empty() {
                        let _ = stream.write_all(&reply.2).await;
                    }
                    let _ = stream.shutdown().await;
                });
            }
        });
        Self {
            url: format!("http://127.0.0.1:{port}"),
            task,
        }
    }
}

impl Drop for PageServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

async fn wait_resolution_done(engine: &Engine, id: &str) -> Value {
    for _ in 0..500 {
        let (status, body) = engine
            .call("GET", &format!("/resolutions/{id}"), None)
            .await;
        assert_eq!(status, 200, "{body}");
        if body["state"] != "running" {
            return body;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("resolution {id} did not finish");
}

async fn wait_verified(engine: &Engine, id: &str, wanted: &str) -> Value {
    for _ in 0..500 {
        let item = engine.item(id).await;
        if item["verified"] == wanted {
            return item;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!(
        "download {id} did not become verified={wanted}: {}",
        engine.item(id).await
    );
}

#[tokio::test]
async fn page_with_3_links_resolves_3_files_and_link_checks_work_ac1() {
    let html = r#"
        <html>
            <head><title>Downloads</title></head>
            <body>
                <a href="/files/one.bin">One</a>
                <a href="/files/two.bin">Two</a>
                <a href="/files/three.bin">Three</a>
            </body>
        </html>
    "#;
    let replies = HashMap::from([
        (
            "/page".to_owned(),
            (
                200,
                "text/html; charset=utf-8".to_owned(),
                html.as_bytes().to_vec(),
            ),
        ),
        (
            "/files/one.bin".to_owned(),
            (200, "application/octet-stream".to_owned(), vec![1_u8; 100]),
        ),
        (
            "/files/two.bin".to_owned(),
            (200, "application/octet-stream".to_owned(), vec![2_u8; 200]),
        ),
        (
            "/files/three.bin".to_owned(),
            (200, "application/octet-stream".to_owned(), vec![3_u8; 300]),
        ),
    ]);
    let page_server = PageServer::start(replies).await;
    let file_server = FakeServer::start(1).await;
    file_server.file("/alive.bin", 512);

    let script = Script::new(Plan::file(10));
    let engine = Engine::with(&script, Setup::RealHttp).await;

    let body = json!({ "links": [format!("{}/page", page_server.url)] });
    let (status, started) = engine.call("POST", "/resolutions", Some(&body)).await;
    assert_eq!(status, 202, "{started}");
    let id = started["id"].as_str().expect("resolution id");

    let resolved = wait_resolution_done(&engine, id).await;
    assert_eq!(resolved["state"], "done", "{resolved}");
    assert_eq!(resolved["title"], "Downloads");
    let items = resolved["items"].as_array().expect("items");
    assert_eq!(items.len(), 3, "{resolved}");
    let names: Vec<&str> = items
        .iter()
        .map(|entry| entry["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["one.bin", "two.bin", "three.bin"]);
    assert_eq!(items[0]["size"], 100);
    assert_eq!(items[1]["size"], 200);
    assert_eq!(items[2]["size"], 300);

    let alive = format!("{}/alive.bin", file_server.url);
    let gone = format!("{}/missing.bin", file_server.url);
    let (check_status, checks) = engine
        .call(
            "POST",
            "/link-checks",
            Some(&json!({ "links": [alive, gone] })),
        )
        .await;
    assert_eq!(check_status, 200, "{checks}");
    assert_eq!(checks[0]["alive"], true);
    assert_eq!(checks[0]["size"], 512);
    assert_eq!(checks[1]["alive"], false);
    assert_eq!(checks[1]["code"], "source.missing");

    engine.end().await;
}

#[tokio::test]
async fn wrong_sha256_marks_mismatched_keeps_file_and_blocks_opening_ac2() {
    let script = Script::new(Plan::file(1024));
    let engine = Engine::start(&script).await;
    let expected_bytes = content(1024);
    let actual_hash = sha256_hex(&expected_bytes);
    let wrong_hash = "0".repeat(64);

    let body = json!({
        "url": "fake://host/a.bin",
        "desired_state": "running",
        "extras": {
            "checksum": {
                "algorithm": "sha256",
                "value": wrong_hash
            }
        }
    });
    let (status, created) = engine.call("POST", "/downloads", Some(&body)).await;
    assert_eq!(status, 201, "{created}");
    let id = created["id"].as_str().unwrap().to_owned();

    engine.until(&id, "completed").await;
    let checked = wait_verified(&engine, &id, "mismatched").await;
    assert_eq!(checked["state"], "completed");
    assert_eq!(checked["verified"], "mismatched");
    assert_eq!(checked["failure"]["code"], "checksum.mismatch");
    assert_eq!(checked["failure"]["values"]["expected"], wrong_hash);
    assert_eq!(checked["failure"]["values"]["actual"], actual_hash);

    // File is kept intact on disk.
    assert_eq!(engine.saved("a.bin"), expected_bytes);

    // GET /downloads list also shows verified and failure.
    let (list_status, list) = engine.call("GET", "/downloads", None).await;
    assert_eq!(list_status, 200, "{list}");
    assert_eq!(list["items"][0]["verified"], "mismatched");
    assert_eq!(list["items"][0]["failure"]["code"], "checksum.mismatch");

    // Opening without accept_risk is refused with 409 checksum.mismatch.
    let (open_status, problem) = engine
        .call(
            "POST",
            &format!("/downloads/{id}/openings"),
            Some(&json!({ "what": "file" })),
        )
        .await;
    assert_eq!(open_status, 409, "{problem}");
    assert_eq!(problem["code"], "checksum.mismatch");

    // Opening with accept_risk: true succeeds.
    let (ok_status, _) = engine
        .call(
            "POST",
            &format!("/downloads/{id}/openings"),
            Some(&json!({ "what": "file", "accept_risk": true })),
        )
        .await;
    assert_eq!(ok_status, 204);

    engine.end().await;
}

#[tokio::test]
async fn matching_sha256_marks_verified_matched_and_opens_freely_ac2() {
    let script = Script::new(Plan::file(512));
    let engine = Engine::start(&script).await;
    let actual_hash = sha256_hex(&content(512));

    let body = json!({
        "url": "fake://host/ok.bin",
        "desired_state": "running",
        "extras": {
            "checksum": {
                "algorithm": "sha256",
                "value": actual_hash
            }
        }
    });
    let (status, created) = engine.call("POST", "/downloads", Some(&body)).await;
    assert_eq!(status, 201, "{created}");
    let id = created["id"].as_str().unwrap().to_owned();

    engine.until(&id, "completed").await;
    let checked = wait_verified(&engine, &id, "matched").await;
    assert_eq!(checked["verified"], "matched");
    assert_eq!(checked["failure"], Value::Null);

    let (ok_status, _) = engine
        .call(
            "POST",
            &format!("/downloads/{id}/openings"),
            Some(&json!({ "what": "file" })),
        )
        .await;
    assert_eq!(ok_status, 204);

    engine.end().await;
}

#[tokio::test]
async fn groups_and_patch_group_work_end_to_end_ac3() {
    let script = Script::new(Plan::file(256));
    let engine = Engine::start(&script).await;

    let first_body = json!({ "url": "fake://host/first.bin", "desired_state": "paused" });
    let second_body = json!({ "url": "fake://host/second.bin", "desired_state": "paused" });
    let (s1, d1) = engine.call("POST", "/downloads", Some(&first_body)).await;
    let (s2, d2) = engine.call("POST", "/downloads", Some(&second_body)).await;
    assert_eq!((s1, s2), (201, 201));
    let id1 = d1["id"].as_str().unwrap().to_owned();
    let id2 = d2["id"].as_str().unwrap().to_owned();

    // Create a group containing the first download via POST /groups (uses Patch::group).
    let (status, group) = engine
        .call(
            "POST",
            "/groups",
            Some(&json!({ "name": "Pack", "ids": [id1] })),
        )
        .await;
    assert_eq!(status, 201, "{group}");
    let gid = group["id"].as_str().unwrap().to_owned();
    assert_eq!(group["files"], 1);
    assert_eq!(group["desired_state"], "paused");
    assert_eq!(engine.item(&id1).await["group"], gid);

    // Assign the second download via PATCH /downloads/{id} with If-Match.
    let rev2 = engine.item(&id2).await["revision"].as_u64().unwrap();
    let (patch_status, patched) = engine
        .call_with(
            "PATCH",
            &format!("/downloads/{id2}"),
            Some(&json!({ "group": gid })),
            &format!("If-Match: \"{rev2}\"\r\n"),
        )
        .await;
    assert_eq!(patch_status, 200, "{patched}");
    assert_eq!(patched["group"], gid);

    // GET /groups lists both files in the bundle.
    let (list_status, list) = engine.call("GET", "/groups", None).await;
    assert_eq!(list_status, 200, "{list}");
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(list[0]["files"], 2);

    // PATCH /groups/{id} starts both downloads and preserves their group membership across transitions.
    let (start_status, started) = engine
        .call(
            "PATCH",
            &format!("/groups/{gid}"),
            Some(&json!({ "name": "Pack Two", "desired_state": "running" })),
        )
        .await;
    assert_eq!(start_status, 200, "{started}");
    assert_eq!(started["name"], "Pack Two");
    assert_eq!(started["desired_state"], "running");
    assert_eq!(started["files"], 2);

    engine.until(&id1, "completed").await;
    engine.until(&id2, "completed").await;
    assert_eq!(engine.item(&id1).await["group"], gid);
    assert_eq!(engine.item(&id2).await["group"], gid);

    // DELETE /groups/{id} unlinks the downloads and keeps them.
    let (del_status, _) = engine.call("DELETE", &format!("/groups/{gid}"), None).await;
    assert_eq!(del_status, 204);
    assert_eq!(engine.item(&id1).await["group"], Value::Null);
    assert_eq!(engine.item(&id2).await["group"], Value::Null);

    engine.end().await;
}
