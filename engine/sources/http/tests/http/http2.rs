//! HTTP/2, and the way back to HTTP/1.1, against the secure front of the fake server.
use crate::{
    common::{TcpLane, collect, only_item, open_with, permanent, request, sent},
    front::{Front, Offer},
};
use bytes::Bytes;
use hyper::{Request as HttpRequest, Version};
use sha2::{Digest, Sha256};
use xd_core::source::{Purpose, Request, Source, SourceError};
use xd_source_http::{Client, HttpSource};
use xd_test_kit::{Act, FakeServer};

const SIZE: u64 = 100_000;

/// A file of the fake server behind a front, and the SHA-256 of the file.
async fn behind(offer: Offer) -> (FakeServer, Front, [u8; 32]) {
    let backend = FakeServer::start(7).await;
    let digest = backend.file("/a", SIZE);
    let front = Front::start(&backend, offer).await;
    (backend, front, digest)
}

fn trusting(front: &Front) -> HttpSource {
    HttpSource::trusting(&front.certificate()).unwrap()
}

/// Asks for the size, then loads the whole file in one range.
async fn load(source: &HttpSource, front: &Front) -> Vec<u8> {
    let req = request(&format!("{}/a", front.url));
    let item = only_item(source.probe(&req, &TcpLane).await.unwrap());
    let size = item.size.unwrap();
    collect(open_with(source, &req, &item, 0..size).await.unwrap()).await
}

fn assert_digest(bytes: &[u8], digest: [u8; 32]) {
    assert_eq!(Sha256::digest(bytes).as_slice(), digest);
}

fn get(link: &str) -> HttpRequest<Bytes> {
    HttpRequest::get(link).body(Bytes::new()).unwrap()
}

#[tokio::test]
async fn a_server_that_offers_h2_sees_http2_for_each_request_and_the_file_is_right_ac1() {
    let (_backend, front, digest) = behind(Offer::Both).await;
    let bytes = load(&trusting(&front), &front).await;
    assert_digest(&bytes, digest);
    assert_eq!(front.versions(), [Version::HTTP_2, Version::HTTP_2]);
    assert_eq!(front.goaways(), 0);
}

#[tokio::test]
async fn parts_over_http2_arrive_in_place_and_only_later_parts_carry_if_range_ac1() {
    let (backend, front, digest) = behind(Offer::Both).await;
    backend.headers("/a", &[("ETag", "\"v1\"")]);
    let source = trusting(&front);
    let req = request(&format!("{}/a", front.url));
    let item = only_item(source.probe(&req, &TcpLane).await.unwrap());
    let first = open_with(&source, &req, &item, 0..40_000).await.unwrap();
    let second = open_with(&source, &req, &item, 40_000..SIZE).await.unwrap();
    assert_eq!((first.start, second.start), (0, 40_000));
    assert_eq!(second.size, Some(SIZE));
    let mut bytes = collect(first).await;
    bytes.extend(collect(second).await);
    assert_digest(&bytes, digest);
    assert_eq!(front.versions(), [Version::HTTP_2; 3]);
    let seen = backend.requests.lock().unwrap();
    let if_range: Vec<_> = seen.iter().map(|r| sent(r, "If-Range")).collect();
    assert_eq!(if_range, [None, None, Some("\"v1\"".to_owned())]);
}

#[tokio::test]
async fn the_request_over_http2_has_the_scheme_the_site_the_path_and_the_headers_of_the_link() {
    let (backend, front, _) = behind(Offer::Both).await;
    backend.file("/q?token=1&x=2", 10);
    let mut req = request(&format!("{}/q?token=1&x=2", front.url));
    req.headers = vec![
        ("Cookie".into(), "session=1".into()),
        ("Host".into(), "other.example".into()),
        ("Range".into(), "bytes=5-".into()),
    ];
    let item = only_item(trusting(&front).probe(&req, &TcpLane).await.unwrap());
    assert_eq!(item.size, Some(10));
    let site = front.url.trim_start_matches("https://");
    let seen = front.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].scheme.as_deref(), Some("https"));
    assert_eq!(seen[0].authority.as_deref(), Some(site));
    assert_eq!(
        seen[0].host, None,
        "HTTP/2 names the site in :authority only"
    );
    assert_eq!(seen[0].target, "/q?token=1&x=2");
    let received = backend.requests.lock().unwrap();
    assert_eq!(sent(&received[0], "Cookie").as_deref(), Some("session=1"));
    assert_eq!(sent(&received[0], "Range").as_deref(), Some("bytes=0-0"));
    assert_eq!(
        sent(&received[0], "Accept-Encoding").as_deref(),
        Some("identity")
    );
}

#[tokio::test]
async fn the_request_over_http1_names_the_site_in_host_and_asks_for_the_path_only() {
    let (_backend, front, _) = behind(Offer::Http1Only).await;
    let source = trusting(&front);
    let req = request(&format!("{}/a", front.url));
    let item = only_item(source.probe(&req, &TcpLane).await.unwrap());
    assert_eq!(item.size, Some(SIZE));
    let site = front.url.trim_start_matches("https://");
    let seen = front.seen();
    assert_eq!(seen[0].host.as_deref(), Some(site));
    assert_eq!(
        (seen[0].scheme.as_deref(), seen[0].authority.as_deref()),
        (None, None)
    );
    assert_eq!(seen[0].target, "/a");
}

#[tokio::test]
async fn redirects_are_followed_over_http2() {
    let (backend, front, digest) = behind(Offer::Both).await;
    backend.script("/go", vec![Act::Redirect("/a".to_owned())]);
    let req = request(&format!("{}/go", front.url));
    let source = trusting(&front);
    let item = only_item(source.probe(&req, &TcpLane).await.unwrap());
    let size = item.size.unwrap();
    let bytes = collect(open_with(&source, &req, &item, 0..size).await.unwrap()).await;
    assert_digest(&bytes, digest);
    let targets: Vec<_> = front.seen().into_iter().map(|seen| seen.target).collect();
    assert_eq!(targets, ["/go", "/a", "/go", "/a"]);
    assert_eq!(front.versions(), [Version::HTTP_2; 4]);
}

#[tokio::test]
async fn a_file_bigger_than_the_first_window_arrives_whole_over_http2() {
    let backend = FakeServer::start(9).await;
    let digest = backend.file("/a", 2_000_000);
    let front = Front::start(&backend, Offer::Both).await;
    let bytes = load(&trusting(&front), &front).await;
    assert_eq!(bytes.len(), 2_000_000);
    assert_digest(&bytes, digest);
    assert_eq!(front.versions(), [Version::HTTP_2, Version::HTTP_2]);
}

#[tokio::test]
async fn a_server_that_offers_only_http1_is_asked_over_http1() {
    let (_backend, front, digest) = behind(Offer::Http1Only).await;
    let bytes = load(&trusting(&front), &front).await;
    assert_digest(&bytes, digest);
    assert_eq!(front.versions(), [Version::HTTP_11, Version::HTTP_11]);
}

#[tokio::test]
async fn with_http2_switched_off_only_http1_is_offered() {
    let (_backend, front, digest) = behind(Offer::Both).await;
    let source = trusting(&front).with_h2(false);
    let bytes = load(&source, &front).await;
    assert_digest(&bytes, digest);
    assert_eq!(front.versions(), [Version::HTTP_11, Version::HTTP_11]);
}

#[tokio::test]
async fn a_server_that_answers_goaway_gets_a_second_try_over_http1_and_the_file_is_right_ac3() {
    let (_backend, front, digest) = behind(Offer::GoAway).await;
    let bytes = load(&trusting(&front), &front).await;
    assert_digest(&bytes, digest);
    assert_eq!(
        front.goaways(),
        2,
        "each of the two requests tried HTTP/2 first"
    );
    assert_eq!(front.versions(), [Version::HTTP_11, Version::HTTP_11]);
}

#[tokio::test]
async fn a_request_that_may_change_something_is_not_sent_again_after_goaway() {
    let (backend, front, _) = behind(Offer::GoAway).await;
    let form = Request {
        method: "POST".into(),
        body: Some(Bytes::from("a=1")),
        ..request(&format!("{}/a", front.url))
    };
    let error = trusting(&front).probe(&form, &TcpLane).await.err().unwrap();
    assert!(matches!(
        error,
        SourceError::Transient {
            retry_after_secs: None
        }
    ));
    assert_eq!(front.goaways(), 1);
    assert!(front.versions().is_empty());
    assert!(backend.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn send_answers_with_the_version_the_server_chose() {
    let (_backend, front, _) = behind(Offer::Both).await;
    let mut request = get(&format!("{}/a", front.url));
    request.extensions_mut().insert(Purpose::User);
    let client = Client::trusting(&front.certificate()).unwrap();
    let response = client.send(&TcpLane, request.clone()).await.unwrap();
    assert_eq!(response.version(), Version::HTTP_2);
    assert_eq!(response.status(), 200);
    let plain = client.with_h2(false).send(&TcpLane, request).await.unwrap();
    assert_eq!(plain.version(), Version::HTTP_11);
}

#[tokio::test]
async fn send_without_a_purpose_is_a_page_and_refuses_the_home_network() {
    let server = FakeServer::start(1).await;
    server.file("/a", 10);
    let link = format!("{}/a", server.url);
    let error = Client::system().send(&TcpLane, get(&link)).await.err();
    assert_eq!(permanent(error.unwrap()).code, "network.private_address");
    assert!(server.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn send_with_the_purpose_user_reaches_the_home_network_over_http1() {
    let server = FakeServer::start(1).await;
    server.file("/a", 10);
    let mut request = get(&format!("{}/a", server.url));
    request.extensions_mut().insert(Purpose::User);
    let response = Client::system().send(&TcpLane, request).await.unwrap();
    assert_eq!(response.version(), Version::HTTP_11);
    assert_eq!(server.requests.lock().unwrap().len(), 1);
}
