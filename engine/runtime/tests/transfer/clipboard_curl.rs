//! XDWL-546: Integration tests for clipboard watch wiring and cURL paste in `POST /downloads`.
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::any;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use xd_platform_os::fake::FakeClipboard;

use crate::rig::{Engine, Plan, Script, Setup};

struct CookieServer {
    port: u16,
    seen: Arc<Mutex<Vec<HeaderMap>>>,
    task: tokio::task::JoinHandle<()>,
}

impl CookieServer {
    async fn start(payload: Vec<u8>, expected_cookie: &'static str) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_ref = Arc::clone(&seen);
        let payload = Arc::new(payload);
        let app = Router::new().fallback(any(move |headers: HeaderMap| {
            let seen_ref = Arc::clone(&seen_ref);
            let payload = Arc::clone(&payload);
            async move {
                seen_ref.lock().unwrap().push(headers.clone());
                let has_cookie = headers.get(header::COOKIE).and_then(|v| v.to_str().ok())
                    == Some(expected_cookie);
                let has_trace =
                    headers.get("x-trace").and_then(|v| v.to_str().ok()) == Some("req-546");
                if has_cookie && has_trace {
                    (StatusCode::OK, payload.as_ref().clone()).into_response()
                } else {
                    StatusCode::FORBIDDEN.into_response()
                }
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

    fn saw_cookie(&self, expected: &str) -> bool {
        self.seen.lock().unwrap().iter().any(|headers| {
            headers.get(header::COOKIE).and_then(|v| v.to_str().ok()) == Some(expected)
        })
    }
}

impl Drop for CookieServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

// AC1: Given the clipboard setting on, when a file link is copied, then one capture.clipboard offer is emitted.
#[tokio::test]
async fn clipboard_watch_emits_one_offer_when_setting_on_ac1() {
    let clipboard = Arc::new(FakeClipboard::with_text(
        "https://files.example.com/before-on.zip",
    ));
    let engine = Engine::with_clipboard(
        &Script::new(Plan::file(0)),
        Setup::Normal,
        Arc::clone(&clipboard) as Arc<dyn xd_platform_os::Clipboard>,
    )
    .await;

    // Default setting is off: the clipboard must not be polled while off.
    let (status, policy) = engine.call("GET", "/capture-policy", None).await;
    assert_eq!(status, 200, "{policy}");
    assert_eq!(policy["clipboard"], false);
    assert_eq!(clipboard.reads(), 0);

    let mut listener = engine.listen().await;

    // Enable clipboard watching via capture policy.
    let rev = policy["revision"].as_u64().unwrap();
    let tag = format!("If-Match: \"{rev}\"\r\n");
    let (status, updated) = engine
        .call_with(
            "PATCH",
            "/capture-policy",
            Some(&json!({"clipboard": true})),
            &tag,
        )
        .await;
    assert_eq!(status, 200, "{updated}");
    assert_eq!(updated["clipboard"], true);

    // Copy a downloadable file link and verify one capture.clipboard offer arrives on /events.
    let link = "https://cdn.example.com/release-1.0.zip";
    clipboard.set(Some(link.to_owned()));
    let stream = tokio::time::timeout(Duration::from_secs(10), listener.until("capture.clipboard"))
        .await
        .expect("capture.clipboard event did not arrive in time");
    assert!(stream.contains(link), "{stream}");
    assert_eq!(
        stream.matches("capture.clipboard").count(),
        1,
        "expected exactly one offer: {stream}"
    );

    // Wait past another poll tick with the same link and private non-link text: no extra offer and no leak.
    let reads_before = clipboard.reads();
    while clipboard.reads() <= reads_before {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    clipboard.set(Some("private-clipboard-note-546".to_owned()));
    let reads_after = clipboard.reads();
    while clipboard.reads() <= reads_after {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let dir = engine.end().await;
    let log = std::fs::read_to_string(dir.path().join("home").join("logs").join("engine.log"))
        .unwrap_or_default();
    assert!(!log.contains("private-clipboard-note-546"), "{log}");
    assert!(!log.contains(link), "{log}");
}

// AC2: Given POST /downloads with a curl command carrying a cookie, when added, then the download
// uses its headers and the cookie is hidden from views.
#[tokio::test]
async fn curl_paste_with_cookie_completes_download_and_hides_cookie_ac2() {
    let payload: Vec<u8> = (0_u32..4096).map(|i| ((i + 11) % 251) as u8).collect();
    let expected = payload.clone();
    let cookie = "sid=demo-session-546";
    let server = CookieServer::start(payload, cookie).await;

    let engine = Engine::with(&Script::new(Plan::file(0)), Setup::RealHttp).await;
    let command = format!(
        "curl '{}' \\\n  -b '{}' \\\n  -H 'X-Trace: req-546' \\\n  -H 'Referer: https://app.example.com/files' \\\n  -o 'report-546.bin'",
        server.url("/protected.bin"),
        cookie
    );
    let (status, created) = engine
        .call("POST", "/downloads", Some(&json!({ "curl": command })))
        .await;
    assert_eq!(status, 201, "{created}");
    let id = created["id"].as_str().unwrap().to_owned();

    // Cookie must be hidden from POST 201, GET /downloads/{id}, and GET /downloads views.
    assert!(
        !created.to_string().contains(cookie),
        "cookie leaked in 201 body: {created}"
    );
    assert_eq!(created["page_url"], "https://app.example.com/files");
    assert_eq!(
        created["extras"]["headers"],
        json!([
            { "name": "X-Trace", "value": "req-546" },
            { "name": "Referer", "value": "https://app.example.com/files" }
        ])
    );

    let view = engine.item(&id).await;
    assert!(
        !view.to_string().contains(cookie),
        "cookie leaked in GET view: {view}"
    );
    let (list_status, list) = engine.call("GET", "/downloads", None).await;
    assert_eq!(list_status, 200);
    assert!(
        !list.to_string().contains(cookie),
        "cookie leaked in list view: {list}"
    );

    // Download completes against the server requiring the cookie and saves under the -o name.
    let done = engine.until(&id, "completed").await;
    assert_eq!(done["done"].as_u64(), Some(expected.len() as u64));
    assert_eq!(engine.saved("report-546.bin"), expected);
    assert!(server.saw_cookie(cookie));

    let dir = engine.end().await;
    let db = rusqlite::Connection::open(dir.path().join("home").join("engine.db")).unwrap();
    let stored: String = db
        .query_row(
            "SELECT request_json FROM core_download WHERE id = ?1",
            [&id],
            |row| row.get(0),
        )
        .unwrap();
    assert!(
        !stored.contains(cookie),
        "cookie must be stripped after completion"
    );
    assert!(stored.contains("req-546"));
    let log = std::fs::read_to_string(dir.path().join("home").join("logs").join("engine.log"))
        .unwrap_or_default();
    assert!(!log.contains(cookie), "cookie leaked in log: {log}");
}

// AC3: Given a curl command with -k, when posted, then it is refused with the needs-consent code.
#[tokio::test]
async fn curl_paste_with_insecure_flag_refused_with_needs_consent_ac3() {
    let engine = Engine::with(&Script::new(Plan::file(0)), Setup::RealHttp).await;

    for command in [
        "curl -k 'https://files.example.com/a.bin'",
        "curl --insecure 'https://files.example.com/a.bin'",
    ] {
        let (status, problem) = engine
            .call("POST", "/downloads", Some(&json!({ "curl": command })))
            .await;
        assert_eq!(status, 422, "{command}: {problem}");
        assert_eq!(problem["code"], "curl.needs_consent", "{problem}");
    }

    // File reading options are refused without leaking the local file path.
    let secret_path = "/home/alice/private-cookies.txt";
    for command in [
        format!("curl 'https://files.example.com/a.bin' -d @{secret_path}"),
        format!("curl 'https://files.example.com/a.bin' -b {secret_path}"),
    ] {
        let (status, problem) = engine
            .call("POST", "/downloads", Some(&json!({ "curl": command })))
            .await;
        assert_eq!(status, 422, "{command}: {problem}");
        assert_eq!(problem["code"], "curl.file_refused", "{problem}");
        assert!(
            !problem.to_string().contains(secret_path),
            "path leaked: {problem}"
        );
    }

    // Invalid curl text and unsupported options return curl.invalid.
    let (status, not_curl) = engine
        .call(
            "POST",
            "/downloads",
            Some(&json!({ "curl": "wget https://files.example.com/a.bin" })),
        )
        .await;
    assert_eq!(status, 422, "{not_curl}");
    assert_eq!(not_curl["code"], "curl.invalid", "{not_curl}");

    let (status, unknown) = engine
        .call(
            "POST",
            "/downloads",
            Some(&json!({ "curl": "curl https://files.example.com/a.bin --proxy-ntlm" })),
        )
        .await;
    assert_eq!(status, 422, "{unknown}");
    assert_eq!(unknown["code"], "curl.invalid", "{unknown}");
    assert_eq!(unknown["values"]["option"], "--proxy-ntlm", "{unknown}");

    // None of the refused requests created a download.
    let (list_status, list) = engine.call("GET", "/downloads", None).await;
    assert_eq!(list_status, 200);
    assert_eq!(list["items"], Value::Array(vec![]));

    engine.end().await;
}

// AC1: Given the real engine and a fake https server with a self-signed certificate,
// when the curl with -k is posted with consent, then it completes and only it skips certificate checks;
// without consent it is refused with curl.needs_consent.
#[tokio::test]
async fn curl_insecure_tls_consent_completes_and_only_that_download_skips_cert_checks_ac1() {
    use sha2::{Digest, Sha256};
    use xd_test_kit::FakeServer;

    let server = FakeServer::start_tls(42).await;
    let expected_hash = server.file("/secret-551.bin", 4096);
    let https_url = format!("{}/secret-551.bin", server.url);
    let secret = "bearer-secret-551";
    let curl_cmd =
        format!("curl -k '{https_url}' -H 'Authorization: Bearer {secret}' -o 'tls-551.bin'");

    let engine = Engine::with(&Script::new(Plan::file(0)), Setup::RealHttp).await;

    // Without consent: refused with curl.needs_consent and server receives nothing.
    let (status, refused) = engine
        .call("POST", "/downloads", Some(&json!({ "curl": curl_cmd })))
        .await;
    assert_eq!(status, 422, "{refused}");
    assert_eq!(refused["code"], "curl.needs_consent", "{refused}");
    assert!(server.requests.lock().unwrap().is_empty());

    // With insecure_tls_consent: true -> accepted, shown in view, and completes over self-signed HTTPS.
    let (status, created) = engine
        .call(
            "POST",
            "/downloads",
            Some(&json!({ "curl": curl_cmd, "insecure_tls_consent": true })),
        )
        .await;
    assert_eq!(status, 201, "{created}");
    assert_eq!(created["insecure_tls_consent"], true, "{created}");
    assert!(!created.to_string().contains(secret));
    let id = created["id"].as_str().unwrap().to_owned();

    let view = engine.item(&id).await;
    assert_eq!(view["insecure_tls_consent"], true, "{view}");
    assert!(!view.to_string().contains(secret));

    let done = engine.until(&id, "completed").await;
    assert_eq!(done["done"].as_u64(), Some(4096));
    assert_eq!(done["insecure_tls_consent"], true);
    let saved = engine.saved("tls-551.bin");
    assert_eq!(Sha256::digest(&saved).as_slice(), &expected_hash);

    // A second download to the same self-signed HTTPS server without consent keeps cert checks ON.
    let (status2, other) = engine
        .call("POST", "/downloads", Some(&json!({ "url": https_url })))
        .await;
    assert_eq!(status2, 201, "{other}");
    assert_eq!(other["insecure_tls_consent"], false, "{other}");
    let other_id = other["id"].as_str().unwrap().to_owned();
    let failed = engine.until(&other_id, "failed").await;
    assert_eq!(failed["failure"]["code"], "tls.invalid", "{failed}");

    // Verify per-download persistence in SQLite and zero leakage in logs.
    let dir = engine.end().await;
    let db = rusqlite::Connection::open(dir.path().join("home").join("engine.db")).unwrap();
    let stored_consented: String = db
        .query_row(
            "SELECT request_json FROM core_download WHERE id = ?1",
            [&id],
            |row| row.get(0),
        )
        .unwrap();
    let stored_other: String = db
        .query_row(
            "SELECT request_json FROM core_download WHERE id = ?1",
            [&other_id],
            |row| row.get(0),
        )
        .unwrap();
    assert!(
        stored_consented.contains("\"insecure\":true"),
        "{stored_consented}"
    );
    assert!(!stored_consented.contains(secret));
    assert!(!stored_other.contains("\"insecure\""), "{stored_other}");

    let log = std::fs::read_to_string(dir.path().join("home").join("logs").join("engine.log"))
        .unwrap_or_default();
    assert!(!log.contains(secret), "secret leaked in log: {log}");
    assert!(
        !log.contains("curl -k"),
        "curl command leaked in log: {log}"
    );
}
