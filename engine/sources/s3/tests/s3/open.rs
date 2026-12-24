use crate::common::{CREDENTIAL, Mini, TcpLane, reply, source};
use futures_util::StreamExt;
use xd_core::{
    resume::Validator,
    source::{Item, RangedSource, SourceError},
};

const LINK: &str = "s3://examplebucket/big.bin";

fn item(validator: Option<(&str, bool)>) -> Item {
    Item {
        name: "big.bin".to_owned(),
        size: Some(100),
        validator: validator.map(|(value, strong)| Validator {
            value: value.to_owned(),
            strong,
        }),
        modified: None,
        content_type: None,
        digests: Vec::new(),
        mirrors: Vec::new(),
    }
}

async fn read(opened: xd_core::source::Opened) -> Vec<u8> {
    let mut data = Vec::new();
    let mut stream = opened.stream;
    while let Some(part) = stream.next().await {
        data.extend_from_slice(&part.unwrap());
    }
    data
}

#[tokio::test]
async fn open_sends_exactly_the_range_and_guards_the_version() {
    let server = Mini::start(vec![reply(
        206,
        &[("Content-Range", "bytes 5-14/100"), ("ETag", "\"v1\"")],
        "0123456789",
    )])
    .await;
    let opened = source(Ok(CREDENTIAL))
        .open(
            &server.request(LINK, true),
            &item(Some(("\"v1\"", true))),
            5..15,
            &TcpLane,
        )
        .await
        .unwrap();
    assert_eq!((opened.start, opened.size), (5, Some(100)));
    assert_eq!(
        opened.validator.as_ref().map(|v| v.value.as_str()),
        Some("\"v1\"")
    );
    assert_eq!(read(opened).await, b"0123456789");
    assert_eq!(server.header(0, "range").as_deref(), Some("bytes=5-14"));
    assert_eq!(server.header(0, "if-match").as_deref(), Some("\"v1\""));
    assert!(
        server
            .header(0, "authorization")
            .unwrap()
            .contains("range;")
    );
}

#[tokio::test]
async fn the_first_range_and_a_weak_version_ask_for_no_match() {
    let server = Mini::start(vec![reply(
        206,
        &[("Content-Range", "bytes 0-3/100")],
        "0123",
    )])
    .await;
    let s3 = source(Ok(CREDENTIAL));
    let first = s3
        .open(
            &server.request(LINK, false),
            &item(Some(("\"v1\"", true))),
            0..4,
            &TcpLane,
        )
        .await
        .unwrap();
    assert_eq!(first.validator.map(|v| v.value), None);
    assert_eq!(server.header(0, "if-match"), None);
    let weak = s3
        .open(
            &server.request(LINK, false),
            &item(Some(("W/\"v1\"", false))),
            4..8,
            &TcpLane,
        )
        .await;
    assert!(weak.is_ok());
    assert_eq!(server.header(1, "if-match"), None);
}

#[tokio::test]
async fn a_version_that_cannot_be_written_in_a_header_is_left_out() {
    let server = Mini::start(vec![reply(
        206,
        &[("Content-Range", "bytes 4-7/100")],
        "4567",
    )])
    .await;
    let opened = source(Ok(CREDENTIAL))
        .open(
            &server.request(LINK, false),
            &item(Some(("a\nb", true))),
            4..8,
            &TcpLane,
        )
        .await;
    assert!(opened.is_ok());
    assert_eq!(server.header(0, "if-match"), None);
}

#[tokio::test]
async fn a_server_that_sends_everything_starts_at_zero() {
    let server = Mini::start(vec![reply(200, &[("Content-Length", "6")], "abcdef")]).await;
    let opened = source(Ok(CREDENTIAL))
        .open(&server.request(LINK, false), &item(None), 2..4, &TcpLane)
        .await
        .unwrap();
    assert_eq!((opened.start, opened.size), (0, Some(6)));
}

#[tokio::test]
async fn an_empty_range_asks_nothing() {
    let server = Mini::start(vec![reply(500, &[], "")]).await;
    let opened = source(Ok(CREDENTIAL))
        .open(&server.request(LINK, false), &item(None), 7..7, &TcpLane)
        .await
        .unwrap();
    assert_eq!(opened.start, 7);
    assert!(read(opened).await.is_empty());
    assert!(server.heads.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_changed_object_is_reported() {
    let server = Mini::start(vec![reply(
        412,
        &[],
        "<Error><Code>PreconditionFailed</Code></Error>",
    )])
    .await;
    let s3 = source(Ok(CREDENTIAL));
    let error = s3
        .open(
            &server.request(LINK, true),
            &item(Some(("\"v1\"", true))),
            5..9,
            &TcpLane,
        )
        .await
        .err()
        .unwrap();
    assert!(matches!(error, SourceError::Changed));
    let server = Mini::start(vec![reply(
        206,
        &[("Content-Range", "bytes 5-8/100"), ("ETag", "\"v2\"")],
        "5678",
    )])
    .await;
    let error = s3
        .open(
            &server.request(LINK, true),
            &item(Some(("W/\"v1\"", false))),
            5..9,
            &TcpLane,
        )
        .await
        .err()
        .unwrap();
    assert!(matches!(error, SourceError::Changed));
}

#[tokio::test]
async fn a_range_that_makes_no_sense_is_a_bad_answer() {
    for headers in [
        vec![("Content-Range", "bytes 5-8")],
        vec![],
        vec![("Content-Range", "bytes x-8/9")],
    ] {
        let server = Mini::start(vec![reply(206, &headers, "5678")]).await;
        let error = source(Ok(CREDENTIAL))
            .open(&server.request(LINK, true), &item(None), 5..9, &TcpLane)
            .await
            .err()
            .unwrap();
        let SourceError::Permanent(failure) = error else {
            panic!("not permanent");
        };
        assert_eq!(failure.code, "source.bad_response");
    }
}

#[tokio::test]
async fn an_answer_without_a_length_has_no_size_and_a_broken_body_is_tried_again() {
    let cut = b"HTTP/1.1 200 Fake\r\nContent-Length: 10\r\nConnection: close\r\n\r\nabcd".to_vec();
    let server = Mini::start(vec![cut]).await;
    let opened = source(Ok(CREDENTIAL))
        .open(&server.request(LINK, false), &item(None), 0..10, &TcpLane)
        .await
        .unwrap();
    assert_eq!(opened.size, Some(10));
    let mut stream = opened.stream;
    let mut failed = false;
    while let Some(part) = stream.next().await {
        failed |= matches!(part, Err(SourceError::Transient { .. }));
    }
    assert!(failed);
    let open_ended = b"HTTP/1.1 200 Fake\r\nConnection: close\r\n\r\nabc".to_vec();
    let server = Mini::start(vec![open_ended]).await;
    let opened = source(Ok(CREDENTIAL))
        .open(&server.request(LINK, false), &item(None), 0..3, &TcpLane)
        .await
        .unwrap();
    assert_eq!(opened.size, None);
    assert_eq!(read(opened).await, b"abc");
}
