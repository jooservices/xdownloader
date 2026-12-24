use std::sync::Arc;

use rustls::{ClientConfig, RootCertStore, pki_types::CertificateDer, pki_types::ServerName};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use xd_test_kit::{Act, FakeServer};

fn connector(trusted: Option<Vec<u8>>) -> TlsConnector {
    let mut roots = RootCertStore::empty();
    if let Some(der) = trusted {
        roots.add(CertificateDer::from(der)).expect("add root");
    }
    let config = ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    TlsConnector::from(Arc::new(config))
}

async fn get_over_tls(server: &FakeServer, path: &str, trusted: Option<Vec<u8>>) -> Vec<u8> {
    let address = server.url.trim_start_matches("https://");
    let tcp = TcpStream::connect(address).await.expect("connect");
    let name = ServerName::try_from("127.0.0.1").expect("server name");
    let mut tls = connector(trusted)
        .connect(name, tcp)
        .await
        .expect("handshake");
    let request = format!("GET {path} HTTP/1.1\r\nHost: x\r\n\r\n");
    tls.write_all(request.as_bytes()).await.expect("write");
    let mut out = Vec::new();
    // The server closes without a close_notify when the body ends; the bytes are all here.
    let _ = tls.read_to_end(&mut out).await;
    out
}

#[tokio::test]
async fn tls_server_has_an_https_address_and_a_certificate() {
    let server = FakeServer::start_tls(1).await;
    assert!(server.url.starts_with("https://127.0.0.1:"));
    assert!(server.certificate().is_some_and(|der| !der.is_empty()));
}

#[tokio::test]
async fn plain_server_has_no_certificate() {
    let server = FakeServer::start(1).await;
    assert!(server.certificate().is_none());
}

#[tokio::test]
async fn client_that_trusts_the_certificate_gets_the_file() {
    let server = FakeServer::start_tls(1).await;
    server.file("/a", 10);
    server.script("/a", vec![Act::Serve]);
    let out = get_over_tls(&server, "/a", server.certificate()).await;
    assert!(out.starts_with(b"HTTP/1.1 200"));
    let split = out.windows(4).position(|w| w == b"\r\n\r\n").expect("head");
    assert_eq!(out.len() - (split + 4), 10);
    assert_eq!(server.requests.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn client_that_does_not_trust_the_certificate_is_refused_and_unseen() {
    let server = FakeServer::start_tls(1).await;
    server.file("/a", 10);
    let address = server.url.trim_start_matches("https://");
    let tcp = TcpStream::connect(address).await.expect("connect");
    let name = ServerName::try_from("127.0.0.1").expect("server name");
    assert!(connector(None).connect(name, tcp).await.is_err());
    // A later good client still works: the failed handshake did not stop the server.
    let out = get_over_tls(&server, "/a", server.certificate()).await;
    assert!(out.starts_with(b"HTTP/1.1 200"));
    assert_eq!(server.requests.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn client_that_speaks_plain_text_to_a_tls_server_is_dropped_unseen() {
    let server = FakeServer::start_tls(1).await;
    let address = server.url.trim_start_matches("https://");
    let mut tcp = TcpStream::connect(address).await.expect("connect");
    tcp.write_all(b"GET /a HTTP/1.1\r\nHost: x\r\n\r\n")
        .await
        .expect("write");
    let mut out = Vec::new();
    let _ = tcp.read_to_end(&mut out).await;
    assert!(!out.starts_with(b"HTTP/1.1"));
    assert!(server.requests.lock().unwrap().is_empty());
}
