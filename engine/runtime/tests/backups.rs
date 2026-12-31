//! The copies of the download list: routes, a damaged database at start, and the restoration.
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tower::ServiceExt;
use xd_core::control::Stop;
use xd_runtime::http::{Backups, Listen, backup_routes, damaged_router};
use xd_runtime::{EngineFile, Options, run};

async fn pool_in(home: &Path) -> xd_store_kit::Pool {
    let pool = xd_store_kit::open(&home.join("engine.db")).await.unwrap();
    pool.write(|tx| {
        tx.execute_batch(
            "CREATE TABLE list_item(name TEXT); INSERT INTO list_item VALUES ('mine');",
        )?;
        Ok(())
    })
    .await
    .unwrap();
    pool
}

async fn call(router: &Router, method: Method, path: &str) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(method)
        .uri(path)
        .body(Body::empty())
        .unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn code(body: &Value) -> &str {
    body["code"].as_str().unwrap_or_default()
}

/// An engine that runs in a home folder, called over its port with its key.
struct Running {
    dir: tempfile::TempDir,
    port: u16,
    key: String,
    stop: watch::Sender<bool>,
    engine: tokio::task::JoinHandle<Result<(), xd_runtime::StartError>>,
}

impl Running {
    async fn start(dir: tempfile::TempDir) -> Self {
        let (stop, rx) = watch::channel(false);
        let options = Options {
            home: dir.path().to_path_buf(),
            port: 0,
            open_browser: false,
            web_dir: None,
            listen: Some(Listen {
                address: SocketAddr::from(([127, 0, 0, 1], 0)),
                allow_remote: false,
            }),
        };
        let mut engine = tokio::spawn(run(options, Stop(rx)));
        let port = loop {
            if let Some(file) = EngineFile::read(dir.path())
                && file.port > 0
            {
                break file.port;
            }
            tokio::select! {
                result = &mut engine => panic!("the engine ended before readiness: {result:?}"),
                () = tokio::time::sleep(Duration::from_millis(20)) => {}
            }
        };
        let key = std::fs::read_to_string(dir.path().join("engine.key")).unwrap();
        Self {
            dir,
            port,
            key,
            stop,
            engine,
        }
    }

    async fn call(&self, method: &str, path: &str) -> (u16, Value) {
        http(self.port, method, path, Some(&self.key)).await
    }

    /// Stops the engine; the home folder stays as long as the caller keeps it.
    async fn end(self) -> tempfile::TempDir {
        self.stop.send(true).unwrap();
        self.engine.await.unwrap().unwrap();
        self.dir
    }
}

#[tokio::test]
async fn a_healthy_engine_says_ready_and_makes_lists_and_restores_copies() {
    let running = Running::start(tempfile::tempdir().unwrap()).await;
    let (status, body) = http(running.port, "GET", "/api/v1/health", None).await;
    assert_eq!((status, body["status"].as_str()), (200, Some("ready")));
    let (status, made) = running.call("POST", "/api/v1/backups").await;
    assert_eq!(status, 201);
    assert_eq!(made["automatic"], false);
    assert!(made["bytes"].as_u64().unwrap() > 0);
    assert!(made["created_at"].as_str().unwrap().ends_with('Z'));
    let path = format!(
        "/api/v1/backups/{}/restorations",
        made["id"].as_str().unwrap()
    );
    let (status, operation) = running.call("POST", &path).await;
    assert_eq!(status, 202);
    assert_eq!(operation["state"], "done");
    assert_eq!(operation["results"][0]["ok"], true);
    assert_eq!(operation["results"][0]["id"], made["id"]);
    assert!(operation["undo_until"].is_null());
    let (_, all) = running.call("GET", "/api/v1/backups").await;
    let kinds: Vec<_> = all
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["automatic"].clone())
        .collect();
    assert!(kinds.len() >= 2, "the present list was copied first: {all}");
    let (status, body) = running
        .call("POST", "/api/v1/backups/list-1-a/restorations")
        .await;
    assert_eq!((status, code(&body)), (404, "backup.missing"));
    running.end().await;
}

#[tokio::test]
async fn a_folder_that_cannot_be_used_is_store_failed() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("backups"), "a file").unwrap();
    let running = Running::start(dir).await;
    let (status, body) = running.call("GET", "/api/v1/backups").await;
    assert_eq!((status, code(&body)), (500, "store.failed"));
    let (status, body) = running.call("POST", "/api/v1/backups").await;
    assert_eq!((status, code(&body)), (500, "store.failed"));
    running.end().await;
}

#[tokio::test]
async fn a_damaged_engine_serves_health_and_backups_and_nothing_else() {
    let dir = tempfile::tempdir().unwrap();
    let backups = Arc::new(Backups::damaged(
        dir.path().join("engine.db"),
        dir.path().join("backups"),
    ));
    let router = damaged_router(&backups);
    let (status, body) = call(&router, Method::GET, "/api/v1/health").await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::SERVICE_UNAVAILABLE, "engine.not_ready")
    );
    assert_eq!(body["values"]["part"], "store");
    assert!(
        body["values"].get("backup_at").is_none(),
        "there is no copy"
    );
    let (status, body) = call(&router, Method::POST, "/api/v1/backups").await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::SERVICE_UNAVAILABLE, "engine.not_ready")
    );
    let (status, body) = call(&router, Method::GET, "/api/v1/downloads").await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::SERVICE_UNAVAILABLE, "engine.not_ready")
    );
    assert_eq!(body["values"]["part"], "store");
    let (status, list) = call(&router, Method::GET, "/api/v1/backups").await;
    assert_eq!((status, list), (StatusCode::OK, serde_json::json!([])));
}

#[tokio::test]
async fn the_routes_say_what_the_approved_file_says() {
    let dir = tempfile::tempdir().unwrap();
    let pool = pool_in(dir.path()).await;
    let backups = Arc::new(Backups::ready(
        pool,
        dir.path().join("engine.db"),
        dir.path().join("backups"),
    ));
    let document = xd_api_kit::document(vec![backup_routes(&backups)]);
    let code = serde_json::to_value(document).unwrap();
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../api/openapi.yaml");
    let approved: Value = serde_yaml_ng::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
    let report = xd_api_kit::compare(&code, &approved);
    assert!(report.is_empty(), "{}", report.join("\n"));
    let paths = code["paths"].as_object().unwrap();
    let mut names: Vec<_> = paths.keys().map(String::as_str).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        ["/api/v1/backups", "/api/v1/backups/{id}/restorations"]
    );
}

async fn http(port: u16, method: &str, path: &str, key: Option<&str>) -> (u16, Value) {
    try_http(port, method, path, key).await.unwrap()
}

/// `None` while nothing listens on the port.
async fn try_http(port: u16, method: &str, path: &str, key: Option<&str>) -> Option<(u16, Value)> {
    let mut socket = TcpStream::connect(("127.0.0.1", port)).await.ok()?;
    let auth = key.map_or(String::new(), |k| format!("Authorization: Bearer {k}\r\n"));
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n{auth}Content-Length: 0\r\nConnection: close\r\n\r\n"
    );
    socket.write_all(request.as_bytes()).await.unwrap();
    let mut text = String::new();
    socket.read_to_string(&mut text).await.unwrap();
    let status = text[9..12].parse().unwrap();
    let body = text.split_once("\r\n\r\n").map_or("", |(_, b)| b);
    let start = body.find(['{', '[']).unwrap_or(body.len());
    let end = body.rfind(['}', ']']).map_or(start, |e| e + 1);
    let json = serde_json::from_str(&body[start..end]).unwrap_or(Value::Null);
    Some((status, json))
}

async fn home_with_one_copy_and_damage() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let pool = pool_in(dir.path()).await;
    xd_store_kit::copy(&pool, &dir.path().join("backups"), 7, true)
        .await
        .unwrap();
    drop(pool);
    let database = dir.path().join("engine.db");
    std::fs::write(&database, vec![0x55u8; 8192]).unwrap();
    for sidecar in ["engine.db-wal", "engine.db-shm"] {
        let _ = std::fs::remove_file(dir.path().join(sidecar));
    }
    (dir, database)
}

#[tokio::test]
async fn ac1_a_damaged_database_offers_the_copy_and_the_restoration_brings_the_list_back() {
    let (dir, _) = home_with_one_copy_and_damage().await;
    let running = Running::start(dir).await;
    let (port, key) = (running.port, running.key.clone());
    let (status, body) = http(port, "GET", "/api/v1/health", None).await;
    assert_eq!((status, code(&body)), (503, "engine.not_ready"));
    assert_eq!(body["values"]["part"], "store");
    let at = body["values"]["backup_at"].as_str().unwrap();
    assert!(at.ends_with('Z'), "{at}");
    let (status, other) = http(port, "GET", "/api/v1/downloads", Some(&key)).await;
    assert_eq!((status, code(&other)), (503, "engine.not_ready"));
    let (status, other) = http(port, "GET", "/api/v1/backups", None).await;
    assert_eq!((status, code(&other)), (401, "access.no_key"));
    let (status, all) = http(port, "GET", "/api/v1/backups", Some(&key)).await;
    assert_eq!((status, all.as_array().map(Vec::len)), (200, Some(1)));
    let id = all[0]["id"].as_str().unwrap();
    assert_eq!(all[0]["created_at"], at);
    let path = format!("/api/v1/backups/{id}/restorations");
    let (status, operation) = http(port, "POST", &path, Some(&key)).await;
    assert_eq!((status, operation["state"].as_str()), (202, Some("done")));
    let (mut port, mut answer) = (port, (0, Value::Null));
    for _ in 0..200 {
        if let Some(file) = EngineFile::read(running.dir.path())
            && file.port > 0
        {
            port = file.port;
            answer = try_http(port, "GET", "/api/v1/health", None)
                .await
                .unwrap_or_default();
            if answer.0 == 200 {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        (answer.0, answer.1["status"].as_str()),
        (200, Some("ready"))
    );
    let (status, _) = http(port, "GET", "/api/v1/storage/roots", Some(&key)).await;
    assert_eq!(status, 200);
    assert!(running.dir.path().join("engine.db.damaged").exists());
    let home = running.end().await;
    assert_eq!(rows(&home.path().join("engine.db")).await, 1);
}

/// The rows of the restored list, read with the store kit.
async fn rows(database: &Path) -> i64 {
    let pool = xd_store_kit::open(database).await.unwrap();
    pool.read(|c| Ok(c.query_row("SELECT count(*) FROM list_item", [], |r| r.get(0))?))
        .await
        .unwrap()
}

#[tokio::test]
async fn a_damaged_engine_that_is_stopped_ends_cleanly() {
    let (dir, _) = home_with_one_copy_and_damage().await;
    let running = Running::start(dir).await;
    let (home, port) = (running.dir.path().to_path_buf(), running.port);
    running.end().await;
    assert!(EngineFile::read(&home).is_none());
    assert!(TcpListener::bind(("127.0.0.1", port)).await.is_ok());
}
