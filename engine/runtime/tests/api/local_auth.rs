//! Only programs that know the key of this computer, and the own Web UI, may call the engine.
use std::fs;
use std::path::Path;

use axum::http::header::{HOST as HOST_HEADER, ORIGIN as ORIGIN_HEADER};
use axum::http::{HeaderValue, Method};
use bytes::Bytes;
use serde_json::json;
use xd_runtime::http::{Access, LocalKey, write_key};

use crate::common::{answer, request};
use crate::guarded::{EVIL, HOST, ORIGIN, PORT, guarded, guarded_with};

const LIST: &str = "/api/v1/downloads";
/// The shape of the id of an extension in Chrome and Edge.
const EXTENSION: &str = "abcdefghijklmnopabcdefghijklmnop";

// AC1
#[tokio::test]
async fn without_a_key_or_a_cookie_every_route_but_health_answers_401() {
    let g = guarded().await;
    for uri in [
        LIST,
        "/api/v1/downloads/dl_x",
        "/api/v1/storage/roots",
        "/api/v1/nothing",
        "/",
    ] {
        g.ask(uri, &[("host", HOST)])
            .await
            .problem(401, "access.no_key");
    }
    let health = g.ask("/api/v1/health", &[("host", HOST)]).await;
    assert_eq!(health.status, 200, "{}", health.body);
    assert_eq!(health.body["status"], "ready");
    g.assert_no_route_ran();
}

#[tokio::test]
async fn a_wrong_key_or_cookie_is_the_same_as_none() {
    let g = guarded().await;
    let key = g.key.clone();
    let other = format!(
        "{}{}",
        if key.starts_with('0') { '1' } else { '0' },
        &key[1..]
    );
    let wrong = [
        ("authorization", format!("Bearer {other}")),
        ("authorization", "Bearer ".to_owned()),
        ("authorization", "Bearer".to_owned()),
        ("authorization", key.clone()),
        ("authorization", format!("Basic {key}")),
        ("authorization", format!("Bearer {key}0")),
        ("authorization", format!("Bearer {}", &key[..63])),
        ("cookie", "xdl_session=0123".to_owned()),
        ("cookie", format!("xdl_session={key}")),
        ("cookie", format!("session={key}")),
        ("cookie", "xdl_session=".to_owned()),
        ("cookie", "xdl_session".to_owned()),
    ];
    for (name, value) in &wrong {
        let answer = g.ask(LIST, &[("host", HOST), (name, value)]).await;
        answer.problem(401, "access.no_key");
    }
    g.assert_no_route_ran();
}

// AC2
#[tokio::test]
async fn a_foreign_host_or_origin_is_refused_before_the_route_runs() {
    let g = guarded().await;
    let bearer = g.bearer();
    let body = json!({ "url": "http://127.0.0.1:17999/a.bin" }).to_string();
    // The right key with a foreign host, and the right key with a foreign origin.
    let cases = [("evil.com", None), (HOST, Some(EVIL))];
    for (host, origin) in cases {
        let mut headers = vec![
            ("host", host),
            ("authorization", bearer.as_str()),
            ("content-type", "application/json"),
            ("idempotency-key", "k-1"),
        ];
        headers.extend(origin.map(|origin| ("origin", origin)));
        let routes = [
            (Method::GET, LIST, None),
            (Method::POST, LIST, Some(Bytes::from(body.clone()))),
            (Method::DELETE, "/api/v1/downloads/dl_1", None),
            (Method::GET, "/api/v1/health", None),
            (Method::GET, "/start?code=x", None),
            (Method::GET, "/api/v1/nothing", None),
        ];
        for (method, uri, body) in routes {
            let a = g.call(method, uri, &headers, body).await;
            a.problem(403, "access.origin");
        }
    }
    g.assert_no_route_ran();
}

#[tokio::test]
async fn only_these_hosts_are_local() {
    let g = guarded().await;
    let bearer = g.bearer();
    let local = [
        "127.0.0.1",
        "127.0.0.1:17480",
        "127.0.0.1:1",
        "[::1]",
        "[::1]:17480",
        "localhost",
        "localhost:17480",
        "LOCALHOST",
        "Localhost:9",
    ];
    for host in local {
        let a = g
            .ask(LIST, &[("host", host), ("authorization", &bearer)])
            .await;
        assert_eq!(a.status, 200, "{host}: {}", a.body);
    }
    let foreign = [
        "evil.com",
        "evil.com:17480",
        "127.0.0.1.evil.com",
        "localhost.evil.com",
        "127.0.0.2",
        "127.1",
        "[::2]",
        "[::ffff:127.0.0.1]",
        "0.0.0.0",
        "",
        "127.0.0.1@evil.com",
        "evil.com@127.0.0.1",
        "127.0.0.1:80:90",
        "127.0.0.1 evil.com",
        "localhost.",
        "a.localhost",
    ];
    for host in foreign {
        let a = g
            .ask(LIST, &[("host", host), ("authorization", &bearer)])
            .await;
        a.problem(403, "access.origin");
    }
}

#[tokio::test]
async fn the_host_may_come_from_the_target_but_is_never_missing_or_foreign() {
    let g = guarded().await;
    let bearer = g.bearer();
    let auth = [("authorization", bearer.as_str())];
    g.ask(LIST, &auth).await.problem(403, "access.origin");
    let own = format!("http://{HOST}{LIST}");
    assert_eq!(g.ask(&own, &auth).await.status, 200);
    let foreign = format!("http://evil.com{LIST}");
    let both = [("host", HOST), auth[0]];
    g.ask(&foreign, &both).await.problem(403, "access.origin");
    let two = [("host", HOST), ("host", "evil.com"), auth[0]];
    g.ask(LIST, &two).await.problem(403, "access.origin");
    let mut unreadable = request(Method::GET, LIST, &auth, None);
    let bytes = HeaderValue::from_bytes(b"127.0.0.1\xff").unwrap();
    unreadable.headers_mut().insert(HOST_HEADER, bytes);
    answer(&g.router, unreadable)
        .await
        .problem(403, "access.origin");
}

#[tokio::test]
async fn only_the_own_address_and_the_own_extension_are_known_origins() {
    let g = guarded_with(|access| access.with_extension(EXTENSION)).await;
    let bearer = g.bearer();
    let chrome = format!("chrome-extension://{EXTENSION}");
    let firefox = format!("moz-extension://{EXTENSION}");
    for origin in [ORIGIN, chrome.as_str(), firefox.as_str()] {
        let headers = [
            ("host", HOST),
            ("authorization", &bearer),
            ("origin", origin),
        ];
        let a = g.ask(LIST, &headers).await;
        assert_eq!(a.status, 200, "{origin}: {}", a.body);
    }
    let foreign = [
        EVIL,
        "http://127.0.0.1:17481",
        "http://127.0.0.1",
        "http://localhost:17480",
        "https://127.0.0.1:17480",
        "null",
        "http://127.0.0.1:17480/",
        "chrome-extension://bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        "chrome-extension://abcdefghijklmnopabcdefghijklmnopq",
        "chrome-extension://",
        "moz-extension://other",
        "",
    ];
    for origin in foreign {
        let headers = [
            ("host", HOST),
            ("authorization", &bearer),
            ("origin", origin),
        ];
        g.ask(LIST, &headers).await.problem(403, "access.origin");
    }
}

#[tokio::test]
async fn an_extension_is_foreign_until_its_id_is_given() {
    let g = guarded().await;
    let bearer = g.bearer();
    let chrome = format!("chrome-extension://{EXTENSION}");
    let headers = [
        ("host", HOST),
        ("authorization", &bearer),
        ("origin", &chrome),
    ];
    g.ask(LIST, &headers).await.problem(403, "access.origin");
}

#[tokio::test]
async fn every_origin_of_a_request_must_be_known() {
    let g = guarded().await;
    let bearer = g.bearer();
    let base = [("host", HOST), ("authorization", bearer.as_str())];
    let twice = [base[0], base[1], ("origin", ORIGIN), ("origin", ORIGIN)];
    assert_eq!(g.ask(LIST, &twice).await.status, 200);
    let mixed = [base[0], base[1], ("origin", ORIGIN), ("origin", EVIL)];
    g.ask(LIST, &mixed).await.problem(403, "access.origin");
    let mut unreadable = request(Method::GET, LIST, &base, None);
    let bytes = HeaderValue::from_bytes(b"http://127.0.0.1:17480\xff").unwrap();
    unreadable.headers_mut().insert(ORIGIN_HEADER, bytes);
    answer(&g.router, unreadable)
        .await
        .problem(403, "access.origin");
}

#[tokio::test]
async fn the_host_and_the_origin_come_before_the_key() {
    let g = guarded().await;
    g.ask(LIST, &[("host", "evil.com")])
        .await
        .problem(403, "access.origin");
    g.ask(LIST, &[("host", HOST), ("origin", EVIL)])
        .await
        .problem(403, "access.origin");
    let wrong = [
        ("host", HOST),
        ("origin", ORIGIN),
        ("authorization", "Bearer x"),
    ];
    g.ask(LIST, &wrong).await.problem(401, "access.no_key");
}

// AC3
/// The key file is open to the user alone: on Unix its mode is 0600, on Windows its access list
/// has one entry.
#[cfg(unix)]
fn is_closed(file: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(file).unwrap().permissions().mode() & 0o777 == 0o600
}

#[cfg(windows)]
fn access_list(file: &Path) -> String {
    let listing = std::process::Command::new("icacls")
        .arg(file)
        .output()
        .expect("icacls runs");
    String::from_utf8_lossy(&listing.stdout).into_owned()
}

#[cfg(windows)]
fn is_closed(file: &Path) -> bool {
    access_list(file).matches(":(").count() == 1
}

/// Lets everybody read the file.
#[cfg(unix)]
fn open_to_all(file: &Path) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(file, fs::Permissions::from_mode(0o644)).unwrap();
}

#[cfg(windows)]
fn open_to_all(file: &Path) {
    let granted = std::process::Command::new("icacls")
        .arg(file)
        .args(["/grant", "*S-1-1-0:R"])
        .output()
        .expect("icacls runs");
    assert!(granted.status.success());
}

fn key_file(home: &Path) -> std::path::PathBuf {
    home.join("engine.key")
}

#[test]
fn only_the_user_can_read_the_key_file() {
    let home = tempfile::tempdir().unwrap();
    write_key(home.path()).unwrap();
    let file = key_file(home.path());
    assert!(is_closed(&file), "the key file is open to others");
}

#[test]
fn the_key_is_64_hexadecimal_characters_and_the_file_holds_it() {
    let home = tempfile::tempdir().unwrap();
    let key = write_key(home.path()).unwrap();
    assert_eq!(key.0.len(), 64);
    assert!(key.0.bytes().all(|b| b.is_ascii_hexdigit()), "{}", key.0);
    assert_eq!(fs::read_to_string(key_file(home.path())).unwrap(), key.0);
}

#[test]
fn two_homes_get_two_long_and_different_keys() {
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (a, b) = (write_key(a.path()).unwrap(), write_key(b.path()).unwrap());
    assert_eq!(a.0.len(), 64);
    assert_ne!(a.0, b.0);
}

#[test]
fn the_key_is_never_printed() {
    let key = LocalKey("0123456789abcdef".repeat(4));
    assert_eq!(format!("{key:?}"), "LocalKey(***)");
    let access = Access::new(key, PORT);
    let code = access.issue_code();
    let text = format!("{access:?}");
    assert!(text.contains(&PORT.to_string()), "{text}");
    assert!(!text.contains("0123456789abcdef"), "{text}");
    assert!(!text.contains(&code), "{text}");
}

#[test]
fn the_same_key_comes_back_at_the_next_start() {
    let home = tempfile::tempdir().unwrap();
    let first = write_key(home.path()).unwrap();
    let again = write_key(home.path()).unwrap();
    assert_eq!(first.0, again.0);
    assert_eq!(fs::read_to_string(key_file(home.path())).unwrap(), first.0);
}

#[test]
fn a_key_that_was_written_by_hand_is_kept_as_it_is() {
    let hex: String = (0..64_u32)
        .map(|n| char::from_digit(n % 16, 16).unwrap().to_ascii_uppercase())
        .collect();
    let spellings = [
        hex.clone(),
        format!("{hex}\n"),
        format!("  {hex}\r\n"),
        hex.to_lowercase(),
    ];
    for text in spellings {
        let home = tempfile::tempdir().unwrap();
        fs::write(key_file(home.path()), &text).unwrap();
        let read = write_key(home.path()).unwrap();
        assert_eq!(read.0, text.trim());
        assert_eq!(fs::read_to_string(key_file(home.path())).unwrap(), text);
    }
}

#[test]
fn a_damaged_key_file_gets_a_new_key() {
    let (short, long) = ("0123456789abcdef".repeat(4), "0".repeat(65));
    let not_hex = "g".repeat(64);
    let damaged: [&[u8]; 7] = [
        b"",
        b"not a key",
        &short.as_bytes()[..63],
        long.as_bytes(),
        not_hex.as_bytes(),
        &[0xff; 64],
        b"\n\n",
    ];
    for bytes in damaged {
        let home = tempfile::tempdir().unwrap();
        fs::write(key_file(home.path()), bytes).unwrap();
        let key = write_key(home.path()).unwrap();
        assert_eq!(key.0.len(), 64);
        assert!(key.0.bytes().all(|b| b.is_ascii_hexdigit()), "{}", key.0);
        assert_eq!(fs::read_to_string(key_file(home.path())).unwrap(), key.0);
        assert!(is_closed(&key_file(home.path())));
    }
}

#[test]
fn a_key_file_that_others_can_read_is_closed_again_and_keeps_its_key() {
    let home = tempfile::tempdir().unwrap();
    let key = write_key(home.path()).unwrap();
    let file = key_file(home.path());
    open_to_all(&file);
    assert!(!is_closed(&file), "the file could not be opened to all");
    let again = write_key(home.path()).unwrap();
    assert_eq!(again.0, key.0);
    assert!(is_closed(&file), "the key file is still open to others");
}

#[test]
fn a_key_file_that_cannot_be_opened_is_an_error() {
    let home = tempfile::tempdir().unwrap();
    fs::create_dir(key_file(home.path())).unwrap();
    assert!(write_key(home.path()).is_err());
    assert!(write_key(&home.path().join("missing")).is_err());
}

// AC4
#[tokio::test]
async fn the_right_key_and_a_local_host_answer_and_the_route_runs() {
    let g = guarded().await;
    let bearer = g.bearer();
    for scheme in ["Bearer", "bearer", "BEARER"] {
        let authorization = format!("{scheme} {}", g.key);
        let a = g
            .ask(LIST, &[("host", HOST), ("authorization", &authorization)])
            .await;
        assert_eq!(a.status, 200, "{scheme}: {}", a.body);
        assert!(a.body["items"].is_array(), "{}", a.body);
    }
    assert_eq!(g.rig.fake.queries.lock().unwrap().len(), 3);
    let headers = [
        ("host", HOST),
        ("authorization", bearer.as_str()),
        ("origin", ORIGIN),
        ("content-type", "application/json"),
        ("idempotency-key", "k-1"),
    ];
    let body = json!({ "url": "http://127.0.0.1:17999/a.bin" }).to_string();
    let added = g
        .call(Method::POST, LIST, &headers, Some(Bytes::from(body)))
        .await;
    assert_eq!(added.status, 201, "{}", added.body);
    assert_eq!(g.rig.fake.all.lock().unwrap().len(), 1);
}
