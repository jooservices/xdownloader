//! The date of the file: the source hands on what the server says; the end of the download sets it.
use crate::common::{TcpLane, only_item, request};
use xd_core::source::Source;
use xd_source_http::HttpSource;
use xd_test_kit::FakeServer;

async fn modified_of(last_modified: Option<&str>) -> Option<i64> {
    let server = FakeServer::start(1).await;
    server.file("/a", 10);
    if let Some(date) = last_modified {
        server.headers("/a", &[("Last-Modified", date)]);
    }
    let req = request(&format!("{}/a", server.url));
    only_item(HttpSource::new().probe(&req, &TcpLane).await.unwrap()).modified
}

#[tokio::test]
async fn probe_hands_on_the_date_of_the_server_as_milliseconds_ac2() {
    let date = modified_of(Some("Mon, 21 Dec 2026 10:00:00 GMT")).await;
    assert_eq!(date, Some(1_797_847_200_000));
}

#[tokio::test]
async fn probe_has_no_date_when_the_server_gives_none_or_a_bad_one_ac2() {
    assert_eq!(modified_of(None).await, None);
    assert_eq!(modified_of(Some("yesterday")).await, None);
    assert_eq!(
        modified_of(Some("Wed, 31 Dec 1969 23:59:59 GMT")).await,
        None
    );
}
