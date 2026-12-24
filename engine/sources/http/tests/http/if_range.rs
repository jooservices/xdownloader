//! `If-Range` on every range after the first, and what a whole answer to a range means.
use crate::common::{TcpLane, only_item, open_with, permanent, request, sent};
use std::ops::Range;
use xd_core::source::{Source, SourceError};
use xd_source_http::HttpSource;
use xd_test_kit::{Act, FakeServer};

const DATE: &str = "Sun, 06 Nov 1994 08:49:37 GMT";

/// A file of 50 bytes with these answer headers.
async fn served(headers: &[(&str, &str)]) -> FakeServer {
    let server = FakeServer::start(5).await;
    server.file("/a", 50);
    server.headers("/a", headers);
    server
}

/// Probes `/a`, opens `range`, and returns the `If-Range` header of the second request.
async fn if_range_of(server: &FakeServer, range: Range<u64>) -> Option<String> {
    let req = request(&format!("{}/a", server.url));
    let source = HttpSource::new();
    let item = only_item(source.probe(&req, &TcpLane).await.unwrap());
    open_with(&source, &req, &item, range).await.unwrap();
    let seen = server.requests.lock().unwrap();
    assert_eq!(seen.len(), 2);
    assert!(
        sent(&seen[0], "If-Range").is_none(),
        "the probe is the first range"
    );
    sent(&seen[1], "If-Range")
}

/// What the server says about its file, the range that is asked for, and the `If-Range` that goes with it.
struct Case {
    name: &'static str,
    headers: &'static [(&'static str, &'static str)],
    range: Range<u64>,
    expected: Option<&'static str>,
}

fn case(
    name: &'static str,
    headers: &'static [(&'static str, &'static str)],
    range: Range<u64>,
    expected: Option<&'static str>,
) -> Case {
    Case {
        name,
        headers,
        range,
        expected,
    }
}

#[tokio::test]
async fn if_range_follows_the_version_the_server_gave() {
    let cases = [
        case("strong etag", &[("ETag", "\"v1\"")], 10..20, Some("\"v1\"")),
        case("date", &[("Last-Modified", DATE)], 10..20, Some(DATE)),
        case(
            "etag before date",
            &[("Last-Modified", DATE), ("ETag", "\"v1\"")],
            10..20,
            Some("\"v1\""),
        ),
        case("weak etag", &[("ETag", "W/\"v1\"")], 10..20, None),
        case("no date", &[("Last-Modified", "yesterday")], 10..20, None),
        case("no version", &[], 10..20, None),
        case("first range", &[("ETag", "\"v1\"")], 0..10, None),
        case("second byte", &[("ETag", "\"v1\"")], 1..10, Some("\"v1\"")),
    ];
    for case in cases {
        let server = served(case.headers).await;
        let sent = if_range_of(&server, case.range).await;
        assert_eq!(sent.as_deref(), case.expected, "{}", case.name);
    }
}

#[tokio::test]
async fn a_whole_answer_to_a_later_range_with_another_version_is_changed() {
    let server = served(&[("ETag", "\"v1\"")]).await;
    let req = request(&format!("{}/a", server.url));
    let source = HttpSource::new();
    let item = only_item(source.probe(&req, &TcpLane).await.unwrap());
    server.headers("/a", &[("ETag", "\"v2\"")]);
    server.script("/a", vec![Act::IgnoreRange]);
    let error = open_with(&source, &req, &item, 10..20).await.err().unwrap();
    assert!(matches!(error, SourceError::Changed));
}

#[tokio::test]
async fn a_whole_answer_to_a_later_range_with_the_same_version_starts_at_zero() {
    let server = served(&[("ETag", "\"v1\"")]).await;
    let req = request(&format!("{}/a", server.url));
    let source = HttpSource::new();
    let item = only_item(source.probe(&req, &TcpLane).await.unwrap());
    server.script("/a", vec![Act::IgnoreRange]);
    let opened = open_with(&source, &req, &item, 10..20).await.unwrap();
    assert_eq!((opened.start, opened.size), (0, Some(50)));
    assert_eq!(opened.validator.unwrap().value, "\"v1\"");
}

#[tokio::test]
async fn a_partial_answer_with_another_date_is_changed() {
    let server = served(&[("Last-Modified", DATE)]).await;
    let req = request(&format!("{}/a", server.url));
    let source = HttpSource::new();
    let item = only_item(source.probe(&req, &TcpLane).await.unwrap());
    server.headers("/a", &[("Last-Modified", "Mon, 21 Dec 2026 10:00:00 GMT")]);
    let error = open_with(&source, &req, &item, 10..20).await.err().unwrap();
    assert!(matches!(error, SourceError::Changed));
}

#[tokio::test]
async fn a_refusal_of_the_server_is_not_a_change() {
    let server = served(&[("ETag", "\"v1\"")]).await;
    let req = request(&format!("{}/a", server.url));
    let source = HttpSource::new();
    let item = only_item(source.probe(&req, &TcpLane).await.unwrap());
    server.script("/a", vec![Act::Status(412)]);
    let error = open_with(&source, &req, &item, 10..20).await.err().unwrap();
    assert_eq!(permanent(error).code, "source.refused");
}
