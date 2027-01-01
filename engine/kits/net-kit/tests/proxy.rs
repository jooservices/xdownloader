//! Proxy routing in `xd_net_kit::Client`: HTTP, SOCKS5, SOCKS4, bypass, auth, and SSRF.
use std::future::Future;
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex};

use bytes::Bytes;
use http_body_util::BodyExt;
use hyper::{Request, StatusCode};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use xd_core::source::{Purpose, SourceError};
use xd_net_kit::{Client, Proxy, ProxyKind};
use xd_test_kit::{FakeServer, TcpLane};

type Seen = Arc<Mutex<Vec<String>>>;

fn user_get(link: &str, proxy: Proxy) -> Request<Bytes> {
    let mut req = Request::get(link).body(Bytes::new()).unwrap();
    req.extensions_mut().insert(Purpose::User);
    req.extensions_mut().insert(proxy);
    req
}

fn fixed(kind: ProxyKind, port: u16, bypass: Vec<String>) -> Proxy {
    Proxy {
        kind,
        host: Some("127.0.0.1".into()),
        port: Some(port),
        pac_url: None,
        credential: None,
        bypass,
    }
}

fn perm_code(err: SourceError) -> String {
    match err {
        SourceError::Permanent(f) => f.code,
        other => panic!("expected Permanent, got {other:?}"),
    }
}

async fn listen_with<F, Fut>(handler: F) -> (u16, Seen)
where
    F: Fn(TcpStream, Seen) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen: Seen = Arc::default();
    let seen_loop = Arc::clone(&seen);
    let handler = Arc::new(handler);
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(handler(stream, Arc::clone(&seen_loop)));
        }
    });
    (port, seen)
}

async fn spawn_http_proxy(status_override: Option<u16>) -> (u16, Seen) {
    listen_with(move |mut client, seen| async move {
        let mut buf = Vec::new();
        let mut chunk = [0_u8; 512];
        let head_end = loop {
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
            match client.read(&mut chunk).await {
                Ok(0) | Err(_) => return,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
            }
        };
        let head = String::from_utf8_lossy(&buf[..head_end]);
        let first = head.lines().next().unwrap_or_default().to_owned();
        seen.lock().unwrap().push(first.clone());
        if let Some(code) = status_override {
            let msg =
                format!("HTTP/1.1 {code} Denied\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            let _ = client.write_all(msg.as_bytes()).await;
            let _ = client.shutdown().await;
            return;
        }
        let mut parts = first.split_whitespace();
        let (Some(method), Some(target), Some(ver)) = (parts.next(), parts.next(), parts.next())
        else {
            return;
        };
        if method == "CONNECT" {
            if let Ok(mut up) = TcpStream::connect(target).await {
                let _ = client
                    .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                    .await;
                let _ = tokio::io::copy_bidirectional(&mut client, &mut up).await;
            }
            return;
        }
        let Some(rest) = target.strip_prefix("http://") else {
            return;
        };
        let (auth, path) = rest.find('/').map_or((rest, "/"), |i| rest.split_at(i));
        let Ok(mut up) = TcpStream::connect(auth).await else {
            return;
        };
        let tail: String = head
            .split("\r\n")
            .skip(1)
            .take_while(|l| !l.is_empty())
            .map(|l| format!("{l}\r\n"))
            .collect();
        let _ = up
            .write_all(format!("{method} {path} {ver}\r\n{tail}\r\n").as_bytes())
            .await;
        let _ = tokio::io::copy_bidirectional(&mut client, &mut up).await;
    })
    .await
}

async fn spawn_socks5_proxy(auth_method: u8, reply_code: u8) -> (u16, Seen) {
    listen_with(move |mut client, seen| async move {
        let mut hdr = [0_u8; 2];
        if client.read_exact(&mut hdr).await.is_err() {
            return;
        }
        let mut methods = vec![0_u8; usize::from(hdr[1])];
        if client.read_exact(&mut methods).await.is_err() {
            return;
        }
        let _ = client.write_all(&[0x05, auth_method]).await;
        if auth_method != 0x00 {
            return;
        }
        let mut req = [0_u8; 4];
        if client.read_exact(&mut req).await.is_err() || req[3] != 0x01 {
            return;
        }
        let mut ip = [0_u8; 4];
        let mut port_buf = [0_u8; 2];
        if client.read_exact(&mut ip).await.is_err()
            || client.read_exact(&mut port_buf).await.is_err()
        {
            return;
        }
        let addr = Ipv4Addr::from(ip);
        let dst_port = u16::from_be_bytes(port_buf);
        seen.lock().unwrap().push(format!("{addr}:{dst_port}"));
        let _ = client
            .write_all(&[0x05, reply_code, 0x00, 0x01, 127, 0, 0, 1, 0, 0])
            .await;
        if reply_code == 0x00
            && let Ok(mut up) = TcpStream::connect((addr, dst_port)).await
        {
            let _ = tokio::io::copy_bidirectional(&mut client, &mut up).await;
        }
    })
    .await
}

async fn spawn_socks4_proxy(reply_code: u8) -> (u16, Seen) {
    listen_with(move |mut client, seen| async move {
        let mut head = [0_u8; 8];
        if client.read_exact(&mut head).await.is_err() {
            return;
        }
        let dst_port = u16::from_be_bytes([head[2], head[3]]);
        let ip = Ipv4Addr::new(head[4], head[5], head[6], head[7]);
        let mut byte = [0_u8; 1];
        while client.read_exact(&mut byte).await.is_ok() && byte[0] != 0 {}
        seen.lock().unwrap().push(format!("{ip}:{dst_port}"));
        let _ = client
            .write_all(&[0x00, reply_code, 0, 0, 0, 0, 0, 0])
            .await;
        if reply_code == 0x5a
            && let Ok(mut up) = TcpStream::connect((ip, dst_port)).await
        {
            let _ = tokio::io::copy_bidirectional(&mut client, &mut up).await;
        }
    })
    .await
}

#[tokio::test]
async fn plain_http_request_goes_through_fixed_http_proxy_ac1() {
    let server = FakeServer::start(1).await;
    server.file("/f.bin", 64);
    let (proxy_port, seen) = spawn_http_proxy(None).await;

    let link = format!("{}/f.bin", server.url);
    let req = user_get(&link, fixed(ProxyKind::Http, proxy_port, vec![]));
    let resp = Client::system().send(&TcpLane, req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(body.len(), 64);
    assert_eq!(
        seen.lock().unwrap().as_slice(),
        [format!("GET {link} HTTP/1.1")]
    );
}

#[tokio::test]
async fn bypassed_host_skips_http_proxy_and_connects_directly_ac2() {
    let server = FakeServer::start(1).await;
    server.file("/f.bin", 32);
    let (proxy_port, seen) = spawn_http_proxy(None).await;

    let link = format!("{}/f.bin", server.url);
    let req = user_get(
        &link,
        fixed(ProxyKind::Http, proxy_port, vec!["127.0.0.1".into()]),
    );
    let resp = Client::system().send(&TcpLane, req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(seen.lock().unwrap().is_empty());
    assert_eq!(server.requests.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn https_request_tunnels_with_connect_through_http_proxy() {
    let server = FakeServer::start_tls(1).await;
    server.file("/tls.bin", 48);
    let (proxy_port, seen) = spawn_http_proxy(None).await;

    let link = format!("{}/tls.bin", server.url);
    let client = Client::trusting(&server.certificate().unwrap()).unwrap();
    let req = user_get(&link, fixed(ProxyKind::Http, proxy_port, vec![]));
    let resp = client.send(&TcpLane, req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(body.len(), 48);
    let expected = format!(
        "CONNECT {} HTTP/1.1",
        server.url.trim_start_matches("https://")
    );
    assert_eq!(seen.lock().unwrap().as_slice(), [expected]);
}

#[tokio::test]
async fn http_proxy_407_and_connect_errors_map_to_documented_codes() {
    let server = FakeServer::start(1).await;
    server.file("/a", 10);
    let (port_407, _) = spawn_http_proxy(Some(407)).await;
    let err = Client::system()
        .send(
            &TcpLane,
            user_get(
                &format!("{}/a", server.url),
                fixed(ProxyKind::Http, port_407, vec![]),
            ),
        )
        .await
        .unwrap_err();
    assert_eq!(perm_code(err), "proxy.sign_in");

    let tls_err = Client::system()
        .send(
            &TcpLane,
            user_get(
                "https://127.0.0.1:443/a",
                fixed(ProxyKind::Http, port_407, vec![]),
            ),
        )
        .await
        .unwrap_err();
    assert_eq!(perm_code(tls_err), "proxy.sign_in");

    let (port_403, _) = spawn_http_proxy(Some(403)).await;
    let refused = Client::system()
        .send(
            &TcpLane,
            user_get(
                "https://127.0.0.1:443/a",
                fixed(ProxyKind::Http, port_403, vec![]),
            ),
        )
        .await
        .unwrap_err();
    assert_eq!(perm_code(refused), "proxy.refused");
}

#[tokio::test]
async fn socks5_and_socks4_proxies_forward_requests_and_surface_errors() {
    let server = FakeServer::start(1).await;
    server.file("/s.bin", 20);
    let link = format!("{}/s.bin", server.url);

    let (s5_port, s5_seen) = spawn_socks5_proxy(0x00, 0x00).await;
    let resp = Client::system()
        .send(
            &TcpLane,
            user_get(&link, fixed(ProxyKind::Socks5, s5_port, vec![])),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(s5_seen.lock().unwrap().len(), 1);

    let (s5_auth, _) = spawn_socks5_proxy(0x02, 0x00).await;
    let auth_err = Client::system()
        .send(
            &TcpLane,
            user_get(&link, fixed(ProxyKind::Socks5, s5_auth, vec![])),
        )
        .await
        .unwrap_err();
    assert_eq!(perm_code(auth_err), "proxy.sign_in");

    let (s5_deny, _) = spawn_socks5_proxy(0x00, 0x05).await;
    let deny_err = Client::system()
        .send(
            &TcpLane,
            user_get(&link, fixed(ProxyKind::Socks5, s5_deny, vec![])),
        )
        .await
        .unwrap_err();
    assert_eq!(perm_code(deny_err), "proxy.refused");

    let (s4_port, s4_seen) = spawn_socks4_proxy(0x5a).await;
    let resp = Client::system()
        .send(
            &TcpLane,
            user_get(&link, fixed(ProxyKind::Socks4, s4_port, vec![])),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(s4_seen.lock().unwrap().len(), 1);

    let (s4_deny, _) = spawn_socks4_proxy(0x5b).await;
    let s4_err = Client::system()
        .send(
            &TcpLane,
            user_get(&link, fixed(ProxyKind::Socks4, s4_deny, vec![])),
        )
        .await
        .unwrap_err();
    assert_eq!(perm_code(s4_err), "proxy.refused");
}

#[tokio::test]
async fn page_purpose_still_refuses_private_target_when_proxy_is_set() {
    let server = FakeServer::start(1).await;
    server.file("/a", 10);
    let (proxy_port, seen) = spawn_http_proxy(None).await;
    let mut req = Request::get(format!("{}/a", server.url))
        .body(Bytes::new())
        .unwrap();
    req.extensions_mut().insert(Purpose::Page);
    req.extensions_mut()
        .insert(fixed(ProxyKind::Http, proxy_port, vec![]));
    let err = Client::system().send(&TcpLane, req).await.unwrap_err();
    assert_eq!(perm_code(err), "network.private_address");
    assert!(seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn pac_proxy_in_client_fails_closed() {
    let pac = Proxy {
        kind: ProxyKind::Pac,
        host: None,
        port: None,
        pac_url: Some("https://proxy.test/rules.pac".into()),
        credential: None,
        bypass: vec![],
    };
    let req = user_get("http://127.0.0.1:80/a", pac);
    let err = Client::system().send(&TcpLane, req).await.unwrap_err();
    assert_eq!(perm_code(err), "proxy.refused");
}

#[tokio::test]
async fn a_session_over_an_http_proxy_sends_the_absolute_form_and_maps_407_ac1() {
    let server = FakeServer::start(1).await;
    server.file("/f.bin", 64);
    let (proxy_port, seen) = spawn_http_proxy(None).await;
    let link = format!("{}/f.bin", server.url);
    let req = user_get(&link, fixed(ProxyKind::Http, proxy_port, vec![]));
    let mut session = Client::system().session(&TcpLane, &req).await.unwrap();
    let resp = session.send(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(body.len(), 64);
    assert_eq!(
        seen.lock().unwrap().as_slice(),
        [format!("GET {link} HTTP/1.1")]
    );

    let (port_407, _) = spawn_http_proxy(Some(407)).await;
    let req = user_get(&link, fixed(ProxyKind::Http, port_407, vec![]));
    let mut session = Client::system().session(&TcpLane, &req).await.unwrap();
    let error = session.send(req).await.unwrap_err();
    assert_eq!(perm_code(error), "proxy.sign_in");
}
