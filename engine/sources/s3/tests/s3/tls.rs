use crate::common::{CREDENTIAL, FixedLane, TcpLane, Vault, example_time};
use std::{collections::BTreeMap, sync::Arc};
use tokio::{io::AsyncWriteExt, net::TcpListener};
use xd_core::source::{Request, Source, SourceError};
use xd_source_s3::S3;
use xd_test_kit::FakeServer;

fn request_at(port: &str) -> Request {
    let remote = serde_json::json!({"endpoint": port, "region": "us-east-1", "bucket": "b"});
    Request {
        link: "s3://b/file.bin".to_owned(),
        credential: Some("ref".to_owned()),
        options: BTreeMap::from([("remote".to_owned(), remote)]),
        ..Request::default()
    }
}

fn s3_trusting(certificate: &[u8]) -> S3 {
    S3::trusting(Arc::new(Vault(Ok(CREDENTIAL))), certificate)
        .unwrap()
        .with_clock(example_time)
}

#[tokio::test]
async fn a_server_with_a_known_certificate_is_probed() {
    let server = FakeServer::start_tls(7).await;
    let sha = server.file("/b/file.bin", 4096);
    assert_eq!(sha.len(), 32);
    server.headers("/b/file.bin", &[("ETag", "\"tls\"")]);
    let endpoint = server.url.trim_start_matches("https://").to_owned();
    let probe = s3_trusting(&server.certificate().unwrap())
        .probe(&request_at(&endpoint), &TcpLane)
        .await
        .unwrap();
    assert_eq!(probe.items[0].size, Some(4096));
    assert!(probe.resumable);
    let seen = server.requests.lock().unwrap();
    assert!(
        seen[0]
            .headers
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("authorization"))
    );
}

#[tokio::test]
async fn a_certificate_that_nobody_vouches_for_is_refused() {
    let server = FakeServer::start_tls(7).await;
    server.file("/b/file.bin", 10);
    let endpoint = server.url.trim_start_matches("https://").to_owned();
    let s3 = S3::new(Arc::new(Vault(Ok(CREDENTIAL)))).with_clock(example_time);
    let error = s3
        .probe(&request_at(&endpoint), &TcpLane)
        .await
        .err()
        .unwrap();
    let SourceError::Permanent(failure) = error else {
        panic!("not permanent");
    };
    assert_eq!(failure.code, "tls.invalid");
}

#[tokio::test]
async fn bytes_that_are_no_certificate_are_refused() {
    assert!(S3::trusting(Arc::new(Vault(Ok(CREDENTIAL))), b"nothing").is_err());
}

#[tokio::test]
async fn a_server_that_does_not_speak_tls_fails_the_handshake() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        stream.write_all(&[b'x'; 200]).await.unwrap();
        stream.shutdown().await.unwrap();
    });
    let certificate = FakeServer::start_tls(1).await.certificate().unwrap();
    let error = s3_trusting(&certificate)
        .probe(&request_at(&format!("127.0.0.1:{port}")), &TcpLane)
        .await
        .err()
        .unwrap();
    let SourceError::Permanent(failure) = error else {
        panic!("not permanent");
    };
    assert_eq!(failure.code, "tls.failed");
}

#[tokio::test]
async fn a_server_that_hangs_up_during_the_handshake_is_tried_again() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        stream.shutdown().await.unwrap();
    });
    let certificate = FakeServer::start_tls(1).await.certificate().unwrap();
    let error = s3_trusting(&certificate)
        .probe(&request_at(&format!("127.0.0.1:{port}")), &TcpLane)
        .await
        .err()
        .unwrap();
    assert!(matches!(error, SourceError::Transient { .. }));
}

#[tokio::test]
async fn an_address_that_cannot_be_a_name_of_a_host_is_refused() {
    let server = FakeServer::start_tls(1).await;
    let port: u16 = server.url.rsplit(':').next().unwrap().parse().unwrap();
    let error = s3_trusting(&server.certificate().unwrap())
        .probe(&request_at("a$b.invalid:1"), &FixedLane(port))
        .await
        .err()
        .unwrap();
    let SourceError::Permanent(failure) = error else {
        panic!("not permanent");
    };
    assert_eq!(failure.code, "source.bad_link");
}
