//! The browser-like connection (`options["browser_like"] = true`): what it sends, what it gets,
//! and that the normal connection is not changed by it.
use crate::{
    common::{
        BoundLane, TcpLane, collect, like_a_browser, only_item, open_with, permanent, request, sent,
    },
    fingerprint::{CHROME_142, Fingerprint},
};
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::oneshot,
};
use xd_core::source::{Source, SourceError};
use xd_net_kit::TLS_OPTION;
use xd_source_http::HttpSource;
use xd_test_kit::{Act, FakeServer};

const MEGABYTE: u64 = 1_048_576;

#[tokio::test]
async fn a_site_that_reads_the_hello_refuses_the_plain_client_and_takes_chrome_ac1() {
    let server = Fingerprint::start("recorded-chrome-core.json", MEGABYTE);
    let source = HttpSource::trusting(&server.certificate).unwrap();
    let link = format!("https://localhost:{}/file.bin", server.port);

    assert!(source.probe(&request(&link), &TcpLane).await.is_err());

    let lane = BoundLane::loopback();
    let req = like_a_browser(&link);
    let item = only_item(source.probe(&req, &lane).await.unwrap());
    assert_eq!(item.size, Some(MEGABYTE));
    let opened = crate::common::open_with_lane(&source, &req, &item, 0..MEGABYTE, &lane)
        .await
        .unwrap();
    assert_eq!(collect(opened).await.len() as u64, MEGABYTE);

    let hellos = server.hellos();
    for hello in &hellos {
        eprintln!(
            "fingerprint server: verdict={} ja4={}",
            hello.verdict, hello.ja4
        );
    }
    assert_eq!(hellos.len(), 3, "the plain request, the probe and the open");
    assert_eq!(hellos[0].verdict, "refused");
    for hello in &hellos[1..] {
        assert_eq!(hello.verdict, "accepted");
        assert_eq!(hello.ja4, CHROME_142);
    }
}

fn digest(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

#[tokio::test]
async fn a_range_goes_out_with_the_headers_of_chrome_and_the_ones_of_the_request_ac1() {
    let server = FakeServer::start(7).await;
    let whole = server.file("/secret.bin", 1000);
    let link = format!("{}/secret.bin", server.url);
    let source = HttpSource::new();
    let lane = BoundLane::loopback();
    let mut req = like_a_browser(&link);
    req.headers.push(("X-Test".to_owned(), "1".to_owned()));

    let item = only_item(source.probe(&req, &lane).await.unwrap());
    assert_eq!(item.name, "secret.bin");
    assert_eq!(item.size, Some(1000));
    let probe = source.probe(&req, &lane).await.unwrap();
    assert!(probe.resumable);

    let opened = crate::common::open_with_lane(&source, &req, &item, 250..500, &lane)
        .await
        .unwrap();
    let bytes = collect(opened).await;
    assert_eq!(bytes.len(), 250);
    let plain = open_with(&source, &request(&link), &item, 250..500)
        .await
        .unwrap();
    assert_eq!(
        bytes,
        collect(plain).await,
        "the same bytes as the normal connection"
    );
    let all = crate::common::open_with_lane(&source, &req, &item, 0..1000, &lane)
        .await
        .unwrap();
    assert_eq!(digest(&collect(all).await), whole);

    let seen = server.requests.lock().unwrap().clone();
    let ranged = &seen[2];
    assert_eq!(sent(ranged, "range").as_deref(), Some("bytes=250-499"));
    assert_eq!(sent(ranged, "accept-encoding").as_deref(), Some("identity"));
    assert_eq!(sent(ranged, "x-test").as_deref(), Some("1"));
    let agent = sent(ranged, "user-agent").unwrap();
    assert!(
        agent.contains("Chrome") && !agent.contains("xdownloader"),
        "{agent}"
    );
    // The normal connection of the same source still says who it is, and has not the header.
    let normal = seen
        .iter()
        .find(|seen| {
            sent(seen, "user-agent").is_some_and(|agent| agent.starts_with("xdownloader/"))
        })
        .unwrap();
    assert_eq!(sent(normal, "range").as_deref(), Some("bytes=250-499"));
    assert!(sent(normal, "x-test").is_none());
}

#[tokio::test]
async fn the_headers_of_the_request_replace_the_agent_of_the_profile_ac1() {
    let server = FakeServer::start(1).await;
    server.file("/a", 10);
    let mut req = like_a_browser(&format!("{}/a", server.url));
    req.headers
        .push(("User-Agent".to_owned(), "Mine/1".to_owned()));
    HttpSource::new()
        .probe(&req, &BoundLane::loopback())
        .await
        .unwrap();
    let seen = server.requests.lock().unwrap().clone();
    assert_eq!(sent(&seen[0], "user-agent").as_deref(), Some("Mine/1"));
}

#[tokio::test]
async fn a_redirect_to_another_origin_drops_the_authorization_like_the_normal_path_ac1() {
    let first = FakeServer::start(3).await;
    let second = FakeServer::start(3).await;
    second.file("/secret.bin", 1000);
    first.script(
        "/go",
        vec![Act::Redirect(format!("{}/secret.bin", second.url))],
    );
    let mut req = like_a_browser(&format!("{}/go", first.url));
    req.headers
        .push(("Authorization".to_owned(), "Bearer secret".to_owned()));

    let item = only_item(
        HttpSource::new()
            .probe(&req, &BoundLane::loopback())
            .await
            .unwrap(),
    );
    assert_eq!(item.size, Some(1000));
    let at_first = first.requests.lock().unwrap().clone();
    assert_eq!(
        sent(&at_first[0], "authorization").as_deref(),
        Some("Bearer secret")
    );
    let at_second = second.requests.lock().unwrap().clone();
    assert_eq!(at_second.len(), 1);
    assert!(sent(&at_second[0], "authorization").is_none());
}

#[tokio::test]
async fn a_status_means_what_it_means_for_the_normal_connection() {
    let server = FakeServer::start(1).await;
    for (path, status) in [
        ("/403", 403),
        ("/401", 401),
        ("/404", 404),
        ("/410", 410),
        ("/429", 429),
    ] {
        server.script(path, vec![Act::Status(status)]);
    }
    let source = HttpSource::new();
    let lane = BoundLane::loopback();
    let failure = |path: &str| {
        let req = like_a_browser(&format!("{}{path}", server.url));
        let source = &source;
        let lane = &lane;
        async move { source.probe(&req, lane).await.err().unwrap() }
    };
    let refused = permanent(failure("/403").await);
    assert_eq!(refused.code, "source.refused");
    assert_eq!(refused.values["status"], "403");
    assert!(matches!(failure("/401").await, SourceError::AuthRequired));
    assert_eq!(permanent(failure("/404").await).code, "source.missing");
    assert_eq!(permanent(failure("/410").await).code, "source.missing");
    assert!(matches!(
        failure("/429").await,
        SourceError::Transient { .. }
    ));
}

#[tokio::test]
async fn the_switch_is_the_json_true_only_ac1() {
    let server = FakeServer::start(1).await;
    server.file("/a", 10);
    let source = HttpSource::new();
    for value in [json!(false), json!("true"), json!(1), json!(null)] {
        let mut req = request(&format!("{}/a", server.url));
        req.options.insert("browser_like".to_owned(), value);
        source.probe(&req, &TcpLane).await.unwrap();
    }
    let seen = server.requests.lock().unwrap().clone();
    assert_eq!(seen.len(), 4);
    for one in &seen {
        assert!(sent(one, "user-agent").unwrap().starts_with("xdownloader/"));
    }
}

#[tokio::test]
async fn a_self_signed_certificate_needs_the_consent_or_the_certificate_ac3() {
    let server = FakeServer::start_tls(1).await;
    server.file("/a", 100);
    let link = format!("{}/a", server.url);
    let lane = BoundLane::loopback();

    let error = HttpSource::new().probe(&like_a_browser(&link), &lane).await;
    assert_eq!(permanent(error.err().unwrap()).code, "tls.invalid");
    assert!(server.requests.lock().unwrap().is_empty());

    let mut consent = like_a_browser(&link);
    consent
        .options
        .insert(TLS_OPTION.to_owned(), json!({"insecure": true}));
    let item = only_item(HttpSource::new().probe(&consent, &lane).await.unwrap());
    assert_eq!(item.size, Some(100));

    let trusting = HttpSource::trusting(&server.certificate().unwrap()).unwrap();
    let item = only_item(trusting.probe(&like_a_browser(&link), &lane).await.unwrap());
    assert_eq!(item.size, Some(100));
}

#[tokio::test]
async fn a_server_that_is_not_tls_is_a_failed_handshake_ac3() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut hello = [0_u8; 4096];
        let _ = stream.read(&mut hello).await;
        let _ = stream.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n").await;
        let _ = stream.shutdown().await;
    });
    let req = like_a_browser(&format!("https://127.0.0.1:{port}/a"));
    let error = HttpSource::new().probe(&req, &BoundLane::loopback()).await;
    assert_eq!(permanent(error.err().unwrap()).code, "tls.failed");
}

#[tokio::test]
async fn a_connection_that_cannot_be_made_is_transient_and_a_strange_link_is_a_bad_link() {
    let port = {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        listener.local_addr().unwrap().port()
    };
    let lane = BoundLane::loopback();
    let source = HttpSource::new();
    let closed = like_a_browser(&format!("http://127.0.0.1:{port}/a"));
    let error = source.probe(&closed, &lane).await.err().unwrap();
    assert!(matches!(error, SourceError::Transient { .. }), "{error:?}");
    let strange = like_a_browser("ftp://127.0.0.1/a");
    let error = source.probe(&strange, &lane).await.err().unwrap();
    assert_eq!(permanent(error).code, "source.bad_link");
}

#[tokio::test]
async fn a_stream_that_is_dropped_closes_the_connection_and_leaves_no_task_ac3() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (closed, learn) = oneshot::channel();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut head = vec![0_u8; 4096];
        let _ = stream.read(&mut head).await;
        let body = vec![1_u8; 65_536];
        let wrote = stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1000000000\r\n\r\n")
            .await;
        // The server keeps sending until the client has gone: a write fails or a read ends.
        let mut gone = wrote.is_err();
        while !gone {
            gone = stream.write_all(&body).await.is_err();
        }
        let _ = closed.send(());
    });
    let server_tasks = tokio::runtime::Handle::current()
        .metrics()
        .num_alive_tasks();
    let source = HttpSource::new();
    let req = like_a_browser(&format!("http://127.0.0.1:{port}/a"));
    let lane = BoundLane::loopback();
    let item = xd_core::source::Item {
        name: "a".to_owned(),
        size: None,
        validator: None,
        modified: None,
        content_type: None,
        digests: vec![],
        mirrors: vec![],
    };
    let mut opened = crate::common::open_with_lane(&source, &req, &item, 0..1_000_000_000, &lane)
        .await
        .unwrap();
    let first = futures_util::StreamExt::next(&mut opened.stream).await;
    assert!(first.unwrap().is_ok());
    drop(opened);
    learn.await.unwrap();
    while tokio::runtime::Handle::current()
        .metrics()
        .num_alive_tasks()
        > server_tasks
    {
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn a_name_is_looked_up_through_the_lane_and_a_lane_that_cannot_refuses_ac3() {
    let server = FakeServer::start(1).await;
    server.file("/a", 10);
    let port = server.url.rsplit(':').next().unwrap();
    let link = format!("http://files.test:{port}/a");
    let source = HttpSource::new();
    let item = only_item(
        source
            .probe(&like_a_browser(&link), &BoundLane::loopback())
            .await
            .unwrap(),
    );
    assert_eq!(item.size, Some(10));
    let mut cannot = BoundLane::loopback();
    cannot.names = None;
    let error = source
        .probe(&like_a_browser(&link), &cannot)
        .await
        .err()
        .unwrap();
    assert_eq!(permanent(error).code, "network.refused");
    assert_eq!(server.requests.lock().unwrap().len(), 1);
}
