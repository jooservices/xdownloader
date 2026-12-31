//! HTTP source proxy routing: fixed proxy, bypass, redirects across bypass, and fail-closed.
use std::sync::{Arc, Mutex};

use serde_json::json;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use xd_core::source::Source;
use xd_net_kit::PROXY_OPTION;
use xd_source_http::HttpSource;
use xd_test_kit::{Act, FakeServer, TcpLane};

use crate::common::{collect, only_item, open_with, permanent, request};

async fn forward_one(stream: TcpStream, log: Arc<Mutex<Vec<String>>>) {
    let mut reader = BufReader::new(stream);
    let mut req_line = String::new();
    if reader.read_line(&mut req_line).await.unwrap_or(0) == 0 {
        return;
    }
    let first = req_line.trim().to_owned();
    log.lock().unwrap().push(first.clone());
    let mut header_block = String::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).await.unwrap_or(0) == 0 || line == "\r\n" {
            break;
        }
        header_block.push_str(&line);
    }
    let parts: Vec<&str> = first.split_whitespace().collect();
    if parts.len() != 3 {
        return;
    }
    let Some(rest) = parts[1].strip_prefix("http://") else {
        return;
    };
    let (auth, path) = rest.find('/').map_or((rest, "/"), |idx| rest.split_at(idx));
    let Ok(mut upstream) = TcpStream::connect(auth).await else {
        return;
    };
    let head = format!("{} {path} {}\r\n{header_block}\r\n", parts[0], parts[2]);
    if upstream.write_all(head.as_bytes()).await.is_err() {
        return;
    }
    let mut client = reader.into_inner();
    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
}

async fn start_proxy() -> (u16, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let log: Arc<Mutex<Vec<String>>> = Arc::default();
    let log_loop = Arc::clone(&log);
    tokio::spawn(async move {
        while let Ok((conn, _)) = listener.accept().await {
            tokio::spawn(forward_one(conn, Arc::clone(&log_loop)));
        }
    });
    (port, log)
}

#[tokio::test]
async fn http_source_probe_and_open_use_fixed_proxy_ac1() {
    let server = FakeServer::start(1).await;
    server.file("/data.bin", 128);
    let (proxy_port, seen) = start_proxy().await;

    let mut req = request(&format!("{}/data.bin", server.url));
    req.options.insert(
        PROXY_OPTION.into(),
        json!({"type": "http", "host": "127.0.0.1", "port": proxy_port, "bypass": []}),
    );

    let source = HttpSource::new();
    let probe = source.probe(&req, &TcpLane).await.unwrap();
    let item = only_item(probe);
    assert_eq!(item.size, Some(128));

    let opened = open_with(&source, &req, &item, 0..128).await.unwrap();
    let bytes = collect(opened).await;
    assert_eq!(bytes.len(), 128);
    assert_eq!(seen.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn http_source_bypasses_proxy_when_host_matches_bypass_ac2() {
    let server = FakeServer::start(1).await;
    server.file("/data.bin", 64);
    let (proxy_port, seen) = start_proxy().await;

    let mut req = request(&format!("{}/data.bin", server.url));
    req.options.insert(
        PROXY_OPTION.into(),
        json!({"type": "http", "host": "127.0.0.1", "port": proxy_port, "bypass": ["127.0.0.1"]}),
    );

    let source = HttpSource::new();
    let probe = source.probe(&req, &TcpLane).await.unwrap();
    let item = only_item(probe);
    let bytes = collect(open_with(&source, &req, &item, 0..64).await.unwrap()).await;
    assert_eq!(bytes.len(), 64);
    assert!(seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn http_source_evaluates_bypass_per_redirect_hop() {
    let first = FakeServer::start(1).await;
    let second = FakeServer::start(1).await;
    second.file("/final.bin", 32);
    first.script(
        "/go",
        vec![Act::Redirect(format!("{}/final.bin", second.url))],
    );
    let (proxy_port, seen) = start_proxy().await;

    let second_auth = second.url.trim_start_matches("http://");
    let mut req = request(&format!("{}/go", first.url));
    req.options.insert(
        PROXY_OPTION.into(),
        json!({"type": "http", "host": "127.0.0.1", "port": proxy_port, "bypass": [second_auth]}),
    );

    let probe = HttpSource::new().probe(&req, &TcpLane).await.unwrap();
    assert_eq!(only_item(probe).size, Some(32));
    let proxied = seen.lock().unwrap().clone();
    assert_eq!(proxied.len(), 1, "{proxied:?}");
    assert!(proxied[0].contains("/go"), "{proxied:?}");
    assert_eq!(second.requests.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn http_source_fails_closed_on_malformed_proxy_option() {
    let server = FakeServer::start(1).await;
    server.file("/data.bin", 16);
    let mut req = request(&format!("{}/data.bin", server.url));
    req.options
        .insert(PROXY_OPTION.into(), json!({"type": "invalid"}));

    let err = HttpSource::new().probe(&req, &TcpLane).await.err().unwrap();
    assert_eq!(permanent(err).code, "proxy.refused");
    assert!(server.requests.lock().unwrap().is_empty());
}
