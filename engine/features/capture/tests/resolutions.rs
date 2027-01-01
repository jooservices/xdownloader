//! Integration tests for page resolution (`XDWL-279`): AC1, AC2, limits, TTL, fits, and OpenAPI.

use std::collections::HashMap;
use std::net::IpAddr;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use axum::body::Bytes;
use axum::extract::Path as AxumPath;
use axum::http::header::{
    CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, LOCATION, X_CONTENT_TYPE_OPTIONS,
};
use axum::http::{Method, StatusCode};
use axum::{Extension, Json};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Mutex, Notify, oneshot};
use tokio::task::JoinHandle;
use xd_api_kit::{Role, compare, document};
use xd_core::lane::{Endpoint, Lane, LaneError, Stream};
use xd_core::names::System;
use xd_core::source::{Fit, Found, FoundKind, Purpose, Request, Resolver, SourceError};
use xd_feature_capture::app::resolve::{
    HEAD_CONCURRENCY, ItemKind, KEEP_FOR, MAX_HEAD_PROBES, MAX_HTML_BYTES, MAX_PREVIEW_BYTES,
    PageResolver, RESOLVE_TIMEOUT, Resolution, ResolutionState, Resolutions, wants_javascript,
    with_javascript,
};
use xd_feature_capture::http::resolutions::{get, post, preview, routes};
use xd_tool_kit::fits::Arch;

#[derive(Default)]
struct LocalLane;

#[async_trait]
impl Lane for LocalLane {
    fn id(&self) -> &str {
        "local"
    }

    async fn lookup(&self, host: &str) -> Result<Option<Vec<IpAddr>>, LaneError> {
        Ok(host.parse().ok().map(|address| vec![address]))
    }

    async fn connect(&self, to: &Endpoint) -> Result<Box<dyn Stream>, LaneError> {
        match TcpStream::connect((to.host.as_str(), to.port)).await {
            Ok(stream) => Ok(Box::new(stream)),
            Err(_) => Err(LaneError::Unreachable),
        }
    }
}

#[derive(Clone)]
struct MockReply {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl MockReply {
    fn html(body: impl Into<Vec<u8>>) -> Self {
        Self {
            status: 200,
            headers: vec![("Content-Type".into(), "text/html; charset=utf-8".into())],
            body: body.into(),
        }
    }

    fn sized(size: u64) -> Self {
        Self {
            status: 200,
            headers: vec![("Content-Length".into(), size.to_string())],
            body: Vec::new(),
        }
    }

    fn redirect(location: impl Into<String>) -> Self {
        Self {
            status: 302,
            headers: vec![("Location".into(), location.into())],
            body: Vec::new(),
        }
    }

    fn file(content_type: &str, size: u64) -> Self {
        Self {
            status: 200,
            headers: vec![
                ("Content-Type".into(), content_type.into()),
                ("Content-Length".into(), size.to_string()),
            ],
            body: Vec::new(),
        }
    }

    fn status(status: u16) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: Vec::new(),
        }
    }
}

type RecordedHeaders = Vec<(String, Vec<(String, String)>)>;

struct PageServer {
    url: String,
    head_hits: Arc<AtomicUsize>,
    max_in_flight: Arc<AtomicUsize>,
    seen_headers: Arc<Mutex<RecordedHeaders>>,
    task: JoinHandle<()>,
}

impl PageServer {
    async fn start(replies: HashMap<String, MockReply>, head_delay: Duration) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let replies = Arc::new(replies);
        let head_hits = Arc::new(AtomicUsize::new(0));
        let in_flight = Arc::new(AtomicUsize::new(0));
        let max_in_flight = Arc::new(AtomicUsize::new(0));
        let seen_headers = Arc::new(Mutex::new(Vec::new()));
        let task = tokio::spawn({
            let head_hits = Arc::clone(&head_hits);
            let max_in_flight = Arc::clone(&max_in_flight);
            let seen_headers = Arc::clone(&seen_headers);
            async move {
                loop {
                    let Ok((mut stream, _)) = listener.accept().await else {
                        break;
                    };
                    let replies = Arc::clone(&replies);
                    let head_hits = Arc::clone(&head_hits);
                    let in_flight = Arc::clone(&in_flight);
                    let max_in_flight = Arc::clone(&max_in_flight);
                    let seen_headers = Arc::clone(&seen_headers);
                    tokio::spawn(async move {
                        let Ok(head) = read_http_head(&mut stream).await else {
                            return;
                        };
                        let (method, path, headers) = parse_request(&head);
                        seen_headers.lock().await.push((path.clone(), headers));
                        if method == "HEAD" {
                            head_hits.fetch_add(1, Ordering::SeqCst);
                            let now = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                            max_in_flight.fetch_max(now, Ordering::SeqCst);
                            if !head_delay.is_zero() {
                                tokio::time::sleep(head_delay).await;
                            }
                            in_flight.fetch_sub(1, Ordering::SeqCst);
                        }
                        let reply = replies
                            .get(&path)
                            .cloned()
                            .unwrap_or_else(|| MockReply::status(404));
                        let _ = write_http_reply(&mut stream, &method, &reply).await;
                    });
                }
            }
        });
        Self {
            url: format!("http://127.0.0.1:{port}"),
            head_hits,
            max_in_flight,
            seen_headers,
            task,
        }
    }
}

impl Drop for PageServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn read_http_head(stream: &mut TcpStream) -> std::io::Result<String> {
    let mut raw = Vec::new();
    let mut buf = [0_u8; 1024];
    while !raw.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = stream.read(&mut buf).await?;
        if n == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        raw.extend_from_slice(&buf[..n]);
    }
    Ok(String::from_utf8_lossy(&raw).into_owned())
}

fn parse_request(head: &str) -> (String, String, Vec<(String, String)>) {
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or_default().split(' ');
    let method = first.next().unwrap_or_default().to_owned();
    let path = first.next().unwrap_or_default().to_owned();
    let headers = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(n, v)| (n.trim().to_ascii_lowercase(), v.trim().to_owned()))
        .collect();
    (method, path, headers)
}

async fn write_http_reply(
    stream: &mut TcpStream,
    method: &str,
    reply: &MockReply,
) -> std::io::Result<()> {
    let mut head = format!("HTTP/1.1 {} OK\r\n", reply.status);
    let mut has_len = false;
    for (name, value) in &reply.headers {
        if name.eq_ignore_ascii_case("content-length") {
            has_len = true;
        }
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    if !has_len {
        head.push_str(&format!("Content-Length: {}\r\n", reply.body.len()));
    }
    head.push_str("Connection: close\r\n\r\n");
    stream.write_all(head.as_bytes()).await?;
    if method != "HEAD" && !reply.body.is_empty() {
        stream.write_all(&reply.body).await?;
    }
    stream.shutdown().await
}

fn make_resolutions(system: System, arch: Arch) -> Arc<Resolutions> {
    Arc::new(
        Resolutions::new(vec![Arc::new(PageResolver)], Arc::new(LocalLane)).with_host(system, arch),
    )
}

async fn wait_finished(service: &Arc<Resolutions>, id: &str) -> Resolution {
    for _ in 0..5_000 {
        let current = get(Extension(Arc::clone(service)), AxumPath(id.to_owned()))
            .await
            .unwrap()
            .0;
        if current.state != ResolutionState::Running {
            return current;
        }
        tokio::task::yield_now().await;
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    panic!("resolution {id} did not finish in time");
}

#[tokio::test]
async fn page_with_50_links_and_10_sizes_resolves_all_entries_ac1() {
    let mut html = String::from("<html><head><title>Releases</title></head><body>");
    let mut replies = HashMap::new();
    for i in 1..=50 {
        html.push_str(&format!(r#"<a href="/files/item-{i:02}.bin">Item {i}</a>"#));
        if i <= 10 {
            replies.insert(
                format!("/files/item-{i:02}.bin"),
                MockReply::sized(i * 1024),
            );
        } else {
            replies.insert(format!("/files/item-{i:02}.bin"), MockReply::status(405));
        }
    }
    html.push_str("</body></html>");
    replies.insert("/page".into(), MockReply::html(html));

    let server = PageServer::start(replies, Duration::ZERO).await;
    let service = make_resolutions(System::Linux, Arch::X64);
    let page_url = format!("{}/page", server.url);
    let body = Bytes::from(json!({ "links": [page_url] }).to_string());

    let (status, headers, Json(started)) =
        post(Extension(Arc::clone(&service)), body).await.unwrap();
    assert_eq!(status, StatusCode::ACCEPTED);
    assert!(started.id.starts_with("res_"));
    assert_eq!(
        headers.get(LOCATION).and_then(|v| v.to_str().ok()),
        Some(format!("/api/v1/resolutions/{}", started.id).as_str())
    );

    let done = wait_finished(&service, &started.id).await;
    assert_eq!(done.state, ResolutionState::Done);
    assert_eq!(done.title.as_deref(), Some("Releases"));
    assert_eq!(done.failure, None);
    assert_eq!(done.items.len(), 50);

    let with_size = done.items.iter().filter(|item| item.size.is_some()).count();
    assert_eq!(with_size, 10);
    for (idx, item) in done.items.iter().enumerate() {
        let n = (idx + 1) as u64;
        assert_eq!(item.name, format!("item-{n:02}.bin"));
        assert_eq!(item.link, format!("{}/files/item-{n:02}.bin", server.url));
        if n <= 10 {
            assert_eq!(item.size, Some(n * 1024));
        } else {
            assert_eq!(item.size, None);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn page_that_sends_nothing_fails_with_source_unreachable_after_30s_ac2() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (accepted_tx, accepted_rx) = oneshot::channel::<()>();
    let hold = Arc::new(Notify::new());
    let server_task = tokio::spawn({
        let hold = Arc::clone(&hold);
        async move {
            if let Ok((mut stream, _)) = listener.accept().await {
                let _ = read_http_head(&mut stream).await;
                let _ = accepted_tx.send(());
                hold.notified().await;
            }
        }
    });

    let service = make_resolutions(System::Linux, Arch::X64);
    let body =
        Bytes::from(json!({ "links": [format!("http://127.0.0.1:{port}/hang")] }).to_string());
    let (status, _, Json(started)) = post(Extension(Arc::clone(&service)), body).await.unwrap();
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(started.state, ResolutionState::Running);

    accepted_rx.await.unwrap();
    tokio::time::advance(RESOLVE_TIMEOUT + Duration::from_millis(1)).await;
    let mut failed = get(
        Extension(Arc::clone(&service)),
        AxumPath(started.id.clone()),
    )
    .await
    .unwrap()
    .0;
    for _ in 0..200 {
        if failed.state != ResolutionState::Running {
            break;
        }
        tokio::task::yield_now().await;
        failed = get(
            Extension(Arc::clone(&service)),
            AxumPath(started.id.clone()),
        )
        .await
        .unwrap()
        .0;
    }
    assert_eq!(failed.state, ResolutionState::Failed);
    assert_eq!(
        failed.failure.as_ref().map(|f| f.code.as_str()),
        Some("source.unreachable")
    );
    assert!(failed.items.is_empty());

    hold.notify_one();
    let _ = server_task.await;
}

struct ExactResolver;

#[async_trait]
impl Resolver for ExactResolver {
    fn id(&self) -> &str {
        "exact"
    }

    fn fit(&self, req: &Request) -> Fit {
        if req.link.contains("special") {
            Fit::Exact
        } else {
            Fit::No
        }
    }

    async fn expand(&self, req: &Request, _lane: &dyn Lane) -> Result<Vec<Found>, SourceError> {
        Ok(vec![Found {
            request: Request {
                link: format!("{}/release.msi", req.link),
                ..Request::default()
            },
            name: "release-win-x64.msi".into(),
            size: Some(42),
            kind: FoundKind::File,
        }])
    }
}

#[tokio::test(start_paused = true)]
async fn test_resolution_is_kept_for_one_hour_and_then_missing() {
    let service = Arc::new(
        Resolutions::new(
            vec![Arc::new(PageResolver), Arc::new(ExactResolver)],
            Arc::new(LocalLane),
        )
        .with_host(System::Windows, Arch::X64),
    );

    let body = Bytes::from(json!({ "links": ["https://example.com/special"] }).to_string());
    let (_, _, Json(started)) = post(Extension(Arc::clone(&service)), body).await.unwrap();
    for _ in 0..50 {
        tokio::task::yield_now().await;
        if service
            .get(&started.id)
            .is_some_and(|r| r.state == ResolutionState::Done)
        {
            break;
        }
    }
    let done = get(
        Extension(Arc::clone(&service)),
        AxumPath(started.id.clone()),
    )
    .await
    .unwrap()
    .0;
    assert_eq!(done.state, ResolutionState::Done);
    assert_eq!(done.items.len(), 1);
    assert!(done.items[0].fits);

    tokio::time::advance(KEEP_FOR - Duration::from_secs(1)).await;
    assert!(
        get(
            Extension(Arc::clone(&service)),
            AxumPath(started.id.clone())
        )
        .await
        .is_ok()
    );

    tokio::time::advance(Duration::from_secs(2)).await;
    let err = get(Extension(Arc::clone(&service)), AxumPath(started.id))
        .await
        .unwrap_err();
    assert_eq!(err.status, StatusCode::NOT_FOUND);
    assert_eq!(&*err.code, "resolution.missing");
}

#[tokio::test]
async fn test_fits_marks_only_single_best_file_for_system() {
    let html = r#"
        <html><body>
            <a href="/app-win-x64.zip">win zip</a>
            <a href="/app-win-x64.exe">win exe</a>
            <a href="/app-win-x64.msi">win msi</a>
            <a href="/app-macos-arm64.dmg">mac dmg</a>
            <a href="/app-linux-x64.AppImage">linux appimage</a>
        </body></html>
    "#;
    let mut replies = HashMap::new();
    replies.insert("/page".into(), MockReply::html(html));
    let server = PageServer::start(replies, Duration::ZERO).await;

    let service = make_resolutions(System::Windows, Arch::X64);
    let body = Bytes::from(json!({ "links": [format!("{}/page", server.url)] }).to_string());
    let (_, _, Json(started)) = post(Extension(Arc::clone(&service)), body).await.unwrap();
    let done = wait_finished(&service, &started.id).await;
    assert_eq!(done.state, ResolutionState::Done);
    let fitted: Vec<&str> = done
        .items
        .iter()
        .filter(|i| i.fits)
        .map(|i| i.name.as_str())
        .collect();
    assert_eq!(fitted, vec!["app-win-x64.msi"]);
}

#[tokio::test]
async fn test_head_probes_limited_to_200_and_8_concurrent() {
    let mut html = String::from("<html><body>");
    let mut replies = HashMap::new();
    for i in 0..220 {
        html.push_str(&format!(r#"<a href="/f-{i}.bin">f{i}</a>"#));
        replies.insert(format!("/f-{i}.bin"), MockReply::sized(100));
    }
    html.push_str("</body></html>");
    replies.insert("/page".into(), MockReply::html(html));

    let server = PageServer::start(replies, Duration::from_millis(5)).await;
    let req = Request {
        link: format!("{}/page", server.url),
        purpose: Purpose::User,
        ..Request::default()
    };
    let found = PageResolver.expand(&req, &LocalLane).await.unwrap();
    assert_eq!(found.len(), 220);
    assert_eq!(server.head_hits.load(Ordering::SeqCst), MAX_HEAD_PROBES);
    assert!(server.max_in_flight.load(Ordering::SeqCst) <= HEAD_CONCURRENCY);
    assert_eq!(
        found.iter().filter(|f| f.size == Some(100)).count(),
        MAX_HEAD_PROBES
    );
}

#[tokio::test]
async fn test_html_body_is_capped_at_5_mb() {
    let mut html = String::from("<html><body><a href=\"/first.zip\">first</a>");
    html.push_str(&" ".repeat(MAX_HTML_BYTES + 10_000));
    html.push_str("<a href=\"/after-limit.zip\">after</a></body></html>");
    let mut replies = HashMap::new();
    replies.insert("/big".into(), MockReply::html(html));
    replies.insert("/first.zip".into(), MockReply::sized(55));
    let server = PageServer::start(replies, Duration::ZERO).await;

    let req = Request {
        link: format!("{}/big", server.url),
        purpose: Purpose::User,
        ..Request::default()
    };
    let found = PageResolver.expand(&req, &LocalLane).await.unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].name, "first.zip");
    assert_eq!(found[0].size, Some(55));
}

#[tokio::test]
async fn test_cross_origin_private_link_is_not_probed_and_cookies_stay_on_origin() {
    let mut other_replies = HashMap::new();
    other_replies.insert("/secret.bin".into(), MockReply::sized(999));
    let other = PageServer::start(other_replies, Duration::ZERO).await;

    let mut page_replies = HashMap::new();
    page_replies.insert(
        "/page".into(),
        MockReply::html(format!(
            r#"<a href="/local.bin">local</a><a href="{}/secret.bin">secret</a>"#,
            other.url
        )),
    );
    page_replies.insert("/local.bin".into(), MockReply::sized(123));
    let page_server = PageServer::start(page_replies, Duration::ZERO).await;

    let req = Request {
        link: format!("{}/page", page_server.url),
        headers: vec![("Cookie".into(), "sid=secret".into())],
        purpose: Purpose::User,
        ..Request::default()
    };
    let found = PageResolver.expand(&req, &LocalLane).await.unwrap();
    assert_eq!(found.len(), 2);
    assert_eq!(found[0].size, Some(123));
    assert_eq!(found[1].size, None);
    assert_eq!(other.head_hits.load(Ordering::SeqCst), 0);

    let seen = page_server.seen_headers.lock().await;
    assert!(seen.iter().any(|(path, hdrs)| {
        path == "/local.bin" && hdrs.iter().any(|(k, v)| k == "cookie" && v == "sid=secret")
    }));
}

#[tokio::test]
async fn test_cross_origin_redirect_to_private_host_is_refused() {
    let mut secret_replies = HashMap::new();
    secret_replies.insert(
        "/internal".into(),
        MockReply::html("<a href=\"/x.zip\">x</a>"),
    );
    let secret = PageServer::start(secret_replies, Duration::ZERO).await;

    let mut page_replies = HashMap::new();
    page_replies.insert(
        "/jump".into(),
        MockReply::redirect(format!("{}/internal", secret.url)),
    );
    let page_server = PageServer::start(page_replies, Duration::ZERO).await;

    let service = make_resolutions(System::Linux, Arch::X64);
    let body = Bytes::from(json!({ "links": [format!("{}/jump", page_server.url)] }).to_string());
    let (_, _, Json(started)) = post(Extension(Arc::clone(&service)), body).await.unwrap();
    let finished = wait_finished(&service, &started.id).await;
    assert_eq!(finished.state, ResolutionState::Failed);
    assert_eq!(
        finished.failure.as_ref().map(|f| f.code.as_str()),
        Some("network.private_address")
    );
}

#[tokio::test]
async fn test_multiple_links_merge_and_deduplicate_items() {
    let mut replies = HashMap::new();
    replies.insert(
        "/p1".into(),
        MockReply::html(r#"<a href="/shared.zip">s</a><a href="/one.zip">1</a>"#),
    );
    replies.insert(
        "/p2".into(),
        MockReply::html(r#"<a href="/shared.zip">s</a><a href="/two.zip">2</a>"#),
    );
    let server = PageServer::start(replies, Duration::ZERO).await;
    let service = make_resolutions(System::Linux, Arch::X64);
    let body = Bytes::from(
        json!({
            "links": [format!("{}/p1", server.url), format!("{}/p2", server.url)],
            "headers": [{ "name": "X-Test", "value": "1" }],
            "credential": "cred_1"
        })
        .to_string(),
    );
    let (_, _, Json(started)) = post(Extension(Arc::clone(&service)), body).await.unwrap();
    let done = wait_finished(&service, &started.id).await;
    assert_eq!(done.state, ResolutionState::Done);
    let names: Vec<&str> = done.items.iter().map(|i| i.name.as_str()).collect();
    assert_eq!(names, vec!["shared.zip", "one.zip", "two.zip"]);
}

#[tokio::test]
async fn test_redirects_direct_file_and_error_statuses() {
    let mut replies = HashMap::new();
    replies.insert("/start".into(), MockReply::redirect("/final"));
    replies.insert(
        "/final".into(),
        MockReply::html(r#"<a href="/dl.zip">dl</a>"#),
    );
    replies.insert("/dl.zip".into(), MockReply::sized(777));
    replies.insert("/direct.png".into(), MockReply::file("image/png", 2048));
    replies.insert("/auth".into(), MockReply::status(401));
    replies.insert("/gone".into(), MockReply::status(404));
    replies.insert("/denied".into(), MockReply::status(403));

    let server = PageServer::start(replies, Duration::ZERO).await;
    let service = make_resolutions(System::Linux, Arch::X64);

    let redirected = post(
        Extension(Arc::clone(&service)),
        Bytes::from(json!({ "links": [format!("{}/start", server.url)] }).to_string()),
    )
    .await
    .unwrap()
    .2
    .0;
    let done = wait_finished(&service, &redirected.id).await;
    assert_eq!(done.state, ResolutionState::Done);
    assert_eq!(done.items.len(), 1);
    assert_eq!(done.items[0].size, Some(777));

    let direct = post(
        Extension(Arc::clone(&service)),
        Bytes::from(json!({ "links": [format!("{}/direct.png", server.url)] }).to_string()),
    )
    .await
    .unwrap()
    .2
    .0;
    let done_direct = wait_finished(&service, &direct.id).await;
    assert_eq!(done_direct.state, ResolutionState::Done);
    assert_eq!(done_direct.items.len(), 1);
    assert_eq!(done_direct.items[0].name, "direct.png");
    assert_eq!(done_direct.items[0].kind, ItemKind::Image);
    assert_eq!(done_direct.items[0].size, Some(2048));

    for (path, expected_code) in [
        ("/auth", "source.sign_in"),
        ("/gone", "source.missing"),
        ("/denied", "source.refused"),
    ] {
        let started = post(
            Extension(Arc::clone(&service)),
            Bytes::from(json!({ "links": [format!("{}{path}", server.url)] }).to_string()),
        )
        .await
        .unwrap()
        .2
        .0;
        let finished = wait_finished(&service, &started.id).await;
        assert_eq!(finished.state, ResolutionState::Failed, "{path}");
        assert_eq!(
            finished.failure.as_ref().map(|f| f.code.as_str()),
            Some(expected_code),
            "{path}"
        );
    }

    let unsupported = post(
        Extension(Arc::clone(&service)),
        Bytes::from(json!({ "links": ["ftp://example.com/file.zip"] }).to_string()),
    )
    .await
    .unwrap()
    .2
    .0;
    let failed_ftp = wait_finished(&service, &unsupported.id).await;
    assert_eq!(failed_ftp.state, ResolutionState::Failed);
    assert_eq!(
        failed_ftp.failure.as_ref().map(|f| f.code.as_str()),
        Some("source.unsupported")
    );
}

#[tokio::test]
async fn test_invalid_inputs_return_422_and_missing_id_returns_404() {
    let service = make_resolutions(System::Linux, Arch::X64);
    for body in [
        json!({}),
        json!({ "links": [] }),
        json!({ "links": ["not-a-url"] }),
        json!({ "links": ["https://a.test/ok", "http://"] }),
        json!({ "links": ["https://a.test/ok"], "extra": true }),
    ] {
        let err = post(
            Extension(Arc::clone(&service)),
            Bytes::from(body.to_string()),
        )
        .await
        .unwrap_err();
        assert_eq!(err.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(&*err.code, "link.invalid");
    }

    let missing = get(Extension(Arc::clone(&service)), AxumPath("res_nope".into()))
        .await
        .unwrap_err();
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    assert_eq!(&*missing.code, "resolution.missing");
}

#[test]
fn test_page_resolver_identity_and_fit() {
    assert_eq!(PageResolver.id(), "page");
    let http = Request {
        link: "http://example.com/page".into(),
        ..Request::default()
    };
    let https = Request {
        link: "https://example.com/page".into(),
        ..Request::default()
    };
    let ftp = Request {
        link: "ftp://example.com/file".into(),
        ..Request::default()
    };
    assert_eq!(PageResolver.fit(&http), Fit::Generic);
    assert_eq!(PageResolver.fit(&https), Fit::Generic);
    assert_eq!(PageResolver.fit(&ftp), Fit::No);
}

#[test]
fn test_roles_and_openapi_match_approved_api_file() {
    let service = make_resolutions(System::Linux, Arch::X64);
    let guarded = routes(service);
    assert_eq!(guarded.routes.module, "capture");
    assert_eq!(guarded.needs.len(), 3);
    assert_eq!(guarded.needs[&(Method::POST, "/resolutions")], Role::Member);
    assert_eq!(
        guarded.needs[&(Method::GET, "/resolutions/{id}")],
        Role::Viewer
    );
    assert_eq!(
        guarded.needs[&(Method::GET, "/resolutions/{id}/entries/{n}/preview")],
        Role::Viewer
    );

    let code = serde_json::to_value(document(vec![guarded.routes])).unwrap();
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../api/openapi.yaml");
    let approved: Value = serde_yaml_ng::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
    assert_eq!(compare(&code, &approved), Vec::<String>::new());
}

#[tokio::test]
async fn test_resolution_shows_page_url_and_never_a_cookie_value_ac2_xdwl_531() {
    let mut replies = HashMap::new();
    replies.insert("/page".into(), MockReply::html(r#"<a href="/a.bin">a</a>"#));
    replies.insert("/a.bin".into(), MockReply::sized(5));
    let server = PageServer::start(replies, Duration::ZERO).await;
    let service = make_resolutions(System::Linux, Arch::X64);
    let page = format!("{}/page", server.url);
    let started = service.start(vec![Request {
        link: page.clone(),
        headers: vec![
            ("Cookie".into(), "sid=hunter2".into()),
            ("Authorization".into(), "Bearer topsecret".into()),
        ],
        purpose: Purpose::User,
        ..Request::default()
    }]);
    assert_eq!(started.page_url.as_deref(), Some(page.as_str()));
    let done = wait_finished(&service, &started.id).await;
    assert_eq!(done.page_url.as_deref(), Some(page.as_str()));
    let text = serde_json::to_string(&done).unwrap();
    assert!(
        !text.contains("hunter2") && !text.contains("topsecret"),
        "{text}"
    );
    assert!(!text.to_lowercase().contains("cookie"), "{text}");
}

#[tokio::test]
async fn test_page_url_drops_user_info_and_fragment_xdwl_531() {
    let service = make_resolutions(System::Linux, Arch::X64);
    let started = service.start(vec![Request {
        link: "http://user:pw@127.0.0.1:1/page?x=1#top".into(),
        ..Request::default()
    }]);
    assert_eq!(
        started.page_url.as_deref(),
        Some("http://127.0.0.1:1/page?x=1")
    );
}

#[tokio::test]
async fn test_context_gives_stored_headers_only_to_the_page_origin_xdwl_531() {
    let service = make_resolutions(System::Linux, Arch::X64);
    let started = service.start(vec![Request {
        link: "http://127.0.0.1:1/page".into(),
        headers: vec![
            ("Cookie".into(), "sid=1".into()),
            ("Authorization".into(), "Bearer t".into()),
            ("Proxy-Authorization".into(), "Basic x".into()),
            ("X-Token".into(), "abc".into()),
        ],
        ..Request::default()
    }]);
    let context = service.context(&started.id).expect("kept");
    assert_eq!(context.page_url.as_deref(), Some("http://127.0.0.1:1/page"));
    let page = ("Referer".to_owned(), "http://127.0.0.1:1/page".to_owned());
    assert_eq!(context.headers_for("http://127.0.0.1:1/f.bin").len(), 5);
    let token = ("X-Token".to_owned(), "abc".to_owned());
    let other = context.headers_for("http://127.0.0.1:2/f.bin");
    assert_eq!(other, vec![token.clone(), page.clone()]);
    let bad = context.headers_for("not a link");
    assert_eq!(bad, vec![token, page]);
    assert!(service.context("res_missing").is_none());
}

#[tokio::test]
async fn test_a_finished_resolution_keeps_its_context_xdwl_531() {
    let mut replies = HashMap::new();
    replies.insert("/page".into(), MockReply::html(r#"<a href="/a.bin">a</a>"#));
    let server = PageServer::start(replies, Duration::ZERO).await;
    let service = make_resolutions(System::Linux, Arch::X64);
    let started = service.start(vec![Request {
        link: format!("{}/page", server.url),
        headers: vec![("Cookie".into(), "sid=1".into())],
        ..Request::default()
    }]);
    wait_finished(&service, &started.id).await;
    let context = service.context(&started.id).expect("kept");
    assert_eq!(
        context.headers_for(&format!("{}/a.bin", server.url)),
        vec![
            ("Cookie".to_owned(), "sid=1".to_owned()),
            ("Referer".to_owned(), format!("{}/page", server.url)),
        ]
    );
}

#[tokio::test]
async fn test_a_referer_of_the_request_is_not_replaced_and_no_page_means_no_referer_xdwl_531() {
    let service = make_resolutions(System::Linux, Arch::X64);
    let named = service.start(vec![Request {
        link: "http://127.0.0.1:1/page".into(),
        headers: vec![("referer".into(), "http://elsewhere.test/".into())],
        ..Request::default()
    }]);
    let kept = service.context(&named.id).unwrap();
    assert_eq!(
        kept.headers_for("http://127.0.0.1:1/f.bin"),
        vec![("referer".to_owned(), "http://elsewhere.test/".to_owned())]
    );
    let broken = service.start(vec![Request {
        link: "no page".into(),
        ..Request::default()
    }]);
    assert_eq!(broken.page_url, None);
    let none = service.context(&broken.id).unwrap();
    assert!(none.headers_for("http://127.0.0.1:1/f.bin").is_empty());
}

#[tokio::test]
async fn test_posted_html_is_read_with_the_page_as_base_and_the_page_is_not_fetched_xdwl_534() {
    let mut replies = HashMap::new();
    replies.insert("/docs/a.bin".into(), MockReply::sized(7));
    let server = PageServer::start(replies, Duration::ZERO).await;
    let service = make_resolutions(System::Linux, Arch::X64);
    let page = format!("{}/docs/page#part", server.url);
    let body = Bytes::from(
        json!({
            "links": [page],
            "html": r#"<title>Seen</title><a href="a.bin">a</a><a href="/b.bin">b</a>"#,
        })
        .to_string(),
    );
    let (status, _, Json(started)) = post(Extension(Arc::clone(&service)), body).await.unwrap();
    assert_eq!(status, StatusCode::ACCEPTED);
    let shown = format!("{}/docs/page", server.url);
    assert_eq!(started.page_url.as_deref(), Some(shown.as_str()));
    let done = wait_finished(&service, &started.id).await;
    assert_eq!(done.state, ResolutionState::Done);
    assert_eq!(done.title.as_deref(), Some("Seen"));
    let links: Vec<&str> = done.items.iter().map(|item| item.link.as_str()).collect();
    assert_eq!(
        links,
        vec![
            format!("{}/docs/a.bin", server.url),
            format!("{}/b.bin", server.url)
        ]
    );
    assert_eq!(done.items[0].size, Some(7));
    let paths: Vec<String> = server
        .seen_headers
        .lock()
        .await
        .iter()
        .map(|(path, _)| path.clone())
        .collect();
    assert!(
        !paths.iter().any(|path| path.starts_with("/docs/page")),
        "{paths:?}"
    );
}

#[tokio::test]
async fn test_posted_html_at_the_limit_is_taken_and_one_byte_more_is_refused_xdwl_534() {
    let service = make_resolutions(System::Linux, Arch::X64);
    let page = "http://127.0.0.1:1/page";
    let at_limit = json!({ "links": [page], "html": "a".repeat(MAX_HTML_BYTES) });
    assert!(
        post(
            Extension(Arc::clone(&service)),
            Bytes::from(at_limit.to_string())
        )
        .await
        .is_ok()
    );
    let over = json!({ "links": [page], "html": "a".repeat(MAX_HTML_BYTES + 1) });
    let refused = post(
        Extension(Arc::clone(&service)),
        Bytes::from(over.to_string()),
    )
    .await
    .expect_err("too large");
    assert_eq!(refused.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(refused.code, "html.too_large");
}

#[tokio::test]
async fn test_html_needs_one_page_link_xdwl_534() {
    let service = make_resolutions(System::Linux, Arch::X64);
    for links in [
        json!([]),
        json!(["http://127.0.0.1:1/a", "http://127.0.0.1:1/b"]),
    ] {
        let body = json!({ "links": links, "html": "<a href=\"/x\">x</a>" });
        let refused = post(
            Extension(Arc::clone(&service)),
            Bytes::from(body.to_string()),
        )
        .await
        .expect_err("one link");
        assert_eq!(refused.code, "link.invalid");
    }
}

#[tokio::test]
async fn test_html_with_a_link_that_is_not_an_address_is_refused_xdwl_534() {
    let service = make_resolutions(System::Linux, Arch::X64);
    let body = json!({ "links": ["no page"], "html": "<a href=\"/x\">x</a>" });
    let refused = post(
        Extension(Arc::clone(&service)),
        Bytes::from(body.to_string()),
    )
    .await
    .expect_err("bad link");
    assert_eq!(refused.code, "link.invalid");
}

async fn start_streaming_server(
    content_type: &'static str,
    body: Vec<u8>,
) -> (String, JoinHandle<()>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let body = Arc::new(body);
    let task = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let body = Arc::clone(&body);
            tokio::spawn(async move {
                let Ok(head) = read_http_head(&mut stream).await else {
                    return;
                };
                let (method, _, _) = parse_request(&head);
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nConnection: close\r\n\r\n"
                );
                let _ = stream.write_all(reply.as_bytes()).await;
                if method != "HEAD" {
                    for chunk in body.chunks(64 * 1024) {
                        if stream.write_all(chunk).await.is_err() {
                            break;
                        }
                    }
                }
                let _ = stream.shutdown().await;
            });
        }
    });
    (format!("http://127.0.0.1:{port}"), task)
}

#[tokio::test]
async fn preview_returns_resolved_image_same_origin_ac1() {
    let png = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 1, 2, 3];
    let mut replies = HashMap::new();
    replies.insert(
        "/gallery".into(),
        MockReply::html(r#"<img src="/pic.png" alt="cat">"#),
    );
    replies.insert(
        "/pic.png".into(),
        MockReply {
            status: 200,
            headers: vec![("Content-Type".into(), "image/png; charset=binary".into())],
            body: png.clone(),
        },
    );
    let server = PageServer::start(replies, Duration::ZERO).await;
    let service = make_resolutions(System::Linux, Arch::X64);
    let page = format!("{}/gallery", server.url);
    let body = Bytes::from(
        json!({
            "links": [page],
            "headers": [{ "name": "Cookie", "value": "sid=abc" }]
        })
        .to_string(),
    );
    let (_, _, Json(started)) = post(Extension(Arc::clone(&service)), body).await.unwrap();
    let done = wait_finished(&service, &started.id).await;
    assert_eq!(done.items.len(), 1);
    assert_eq!(done.items[0].kind, ItemKind::Image);

    let response = preview(
        Extension(Arc::clone(&service)),
        AxumPath((started.id.clone(), "0".into())),
    )
    .await
    .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("image/png")
    );
    assert_eq!(
        response
            .headers()
            .get(X_CONTENT_TYPE_OPTIONS)
            .and_then(|v| v.to_str().ok()),
        Some("nosniff")
    );
    assert_eq!(
        response
            .headers()
            .get(CONTENT_SECURITY_POLICY)
            .and_then(|v| v.to_str().ok()),
        Some("default-src 'none'; sandbox")
    );
    assert_eq!(
        response
            .headers()
            .get(CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("private, max-age=300")
    );
    let received = response.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(received.as_ref(), png.as_slice());

    let seen = server.seen_headers.lock().await;
    assert!(seen.iter().any(|(path, hdrs)| {
        path == "/pic.png"
            && hdrs.iter().any(|(k, v)| k == "cookie" && v == "sid=abc")
            && hdrs
                .iter()
                .any(|(k, v)| k == "referer" && v == &format!("{}/gallery", server.url))
    }));
}

#[tokio::test]
async fn preview_refuses_unknown_resolution_id_and_index_ac2() {
    let mut replies = HashMap::new();
    replies.insert("/pic.png".into(), MockReply::file("image/png", 4));
    let server = PageServer::start(replies, Duration::ZERO).await;
    let service = make_resolutions(System::Linux, Arch::X64);

    let missing_res = preview(
        Extension(Arc::clone(&service)),
        AxumPath(("res_missing".into(), "0".into())),
    )
    .await
    .unwrap_err();
    assert_eq!(missing_res.status, StatusCode::NOT_FOUND);
    assert_eq!(&*missing_res.code, "resolution.missing");

    let body = Bytes::from(
        json!({
            "links": [format!("{}/page", server.url)],
            "html": r#"<img src="/pic.png">"#,
        })
        .to_string(),
    );
    let (_, _, Json(started)) = post(Extension(Arc::clone(&service)), body).await.unwrap();
    wait_finished(&service, &started.id).await;

    for bad_index in ["1", "99", "not-a-number"] {
        let missing_entry = preview(
            Extension(Arc::clone(&service)),
            AxumPath((started.id.clone(), bad_index.into())),
        )
        .await
        .unwrap_err();
        assert_eq!(missing_entry.status, StatusCode::NOT_FOUND, "{bad_index}");
        assert_eq!(
            &*missing_entry.code, "resolution.entry_missing",
            "{bad_index}"
        );
    }
}

#[tokio::test]
async fn preview_refuses_non_image_entry_and_non_image_response_ac2() {
    let mut replies = HashMap::new();
    replies.insert(
        "/archive.zip".into(),
        MockReply::file("application/zip", 10),
    );
    replies.insert(
        "/disguised.png".into(),
        MockReply::html("<html><body>not an image</body></html>"),
    );
    replies.insert(
        "/script.svg".into(),
        MockReply {
            status: 200,
            headers: vec![("Content-Type".into(), "image/svg+xml".into())],
            body: b"<svg><script>alert(1)</script></svg>".to_vec(),
        },
    );
    let server = PageServer::start(replies, Duration::ZERO).await;
    let service = make_resolutions(System::Linux, Arch::X64);
    let body = Bytes::from(
        json!({
            "links": [format!("{}/page", server.url)],
            "html": r#"<a href="/archive.zip">zip</a><img src="/disguised.png"><img src="/script.svg">"#,
        })
        .to_string(),
    );
    let (_, _, Json(started)) = post(Extension(Arc::clone(&service)), body).await.unwrap();
    wait_finished(&service, &started.id).await;
    server.seen_headers.lock().await.clear();

    let non_image = preview(
        Extension(Arc::clone(&service)),
        AxumPath((started.id.clone(), "0".into())),
    )
    .await
    .unwrap_err();
    assert_eq!(non_image.status, StatusCode::CONFLICT);
    assert_eq!(&*non_image.code, "resolution.not_image");
    assert!(
        server.seen_headers.lock().await.is_empty(),
        "non-image entry must not trigger an upstream fetch"
    );

    let html_response = preview(
        Extension(Arc::clone(&service)),
        AxumPath((started.id.clone(), "1".into())),
    )
    .await
    .unwrap_err();
    assert_eq!(html_response.status, StatusCode::CONFLICT);
    assert_eq!(&*html_response.code, "resolution.not_image");

    let svg_response = preview(
        Extension(Arc::clone(&service)),
        AxumPath((started.id.clone(), "2".into())),
    )
    .await
    .unwrap_err();
    assert_eq!(svg_response.status, StatusCode::CONFLICT);
    assert_eq!(&*svg_response.code, "resolution.not_image");
}

#[tokio::test]
async fn preview_enforces_size_limit_for_header_and_stream_ac2() {
    let at_limit = vec![0xab; MAX_PREVIEW_BYTES];
    let over_limit = vec![0xcd; MAX_PREVIEW_BYTES + 1];
    let mut replies = HashMap::new();
    replies.insert(
        "/exact.png".into(),
        MockReply {
            status: 200,
            headers: vec![("Content-Type".into(), "image/png".into())],
            body: at_limit.clone(),
        },
    );
    replies.insert(
        "/huge-header.png".into(),
        MockReply {
            status: 200,
            headers: vec![
                ("Content-Type".into(), "image/png".into()),
                ("Content-Length".into(), (MAX_PREVIEW_BYTES + 1).to_string()),
            ],
            body: Vec::new(),
        },
    );
    let server = PageServer::start(replies, Duration::ZERO).await;
    let service = make_resolutions(System::Linux, Arch::X64);
    let body = Bytes::from(
        json!({
            "links": [format!("{}/page", server.url)],
            "html": r#"<img src="/exact.png"><img src="/huge-header.png">"#,
        })
        .to_string(),
    );
    let (_, _, Json(started)) = post(Extension(Arc::clone(&service)), body).await.unwrap();
    wait_finished(&service, &started.id).await;

    let ok = preview(
        Extension(Arc::clone(&service)),
        AxumPath((started.id.clone(), "0".into())),
    )
    .await
    .unwrap();
    assert_eq!(ok.status(), StatusCode::OK);
    let got = ok.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(got.len(), MAX_PREVIEW_BYTES);

    let header_refused = preview(
        Extension(Arc::clone(&service)),
        AxumPath((started.id.clone(), "1".into())),
    )
    .await
    .unwrap_err();
    assert_eq!(header_refused.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(&*header_refused.code, "preview.too_large");

    let (stream_url, stream_task) = start_streaming_server("image/jpeg", over_limit).await;
    let stream_body = Bytes::from(
        json!({
            "links": [format!("{stream_url}/page")],
            "html": r#"<img src="/stream.jpg">"#,
        })
        .to_string(),
    );
    let (_, _, Json(stream_started)) = post(Extension(Arc::clone(&service)), stream_body)
        .await
        .unwrap();
    wait_finished(&service, &stream_started.id).await;

    let stream_refused = preview(
        Extension(Arc::clone(&service)),
        AxumPath((stream_started.id, "0".into())),
    )
    .await
    .unwrap_err();
    assert_eq!(stream_refused.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(&*stream_refused.code, "preview.too_large");
    stream_task.abort();
}

#[tokio::test]
async fn preview_blocks_cross_origin_private_address_and_redirects_ac2() {
    let mut secret_replies = HashMap::new();
    secret_replies.insert(
        "/secret.png".into(),
        MockReply {
            status: 200,
            headers: vec![("Content-Type".into(), "image/png".into())],
            body: vec![1, 2, 3],
        },
    );
    let secret = PageServer::start(secret_replies, Duration::ZERO).await;

    let mut page_replies = HashMap::new();
    page_replies.insert(
        "/jump.png".into(),
        MockReply::redirect(format!("{}/secret.png", secret.url)),
    );
    let page_server = PageServer::start(page_replies, Duration::ZERO).await;
    let service = make_resolutions(System::Linux, Arch::X64);
    let body = Bytes::from(
        json!({
            "links": [format!("{}/page", page_server.url)],
            "html": format!(r#"<img src="{}/secret.png"><img src="/jump.png">"#, secret.url),
        })
        .to_string(),
    );
    let (_, _, Json(started)) = post(Extension(Arc::clone(&service)), body).await.unwrap();
    wait_finished(&service, &started.id).await;

    for idx in ["0", "1"] {
        let refused = preview(
            Extension(Arc::clone(&service)),
            AxumPath((started.id.clone(), idx.into())),
        )
        .await
        .unwrap_err();
        assert_eq!(refused.status, StatusCode::BAD_GATEWAY, "{idx}");
        assert_eq!(&*refused.code, "network.private_address", "{idx}");
    }
    assert!(secret.seen_headers.lock().await.is_empty());
}

#[tokio::test]
async fn preview_uses_resolution_proxy_and_reports_upstream_failures() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let proxy_port = listener.local_addr().unwrap().port();
    let proxied_requests = Arc::new(Mutex::new(Vec::<String>::new()));
    let proxy_task = tokio::spawn({
        let proxied_requests = Arc::clone(&proxied_requests);
        async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let proxied_requests = Arc::clone(&proxied_requests);
                tokio::spawn(async move {
                    let Ok(head) = read_http_head(&mut stream).await else {
                        return;
                    };
                    let (method, target, _) = parse_request(&head);
                    proxied_requests.lock().await.push(target.clone());
                    let reply = if target.ends_with("/missing.png") {
                        MockReply::status(404)
                    } else {
                        MockReply {
                            status: 200,
                            headers: vec![("Content-Type".into(), "image/webp".into())],
                            body: b"RIFFWEBP".to_vec(),
                        }
                    };
                    let _ = write_http_reply(&mut stream, &method, &reply).await;
                });
            }
        }
    });

    let service = make_resolutions(System::Linux, Arch::X64);
    let mut req = Request {
        link: "http://gallery.example/page".into(),
        purpose: Purpose::User,
        ..Request::default()
    };
    req.options.insert(
        xd_net_kit::PROXY_OPTION.to_owned(),
        json!({ "type": "http", "host": "127.0.0.1", "port": proxy_port }),
    );
    let req = xd_feature_capture::app::resolve::with_html(
        req,
        r#"<img src="/proxied.webp"><img src="/missing.png">"#,
    );
    let started = service.start(vec![req]);
    wait_finished(&service, &started.id).await;

    let ok = preview(
        Extension(Arc::clone(&service)),
        AxumPath((started.id.clone(), "0".into())),
    )
    .await
    .unwrap();
    assert_eq!(ok.status(), StatusCode::OK);
    assert_eq!(
        ok.headers().get(CONTENT_TYPE).and_then(|v| v.to_str().ok()),
        Some("image/webp")
    );
    let body = ok.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(body.as_ref(), b"RIFFWEBP");

    let missing_upstream = preview(
        Extension(Arc::clone(&service)),
        AxumPath((started.id, "1".into())),
    )
    .await
    .unwrap_err();
    assert_eq!(missing_upstream.status, StatusCode::BAD_GATEWAY);
    assert_eq!(&*missing_upstream.code, "source.missing");

    let seen = proxied_requests.lock().await;
    assert!(
        seen.iter()
            .any(|target| target == "http://gallery.example/proxied.webp"),
        "{seen:?}"
    );
    proxy_task.abort();
}

/// A resolver with the id `javascript` that finds one file, for the route tests.
struct ScriptedPage;

#[async_trait]
impl Resolver for ScriptedPage {
    fn id(&self) -> &str {
        "javascript"
    }

    fn fit(&self, req: &Request) -> Fit {
        if wants_javascript(req) {
            Fit::Exact
        } else {
            Fit::No
        }
    }

    async fn expand(&self, req: &Request, _lane: &dyn Lane) -> Result<Vec<Found>, SourceError> {
        let file = Request {
            link: format!("{}/built-by-script.zip", req.link.trim_end_matches('/')),
            ..Request::default()
        };
        Ok(vec![Found {
            request: file,
            name: "built-by-script.zip".into(),
            size: Some(5),
            kind: FoundKind::File,
        }])
    }
}

fn with_scripted_page() -> Arc<Resolutions> {
    Arc::new(Resolutions::new(
        vec![Arc::new(PageResolver), Arc::new(ScriptedPage)],
        Arc::new(LocalLane),
    ))
}

#[test]
fn test_has_tells_whether_a_resolver_with_this_id_runs_xdwl_366() {
    assert!(with_scripted_page().has("javascript"));
    assert!(with_scripted_page().has("page"));
    assert!(!make_resolutions(System::Linux, Arch::X64).has("javascript"));
    assert!(!with_scripted_page().has("nothing"));
}

#[test]
fn test_javascript_is_kept_in_the_options_next_to_the_page_xdwl_366() {
    let plain = Request::default();
    assert!(!wants_javascript(&plain));
    let asked = with_javascript(plain);
    assert_eq!(asked.options["javascript"], json!(true));
    assert!(wants_javascript(&asked));
    let mut off = Request::default();
    off.options.insert("javascript".into(), json!(false));
    assert!(!wants_javascript(&off));
}

#[tokio::test]
async fn test_javascript_true_is_read_by_the_resolver_of_the_browser_xdwl_366() {
    let service = with_scripted_page();
    let body = json!({ "links": ["http://127.0.0.1:1/page"], "javascript": true });
    let (_, _, Json(started)) = post(
        Extension(Arc::clone(&service)),
        Bytes::from(body.to_string()),
    )
    .await
    .unwrap();
    let done = wait_finished(&service, &started.id).await;
    assert_eq!(done.state, ResolutionState::Done);
    assert_eq!(done.items.len(), 1);
    assert_eq!(done.items[0].name, "built-by-script.zip");
}

#[tokio::test]
async fn test_javascript_false_or_absent_is_the_static_scan_of_today_xdwl_366() {
    let page = "<a href=\"/static.zip\">s</a>";
    let service = with_scripted_page();
    for extra in [json!({}), json!({ "javascript": false })] {
        let mut body = json!({ "links": ["http://127.0.0.1:1/page"], "html": page });
        body.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let (_, _, Json(started)) = post(
            Extension(Arc::clone(&service)),
            Bytes::from(body.to_string()),
        )
        .await
        .unwrap();
        let done = wait_finished(&service, &started.id).await;
        assert_eq!(done.items.len(), 1);
        assert_ne!(done.items[0].name, "built-by-script.zip");
    }
}

#[tokio::test]
async fn test_javascript_with_html_is_link_invalid_on_the_field_javascript_xdwl_366() {
    let service = with_scripted_page();
    let body = json!({ "links": ["http://127.0.0.1:1/page"], "html": "<a href=\"/x\">x</a>", "javascript": true });
    let refused = post(Extension(service), Bytes::from(body.to_string()))
        .await
        .expect_err("a page that the browser has is not run again");
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(refused.code, "link.invalid");
    assert_eq!(refused.values["field"], "javascript");
}

#[tokio::test]
async fn test_javascript_without_a_browser_is_409_crawl_browser_missing_at_once_xdwl_366() {
    let service = make_resolutions(System::Linux, Arch::X64);
    let body = json!({ "links": ["http://127.0.0.1:1/page"], "javascript": true });
    let refused = post(Extension(service), Bytes::from(body.to_string()))
        .await
        .expect_err("no resolver with the id javascript");
    assert_eq!(refused.status, StatusCode::CONFLICT);
    assert_eq!(refused.code, "crawl.browser_missing");
    // javascript false needs no browser.
    let service = make_resolutions(System::Linux, Arch::X64);
    let body = json!({ "links": ["http://127.0.0.1:1/page"], "javascript": false });
    assert!(
        post(Extension(service), Bytes::from(body.to_string()))
            .await
            .is_ok()
    );
}
