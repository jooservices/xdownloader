use crate::common::{TcpLane, only_item, permanent, request};
use futures_util::StreamExt;
use std::ops::Range;
use xd_core::{
    resume::Validator,
    source::{Item, Opened, Request, Source, SourceError, Transfer},
};
use xd_source_http::HttpSource;
use xd_test_kit::{Act, FakeServer};

fn link(server: &FakeServer, path: &str) -> Request {
    request(&format!("{}{}", server.url, path))
}

async fn probe_item(server: &FakeServer, path: &str) -> (Request, Item) {
    let req = link(server, path);
    let probe = HttpSource::new().probe(&req, &TcpLane).await.unwrap();
    (req, only_item(probe))
}

async fn open_range(req: &Request, item: &Item, range: Range<u64>) -> Result<Opened, SourceError> {
    let source = HttpSource::new();
    let Transfer::Ranged(ranged) = source.transfer() else {
        panic!("the http source is ranged");
    };
    ranged.open(req, item, range, &TcpLane).await
}

async fn collect(opened: Opened) -> Vec<u8> {
    let mut stream = opened.stream;
    let mut bytes = Vec::new();
    while let Some(part) = stream.next().await {
        bytes.extend_from_slice(&part.unwrap());
    }
    bytes
}

#[tokio::test]
async fn open_sends_exactly_the_range_and_reports_what_came() {
    let server = FakeServer::start(5).await;
    server.file("/a", 1000);
    let (req, item) = probe_item(&server, "/a").await;
    let whole = collect(open_range(&req, &item, 0..1000).await.unwrap()).await;
    assert_eq!(whole.len(), 1000);
    let opened = open_range(&req, &item, 10..20).await.unwrap();
    assert_eq!(opened.start, 10);
    assert_eq!(opened.size, Some(1000));
    assert_eq!(collect(opened).await, whole[10..20]);
    let seen = server.requests.lock().unwrap();
    assert_eq!(seen.last().unwrap().range, Some(10..20));
    let sent = seen
        .last()
        .unwrap()
        .headers
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case("range"));
    assert_eq!(sent.map(|(_, v)| v.as_str()), Some("bytes=10-19"));
}

#[tokio::test]
async fn open_of_a_server_that_ignores_the_range_starts_at_zero() {
    let server = FakeServer::start(5).await;
    server.file("/a", 50);
    let (req, item) = probe_item(&server, "/a").await;
    server.script("/a", vec![Act::IgnoreRange]);
    let opened = open_range(&req, &item, 10..20).await.unwrap();
    assert_eq!(opened.start, 0);
    assert_eq!(opened.size, Some(50));
    assert_eq!(collect(opened).await.len(), 50);
}

#[tokio::test]
async fn open_reports_the_version_the_server_sent() {
    let server = FakeServer::start(5).await;
    server.file("/a", 50);
    server.headers("/a", &[("ETag", "\"v1\"")]);
    let (req, item) = probe_item(&server, "/a").await;
    let opened = open_range(&req, &item, 0..10).await.unwrap();
    assert_eq!(opened.validator.unwrap().value, "\"v1\"");
}

#[tokio::test]
async fn open_of_a_file_that_changed_is_changed() {
    let server = FakeServer::start(5).await;
    server.file("/a", 50);
    server.headers("/a", &[("ETag", "\"v1\"")]);
    let (req, item) = probe_item(&server, "/a").await;
    assert!(open_range(&req, &item, 0..10).await.is_ok());
    server.headers("/a", &[("ETag", "\"v2\"")]);
    let error = open_range(&req, &item, 0..10).await.err().unwrap();
    assert!(matches!(error, SourceError::Changed));
}

#[tokio::test]
async fn open_without_a_known_version_does_not_compare() {
    let server = FakeServer::start(5).await;
    server.file("/a", 50);
    let (req, mut item) = probe_item(&server, "/a").await;
    server.headers("/a", &[("ETag", "\"new\"")]);
    assert!(open_range(&req, &item, 0..10).await.is_ok());
    item.validator = Some(Validator {
        value: "\"old\"".into(),
        strong: true,
    });
    server.headers("/a", &[]);
    assert!(open_range(&req, &item, 0..10).await.is_ok());
}

#[tokio::test]
async fn open_maps_the_status_of_the_server() {
    let server = FakeServer::start(5).await;
    server.file("/a", 100);
    let (req, item) = probe_item(&server, "/a").await;
    let past = open_range(&req, &item, 200..300).await.err().unwrap();
    let failure = permanent(past);
    assert_eq!(failure.code, "source.refused");
    assert_eq!(failure.values["status"], "416");
    server.script("/a", vec![Act::Status(404)]);
    let gone = open_range(&req, &item, 0..10).await.err().unwrap();
    assert_eq!(permanent(gone).code, "source.missing");
    server.script("/a", vec![Act::Status(401)]);
    let sign_in = open_range(&req, &item, 0..10).await.err().unwrap();
    assert!(matches!(sign_in, SourceError::AuthRequired));
    server.script(
        "/a",
        vec![Act::RetryAfter {
            status: 503,
            seconds: 3,
        }],
    );
    let busy = open_range(&req, &item, 0..10).await.err().unwrap();
    assert!(matches!(
        busy,
        SourceError::Transient {
            retry_after_secs: Some(3)
        }
    ));
}

#[tokio::test]
async fn open_of_a_partial_answer_without_a_range_fails() {
    let server = FakeServer::start(5).await;
    server.file("/a", 100);
    let (req, item) = probe_item(&server, "/a").await;
    server.script("/a", vec![Act::Status(206)]);
    let error = open_range(&req, &item, 0..10).await.err().unwrap();
    assert_eq!(permanent(error).code, "source.bad_response");
}

#[tokio::test]
async fn open_of_a_cut_connection_gives_data_and_then_a_transient_error() {
    let server = FakeServer::start(5).await;
    server.file("/a", 100);
    let (req, item) = probe_item(&server, "/a").await;
    server.script("/a", vec![Act::CutAfter(5)]);
    let mut stream = open_range(&req, &item, 0..50).await.unwrap().stream;
    let mut got = 0;
    let mut broke = false;
    while let Some(part) = stream.next().await {
        match part {
            Ok(bytes) => got += bytes.len(),
            Err(error) => {
                broke = matches!(
                    error,
                    SourceError::Transient {
                        retry_after_secs: None
                    }
                );
                break;
            }
        }
    }
    assert_eq!(got, 5);
    assert!(broke);
}

#[tokio::test]
async fn open_of_an_empty_range_asks_nothing() {
    let server = FakeServer::start(5).await;
    server.file("/a", 100);
    let (req, item) = probe_item(&server, "/a").await;
    let before = server.requests.lock().unwrap().len();
    let opened = open_range(&req, &item, 5..5).await.unwrap();
    assert_eq!(opened.start, 5);
    assert!(collect(opened).await.is_empty());
    assert_eq!(server.requests.lock().unwrap().len(), before);
}

#[tokio::test]
async fn open_follows_redirects_and_keeps_the_range() {
    let server = FakeServer::start(5).await;
    server.file("/f", 100);
    server.script("/r", vec![Act::Redirect("/f".to_owned())]);
    let req = link(&server, "/r");
    let item = only_item(HttpSource::new().probe(&req, &TcpLane).await.unwrap());
    let opened = open_range(&req, &item, 20..30).await.unwrap();
    assert_eq!(opened.start, 20);
    assert_eq!(
        server.requests.lock().unwrap().last().unwrap().range,
        Some(20..30)
    );
}
