//! The proxy of the request with the browser-like connection: `http` and `socks5` are used, the
//! bypass list is obeyed, and every other proxy is refused before anything is sent.
use crate::common::{BoundLane, like_a_browser, only_item, permanent, start_proxy};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use xd_core::source::{Request, Source, SourceError};
use xd_net_kit::PROXY_OPTION;
use xd_source_http::HttpSource;
use xd_test_kit::FakeServer;

fn with_proxy(link: &str, proxy: Value) -> Request {
    let mut req = like_a_browser(link);
    req.options.insert(PROXY_OPTION.to_owned(), proxy);
    req
}

/// A proxy for SOCKS5 that answers the greeting with `method` and then connects to the address
/// it is given; it logs each `host:port` it is asked for.
async fn socks5_proxy(method: u8) -> (u16, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let log: Arc<Mutex<Vec<String>>> = Arc::default();
    let seen = Arc::clone(&log);
    tokio::spawn(async move {
        while let Ok((client, _)) = listener.accept().await {
            tokio::spawn(socks5_session(client, method, Arc::clone(&seen)));
        }
    });
    (port, log)
}

async fn socks5_session(mut client: TcpStream, method: u8, seen: Arc<Mutex<Vec<String>>>) {
    if !greeted(&mut client, method).await || method != 0 {
        return;
    }
    let Some(target) = asked_for(&mut client).await else {
        return;
    };
    seen.lock().unwrap().push(target.clone());
    let Ok(mut upstream) = TcpStream::connect(target).await else {
        return;
    };
    let _ = client.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await;
    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
}

/// Reads the greeting and answers with the method chosen.
async fn greeted(client: &mut TcpStream, method: u8) -> bool {
    let mut greeting = [0_u8; 2];
    if client.read_exact(&mut greeting).await.is_err() {
        return false;
    }
    let mut methods = vec![0_u8; usize::from(greeting[1])];
    client.read_exact(&mut methods).await.is_ok() && client.write_all(&[5, method]).await.is_ok()
}

/// Reads the request and returns `host:port`, for an address or for a name.
async fn asked_for(client: &mut TcpStream) -> Option<String> {
    let mut head = [0_u8; 4];
    client.read_exact(&mut head).await.ok()?;
    let host = if head[3] == 1 {
        let mut ip = [0_u8; 4];
        client.read_exact(&mut ip).await.ok()?;
        std::net::Ipv4Addr::from(ip).to_string()
    } else {
        let mut size = [0_u8; 1];
        client.read_exact(&mut size).await.ok()?;
        let mut name = vec![0_u8; usize::from(size[0])];
        client.read_exact(&mut name).await.ok()?;
        String::from_utf8_lossy(&name).into_owned()
    };
    let mut port = [0_u8; 2];
    client.read_exact(&mut port).await.ok()?;
    Some(format!("{host}:{}", u16::from_be_bytes(port)))
}

async fn server() -> FakeServer {
    let server = FakeServer::start(9).await;
    server.file("/a", 200);
    server
}

#[tokio::test]
async fn an_http_proxy_carries_the_request_ac3() {
    let server = server().await;
    let (proxy, seen) = start_proxy().await;
    let req = with_proxy(
        &format!("{}/a", server.url),
        json!({"type": "http", "host": "127.0.0.1", "port": proxy}),
    );
    let item = only_item(
        HttpSource::new()
            .probe(&req, &BoundLane::loopback())
            .await
            .unwrap(),
    );
    assert_eq!(item.size, Some(200));
    assert!(
        seen.lock()
            .unwrap()
            .iter()
            .any(|line| line.starts_with("GET http://127.0.0.1:"))
    );
}

#[tokio::test]
async fn the_bypass_list_sends_the_request_straight_to_the_server_ac3() {
    let server = server().await;
    let (proxy, seen) = start_proxy().await;
    let req = with_proxy(
        &format!("{}/a", server.url),
        json!({"type": "http", "host": "127.0.0.1", "port": proxy, "bypass": ["127.0.0.1"]}),
    );
    HttpSource::new()
        .probe(&req, &BoundLane::loopback())
        .await
        .unwrap();
    assert_eq!(server.requests.lock().unwrap().len(), 1);
    assert!(seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_socks5_proxy_carries_the_connection_ac3() {
    let server = server().await;
    let (proxy, seen) = socks5_proxy(0).await;
    let req = with_proxy(
        &format!("{}/a", server.url),
        json!({"type": "socks5", "host": "127.0.0.1", "port": proxy}),
    );
    let item = only_item(
        HttpSource::new()
            .probe(&req, &BoundLane::loopback())
            .await
            .unwrap(),
    );
    assert_eq!(item.size, Some(200));
    assert_eq!(seen.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn the_name_of_the_proxy_is_looked_up_through_the_lane_ac3() {
    let server = server().await;
    let (proxy, seen) = start_proxy().await;
    let req = with_proxy(
        &format!("{}/a", server.url),
        json!({"type": "http", "host": "proxy.test", "port": proxy}),
    );
    HttpSource::new()
        .probe(&req, &BoundLane::loopback())
        .await
        .unwrap();
    assert!(!seen.lock().unwrap().is_empty());
    let mut cannot = BoundLane::loopback();
    cannot.names = None;
    let error = HttpSource::new().probe(&req, &cannot).await.err().unwrap();
    assert_eq!(permanent(error).code, "network.refused");
}

#[tokio::test]
async fn a_socks5_proxy_that_wants_a_sign_in_ends_with_proxy_sign_in_ac3() {
    let server = server().await;
    let (proxy, _) = socks5_proxy(2).await;
    let req = with_proxy(
        &format!("{}/a", server.url),
        json!({"type": "socks5", "host": "127.0.0.1", "port": proxy}),
    );
    let error = HttpSource::new().probe(&req, &BoundLane::loopback()).await;
    assert_eq!(permanent(error.err().unwrap()).code, "proxy.sign_in");
    assert!(server.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn the_proxies_that_this_connection_does_not_use_are_refused_and_nothing_is_sent_ac3() {
    let server = server().await;
    let (proxy, seen) = start_proxy().await;
    let refused = [
        json!({"type": "https", "host": "127.0.0.1", "port": proxy}),
        json!({"type": "socks4", "host": "127.0.0.1", "port": proxy}),
        json!({"type": "system"}),
        json!({"type": "pac", "pac_url": "https://proxy.test/rules.pac"}),
        json!({"type": "http", "host": "127.0.0.1", "port": proxy, "credential": "ref"}),
        json!({"type": "socks5", "host": "127.0.0.1", "port": proxy, "credential": "ref"}),
        json!({"type": "http", "port": proxy}),
        json!({"type": "http", "host": "  ", "port": proxy}),
    ];
    for proxy in refused {
        let req = with_proxy(&format!("{}/a", server.url), proxy.clone());
        let error = HttpSource::new().probe(&req, &BoundLane::loopback()).await;
        assert_eq!(
            permanent(error.err().unwrap()).code,
            "network.refused",
            "{proxy}"
        );
    }
    assert!(server.requests.lock().unwrap().is_empty());
    assert!(seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_proxy_that_is_down_is_a_transient_error() {
    let port = {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        listener.local_addr().unwrap().port()
    };
    let server = server().await;
    let req = with_proxy(
        &format!("{}/a", server.url),
        json!({"type": "http", "host": "127.0.0.1", "port": port}),
    );
    let error = HttpSource::new().probe(&req, &BoundLane::loopback()).await;
    assert!(matches!(
        error.err().unwrap(),
        SourceError::Transient { .. }
    ));
    assert!(server.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_page_cannot_use_a_proxy_to_reach_the_home_network_ac3() {
    let server = server().await;
    let (proxy, seen) = start_proxy().await;
    let mut req = with_proxy(
        &format!("{}/a", server.url),
        json!({"type": "http", "host": "127.0.0.1", "port": proxy}),
    );
    req.purpose = xd_core::source::Purpose::Page;
    let error = HttpSource::new().probe(&req, &BoundLane::loopback()).await;
    assert_eq!(
        permanent(error.err().unwrap()).code,
        "network.private_address"
    );
    assert!(seen.lock().unwrap().is_empty());
}
