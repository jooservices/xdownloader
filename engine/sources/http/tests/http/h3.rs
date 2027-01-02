//! HTTP/3 selection and fallback against loopback-only HTTP/2 and HTTP/3 servers.
use crate::common::{collect, like_a_browser, only_item, open_with_lane, request};
use ::h3 as h3_lib;
use bytes::Bytes;
use h3_quinn::quinn::{self, crypto::rustls::QuicServerConfig};
use hyper::{
    Request as HttpRequest, Response, StatusCode,
    body::Incoming,
    header::{CONTENT_LENGTH, CONTENT_RANGE, RANGE},
    server::conn::http2,
    service::service_fn,
};
use hyper_util::rt::{TokioExecutor, TokioIo};
use rustls::{
    ServerConfig,
    pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer},
};
use sha2::{Digest, Sha256};
use std::{
    convert::Infallible,
    net::IpAddr,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    net::{TcpListener, TcpStream, UdpSocket},
    task::JoinHandle,
};
use tokio_rustls::TlsAcceptor;
use xd_core::{
    lane::{Binding, Endpoint, Lane, LaneError, Stream},
    source::{Item, Request as DownloadRequest, Source},
};
use xd_source_http::HttpSource;

const DATA: &[u8] = b"xDownloader HTTP/3 fallback keeps the downloaded bytes intact";

/// A lane that can carry TCP requests and bind a direct QUIC socket to loopback.
struct H3Lane;

#[async_trait::async_trait]
impl Lane for H3Lane {
    fn id(&self) -> &str {
        "h3-loopback"
    }

    async fn lookup(&self, _host: &str) -> Result<Option<Vec<IpAddr>>, LaneError> {
        Ok(Some(vec![IpAddr::from([127, 0, 0, 1])]))
    }

    async fn connect(&self, to: &Endpoint) -> Result<Box<dyn Stream>, LaneError> {
        TcpStream::connect((to.host.as_str(), to.port))
            .await
            .map(|stream| Box::new(stream) as Box<dyn Stream>)
            .map_err(|_| LaneError::Refused)
    }

    fn binding(&self) -> Option<Binding> {
        Some(Binding {
            device: None,
            address: Some(IpAddr::from([127, 0, 0, 1])),
        })
    }
}

struct LoopbackFront {
    url: String,
    certificate: Vec<u8>,
    h2_requests: Arc<AtomicUsize>,
    h3_requests: Arc<AtomicUsize>,
    h2_task: JoinHandle<()>,
    h3_task: Option<JoinHandle<()>>,
}

impl LoopbackFront {
    async fn start(advertised_port: u16, serve_h3: bool) -> Self {
        let made = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_owned()]).unwrap();
        let certificate = made.cert.der().clone();
        let key = made.signing_key.serialize_der();
        let (h2_acceptor, h3_config) = acceptors(&certificate, &key);
        let h2_requests = Arc::new(AtomicUsize::new(0));
        let h3_requests = Arc::new(AtomicUsize::new(0));
        let (advertised_port, h3_task) = if serve_h3 {
            let (port, task) = start_h3_front(h3_config, Arc::clone(&h3_requests));
            (port, Some(task))
        } else {
            (advertised_port, None)
        };
        let h2_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let h2_port = h2_listener.local_addr().unwrap().port();
        let h2_task = tokio::spawn(serve_h2_front(
            h2_listener,
            h2_acceptor,
            advertised_port,
            Arc::clone(&h2_requests),
        ));
        Self {
            url: format!("https://127.0.0.1:{h2_port}/file"),
            certificate: certificate.as_ref().to_vec(),
            h2_requests,
            h3_requests,
            h2_task,
            h3_task,
        }
    }
}

impl Drop for LoopbackFront {
    fn drop(&mut self) {
        self.h2_task.abort();
        if let Some(task) = &self.h3_task {
            task.abort();
        }
    }
}

fn source(server: &LoopbackFront, enabled: bool) -> HttpSource {
    HttpSource::trusting(&server.certificate)
        .unwrap()
        .with_h3(enabled)
}

async fn probe(source: &HttpSource, server: &LoopbackFront) -> (DownloadRequest, Item) {
    let request = request(&server.url);
    let item = only_item(source.probe(&request, &H3Lane).await.unwrap());
    (request, item)
}

async fn load(
    source: &HttpSource,
    request: &DownloadRequest,
    item: &Item,
    lane: &dyn Lane,
) -> Vec<u8> {
    let opened = open_with_lane(source, request, item, 0..DATA.len() as u64, lane)
        .await
        .unwrap();
    collect(opened).await
}

fn assert_file(bytes: &[u8]) {
    assert_eq!(
        Sha256::digest(bytes).as_slice(),
        Sha256::digest(DATA).as_slice()
    );
}

async fn blackholed_front() -> (UdpSocket, LoopbackFront) {
    let socket = UdpSocket::bind(("127.0.0.1", 0)).await.unwrap();
    let port = socket.local_addr().unwrap().port();
    let server = LoopbackFront::start(port, false).await;
    (socket, server)
}

fn acceptors(
    certificate: &CertificateDer<'static>,
    key: &[u8],
) -> (TlsAcceptor, quinn::ServerConfig) {
    let private_key = || PrivateKeyDer::from(PrivatePkcs8KeyDer::from(key.to_vec()));
    let mut h2_crypto = ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(vec![certificate.clone()], private_key())
        .unwrap();
    h2_crypto.alpn_protocols = vec![b"h2".to_vec()];
    let mut h3_crypto = ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(vec![certificate.clone()], private_key())
        .unwrap();
    h3_crypto.alpn_protocols = vec![b"h3".to_vec()];
    let quic_crypto = QuicServerConfig::try_from(h3_crypto).unwrap();
    (
        TlsAcceptor::from(Arc::new(h2_crypto)),
        quinn::ServerConfig::with_crypto(Arc::new(quic_crypto)),
    )
}

async fn serve_h2_front(
    listener: TcpListener,
    acceptor: TlsAcceptor,
    h3_port: u16,
    requests: Arc<AtomicUsize>,
) {
    while let Ok((tcp, _)) = listener.accept().await {
        let Ok(tls) = acceptor.accept(tcp).await else {
            continue;
        };
        let service_requests = Arc::clone(&requests);
        let service = service_fn(move |request| {
            let requests = Arc::clone(&service_requests);
            async move { Ok::<_, Infallible>(response(&request, h3_port, &requests)) }
        });
        let _ = http2::Builder::new(TokioExecutor::new())
            .serve_connection(TokioIo::new(tls), service)
            .await;
    }
}

fn response(
    request: &HttpRequest<Incoming>,
    h3_port: u16,
    requests: &AtomicUsize,
) -> Response<http_body_util::Full<Bytes>> {
    requests.fetch_add(1, Ordering::SeqCst);
    let body = body_for(
        request
            .headers()
            .get(RANGE)
            .and_then(|value| value.to_str().ok()),
    );
    Response::builder()
        .status(StatusCode::PARTIAL_CONTENT)
        .header(
            CONTENT_RANGE,
            format!("bytes 0-{}/{}", body.len() - 1, DATA.len()),
        )
        .header(CONTENT_LENGTH, body.len().to_string())
        .header("Alt-Svc", format!("h3=\":{h3_port}\"; ma=86400"))
        .body(http_body_util::Full::new(body))
        .unwrap()
}

fn body_for(range: Option<&str>) -> Bytes {
    if range == Some("bytes=0-0") {
        Bytes::copy_from_slice(&DATA[..1])
    } else {
        Bytes::from_static(DATA)
    }
}

fn start_h3_front(
    config: quinn::ServerConfig,
    requests: Arc<AtomicUsize>,
) -> (u16, JoinHandle<()>) {
    let endpoint = quinn::Endpoint::server(config, "127.0.0.1:0".parse().unwrap()).unwrap();
    let port = endpoint.local_addr().unwrap().port();
    let task = tokio::spawn(async move {
        while let Some(incoming) = endpoint.accept().await {
            let Ok(connection) = incoming.await else {
                continue;
            };
            serve_h3_connection(connection, Arc::clone(&requests)).await;
        }
    });
    (port, task)
}

async fn serve_h3_connection(connection: quinn::Connection, requests: Arc<AtomicUsize>) {
    let Ok(mut h3) = h3_lib::server::builder()
        .build(h3_quinn::Connection::new(connection))
        .await
    else {
        return;
    };
    while let Ok(Some(resolver)) = h3.accept().await {
        let Ok((request, mut stream)) = resolver.resolve_request().await else {
            continue;
        };
        requests.fetch_add(1, Ordering::SeqCst);
        let body = body_for(
            request
                .headers()
                .get(RANGE)
                .and_then(|value| value.to_str().ok()),
        );
        let response = Response::builder()
            .status(StatusCode::PARTIAL_CONTENT)
            .header(
                CONTENT_RANGE,
                format!("bytes 0-{}/{}", body.len() - 1, DATA.len()),
            )
            .header(CONTENT_LENGTH, body.len().to_string())
            .body(())
            .unwrap();
        if stream.send_response(response).await.is_err()
            || stream.send_data(body).await.is_err()
            || stream.finish().await.is_err()
        {
            return;
        }
    }
}

#[tokio::test]
async fn h3_setting_off_uses_http2_and_keeps_the_file_right_ac2() {
    let (_blackhole, server) = blackholed_front().await;
    let source = source(&server, false);
    let (request, item) = probe(&source, &server).await;
    assert_file(&load(&source, &request, &item, &H3Lane).await);
    assert_eq!(server.h2_requests.load(Ordering::SeqCst), 2);
    assert_eq!(server.h3_requests.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn h3_setting_on_uses_http3_and_keeps_the_sha256_right_ac2() {
    let server = LoopbackFront::start(0, true).await;
    let source = source(&server, true);
    let (request, item) = probe(&source, &server).await;
    assert_file(&load(&source, &request, &item, &H3Lane).await);
    assert_eq!(server.h2_requests.load(Ordering::SeqCst), 1);
    assert_eq!(server.h3_requests.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn dropped_udp_falls_back_to_http2_within_the_connect_limit_ac1() {
    let (_blackhole, server) = blackholed_front().await;
    let source = source(&server, true);
    let (request, item) = probe(&source, &server).await;
    let started = Instant::now();
    let result = tokio::time::timeout(
        Duration::from_millis(1_300),
        open_with_lane(&source, &request, &item, 0..DATA.len() as u64, &H3Lane),
    )
    .await;
    let bytes = collect(result.unwrap().unwrap()).await;
    assert_file(&bytes);
    assert!(started.elapsed() < Duration::from_millis(1_300));
    assert_eq!(server.h2_requests.load(Ordering::SeqCst), 2);
    assert_eq!(server.h3_requests.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_lane_without_binding_uses_http2_ac1() {
    let (_blackhole, server) = blackholed_front().await;
    let source = source(&server, true);
    let (request, item) = probe(&source, &server).await;
    assert_file(&load(&source, &request, &item, &xd_test_kit::TcpLane).await);
    assert_eq!(server.h2_requests.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn browser_like_requests_keep_the_browser_http2_path_ac1() {
    let server = LoopbackFront::start(0, true).await;
    let source = source(&server, true);
    let req = like_a_browser(&server.url);
    let found = only_item(source.probe(&req, &H3Lane).await.unwrap());
    assert_eq!(load(&source, &req, &found, &H3Lane).await, DATA);
    assert_eq!(server.h3_requests.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn tls_consent_requests_keep_the_verified_http2_client_path_ac1() {
    let server = LoopbackFront::start(0, true).await;
    let source = HttpSource::new().with_h3(true);
    let mut req = request(&server.url);
    req.options.insert(
        xd_net_kit::TLS_OPTION.to_owned(),
        xd_net_kit::insecure_tls_value(),
    );
    let found = only_item(source.probe(&req, &H3Lane).await.unwrap());
    assert_eq!(load(&source, &req, &found, &H3Lane).await, DATA);
    assert_eq!(server.h2_requests.load(Ordering::SeqCst), 2);
    assert_eq!(server.h3_requests.load(Ordering::SeqCst), 0);
}
