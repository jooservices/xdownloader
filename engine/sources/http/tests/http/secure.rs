use crate::common::{MapLane, TcpLane, only_item, permanent, request};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use xd_core::source::{Source, SourceError};
use xd_source_http::HttpSource;
use xd_test_kit::FakeServer;

async fn tls_server() -> FakeServer {
    let server = FakeServer::start_tls(1).await;
    server.file("/a", 100);
    server
}

fn trusting(server: &FakeServer) -> HttpSource {
    HttpSource::trusting(&server.certificate().unwrap()).unwrap()
}

#[tokio::test]
async fn a_self_signed_certificate_is_refused_and_the_server_sees_nothing_ac3() {
    let server = tls_server().await;
    let req = request(&format!("{}/a", server.url));
    let error = HttpSource::new().probe(&req, &TcpLane).await.err().unwrap();
    assert_eq!(permanent(error).code, "tls.invalid");
    assert!(server.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_trusted_certificate_gives_the_file() {
    let server = tls_server().await;
    let req = request(&format!("{}/a", server.url));
    let probe = trusting(&server).probe(&req, &TcpLane).await.unwrap();
    assert!(probe.resumable);
    assert_eq!(only_item(probe).size, Some(100));
    assert_eq!(server.requests.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_trusted_certificate_is_checked_against_the_name_of_the_link() {
    let server = tls_server().await;
    let port = server.url.rsplit(':').next().unwrap();
    let source = trusting(&server);
    let by_name = request(&format!("https://localhost:{port}/a"));
    assert!(source.probe(&by_name, &TcpLane).await.is_ok());
    let other_name = request("https://other.example/a");
    let lane = MapLane::new(port.parse().unwrap());
    let error = source.probe(&other_name, &lane).await.err().unwrap();
    assert_eq!(permanent(error).code, "tls.invalid");
}

#[tokio::test]
async fn a_certificate_that_cannot_be_read_is_not_trusted() {
    assert!(HttpSource::trusting(b"not a certificate").is_err());
}

async fn one_shot_server(answer: &'static [u8]) -> u16 {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut hello = [0_u8; 4096];
        let _ = stream.read(&mut hello).await;
        let _ = stream.write_all(answer).await;
        let _ = stream.shutdown().await;
    });
    port
}

#[tokio::test]
async fn a_server_that_does_not_speak_tls_is_a_failed_handshake() {
    let port = one_shot_server(b"HTTP/1.1 400 Bad Request\r\n\r\n").await;
    let req = request(&format!("https://127.0.0.1:{port}/a"));
    let error = HttpSource::new().probe(&req, &TcpLane).await.err().unwrap();
    assert_eq!(permanent(error).code, "tls.failed");
}

#[tokio::test]
async fn a_server_that_hangs_up_during_the_handshake_is_transient() {
    let port = one_shot_server(b"").await;
    let req = request(&format!("https://127.0.0.1:{port}/a"));
    let error = HttpSource::new().probe(&req, &TcpLane).await.err().unwrap();
    assert!(matches!(
        error,
        SourceError::Transient {
            retry_after_secs: None
        }
    ));
}

#[tokio::test]
async fn a_secure_link_without_a_port_goes_to_443_and_a_plain_one_to_80() {
    let port = one_shot_server(b"").await;
    let lane = MapLane::new(port);
    let source = HttpSource::new();
    let _ = source
        .probe(&request("https://files.example/a"), &lane)
        .await;
    let _ = source
        .probe(&request("http://files.example/a"), &lane)
        .await;
    let seen = lane.seen.lock().unwrap().clone();
    let asked: Vec<_> = seen.iter().map(|to| (to.host.as_str(), to.port)).collect();
    assert_eq!(asked, [("files.example", 443), ("files.example", 80)]);
}
