//! A secure front for the fake server.
//!
//! It speaks HTTP/2 or HTTP/1.1 to the client, as its [`Offer`] says, and plain HTTP/1.1 to the
//! fake server behind it, so the files and the scripts are those of the fake server. It
//! remembers the protocol version of every request that reached it.
use bytes::Bytes;
use http_body_util::Full;
use hyper::{
    Request, Response, Version,
    body::Incoming,
    header::HOST,
    server::conn::{http1, http2},
    service::service_fn,
};
use hyper_util::rt::{TokioExecutor, TokioIo};
use rustls::{
    ServerConfig,
    pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer},
};
use std::{
    convert::Infallible,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinHandle,
};
use tokio_rustls::{TlsAcceptor, server::TlsStream};
use xd_test_kit::FakeServer;

/// What the front tells the client in the TLS handshake, and what it does after it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Offer {
    /// `h2` and `http/1.1`; every request is answered.
    Both,
    /// Only `http/1.1`.
    Http1Only,
    /// `h2` and `http/1.1`, but an HTTP/2 connection is answered with GOAWAY instead of a file.
    GoAway,
}

/// What a request looked like when it reached the front.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seen {
    pub version: Version,
    /// `:scheme` of an HTTP/2 request; HTTP/1.1 has none.
    pub scheme: Option<String>,
    /// `:authority` of an HTTP/2 request; HTTP/1.1 has none.
    pub authority: Option<String>,
    /// The `Host` header.
    pub host: Option<String>,
    /// Path and query.
    pub target: String,
}

struct Shared {
    backend: u16,
    offer: Offer,
    seen: Mutex<Vec<Seen>>,
    goaways: AtomicUsize,
}

/// The front. It stops when the value is dropped.
pub struct Front {
    /// `https` address of the front.
    pub url: String,
    shared: Arc<Shared>,
    certificate: Vec<u8>,
    task: JoinHandle<Infallible>,
}

impl Front {
    /// Listens on 127.0.0.1 and asks `backend` for everything.
    pub async fn start(backend: &FakeServer, offer: Offer) -> Self {
        let (certificate, acceptor) = secure(offer);
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let shared = Arc::new(Shared {
            backend: backend.url.rsplit(':').next().unwrap().parse().unwrap(),
            offer,
            seen: Mutex::new(Vec::new()),
            goaways: AtomicUsize::new(0),
        });
        let task = tokio::spawn(accept_loop(listener, acceptor, Arc::clone(&shared)));
        Self {
            url: format!("https://127.0.0.1:{port}"),
            shared,
            certificate,
            task,
        }
    }

    /// The certificate of the front in DER form.
    pub fn certificate(&self) -> Vec<u8> {
        self.certificate.clone()
    }

    /// Every request that was answered, in order.
    pub fn seen(&self) -> Vec<Seen> {
        self.shared.seen.lock().unwrap().clone()
    }

    /// The protocol version of every request that was answered, in order.
    pub fn versions(&self) -> Vec<Version> {
        self.seen().iter().map(|seen| seen.version).collect()
    }

    /// How many HTTP/2 connections were answered with GOAWAY.
    pub fn goaways(&self) -> usize {
        self.shared.goaways.load(Ordering::SeqCst)
    }
}

impl Drop for Front {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn secure(offer: Offer) -> (Vec<u8>, TlsAcceptor) {
    let names = vec!["127.0.0.1".to_owned(), "localhost".to_owned()];
    let made = rcgen::generate_simple_self_signed(names).unwrap();
    let key = PrivateKeyDer::from(PrivatePkcs8KeyDer::from(made.signing_key.serialize_der()));
    let mut config = ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(vec![made.cert.der().clone()], key)
        .unwrap();
    config.alpn_protocols = match offer {
        Offer::Http1Only => vec![b"http/1.1".to_vec()],
        Offer::Both | Offer::GoAway => vec![b"h2".to_vec(), b"http/1.1".to_vec()],
    };
    (
        made.cert.der().to_vec(),
        TlsAcceptor::from(Arc::new(config)),
    )
}

async fn accept_loop(
    listener: TcpListener,
    acceptor: TlsAcceptor,
    shared: Arc<Shared>,
) -> Infallible {
    loop {
        let (tcp, _) = listener.accept().await.unwrap();
        tokio::spawn(serve(tcp, acceptor.clone(), Arc::clone(&shared)));
    }
}

async fn serve(tcp: TcpStream, acceptor: TlsAcceptor, shared: Arc<Shared>) {
    // A client that leaves early, or that does not trust the certificate, is not an error of the test.
    let Ok(tls) = acceptor.accept(tcp).await else {
        return;
    };
    let h2 = tls.get_ref().1.alpn_protocol() == Some(b"h2");
    if h2 && shared.offer == Offer::GoAway {
        shared.goaways.fetch_add(1, Ordering::SeqCst);
        return refuse(tls).await;
    }
    let service = service_fn(move |request| forward(request, Arc::clone(&shared)));
    let io = TokioIo::new(tls);
    let _ = if h2 {
        http2::Builder::new(TokioExecutor::new())
            .serve_connection(io, service)
            .await
    } else {
        http1::Builder::new().serve_connection(io, service).await
    };
}

/// Ends an HTTP/2 connection with GOAWAY before any stream is processed.
async fn refuse(tls: TlsStream<TcpStream>) {
    let Ok(mut connection) = h2::server::handshake(tls).await else {
        return;
    };
    connection.abrupt_shutdown(h2::Reason::INTERNAL_ERROR);
    while connection.accept().await.is_some() {}
}

async fn forward(
    request: Request<Incoming>,
    shared: Arc<Shared>,
) -> Result<Response<Full<Bytes>>, Infallible> {
    shared.seen.lock().unwrap().push(seen_of(&request));
    let mut backend = TcpStream::connect(("127.0.0.1", shared.backend))
        .await
        .unwrap();
    backend.write_all(&head_of(&request)).await.unwrap();
    let mut answer = Vec::new();
    backend.read_to_end(&mut answer).await.unwrap();
    Ok(response_of(&answer))
}

fn seen_of(request: &Request<Incoming>) -> Seen {
    let uri = request.uri();
    let header = request.headers().get(HOST).map(|v| v.to_str().unwrap());
    Seen {
        version: request.version(),
        scheme: uri.scheme_str().map(str::to_owned),
        authority: uri
            .authority()
            .map(|authority| authority.as_str().to_owned()),
        host: header.map(str::to_owned),
        target: uri.path_and_query().map_or("/", |t| t.as_str()).to_owned(),
    }
}

/// The request as plain HTTP/1.1, with the headers the client sent, except `Host`.
fn head_of(request: &Request<Incoming>) -> Vec<u8> {
    let target = request
        .uri()
        .path_and_query()
        .map_or("/", |target| target.as_str());
    let mut head = format!(
        "{} {target} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n",
        request.method()
    );
    for (name, value) in request.headers().iter().filter(|(name, _)| *name != HOST) {
        head.push_str(&format!("{name}: {}\r\n", value.to_str().unwrap()));
    }
    head.push_str("\r\n");
    head.into_bytes()
}

/// The answer of the fake server; the length is left to the front, which knows the body.
fn response_of(answer: &[u8]) -> Response<Full<Bytes>> {
    let split = answer.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = String::from_utf8_lossy(&answer[..split]).into_owned();
    let mut lines = head.split("\r\n");
    let status = lines.next().unwrap().split(' ').nth(1).unwrap();
    let mut response = Response::builder().status(status.parse::<u16>().unwrap());
    for (name, value) in lines.filter_map(|line| line.split_once(": ")) {
        if !["content-length", "connection"].contains(&name.to_ascii_lowercase().as_str()) {
            response = response.header(name, value);
        }
    }
    let body = Bytes::copy_from_slice(&answer[split + 4..]);
    response.body(Full::new(body)).unwrap()
}
