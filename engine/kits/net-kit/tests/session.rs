//! One connection that stays open for several requests (XDWL-198).
use bytes::Bytes;
use futures_util::poll;
use http_body_util::BodyExt;
use hyper::{Request, Version};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use xd_core::source::{Purpose, SourceError};
use xd_net_kit::Client;
use xd_test_kit::{FakeServer, TcpLane};

/// A server that counts connections and keeps the heads of the requests it reads.
struct Counting {
    url: String,
    connections: Arc<AtomicUsize>,
    heads: Arc<Mutex<Vec<String>>>,
}

impl Counting {
    /// Answers every request with ten bytes; the body comes in two pieces with `gap` between them.
    async fn start(gap: Duration) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let connections = Arc::new(AtomicUsize::new(0));
        let heads = Arc::new(Mutex::new(Vec::new()));
        let (count, seen) = (Arc::clone(&connections), Arc::clone(&heads));
        tokio::spawn(async move {
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                count.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(serve(stream, Arc::clone(&seen), gap));
            }
        });
        Self {
            url,
            connections,
            heads,
        }
    }
}

async fn serve(mut stream: TcpStream, heads: Arc<Mutex<Vec<String>>>, gap: Duration) {
    let mut pending = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        while let Some(end) = find_end(&pending) {
            let head = String::from_utf8_lossy(&pending[..end]).into_owned();
            pending.drain(..end);
            heads.lock().unwrap().push(head);
            let head = b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\n";
            if stream.write_all(head).await.is_err() {
                return;
            }
            let _ = stream.write_all(b"01234").await;
            tokio::time::sleep(gap).await;
            let _ = stream.write_all(b"56789").await;
        }
        match stream.read(&mut chunk).await {
            Ok(0) | Err(_) => return,
            Ok(n) => pending.extend_from_slice(&chunk[..n]),
        }
    }
}

fn find_end(bytes: &[u8]) -> Option<usize> {
    bytes
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|at| at + 4)
}

fn get(link: &str) -> Request<Bytes> {
    let mut request = Request::get(link).body(Bytes::new()).unwrap();
    request.extensions_mut().insert(Purpose::User);
    request
}

async fn body_of<B>(body: B) -> Vec<u8>
where
    B: hyper::body::Body<Data = Bytes> + Unpin,
    B::Error: std::fmt::Debug,
{
    body.collect().await.unwrap().to_bytes().to_vec()
}

#[tokio::test]
async fn two_requests_go_over_one_connection_and_the_second_waits_for_the_first_body_ac1() {
    let server = Counting::start(Duration::from_millis(50)).await;
    let link = format!("{}/a", server.url);
    let mut session = Client::system()
        .session(&TcpLane, &get(&link))
        .await
        .unwrap();
    assert!(
        server.heads.lock().unwrap().is_empty(),
        "opening sends nothing"
    );
    let first = session.send(get(&link)).await.unwrap();
    assert_eq!(first.version(), Version::HTTP_11);
    let mut second = Box::pin(session.send(get(&format!("{}/b", server.url))));
    assert!(poll!(second.as_mut()).is_pending());
    assert_eq!(
        server.heads.lock().unwrap().len(),
        1,
        "the second request waits"
    );
    assert_eq!(body_of(first.into_body()).await, b"0123456789");
    let answer = second.await.unwrap();
    assert_eq!(body_of(answer.into_body()).await, b"0123456789");
    assert_eq!(server.connections.load(Ordering::SeqCst), 1);
    let heads = server.heads.lock().unwrap();
    assert_eq!(heads.len(), 2);
    assert!(heads[0].starts_with("GET /a HTTP/1.1\r\n"));
    assert!(heads[1].starts_with("GET /b HTTP/1.1\r\n"));
    for head in heads.iter() {
        assert!(!head.to_ascii_lowercase().contains("connection: close"));
        assert!(head.to_ascii_lowercase().contains("host: 127.0.0.1:"));
    }
}

#[tokio::test]
async fn an_address_that_is_not_http_is_a_bad_link() {
    let error = Client::system()
        .session(&TcpLane, &get("ftp://a/b"))
        .await
        .err();
    match error.unwrap() {
        SourceError::Permanent(failure) => assert_eq!(failure.code, "source.bad_link"),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_session_without_a_purpose_refuses_the_home_network() {
    let server = FakeServer::start(1).await;
    let request = Request::get(format!("{}/a", server.url))
        .body(Bytes::new())
        .unwrap();
    let error = Client::system().session(&TcpLane, &request).await.err();
    match error.unwrap() {
        SourceError::Permanent(failure) => assert_eq!(failure.code, "network.private_address"),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_server_that_closes_the_connection_ends_the_next_send_with_the_transient_error() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let link = format!("http://{}/a", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        drop(stream);
    });
    let mut session = Client::system()
        .session(&TcpLane, &get(&link))
        .await
        .unwrap();
    let error = session.send(get(&link)).await.err();
    assert!(matches!(
        error.unwrap(),
        SourceError::Transient {
            reason: xd_core::source::TransientReason::Interrupted,
            retry_after_secs: None,
        }
    ));
}

#[tokio::test]
async fn a_session_over_tls_speaks_http1() {
    let server = FakeServer::start_tls(1).await;
    server.file("/a", 10);
    let client = Client::trusting(&server.certificate().unwrap()).unwrap();
    let link = format!("{}/a", server.url);
    let mut session = client.session(&TcpLane, &get(&link)).await.unwrap();
    let response = session.send(get(&link)).await.unwrap();
    assert_eq!(response.version(), Version::HTTP_11);
    assert_eq!(body_of(response.into_body()).await.len(), 10);
}
