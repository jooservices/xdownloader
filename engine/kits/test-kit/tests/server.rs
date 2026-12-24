use std::time::Duration;

use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use xd_test_kit::{Act, FakeServer};

struct Answer {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Answer {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

async fn raw(server: &FakeServer, request: &str) -> Vec<u8> {
    let addr = server.url.trim_start_matches("http://");
    let mut stream = TcpStream::connect(addr).await.expect("connect");
    stream.write_all(request.as_bytes()).await.expect("write");
    stream.shutdown().await.expect("shutdown write");
    let mut out = Vec::new();
    stream.read_to_end(&mut out).await.expect("read");
    out
}

async fn get_with(server: &FakeServer, path: &str, extra: &str) -> Answer {
    let request = format!("GET {path} HTTP/1.1\r\nHost: x\r\n{extra}\r\n");
    let out = raw(server, &request).await;
    let split = out.windows(4).position(|w| w == b"\r\n\r\n").expect("head");
    let head = String::from_utf8(out[..split].to_vec()).expect("utf8");
    let mut lines = head.split("\r\n");
    let status = lines
        .next()
        .and_then(|l| l.split(' ').nth(1))
        .and_then(|s| s.parse().ok())
        .expect("status");
    let headers = lines
        .filter_map(|l| l.split_once(": "))
        .map(|(n, v)| (n.to_owned(), v.to_owned()))
        .collect();
    Answer {
        status,
        headers,
        body: out[split + 4..].to_vec(),
    }
}

async fn get(server: &FakeServer, path: &str) -> Answer {
    get_with(server, path, "").await
}

fn sha(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

#[tokio::test]
async fn ac1_script_answers_in_order_and_last_repeats() {
    let server = FakeServer::start(1).await;
    server.file("/a", 10);
    server.script("/a", vec![Act::Status(503), Act::Serve]);
    assert_eq!(get(&server, "/a").await.status, 503);
    assert_eq!(get(&server, "/a").await.status, 200);
    assert_eq!(get(&server, "/a").await.status, 200);
}

#[tokio::test(start_paused = true)]
async fn ac2_link_expires_after_test_time() {
    let server = FakeServer::start(1).await;
    server.file("/a", 10);
    server.script("/a", vec![Act::ExpireAfter(Duration::from_secs(60))]);
    assert_eq!(get(&server, "/a").await.status, 200);
    tokio::time::advance(Duration::from_secs(61)).await;
    assert_eq!(get(&server, "/a").await.status, 403);
}

#[tokio::test]
async fn ac3_same_seed_same_bytes() {
    let one = FakeServer::start(7).await;
    let two = FakeServer::start(7).await;
    let sha_one = one.file("/a", 1000);
    let sha_two = two.file("/a", 1000);
    let body_one = get(&one, "/a").await.body;
    let body_two = get(&two, "/a").await.body;
    assert_eq!(body_one, body_two);
    assert_eq!(body_one.len(), 1000);
    assert_eq!(sha_one, sha_two);
    assert_eq!(sha(&body_one), sha_one);
}

#[tokio::test]
async fn other_seed_gives_other_bytes() {
    let one = FakeServer::start(7).await;
    let two = FakeServer::start(8).await;
    assert_ne!(one.file("/a", 100), two.file("/a", 100));
}

#[tokio::test]
async fn unknown_path_is_404_and_recorded() {
    let server = FakeServer::start(1).await;
    assert_eq!(get(&server, "/nope").await.status, 404);
    let seen = server.requests.lock().unwrap().clone();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].method, "GET");
    assert_eq!(seen[0].path, "/nope");
    assert!(
        seen[0]
            .headers
            .contains(&("Host".to_owned(), "x".to_owned()))
    );
    assert_eq!(seen[0].range, None);
}

#[tokio::test]
async fn script_without_file_is_404() {
    let server = FakeServer::start(1).await;
    server.script("/a", vec![Act::Serve]);
    assert_eq!(get(&server, "/a").await.status, 404);
}

#[tokio::test]
async fn range_gives_206_and_matching_bytes() {
    let server = FakeServer::start(3).await;
    server.file("/a", 100);
    let whole = get(&server, "/a").await;
    assert_eq!(whole.status, 200);
    assert_eq!(whole.header("Accept-Ranges"), Some("bytes"));
    let part = get_with(&server, "/a", "range: bytes=10-19\r\n").await;
    assert_eq!(part.status, 206);
    assert_eq!(part.header("Content-Range"), Some("bytes 10-19/100"));
    assert_eq!(part.body, whole.body[10..20]);
    let tail = get_with(&server, "/a", "Range: bytes=90-\r\n").await;
    assert_eq!(tail.body, whole.body[90..]);
    let beyond = get_with(&server, "/a", "Range: bytes=95-500\r\n").await;
    assert_eq!(beyond.body, whole.body[95..]);
    let seen = server.requests.lock().unwrap().clone();
    assert_eq!(seen[1].range, Some(10..20));
    assert_eq!(seen[2].range, Some(90..100));
}

#[tokio::test]
async fn range_start_past_end_is_416() {
    let server = FakeServer::start(3).await;
    server.file("/a", 100);
    let answer = get_with(&server, "/a", "Range: bytes=100-\r\n").await;
    assert_eq!(answer.status, 416);
    assert_eq!(answer.header("Content-Range"), Some("bytes */100"));
    assert!(answer.body.is_empty());
}

#[tokio::test]
async fn range_that_is_not_understood_is_ignored() {
    let server = FakeServer::start(3).await;
    server.file("/a", 100);
    for value in ["items=1-2", "bytes=12", "bytes=-5", "bytes=x-2"] {
        let answer = get_with(&server, "/a", &format!("Range: {value}\r\n")).await;
        assert_eq!(answer.status, 200, "{value}");
        assert_eq!(answer.body.len(), 100);
    }
    let seen = server.requests.lock().unwrap().clone();
    assert!(seen.iter().all(|r| r.range.is_none()));
}

#[tokio::test]
async fn range_of_a_missing_file_is_recorded_with_open_end() {
    let server = FakeServer::start(3).await;
    assert_eq!(
        get_with(&server, "/m", "Range: bytes=5-\r\n").await.status,
        404
    );
    let seen = server.requests.lock().unwrap().clone();
    assert_eq!(seen[0].range, Some(5..u64::MAX));
}

#[tokio::test]
async fn retry_after_redirect_and_html() {
    let server = FakeServer::start(1).await;
    server.file("/a", 10);
    server.script(
        "/a",
        vec![
            Act::RetryAfter {
                status: 429,
                seconds: 7,
            },
            Act::Redirect("/b".to_owned()),
            Act::HtmlPage,
        ],
    );
    let limited = get(&server, "/a").await;
    assert_eq!(limited.status, 429);
    assert_eq!(limited.header("Retry-After"), Some("7"));
    let moved = get(&server, "/a").await;
    assert_eq!(moved.status, 302);
    assert_eq!(moved.header("Location"), Some("/b"));
    let page = get(&server, "/a").await;
    assert_eq!(page.status, 200);
    assert_eq!(page.header("Content-Type"), Some("text/html"));
    assert!(String::from_utf8(page.body).unwrap().contains("<html>"));
}

#[tokio::test]
async fn ignore_range_sends_the_whole_file() {
    let server = FakeServer::start(1).await;
    server.file("/a", 50);
    server.script("/a", vec![Act::IgnoreRange]);
    let answer = get_with(&server, "/a", "Range: bytes=10-19\r\n").await;
    assert_eq!(answer.status, 200);
    assert_eq!(answer.body.len(), 50);
}

#[tokio::test]
async fn change_file_changes_the_bytes() {
    let server = FakeServer::start(1).await;
    server.file("/a", 50);
    server.script("/a", vec![Act::Serve, Act::ChangeFile]);
    let before = get(&server, "/a").await.body;
    let after = get(&server, "/a").await.body;
    assert_ne!(before, after);
    assert_eq!(after.len(), 50);
}

#[tokio::test]
async fn cut_after_sends_fewer_bytes_than_promised() {
    let server = FakeServer::start(1).await;
    server.file("/a", 50);
    server.script("/a", vec![Act::CutAfter(20), Act::CutAfter(500)]);
    let cut = get(&server, "/a").await;
    assert_eq!(cut.body.len(), 20);
    let all = get(&server, "/a").await;
    assert_eq!(all.body.len(), 50);
}

#[tokio::test]
async fn client_that_leaves_early_does_not_break_the_server() {
    let server = FakeServer::start(1).await;
    server.file("/a", 5);
    assert!(raw(&server, "").await.is_empty());
    assert_eq!(get(&server, "/a").await.status, 200);
}

#[tokio::test]
async fn garbage_request_is_recorded_and_answered() {
    let server = FakeServer::start(1).await;
    let out = raw(&server, "\r\n\r\n").await;
    assert!(out.starts_with(b"HTTP/1.1 404"));
    let seen = server.requests.lock().unwrap().clone();
    assert_eq!(seen[0].path, "");
}

#[tokio::test]
async fn poisoned_lock_is_still_usable() {
    let server = FakeServer::start(1).await;
    let requests = std::sync::Arc::clone(&server.requests);
    let _ = std::thread::spawn(move || {
        let _guard = requests.lock().unwrap();
        panic!("poison");
    })
    .join();
    server.file("/a", 5);
    assert_eq!(get(&server, "/a").await.status, 200);
}

#[tokio::test]
async fn headers_are_added_to_every_answer_of_the_path() {
    let server = FakeServer::start(1).await;
    server.file("/a", 10);
    server.headers(
        "/a",
        &[
            ("Content-Disposition", "attachment; filename=\"bài 1.pdf\""),
            ("ETag", "\"v1\""),
        ],
    );
    let first = get(&server, "/a").await;
    assert_eq!(
        first.header("Content-Disposition"),
        Some("attachment; filename=\"bài 1.pdf\"")
    );
    assert_eq!(first.header("ETag"), Some("\"v1\""));
    let part = get_with(&server, "/a", "Range: bytes=0-0\r\n").await;
    assert_eq!(part.status, 206);
    assert_eq!(part.header("ETag"), Some("\"v1\""));
    assert_eq!(get(&server, "/other").await.header("ETag"), None);
}

#[tokio::test]
async fn setting_headers_again_replaces_the_old_ones() {
    let server = FakeServer::start(1).await;
    server.file("/a", 10);
    server.headers("/a", &[("ETag", "\"v1\"")]);
    server.headers("/a", &[("ETag", "\"v2\"")]);
    let answer = get(&server, "/a").await;
    assert_eq!(answer.header("ETag"), Some("\"v2\""));
    assert_eq!(
        answer.headers.iter().filter(|(n, _)| n == "ETag").count(),
        1
    );
}

#[tokio::test]
async fn headers_of_a_path_without_a_file_are_kept_for_its_script() {
    let server = FakeServer::start(1).await;
    server.headers("/m", &[("X-One", "1")]);
    server.script("/m", vec![Act::Status(410)]);
    let answer = get(&server, "/m").await;
    assert_eq!(answer.status, 410);
    assert_eq!(answer.header("X-One"), Some("1"));
}

#[tokio::test]
async fn multistatus_answers_207_with_the_xml_and_unauthorized_answers_401() {
    let server = FakeServer::start(1).await;
    server.script(
        "/dav/",
        vec![
            Act::Multistatus("<multistatus/>".to_owned()),
            Act::Status(401),
        ],
    );
    let request = "PROPFIND /dav/ HTTP/1.1\r\nHost: x\r\nDepth: 1\r\n\r\n";
    let out = raw(&server, request).await;
    let text = String::from_utf8(out).unwrap();
    assert!(text.starts_with("HTTP/1.1 207 "));
    assert!(text.contains("Content-Type: application/xml; charset=utf-8\r\n"));
    assert!(text.ends_with("<multistatus/>"));
    let text = String::from_utf8(raw(&server, request).await).unwrap();
    assert!(text.starts_with("HTTP/1.1 401 "));
    let seen = server.requests.lock().unwrap();
    assert_eq!(seen[0].method, "PROPFIND");
}
