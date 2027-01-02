use super::*;
use async_trait::async_trait;
use std::net::Ipv4Addr;
use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};
use xd_core::lane::{LaneError, Stream};
use xd_core::source::TransientReason;

const PUBLIC: Ipv4Addr = Ipv4Addr::new(93, 184, 216, 34);

/// A lane that opens nothing real: it records what it is asked and lets a fake server answer.
#[derive(Default)]
struct FakeLane {
    lookups: Mutex<Vec<String>>,
    connects: Mutex<Vec<Endpoint>>,
    /// What the fake servers received, one entry for each connection.
    received: Arc<Mutex<Vec<String>>>,
}

#[async_trait]
impl Lane for FakeLane {
    fn id(&self) -> &str {
        "fake"
    }

    async fn lookup(&self, host: &str) -> Result<Option<Vec<IpAddr>>, LaneError> {
        self.lookups.lock().unwrap().push(host.to_owned());
        Ok(Some(vec![IpAddr::V4(PUBLIC)]))
    }

    async fn connect(&self, to: &Endpoint) -> Result<Box<dyn Stream>, LaneError> {
        self.connects.lock().unwrap().push(to.clone());
        if to.port == 1 {
            return Err(LaneError::Refused);
        }
        let (near, mut far) = duplex(64 * 1024);
        let received = Arc::clone(&self.received);
        tokio::spawn(async move {
            let mut got = Vec::new();
            let mut chunk = [0_u8; 1024];
            while !got.windows(4).any(|window| window == b"\r\n\r\n") {
                let read = far.read(&mut chunk).await.unwrap_or(0);
                if read == 0 {
                    return;
                }
                got.extend_from_slice(&chunk[..read]);
            }
            received
                .lock()
                .unwrap()
                .push(String::from_utf8_lossy(&got).into_owned());
            let _ = far
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nX-Site: yes\r\nConnection: keep-alive\r\n\r\nok")
                .await;
        });
        Ok(Box::new(near))
    }
}

fn origin(host: &str, port: u16) -> Origin {
    Origin {
        host: host.to_owned(),
        port,
    }
}

async fn start(lane: &Arc<FakeLane>, asked: Origin) -> Proxy {
    let lane: Arc<dyn Lane> = lane.clone();
    Proxy::start(lane, asked, None).await.unwrap()
}

/// Sends `raw` to the proxy like a browser and reads the answer until the proxy closes.
async fn ask(proxy: &Proxy, raw: &[u8]) -> String {
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, proxy.port()))
        .await
        .unwrap();
    stream.write_all(raw).await.unwrap();
    stream.shutdown().await.unwrap();
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).await.unwrap();
    String::from_utf8_lossy(&answer).into_owned()
}

#[tokio::test]
async fn a_connect_to_a_private_address_is_403_and_opens_nothing() {
    let lane = Arc::new(FakeLane::default());
    let proxy = start(&lane, origin("www.example.test", 80)).await;
    let answer = ask(
        &proxy,
        b"CONNECT 192.168.1.5:443 HTTP/1.1\r\nHost: 192.168.1.5:443\r\n\r\n",
    )
    .await;
    assert!(answer.starts_with("HTTP/1.1 403"), "{answer}");
    assert!(lane.connects.lock().unwrap().is_empty());
    assert_eq!(
        proxy.refusals(),
        [Refusal {
            host: "192.168.1.5".into(),
            port: 443,
            failure: Failure::new("network.private_address"),
        }]
    );
}

#[tokio::test]
async fn a_request_to_a_public_name_goes_through_the_lane_as_a_page() {
    let lane = Arc::new(FakeLane::default());
    let proxy = start(&lane, origin("other.example.test", 80)).await;
    let answer = ask(
        &proxy,
        b"GET http://www.example.test/a?x=1 HTTP/1.1\r\nHost: www.example.test\r\nProxy-Connection: keep-alive\r\nAccept: text/html\r\n\r\n",
    )
    .await;
    assert!(answer.starts_with("HTTP/1.1 200 OK\r\n"), "{answer}");
    assert!(answer.contains("x-site: yes"));
    assert!(answer.contains("Connection: close"));
    assert!(!answer.contains("keep-alive"));
    assert!(answer.ends_with("\r\n\r\nok"));
    assert_eq!(*lane.lookups.lock().unwrap(), ["www.example.test"]);
    assert_eq!(
        *lane.connects.lock().unwrap(),
        [Endpoint {
            host: PUBLIC.to_string(),
            port: 80
        }]
    );
    let seen = lane.received.lock().unwrap().join("");
    assert!(seen.starts_with("GET /a?x=1 HTTP/1.1\r\n"), "{seen}");
    assert!(seen.to_lowercase().contains("accept: text/html"));
    assert!(!seen.to_lowercase().contains("proxy-connection"));
    assert!(proxy.refusals().is_empty());
}

#[tokio::test]
async fn only_the_asked_origin_may_be_private() {
    let lane = Arc::new(FakeLane::default());
    let proxy = start(&lane, origin("192.168.1.5", 8080)).await;
    let asked = ask(
        &proxy,
        b"GET http://192.168.1.5:8080/x HTTP/1.1\r\nHost: 192.168.1.5:8080\r\n\r\n",
    )
    .await;
    assert!(asked.starts_with("HTTP/1.1 200 OK"), "{asked}");
    let other_port = ask(
        &proxy,
        b"GET http://192.168.1.5:8081/x HTTP/1.1\r\nHost: 192.168.1.5:8081\r\n\r\n",
    )
    .await;
    assert!(other_port.starts_with("HTTP/1.1 403"), "{other_port}");
    let other_host = ask(
        &proxy,
        b"GET http://192.168.1.6:8080/x HTTP/1.1\r\nHost: 192.168.1.6:8080\r\n\r\n",
    )
    .await;
    assert!(other_host.starts_with("HTTP/1.1 403"), "{other_host}");
    assert_eq!(lane.connects.lock().unwrap().len(), 1);
    assert_eq!(proxy.refusals().len(), 2);
    assert!(
        proxy
            .refusals()
            .iter()
            .all(|refusal| refusal.failure.code == "network.private_address")
    );
}

#[tokio::test]
async fn a_tunnel_to_a_public_name_opens_through_the_lane_and_carries_bytes() {
    let lane = Arc::new(FakeLane::default());
    let proxy = start(&lane, origin("asked.example.test", 443)).await;
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, proxy.port()))
        .await
        .unwrap();
    stream
        .write_all(b"CONNECT www.example.test:443 HTTP/1.1\r\nHost: www.example.test:443\r\n\r\n")
        .await
        .unwrap();
    let mut ready = [0_u8; 39];
    stream.read_exact(&mut ready).await.unwrap();
    assert_eq!(&ready, b"HTTP/1.1 200 Connection Established\r\n\r\n");
    stream.write_all(b"GET / HTTP/1.1\r\n\r\n").await.unwrap();
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).await.ok();
    assert!(String::from_utf8_lossy(&answer).starts_with("HTTP/1.1 200 OK"));
    assert_eq!(
        *lane.connects.lock().unwrap(),
        [Endpoint {
            host: PUBLIC.to_string(),
            port: 443
        }]
    );
}

#[tokio::test]
async fn a_tunnel_to_the_asked_private_origin_is_allowed() {
    let lane = Arc::new(FakeLane::default());
    let proxy = start(&lane, origin("10.0.0.5", 8443)).await;
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, proxy.port()))
        .await
        .unwrap();
    stream
        .write_all(b"CONNECT 10.0.0.5:8443 HTTP/1.1\r\n\r\n")
        .await
        .unwrap();
    let mut ready = [0_u8; 12];
    stream.read_exact(&mut ready).await.unwrap();
    assert_eq!(&ready, b"HTTP/1.1 200");
    assert!(proxy.refusals().is_empty());
}

#[tokio::test]
async fn a_refusal_of_the_lane_is_403_with_its_code() {
    let lane = Arc::new(FakeLane::default());
    let proxy = start(&lane, origin("asked.example.test", 80)).await;
    let tunnel = ask(&proxy, b"CONNECT www.example.test:1 HTTP/1.1\r\n\r\n").await;
    let plain = ask(&proxy, b"GET http://www.example.test:1/ HTTP/1.1\r\n\r\n").await;
    assert!(tunnel.starts_with("HTTP/1.1 403"));
    assert!(plain.starts_with("HTTP/1.1 403"));
    let codes: Vec<String> = proxy
        .refusals()
        .into_iter()
        .map(|refusal| refusal.failure.code)
        .collect();
    assert_eq!(codes, ["network.refused", "network.refused"]);
}

#[tokio::test]
async fn a_body_is_sent_on_and_bad_requests_are_400() {
    let lane = Arc::new(FakeLane::default());
    let proxy = start(&lane, origin("asked.example.test", 80)).await;
    let post = ask(
        &proxy,
        b"POST http://www.example.test/b HTTP/1.1\r\nContent-Length: 4\r\n\r\nping",
    )
    .await;
    assert!(post.starts_with("HTTP/1.1 200"), "{post}");
    assert!(
        lane.received
            .lock()
            .unwrap()
            .join("")
            .starts_with("POST /b HTTP/1.1")
    );
    for raw in [
        &b"GET /relative HTTP/1.1\r\n\r\n"[..],
        b"CONNECT nonsense HTTP/1.1\r\n\r\n",
        b"POST http://www.example.test/ HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n",
        b"POST http://www.example.test/ HTTP/1.1\r\nContent-Length: 99999999\r\n\r\n",
        b"POST http://www.example.test/ HTTP/1.1\r\nContent-Length: many\r\n\r\n",
        b"GET ftp://www.example.test/ HTTP/1.1\r\n\r\n",
    ] {
        let answer = ask(&proxy, raw).await;
        assert!(answer.starts_with("HTTP/1.1 400"), "{answer}");
    }
    assert_eq!(lane.connects.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_body_that_stops_early_or_a_head_that_never_ends_is_dropped() {
    let lane = Arc::new(FakeLane::default());
    let proxy = start(&lane, origin("asked.example.test", 80)).await;
    let short = ask(
        &proxy,
        b"POST http://www.example.test/ HTTP/1.1\r\nContent-Length: 10\r\n\r\nab",
    )
    .await;
    assert!(short.starts_with("HTTP/1.1 400"));
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, proxy.port()))
        .await
        .unwrap();
    stream.write_all(&vec![b'a'; MAX_HEAD + 10]).await.unwrap();
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).await.ok();
    assert!(answer.is_empty());
    let silent = ask(&proxy, b"").await;
    assert!(silent.is_empty());
    assert!(lane.connects.lock().unwrap().is_empty());
}

#[test]
fn origins_read_hosts_ports_and_brackets() {
    let of = |text: &str| Origin::of(&Url::parse(text).unwrap());
    assert_eq!(
        of("https://WWW.Example.test/x"),
        Some(origin("www.example.test", 443))
    );
    assert_eq!(of("http://[::1]:8080/"), Some(origin("::1", 8080)));
    assert_eq!(of("http://127.0.0.1/"), Some(origin("127.0.0.1", 80)));
    assert_eq!(of("data:text/plain,hi"), None);
    assert_eq!(Origin::of_authority("[::1]:443"), Some(origin("::1", 443)));
    assert_eq!(
        Origin::of_authority("Host.test:8443"),
        Some(origin("host.test", 8443))
    );
    assert_eq!(Origin::of_authority("host.test"), None);
    assert_eq!(Origin::of_authority("host.test:notaport"), None);
}

#[test]
fn every_failure_of_net_kit_becomes_a_code() {
    let permanent = SourceError::Permanent(Failure::new("network.private_address"));
    assert_eq!(failure_of(permanent).code, "network.private_address");
    for error in [
        SourceError::Transient {
            retry_after_secs: None,
            reason: TransientReason::Interrupted,
        },
        SourceError::Changed,
        SourceError::AuthRequired,
    ] {
        assert_eq!(failure_of(error).code, "network.unreachable");
    }
}
