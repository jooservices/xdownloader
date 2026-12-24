//! The client of the sources: who chose the address, and which version of HTTP answers.
use async_trait::async_trait;
use bytes::Bytes;
use hyper::{Request, Version};
use std::net::IpAddr;
use tokio::net::TcpStream;
use xd_core::{
    lane::{Endpoint, Lane, LaneError, Stream},
    source::{Purpose, SourceError},
};
use xd_net_kit::Client;
use xd_test_kit::FakeServer;

/// A lane that opens a plain TCP connection to the endpoint it is given.
struct TcpLane;

#[async_trait]
impl Lane for TcpLane {
    fn id(&self) -> &str {
        "tcp"
    }

    async fn lookup(&self, _host: &str) -> Result<Option<Vec<IpAddr>>, LaneError> {
        Ok(None)
    }

    async fn connect(&self, to: &Endpoint) -> Result<Box<dyn Stream>, LaneError> {
        let stream = TcpStream::connect((to.host.as_str(), to.port))
            .await
            .map_err(|_| LaneError::Refused)?;
        Ok(Box::new(stream))
    }
}

fn get(link: &str) -> Request<Bytes> {
    Request::get(link).body(Bytes::new()).unwrap()
}

#[tokio::test]
async fn send_without_a_purpose_is_a_page_and_refuses_the_home_network() {
    let server = FakeServer::start(1).await;
    server.file("/a", 10);
    let link = format!("{}/a", server.url);
    let error = Client::system().send(&TcpLane, get(&link)).await.err();
    match error.unwrap() {
        SourceError::Permanent(failure) => assert_eq!(failure.code, "network.private_address"),
        other => panic!("{other:?}"),
    }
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

#[tokio::test]
async fn an_address_that_is_not_http_is_a_bad_link() {
    let error = Client::system()
        .send(&TcpLane, get("ftp://a/b"))
        .await
        .err();
    match error.unwrap() {
        SourceError::Permanent(failure) => assert_eq!(failure.code, "source.bad_link"),
        other => panic!("{other:?}"),
    }
}
