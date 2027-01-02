//! Real-engine integration tests for `POST /credentials` and `POST /cookies` with `KeyFileVault`
//! (XDWL-562 AC1 and AC2).
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use axum::body::Body;
use axum::http::{Method, Request as HttpRequest, StatusCode};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::{OnceCell, broadcast, watch};
use tower::ServiceExt;
use xd_api_kit::{ApiState, assemble};
use xd_core::control::{Downloads, Events, Secrets, Stop};
use xd_core::lane::{Endpoint, Lane, LaneError, Lanes, Stream};
use xd_core::module::{Context, Contributions, Manifest, Module, ModuleError};
use xd_core::source::{Request as Link, SourceError};
use xd_feature_library::{Remotes, prepare as prepare_library, routes as remote_routes};
use xd_net_kit::{ListedEntry, Listing};
use xd_platform_os::fake::FakeOs;
use xd_platform_secrets::KeyFileVault;
use xd_runtime::http::Listen;
use xd_runtime::{Computer, EngineFile, Options, StartError, serve_with_secrets};

type ContextSlot = Arc<OnceCell<(Arc<dyn Secrets>, Arc<dyn Downloads>)>>;

struct CapturedContext {
    slot: ContextSlot,
}

#[async_trait]
impl Module for CapturedContext {
    fn manifest(&self) -> Manifest {
        Manifest {
            id: "test_secrets_probe",
            requires: &[],
            capabilities: &[],
            settings_schema: "{}",
        }
    }

    async fn start(&self, cx: Context) -> Result<Contributions, ModuleError> {
        let _ = self.slot.set((cx.secrets, cx.downloads));
        Ok(Contributions::default())
    }
}

struct StubLane;

#[async_trait]
impl Lane for StubLane {
    fn id(&self) -> &str {
        "direct"
    }
    async fn lookup(&self, _: &str) -> Result<Option<Vec<std::net::IpAddr>>, LaneError> {
        Ok(None)
    }
    async fn connect(&self, _: &Endpoint) -> Result<Box<dyn Stream>, LaneError> {
        Err(LaneError::Refused)
    }
}

struct OneLane(Arc<dyn Lane>);

#[async_trait]
impl Lanes for OneLane {
    fn allowed(&self) -> Vec<Arc<dyn Lane>> {
        vec![self.0.clone()]
    }
    async fn changed(&self) {
        std::future::pending::<()>().await;
    }
}

/// A remote listing that opens the credential reference from the engine's `Secrets` vault.
struct VaultListing {
    secrets: Arc<dyn Secrets>,
    opened_passwords: Arc<Mutex<Vec<String>>>,
}

#[async_trait]
impl Listing for VaultListing {
    async fn list(
        &self,
        at: &Link,
        path: &str,
        _after: Option<&str>,
        _lane: &dyn Lane,
    ) -> Result<(Vec<ListedEntry>, Option<String>), SourceError> {
        let reference = at.credential.as_deref().ok_or(SourceError::AuthRequired)?;
        let secret = self
            .secrets
            .open(reference)
            .await
            .map_err(|_| SourceError::AuthRequired)?;
        self.opened_passwords
            .lock()
            .expect("lock")
            .push(secret.0.clone());
        Ok((
            vec![ListedEntry {
                name: "archive.tar.gz".to_owned(),
                path: format!("{}/archive.tar.gz", path.trim_end_matches('/')),
                folder: false,
                size: Some(4096),
                modified: None,
            }],
            None,
        ))
    }
}

struct RunningEngine {
    port: u16,
    home: std::path::PathBuf,
    stop: watch::Sender<bool>,
    task: tokio::task::JoinHandle<Result<(), StartError>>,
    context_cell: ContextSlot,
}

impl RunningEngine {
    async fn start(home: &Path, secrets: Arc<dyn Secrets>) -> Self {
        let folder = home.join("downloads");
        let computer = Computer {
            os: Arc::new(FakeOs::default()),
            folder,
        };
        let options = Options {
            rule_keys: Vec::new(),
            home: home.to_path_buf(),
            port: 0,
            open_browser: false,
            web_dir: None,
            listen: Some(Listen {
                address: SocketAddr::from(([127, 0, 0, 1], 0)),
                allow_remote: false,
            }),
        };
        let context_cell = Arc::new(OnceCell::new());
        let probe: Arc<dyn Module> = Arc::new(CapturedContext {
            slot: context_cell.clone(),
        });
        let (tx, rx) = watch::channel(false);
        let mut task = tokio::spawn(serve_with_secrets(
            options,
            Stop(rx),
            vec![probe],
            computer,
            secrets,
        ));
        let port = loop {
            if let Some(file) = EngineFile::read(home)
                && file.port > 0
            {
                break file.port;
            }
            tokio::select! {
                res = &mut task => panic!("engine stopped before ready: {res:?}"),
                () = tokio::time::sleep(Duration::from_millis(20)) => {}
            }
        };
        Self {
            port,
            home: home.to_path_buf(),
            stop: tx,
            task,
            context_cell,
        }
    }

    fn key(&self) -> String {
        std::fs::read_to_string(self.home.join("engine.key")).expect("engine.key")
    }

    async fn send(
        &self,
        method: &str,
        path: &str,
        content_type: Option<&str>,
        body: &[u8],
    ) -> (u16, String, Value) {
        let mut socket = TcpStream::connect(("127.0.0.1", self.port))
            .await
            .expect("connect");
        let mut head = format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {}\r\n",
            self.port,
            self.key()
        );
        if let Some(kind) = content_type {
            head.push_str(&format!("Content-Type: {kind}\r\n"));
        }
        head.push_str(&format!(
            "Content-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        ));
        socket.write_all(head.as_bytes()).await.expect("write head");
        socket.write_all(body).await.expect("write body");
        let mut raw = Vec::new();
        socket.read_to_end(&mut raw).await.expect("read response");
        let text = String::from_utf8(raw).expect("utf8");
        let (headers, payload) = text.split_once("\r\n\r\n").expect("http split");
        let status: u16 = headers
            .lines()
            .next()
            .expect("status line")
            .split_whitespace()
            .nth(1)
            .expect("status code")
            .parse()
            .expect("u16");
        let parsed = serde_json::from_str(payload).unwrap_or(Value::Null);
        (status, payload.to_owned(), parsed)
    }

    async fn stop(self) {
        let _ = self.stop.send(true);
        self.task.await.expect("join").expect("clean stop");
    }
}

fn multipart_cookies(boundary: &str, content: &str) -> Vec<u8> {
    format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"cookies.txt\"\r\nContent-Type: text/plain\r\n\r\n{content}\r\n--{boundary}--\r\n"
    )
    .into_bytes()
}

#[tokio::test]
async fn test_post_credentials_saves_in_key_file_vault_and_remote_listing_uses_it_ac1() {
    let home = tempfile::tempdir().expect("home");
    let keys = tempfile::tempdir().expect("keys");
    let key_file = keys.path().join("secrets.key");
    let vault = Arc::new(KeyFileVault::new(home.path(), &key_file));

    let engine = RunningEngine::start(home.path(), vault).await;
    let password = "Sftp-Pass-Value-9182";
    let payload = json!({
        "site": "sftp.example.test",
        "user": "alice",
        "password": password,
        "method": "auto"
    });
    let (status, raw, body) = engine
        .send(
            "POST",
            "/api/v1/credentials",
            Some("application/json"),
            payload.to_string().as_bytes(),
        )
        .await;
    assert_eq!(status, 201, "{raw}");
    let cred_id = body["id"].as_str().expect("credential id").to_owned();
    assert!(cred_id.starts_with("cr_"), "{cred_id}");
    assert_eq!(body["site"], "sftp.example.test");
    assert_eq!(body["user"], "alice");
    assert_eq!(body["method"], "auto");
    assert!(body.get("password").is_none(), "{body}");
    assert!(!raw.contains(password), "password echoed in response");

    // GET /credentials returns metadata without password.
    let (list_status, list_raw, list_body) =
        engine.send("GET", "/api/v1/credentials", None, b"").await;
    assert_eq!(list_status, 200, "{list_raw}");
    assert_eq!(list_body.as_array().expect("array").len(), 1);
    assert_eq!(list_body[0]["id"], cred_id);
    assert!(!list_raw.contains(password));

    // A later remote listing using the engine's Secrets store opens the password by id.
    let (engine_secrets, engine_downloads) =
        engine.context_cell.get().expect("captured context").clone();
    let opened_passwords = Arc::new(Mutex::new(Vec::new()));
    let listing = Arc::new(VaultListing {
        secrets: engine_secrets,
        opened_passwords: opened_passwords.clone(),
    });
    let remote_dir = tempfile::tempdir().expect("remote db");
    let pool = xd_store_kit::open(&remote_dir.path().join("remotes.db"))
        .await
        .expect("pool");
    prepare_library(&pool).await.expect("prepare library");
    let api = ApiState {
        downloads: engine_downloads,
        pool,
        events: Events(broadcast::channel(4).0),
    };
    let remotes = Arc::new(Remotes::new(
        BTreeMap::from([("sftp".to_owned(), listing as Arc<dyn Listing>)]),
        Arc::new(OneLane(Arc::new(StubLane))),
    ));
    let (router, _) = assemble(vec![remote_routes(remotes)], api);

    let add_remote = json!({
        "name": "Lab SFTP",
        "protocol": "sftp",
        "host": "sftp.example.test",
        "port": 22,
        "user": "alice",
        "path": "/pub",
        "credential": cred_id,
        "bucket": null,
        "region": null
    });
    let add_resp = router
        .clone()
        .oneshot(
            HttpRequest::builder()
                .method(Method::POST)
                .uri("/api/v1/remotes")
                .header("content-type", "application/json")
                .body(Body::from(add_remote.to_string()))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(add_resp.status(), StatusCode::CREATED);
    let add_bytes = add_resp
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    let remote_json: Value = serde_json::from_slice(&add_bytes).expect("json");
    let remote_id = remote_json["id"].as_str().expect("remote id");

    let entries_resp = router
        .oneshot(
            HttpRequest::builder()
                .method(Method::GET)
                .uri(format!("/api/v1/remotes/{remote_id}/entries"))
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(entries_resp.status(), StatusCode::OK);
    let entries_bytes = entries_resp
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    let entries_json: Value = serde_json::from_slice(&entries_bytes).expect("json");
    assert_eq!(entries_json["items"][0]["name"], "archive.tar.gz");
    assert_eq!(
        opened_passwords.lock().expect("lock").as_slice(),
        &[password.to_owned()]
    );

    // POST /cookies also stores cookie jars through KeyFileVault without echoing secret values.
    let cookie_val = "Cookie-Token-4827";
    let jar = format!(
        "# Netscape HTTP Cookie File\n.cdn.example.test\tTRUE\t/\tTRUE\t0\tsid\t{cookie_val}\n"
    );
    let boundary = "xdwl562boundary";
    let form = multipart_cookies(boundary, &jar);
    let (cookie_status, cookie_raw, cookie_body) = engine
        .send(
            "POST",
            "/api/v1/cookies",
            Some(&format!("multipart/form-data; boundary={boundary}")),
            &form,
        )
        .await;
    assert_eq!(cookie_status, 201, "{cookie_raw}");
    assert_eq!(cookie_body.as_array().expect("cookies array").len(), 1);
    assert_eq!(cookie_body[0]["site"], "cdn.example.test");
    assert_eq!(cookie_body[0]["method"], "cookie");
    assert!(!cookie_raw.contains(cookie_val));

    engine.stop().await;

    // Neither engine.db nor logs contain the password or cookie value.
    let db_bytes = std::fs::read(home.path().join("engine.db")).expect("db bytes");
    let log_text = std::fs::read_to_string(home.path().join("logs/engine.log")).unwrap_or_default();
    for secret_value in [password, cookie_val] {
        assert!(!String::from_utf8_lossy(&db_bytes).contains(secret_value));
        assert!(!log_text.contains(secret_value));
    }

    // Reopening with a fresh KeyFileVault after stop still reads the credential.
    let reopened = KeyFileVault::new(home.path(), &key_file);
    assert_eq!(reopened.open(&cred_id).await.expect("reopen").0, password);
}

#[tokio::test]
async fn test_post_credentials_and_cookies_without_key_return_secrets_locked_ac2() {
    let home = tempfile::tempdir().expect("home");
    let missing_parent = tempfile::tempdir().expect("parent");
    let missing_key = missing_parent.path().join("unmounted").join("secrets.key");
    let vault = Arc::new(KeyFileVault::new(home.path(), &missing_key));

    let engine = RunningEngine::start(home.path(), vault).await;
    let payload = json!({
        "site": "ftp.example.test",
        "user": "bob",
        "password": "Never-Saved-991",
        "method": "basic"
    });
    let (status, raw, body) = engine
        .send(
            "POST",
            "/api/v1/credentials",
            Some("application/json"),
            payload.to_string().as_bytes(),
        )
        .await;
    assert_eq!(status, 503, "{raw}");
    assert_eq!(body["code"], "secrets.locked");
    assert!(!raw.contains("Never-Saved-991"));

    // POST /cookies also fails with secrets.locked when no usable key exists.
    let boundary = "xdwl562locked";
    let form = multipart_cookies(
        boundary,
        ".ftp.example.test\tTRUE\t/\tTRUE\t0\tsid\tNever-Saved-Cookie\n",
    );
    let (cookie_status, cookie_raw, cookie_body) = engine
        .send(
            "POST",
            "/api/v1/cookies",
            Some(&format!("multipart/form-data; boundary={boundary}")),
            &form,
        )
        .await;
    assert_eq!(cookie_status, 503, "{cookie_raw}");
    assert_eq!(cookie_body["code"], "secrets.locked");
    assert!(!cookie_raw.contains("Never-Saved-Cookie"));

    // Nothing was stored in SQLite or secrets.bin.
    let (list_status, _, list_body) = engine.send("GET", "/api/v1/credentials", None, b"").await;
    assert_eq!(list_status, 200);
    assert_eq!(list_body, json!([]));
    assert!(!home.path().join("secrets.bin").exists());
    assert!(!missing_key.exists());

    engine.stop().await;
}
