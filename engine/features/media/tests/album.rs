//! Integration and unit tests for XDWL-348 (profiles and image albums).
//!
//! No test touches the external network: every HTTP exchange runs against a local loopback server
//! inside the test process via [`xd_test_kit::TcpLane`] / [`xd_test_kit::ShapedLane`].

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex;
use tokio::task::JoinHandle;
use url::Url;
use xd_core::source::{Fit, FoundKind, Purpose, Request, Resolver, SourceError};
use xd_feature_media::app::album::{
    Album, MAX_PAGE_BYTES, MAX_PAGES, MAX_PICTURES, PAGE_DELAY, PAGE_TIMEOUT, next_page,
};
use xd_net_kit::PROXY_OPTION;
use xd_test_kit::{Shape, ShapedLane, TcpLane};

#[derive(Clone)]
struct StubPage {
    code: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    declared_len: Option<usize>,
    raw_response: Option<Vec<u8>>,
}

impl StubPage {
    fn html(markup: impl Into<String>) -> Self {
        Self {
            code: 200,
            headers: vec![("Content-Type".into(), "text/html; charset=utf-8".into())],
            body: markup.into().into_bytes(),
            declared_len: None,
            raw_response: None,
        }
    }

    fn code(code: u16) -> Self {
        Self {
            code,
            headers: Vec::new(),
            body: Vec::new(),
            declared_len: None,
            raw_response: None,
        }
    }

    fn with_header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    fn redirect(code: u16, to: impl Into<String>) -> Self {
        Self {
            code,
            headers: vec![("Location".into(), to.into())],
            body: Vec::new(),
            declared_len: None,
            raw_response: None,
        }
    }

    fn truncated_body(body: Vec<u8>, advertised_len: usize) -> Self {
        Self {
            code: 200,
            headers: vec![("Content-Type".into(), "text/html".into())],
            body,
            declared_len: Some(advertised_len),
            raw_response: None,
        }
    }

    fn raw(wire: Vec<u8>) -> Self {
        Self {
            code: 200,
            headers: Vec::new(),
            body: Vec::new(),
            declared_len: None,
            raw_response: Some(wire),
        }
    }
}

struct RecordedCall {
    path: String,
    headers: Vec<(String, String)>,
}

struct LocalAlbumServer {
    origin: String,
    calls: Arc<Mutex<Vec<RecordedCall>>>,
    handle: JoinHandle<()>,
}

impl LocalAlbumServer {
    async fn spawn(routes: HashMap<String, StubPage>) -> Self {
        let socket = TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind loopback");
        let port = socket.local_addr().expect("local addr").port();
        let table = Arc::new(routes);
        let calls = Arc::new(Mutex::new(Vec::new()));
        let handle = tokio::spawn(serve_loop(socket, table, Arc::clone(&calls)));
        Self {
            origin: format!("http://127.0.0.1:{port}"),
            calls,
            handle,
        }
    }

    async fn recorded_paths(&self) -> Vec<String> {
        self.calls
            .lock()
            .await
            .iter()
            .map(|c| c.path.clone())
            .collect()
    }
}

impl Drop for LocalAlbumServer {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

async fn serve_loop(
    socket: TcpListener,
    table: Arc<HashMap<String, StubPage>>,
    calls: Arc<Mutex<Vec<RecordedCall>>>,
) {
    while let Ok((conn, _)) = socket.accept().await {
        let table = Arc::clone(&table);
        let calls = Arc::clone(&calls);
        tokio::spawn(async move {
            let _ = handle_conn(conn, table, calls).await;
        });
    }
}

async fn handle_conn(
    mut conn: TcpStream,
    table: Arc<HashMap<String, StubPage>>,
    calls: Arc<Mutex<Vec<RecordedCall>>>,
) -> std::io::Result<()> {
    let mut raw = Vec::new();
    let mut chunk = [0_u8; 512];
    while !raw.windows(4).any(|w| w == b"\r\n\r\n") {
        let read = conn.read(&mut chunk).await?;
        if read == 0 {
            return Ok(());
        }
        raw.extend_from_slice(&chunk[..read]);
    }
    let text = String::from_utf8_lossy(&raw);
    let mut rows = text.split("\r\n");
    let target = rows
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap_or("/")
        .to_owned();
    let headers: Vec<(String, String)> = rows
        .filter_map(|row| row.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_owned()))
        .collect();
    calls.lock().await.push(RecordedCall {
        path: target.clone(),
        headers,
    });
    let reply = table
        .get(&target)
        .cloned()
        .unwrap_or_else(|| StubPage::code(404));
    if let Some(wire) = reply.raw_response {
        conn.write_all(&wire).await?;
        return conn.shutdown().await;
    }
    let content_len = reply.declared_len.unwrap_or(reply.body.len());
    let mut head = format!("HTTP/1.1 {} Test\r\n", reply.code);
    for (k, v) in &reply.headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str(&format!(
        "Content-Length: {content_len}\r\nConnection: close\r\n\r\n"
    ));
    conn.write_all(head.as_bytes()).await?;
    conn.write_all(&reply.body).await?;
    conn.shutdown().await
}

fn user_req(link: impl Into<String>) -> Request {
    Request {
        link: link.into(),
        purpose: Purpose::User,
        ..Request::default()
    }
}

fn fast_album() -> Album {
    Album::new().with_page_delay(Duration::ZERO)
}

fn build_gallery_page(images: &[String], next: Option<&str>) -> String {
    let mut out = String::from("<!doctype html><html><head><title>Album</title>");
    if let Some(next_href) = next {
        out.push_str(&format!(r#"<link rel="next" href="{next_href}">"#));
    }
    out.push_str("</head><body>");
    for src in images {
        out.push_str(&format!(r#"<img src="{src}">"#));
    }
    out.push_str("</body></html>");
    out
}

#[tokio::test]
async fn test_album_three_pages_sixty_pictures_two_duplicates_ac1() {
    // 3 pages x 20 pictures = 60 pictures total.
    // Page 2 repeats img_05 from page 1; page 3 repeats img_25 from page 2 -> 58 unique in order.
    let page1_imgs: Vec<String> = (1..=20).map(|i| format!("/img/p_{i:02}.jpg")).collect();
    let mut page2_imgs: Vec<String> = (21..=39).map(|i| format!("/img/p_{i:02}.jpg")).collect();
    page2_imgs.insert(3, "/img/p_05.jpg".into());
    let mut page3_imgs: Vec<String> = (40..=58).map(|i| format!("/img/p_{i:02}.jpg")).collect();
    page3_imgs.insert(10, "/img/p_25.jpg".into());

    assert_eq!(page1_imgs.len() + page2_imgs.len() + page3_imgs.len(), 60);

    let mut routes = HashMap::new();
    routes.insert(
        "/album/1".into(),
        StubPage::html(build_gallery_page(&page1_imgs, Some("/album/2"))),
    );
    routes.insert(
        "/album/2".into(),
        StubPage::html(build_gallery_page(&page2_imgs, Some("3"))),
    );
    routes.insert(
        "/album/3".into(),
        StubPage::html(build_gallery_page(&page3_imgs, None)),
    );

    let server = LocalAlbumServer::spawn(routes).await;
    let found = fast_album()
        .expand(&user_req(format!("{}/album/1", server.origin)), &TcpLane)
        .await
        .expect("three-page album must resolve");

    assert_eq!(found.len(), 58);
    let expected_links: Vec<String> = (1..=58)
        .map(|i| format!("{}/img/p_{i:02}.jpg", server.origin))
        .collect();
    let actual_links: Vec<String> = found.iter().map(|f| f.request.link.clone()).collect();
    assert_eq!(actual_links, expected_links);

    for (idx, item) in found.iter().enumerate() {
        let num = idx + 1;
        assert_eq!(item.kind, FoundKind::Image);
        assert_eq!(item.size, None);
        assert_eq!(item.name, format!("p_{num:02}.jpg"));
        assert_eq!(item.request.purpose, Purpose::Page);
    }
    assert_eq!(
        found[4].request.page.as_deref(),
        Some(format!("{}/album/1", server.origin).as_str())
    );
    assert_eq!(
        found[24].request.page.as_deref(),
        Some(format!("{}/album/2", server.origin).as_str())
    );
    assert_eq!(
        server.recorded_paths().await,
        vec!["/album/1", "/album/2", "/album/3"]
    );
}

#[tokio::test]
async fn test_album_private_profile_403_returns_media_sign_in_ac2() {
    let mut routes = HashMap::new();
    routes.insert("/u/private".into(), StubPage::code(403));
    routes.insert("/u/unauth".into(), StubPage::code(401));
    routes.insert(
        "/u/partial".into(),
        StubPage::html(build_gallery_page(
            &["/img/open.jpg".into()],
            Some("/u/private"),
        )),
    );
    let server = LocalAlbumServer::spawn(routes).await;

    for path in ["/u/private", "/u/unauth", "/u/partial"] {
        let err = fast_album()
            .expand(&user_req(format!("{}{path}", server.origin)), &TcpLane)
            .await
            .expect_err("private profile must fail");
        match err {
            SourceError::Permanent(failure) => assert_eq!(failure.code, "media.sign_in"),
            other => panic!("expected media.sign_in for {path}, got {other:?}"),
        }
    }
}

#[test]
fn test_album_resolver_identity_and_defaults() {
    let album = Album::default();
    assert_eq!(album.id(), "album");
    assert_eq!(MAX_PAGES, 200);
    assert_eq!(MAX_PICTURES, 10_000);
    assert_eq!(PAGE_DELAY, Duration::from_secs(1));
    assert_eq!(MAX_PAGE_BYTES, 5_000_000);
    assert_eq!(PAGE_TIMEOUT, Duration::from_secs(30));
}

#[test]
fn test_album_resolver_fit() {
    let album = Album::new();
    for (link, expected) in [
        ("https://example.com/album/1", Fit::Generic),
        ("http://example.com/profile", Fit::Generic),
        ("ftp://example.com/a", Fit::No),
        ("not-a-url", Fit::No),
    ] {
        assert_eq!(album.fit(&user_req(link)), expected, "link={link}");
    }
}

#[test]
fn test_next_page_rel_next_resolution_and_edge_cases() {
    let base = Url::parse("https://photos.example/gallery/p1.html").expect("base");

    // Relative <a rel="next">
    assert_eq!(
        next_page(r#"<a rel="next" href="p2.html">Next</a>"#, &base).as_deref(),
        Some("https://photos.example/gallery/p2.html")
    );

    // <link rel="next"> in <head> with query string and fragment stripped
    assert_eq!(
        next_page(
            r#"<html><head><link rel="next" href="?page=2#top"></head></html>"#,
            &base
        )
        .as_deref(),
        Some("https://photos.example/gallery/p1.html?page=2")
    );

    // Multi-token, case-insensitive rel="nofollow NEXT"
    assert_eq!(
        next_page(r#"<a rel="nofollow NEXT" href="/gallery/p3">Go</a>"#, &base).as_deref(),
        Some("https://photos.example/gallery/p3")
    );

    // <base href="..."> honored for relative rel="next"
    assert_eq!(
        next_page(
            r#"<base href="https://cdn.example/sets/"><a rel="next" href="2.html">2</a>"#,
            &base
        )
        .as_deref(),
        Some("https://cdn.example/sets/2.html")
    );

    // Non-http <base> ignored
    assert_eq!(
        next_page(
            r#"<base href="javascript:void(0)"><a rel="next" href="p2.html">2</a>"#,
            &base
        )
        .as_deref(),
        Some("https://photos.example/gallery/p2.html")
    );

    // Skips invalid/empty/fragment/non-http rel="next" and picks the next valid one
    let skip_html = r##"
        <a rel="next" href="">empty</a>
        <a rel="next" href="#section">frag</a>
        <a rel="next" href="javascript:next()">js</a>
        <a rel="next" href="mailto:test@example.com">mail</a>
        <a rel="next" href="valid.html">ok</a>
    "##;
    assert_eq!(
        next_page(skip_html, &base).as_deref(),
        Some("https://photos.example/gallery/valid.html")
    );

    // No rel="next" returns None (including substrings like "nextpage" or "prev")
    assert_eq!(
        next_page(
            r#"<a rel="prev" href="p0.html">Prev</a><a rel="nextpage" href="p2.html">Other</a>"#,
            &base
        ),
        None
    );
}

#[tokio::test]
async fn test_album_enforces_page_and_picture_limits() {
    let mut routes = HashMap::new();
    for page in 1..=5 {
        let pics: Vec<String> = (1..=4).map(|i| format!("/p{page}_{i}.jpg")).collect();
        let next = (page < 5).then(|| format!("/set/{}", page + 1));
        routes.insert(
            format!("/set/{page}"),
            StubPage::html(build_gallery_page(&pics, next.as_deref())),
        );
    }
    let server = LocalAlbumServer::spawn(routes).await;

    // Max 2 pages -> 8 pictures, only 2 pages fetched.
    let by_pages = fast_album()
        .with_limits(2, 100)
        .expand(&user_req(format!("{}/set/1", server.origin)), &TcpLane)
        .await
        .expect("page limit");
    assert_eq!(by_pages.len(), 8);
    assert_eq!(server.recorded_paths().await, vec!["/set/1", "/set/2"]);

    // Max 6 pictures -> stops mid-page-2, never fetches page 3.
    server.calls.lock().await.clear();
    let by_pics = fast_album()
        .with_limits(10, 6)
        .expand(&user_req(format!("{}/set/1", server.origin)), &TcpLane)
        .await
        .expect("picture limit");
    assert_eq!(by_pics.len(), 6);
    assert_eq!(server.recorded_paths().await, vec!["/set/1", "/set/2"]);

    // Exact boundary: 4 pictures on page 1 with limit 4 stops after page 1.
    server.calls.lock().await.clear();
    let exact = fast_album()
        .with_limits(10, 4)
        .expand(&user_req(format!("{}/set/1", server.origin)), &TcpLane)
        .await
        .expect("exact picture limit");
    assert_eq!(exact.len(), 4);
    assert_eq!(server.recorded_paths().await, vec!["/set/1"]);

    // Zero limits fetch nothing.
    server.calls.lock().await.clear();
    let zero_pages = fast_album()
        .with_limits(0, 10)
        .expand(&user_req(format!("{}/set/1", server.origin)), &TcpLane)
        .await
        .expect("zero page limit");
    assert!(zero_pages.is_empty());
    let zero_pics = fast_album()
        .with_limits(10, 0)
        .expand(&user_req(format!("{}/set/1", server.origin)), &TcpLane)
        .await
        .expect("zero picture limit");
    assert!(zero_pics.is_empty());
    assert!(server.recorded_paths().await.is_empty());
}

#[tokio::test]
async fn test_album_loop_guard_stops_cycles_and_redirect_cycles() {
    let mut routes = HashMap::new();
    routes.insert(
        "/loop/1".into(),
        StubPage::html(build_gallery_page(&["/a.jpg".into()], Some("/loop/2"))),
    );
    routes.insert(
        "/loop/2".into(),
        StubPage::html(build_gallery_page(&["/b.jpg".into()], Some("/loop/1#top"))),
    );
    routes.insert("/entry".into(), StubPage::redirect(302, "/canonical"));
    routes.insert(
        "/canonical".into(),
        StubPage::html(build_gallery_page(&["/c.jpg".into()], Some("/entry"))),
    );
    routes.insert(
        "/self".into(),
        StubPage::html(build_gallery_page(&["/s.jpg".into()], Some("/self"))),
    );
    let server = LocalAlbumServer::spawn(routes).await;

    // 2-page cycle stops without sleeping on loop termination.
    let started = Instant::now();
    let cycled = fast_album()
        .expand(&user_req(format!("{}/loop/1", server.origin)), &TcpLane)
        .await
        .expect("cycle must terminate");
    assert_eq!(cycled.len(), 2);
    assert_eq!(server.recorded_paths().await, vec!["/loop/1", "/loop/2"]);
    assert!(started.elapsed() < Duration::from_secs(2));

    // Redirect from /entry -> /canonical whose rel="next" points back to /entry stops immediately.
    server.calls.lock().await.clear();
    let redir_started = Instant::now();
    let redirected = Album::new()
        .with_page_delay(Duration::from_secs(10))
        .expand(&user_req(format!("{}/entry", server.origin)), &TcpLane)
        .await
        .expect("redirect cycle must terminate");
    assert_eq!(redirected.len(), 1);
    assert_eq!(server.recorded_paths().await, vec!["/entry", "/canonical"]);
    assert!(redir_started.elapsed() < Duration::from_secs(5));

    // Self-loop stops after 1 page without sleeping.
    server.calls.lock().await.clear();
    let self_started = Instant::now();
    let self_loop = Album::new()
        .with_page_delay(Duration::from_secs(10))
        .expand(&user_req(format!("{}/self", server.origin)), &TcpLane)
        .await
        .expect("self loop must terminate");
    assert_eq!(self_loop.len(), 1);
    assert_eq!(server.recorded_paths().await, vec!["/self"]);
    assert!(self_started.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
async fn test_album_relative_links_srcset_picture_anchors_and_names() {
    let html = r##"<!doctype html>
    <html>
      <head><base href="/media/"></head>
      <body>
        <img src="one.jpg">
        <img srcset="two.png 1x, ftp://example.com/skip.jpg 2x, sub/three.webp 2x, , ">
        <picture>
          <source srcset="four.avif 600w, one.jpg 300w">
          <source src="five.gif">
          <img src="six.jpeg#frag">
        </picture>
        <a href="full/seven.PNG?raw=1#v">Download full</a>
        <a href="/about.html">Not a picture</a>
        <a href="/folder/">Trailing slash</a>
        <a href="/noext">No extension</a>
        <img src="data:image/png;base64,AAAA">
        <img src="javascript:alert(1)">
        <img src="#ignored">
        <img src="">
        <img src="/photo" alt="  Sunset View  ">
        <img src="/" alt="   ">
      </body>
    </html>"##;

    let mut routes = HashMap::new();
    routes.insert("/gallery/index.html".into(), StubPage::html(html));
    let server = LocalAlbumServer::spawn(routes).await;

    let found = fast_album()
        .expand(
            &user_req(format!("{}/gallery/index.html", server.origin)),
            &TcpLane,
        )
        .await
        .expect("relative gallery");

    let summary: Vec<(&str, &str)> = found
        .iter()
        .map(|f| {
            (
                f.request
                    .link
                    .strip_prefix(&server.origin)
                    .expect("same origin"),
                f.name.as_str(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        vec![
            ("/media/one.jpg", "one.jpg"),
            ("/media/two.png", "two.png"),
            ("/media/sub/three.webp", "three.webp"),
            ("/media/four.avif", "four.avif"),
            ("/media/five.gif", "five.gif"),
            ("/media/six.jpeg", "six.jpeg"),
            ("/media/full/seven.PNG?raw=1", "seven.PNG"),
            ("/photo", "photo"),
            ("/", "image"),
        ]
    );
    // Test picture limit triggered mid-srcset as well.
    let capped = fast_album()
        .with_limits(5, 2)
        .expand(
            &user_req(format!("{}/gallery/index.html", server.origin)),
            &TcpLane,
        )
        .await
        .expect("mid-srcset cap");
    assert_eq!(capped.len(), 2);

    // Alt text fallback when URL path is "/" and alt is non-empty.
    let mut alt_routes = HashMap::new();
    alt_routes.insert(
        "/alt".into(),
        StubPage::html(r#"<img src="/" alt="  Hero Shot  ">"#),
    );
    let alt_server = LocalAlbumServer::spawn(alt_routes).await;
    let alt_found = fast_album()
        .expand(&user_req(format!("{}/alt", alt_server.origin)), &TcpLane)
        .await
        .expect("alt name");
    assert_eq!(alt_found.len(), 1);
    assert_eq!(alt_found[0].name, "Hero Shot");
}

#[tokio::test]
async fn test_album_redirects_headers_and_cross_origin_guards() {
    let mut other_routes = HashMap::new();
    other_routes.insert("/other".into(), StubPage::html(r#"<img src="/x.jpg">"#));
    let other_server = LocalAlbumServer::spawn(other_routes).await;

    let mut routes = HashMap::new();
    routes.insert("/moved".into(), StubPage::redirect(301, "/final/page"));
    routes.insert(
        "/final/page".into(),
        StubPage::html(r#"<img src="pic.jpg"><a rel="next" href="page2">"#),
    );
    routes.insert(
        "/final/page2".into(),
        StubPage::html(r#"<img src="pic2.jpg">"#),
    );
    // Redirect loop exceeding 10 hops
    for i in 0..=11 {
        routes.insert(
            format!("/hop/{i}"),
            StubPage::redirect(302, format!("/hop/{}", i + 1)),
        );
    }
    // Cross-origin redirect to other_server (different port -> Purpose::Page -> private_address)
    routes.insert(
        "/xorigin-redir".into(),
        StubPage::redirect(302, format!("{}/other", other_server.origin)),
    );
    // Cross-origin rel="next" to other_server -> private_address
    routes.insert(
        "/xorigin-next".into(),
        StubPage::html(format!(
            r#"<img src="/ok.jpg"><a rel="next" href="{}/other">next</a>"#,
            other_server.origin
        )),
    );

    let server = LocalAlbumServer::spawn(routes).await;

    // Redirect updates base URL for relative images and next links, and forwards safe headers.
    let mut req = user_req(format!("{}/moved", server.origin));
    req.headers = vec![
        ("Cookie".into(), "sid=abc".into()),
        ("X-Custom".into(), "yes".into()),
        ("Host".into(), "spoofed.example".into()),
        ("Bad Name".into(), "val".into()),
        ("X-BadVal".into(), "a\r\nb".into()),
    ];
    let found = fast_album()
        .expand(&req, &TcpLane)
        .await
        .expect("redirected album");
    assert_eq!(found.len(), 2);
    assert_eq!(
        found[0].request.link,
        format!("{}/final/pic.jpg", server.origin)
    );
    assert_eq!(
        found[1].request.link,
        format!("{}/final/pic2.jpg", server.origin)
    );

    let calls = server.calls.lock().await;
    assert!(calls.iter().all(|c| {
        c.headers
            .iter()
            .any(|(k, v)| k == "cookie" && v == "sid=abc")
            && c.headers.iter().any(|(k, v)| k == "x-custom" && v == "yes")
            && c.headers
                .iter()
                .any(|(k, v)| k == "accept-encoding" && v == "identity")
    }));
    drop(calls);

    // Too many redirects -> source.redirects
    let redir_err = fast_album()
        .expand(&user_req(format!("{}/hop/0", server.origin)), &TcpLane)
        .await
        .expect_err("redirect cap");
    match redir_err {
        SourceError::Permanent(f) => assert_eq!(f.code, "source.redirects"),
        other => panic!("expected source.redirects, got {other:?}"),
    }

    // Cross-origin redirect and rel="next" downgrade Purpose to Page and refuse private address.
    for path in ["/xorigin-redir", "/xorigin-next"] {
        let err = fast_album()
            .expand(&user_req(format!("{}{path}", server.origin)), &TcpLane)
            .await
            .expect_err("cross-origin private address must be refused");
        match err {
            SourceError::Permanent(f) => assert_eq!(f.code, "network.private_address"),
            other => panic!("expected network.private_address for {path}, got {other:?}"),
        }
    }
}

#[tokio::test]
async fn test_album_http_error_statuses_and_transport_failures() {
    let mut routes = HashMap::new();
    routes.insert("/missing".into(), StubPage::code(404));
    routes.insert("/gone".into(), StubPage::code(410));
    routes.insert(
        "/rate".into(),
        StubPage::code(429).with_header("Retry-After", "7"),
    );
    routes.insert("/busy".into(), StubPage::code(503));
    routes.insert("/boom".into(), StubPage::code(500));
    routes.insert(
        "/empty".into(),
        StubPage::html("<html><body>No pics</body></html>"),
    );
    routes.insert(
        "/huge".into(),
        StubPage::html(format!(
            r#"<img src="/first.jpg"><!--{}--><img src="/after.jpg">"#,
            "x".repeat(512)
        )),
    );
    routes.insert(
        "/cut".into(),
        StubPage::truncated_body(b"<html><img src=\"/a.jpg\">".to_vec(), 4096),
    );
    routes.insert(
        "/chunked".into(),
        StubPage::raw(
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n\
              16\r\n<img src=\"/chunk.jpg\">\r\n0\r\nX-Trailer: done\r\n\r\n"
                .to_vec(),
        ),
    );
    let server = LocalAlbumServer::spawn(routes).await;

    // 404 and 410 -> source.missing
    for path in ["/missing", "/gone"] {
        match fast_album()
            .expand(&user_req(format!("{}{path}", server.origin)), &TcpLane)
            .await
            .expect_err("missing")
        {
            SourceError::Permanent(f) => assert_eq!(f.code, "source.missing"),
            other => panic!("expected source.missing, got {other:?}"),
        }
    }

    // Both throttling statuses are ServerBusy; 429 also preserves Retry-After.
    match fast_album()
        .expand(&user_req(format!("{}/rate", server.origin)), &TcpLane)
        .await
        .expect_err("429")
    {
        SourceError::Transient {
            reason: xd_core::source::TransientReason::ServerBusy,
            retry_after_secs,
        } => assert_eq!(retry_after_secs, Some(7)),
        other => panic!("expected transient 429, got {other:?}"),
    }
    match fast_album()
        .expand(&user_req(format!("{}/busy", server.origin)), &TcpLane)
        .await
        .expect_err("503")
    {
        SourceError::Transient {
            reason: xd_core::source::TransientReason::ServerBusy,
            retry_after_secs,
        } => assert_eq!(retry_after_secs, None),
        other => panic!("expected transient 503, got {other:?}"),
    }

    // 500 -> source.refused with status
    match fast_album()
        .expand(&user_req(format!("{}/boom", server.origin)), &TcpLane)
        .await
        .expect_err("500")
    {
        SourceError::Permanent(f) => {
            assert_eq!(f.code, "source.refused");
            assert_eq!(f.values.get("status").map(String::as_str), Some("500"));
        }
        other => panic!("expected source.refused, got {other:?}"),
    }

    // Empty page -> Ok(vec![])
    let empty = fast_album()
        .expand(&user_req(format!("{}/empty", server.origin)), &TcpLane)
        .await
        .expect("empty page");
    assert!(empty.is_empty());

    // Body exceeding max_page_bytes is truncated safely.
    let truncated = fast_album()
        .with_max_page_bytes(64)
        .expand(&user_req(format!("{}/huge", server.origin)), &TcpLane)
        .await
        .expect("truncated huge page");
    assert_eq!(truncated.len(), 1);
    assert_eq!(truncated[0].name, "first.jpg");

    // Server closes connection before promised Content-Length -> source.interrupted.
    match fast_album()
        .expand(&user_req(format!("{}/cut", server.origin)), &TcpLane)
        .await
        .expect_err("cut body")
    {
        SourceError::Transient { .. } => {}
        other => panic!("expected transient interrupted error, got {other:?}"),
    }

    // Chunked body with HTTP trailer frame ignores trailer and collects image.
    let chunked = fast_album()
        .expand(&user_req(format!("{}/chunked", server.origin)), &TcpLane)
        .await
        .expect("chunked with trailer");
    assert_eq!(chunked.len(), 1);
    assert_eq!(chunked[0].name, "chunk.jpg");

    // Invalid URLs -> source.bad_link
    for bad in ["ftp://example.com/a", "not-a-url"] {
        match fast_album()
            .expand(&user_req(bad), &TcpLane)
            .await
            .expect_err("bad link")
        {
            SourceError::Permanent(f) => assert_eq!(f.code, "source.bad_link"),
            other => panic!("expected source.bad_link for {bad}, got {other:?}"),
        }
    }

    // Invalid proxy option -> Permanent failure
    let mut bad_proxy = user_req(format!("{}/empty", server.origin));
    bad_proxy
        .options
        .insert(PROXY_OPTION.into(), serde_json::json!({"mode": "manual"}));
    assert!(matches!(
        fast_album().expand(&bad_proxy, &TcpLane).await,
        Err(SourceError::Permanent(_))
    ));

    // Purpose::Page to loopback -> network.private_address
    let page_req = Request {
        link: format!("{}/empty", server.origin),
        purpose: Purpose::Page,
        ..Request::default()
    };
    match fast_album()
        .expand(&page_req, &TcpLane)
        .await
        .expect_err("private")
    {
        SourceError::Permanent(f) => assert_eq!(f.code, "network.private_address"),
        other => panic!("expected network.private_address, got {other:?}"),
    }

    // Per-page timeout on silent connection -> source.unreachable
    let silent_lane = ShapedLane::new(
        Arc::new(TcpLane),
        vec![Shape {
            silent_after: Some(0),
            ..Shape::default()
        }],
    );
    match fast_album()
        .with_page_timeout(Duration::from_millis(60))
        .expand(&user_req(format!("{}/empty", server.origin)), &silent_lane)
        .await
        .expect_err("timeout")
    {
        SourceError::Permanent(f) => assert_eq!(f.code, "source.unreachable"),
        other => panic!("expected source.unreachable on timeout, got {other:?}"),
    }

    // Timeout while reading body after headers arrive -> source.unreachable
    let slow_body_lane = ShapedLane::new(
        Arc::new(TcpLane),
        vec![Shape {
            silent_after: Some(150),
            ..Shape::default()
        }],
    );
    match fast_album()
        .with_page_timeout(Duration::from_millis(120))
        .expand(
            &user_req(format!("{}/huge", server.origin)),
            &slow_body_lane,
        )
        .await
        .expect_err("body timeout")
    {
        SourceError::Permanent(f) => assert_eq!(f.code, "source.unreachable"),
        other => panic!("expected source.unreachable on body timeout, got {other:?}"),
    }
}

#[tokio::test]
async fn test_album_page_delay_waits_between_pages_only() {
    let mut routes = HashMap::new();
    routes.insert(
        "/one".into(),
        StubPage::html(build_gallery_page(&["/1.jpg".into()], None)),
    );
    routes.insert(
        "/two/1".into(),
        StubPage::html(build_gallery_page(&["/1.jpg".into()], Some("/two/2"))),
    );
    routes.insert(
        "/two/2".into(),
        StubPage::html(build_gallery_page(&["/2.jpg".into()], None)),
    );
    let server = LocalAlbumServer::spawn(routes).await;

    // Single page with default 1s delay does not sleep at all.
    let t0 = Instant::now();
    let one = Album::default()
        .expand(&user_req(format!("{}/one", server.origin)), &TcpLane)
        .await
        .expect("single page");
    assert_eq!(one.len(), 1);
    assert!(t0.elapsed() < Duration::from_millis(800));

    // Two pages with 60ms delay sleeps once between page 1 and page 2.
    let t1 = Instant::now();
    let two = Album::new()
        .with_page_delay(Duration::from_millis(60))
        .expand(&user_req(format!("{}/two/1", server.origin)), &TcpLane)
        .await
        .expect("two pages");
    assert_eq!(two.len(), 2);
    assert!(t1.elapsed() >= Duration::from_millis(50));
}
