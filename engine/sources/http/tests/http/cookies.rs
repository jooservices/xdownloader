//! A request whose `credential` names a cookie file sends the cookies that fit the link.
use crate::common::{MapLane, only_item, request, sent};
use async_trait::async_trait;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use xd_core::{
    control::{Secret, SecretError, Secrets},
    source::{Request, Source, SourceError},
};
use xd_source_http::HttpSource;
use xd_test_kit::{Act, FakeServer};

const JAR: &str = "# Netscape HTTP Cookie File\n\
    .a.com\tTRUE\t/\tFALSE\t0\tsid\ttestvalue1\n\
    #HttpOnly_.a.com\tTRUE\t/f\tFALSE\t0\ttok\ttestvalue2\n\
    .a.com\tTRUE\t/\tTRUE\t0\tsecureone\ttestvalue3\n\
    .a.com\tTRUE\t/other\tFALSE\t0\tpathone\ttestvalue4\n\
    .a.com\tTRUE\t/\tFALSE\t5\told\ttestvalue5\n\
    b.com\tFALSE\t/\tFALSE\t0\tbee\ttestvalue6\n";

struct Vault(Result<String, SecretError>, AtomicUsize);

#[async_trait]
impl Secrets for Vault {
    async fn open(&self, _: &str) -> Result<Secret, SecretError> {
        self.1.fetch_add(1, Ordering::SeqCst);
        self.0.clone().map(Secret)
    }

    async fn put(&self, _: &str, _: Secret) -> Result<String, SecretError> {
        unreachable!()
    }

    async fn remove(&self, _: &str) -> Result<(), SecretError> {
        unreachable!()
    }
}

fn source(secret: Result<String, SecretError>) -> HttpSource {
    HttpSource::new().with_secrets(Arc::new(Vault(secret, AtomicUsize::new(0))) as Arc<dyn Secrets>)
}

fn with_jar(link: &str) -> Request {
    Request {
        credential: Some("ck_jar".to_owned()),
        ..request(link)
    }
}

async fn server() -> (FakeServer, MapLane) {
    let server = FakeServer::start(1).await;
    server.file("/f", 100);
    let port = server.url.rsplit(':').next().unwrap().parse().unwrap();
    (server, MapLane::new(port))
}

fn cookie_headers(server: &FakeServer) -> Vec<Option<String>> {
    let seen = server.requests.lock().unwrap();
    seen.iter().map(|one| sent(one, "cookie")).collect()
}

#[tokio::test]
async fn only_the_cookies_of_a_com_with_subdomains_are_sent_to_x_a_com_ac1() {
    let (server, lane) = server().await;
    let req = with_jar("http://x.a.com:80/f");
    let probe = source(Ok(JAR.to_owned())).probe(&req, &lane).await.unwrap();
    assert_eq!(only_item(probe).size, Some(100));
    // The file lists b.com, a secure cookie (plain http), a path that does not fit and an old one.
    assert_eq!(
        cookie_headers(&server),
        [Some("tok=testvalue2; sid=testvalue1".to_owned())]
    );
}

#[tokio::test]
async fn a_cookie_of_another_site_is_never_sent() {
    let (server, lane) = server().await;
    let req = with_jar("http://other.test/f");
    source(Ok(JAR.to_owned())).probe(&req, &lane).await.unwrap();
    assert_eq!(cookie_headers(&server), [None]);
}

#[tokio::test]
async fn the_cookie_header_of_the_browser_and_the_file_are_one_header() {
    let (server, lane) = server().await;
    let mut req = with_jar("http://x.a.com/f");
    req.headers.push(("Cookie".to_owned(), "mine=1".to_owned()));
    source(Ok(JAR.to_owned())).probe(&req, &lane).await.unwrap();
    assert_eq!(
        cookie_headers(&server),
        [Some("mine=1; tok=testvalue2; sid=testvalue1".to_owned())]
    );
}

#[tokio::test]
async fn a_redirect_to_an_unrelated_host_leaves_the_cookies_at_home() {
    let (server, lane) = server().await;
    server.script("/go", vec![Act::Redirect("http://other.test/f".to_owned())]);
    server.script("/back", vec![Act::Redirect("http://y.a.com/f".to_owned())]);
    let away = with_jar("http://x.a.com/go");
    source(Ok(JAR.to_owned()))
        .probe(&away, &lane)
        .await
        .unwrap();
    let back = with_jar("http://x.a.com/back");
    source(Ok(JAR.to_owned()))
        .probe(&back, &lane)
        .await
        .unwrap();
    let seen = cookie_headers(&server);
    assert_eq!(seen.len(), 4);
    assert!(seen[0].is_some() && seen[1].is_none());
    assert!(seen[2].is_some() && seen[3].is_some());
}

#[tokio::test]
async fn a_text_that_is_not_a_cookie_file_sends_no_cookie() {
    let (server, lane) = server().await;
    let req = with_jar("http://x.a.com/f");
    source(Ok("alice:s3cret".to_owned()))
        .probe(&req, &lane)
        .await
        .unwrap();
    assert_eq!(cookie_headers(&server), [None]);
}

#[tokio::test]
async fn a_password_reference_is_not_opened_for_cookies() {
    let (server, lane) = server().await;
    let req = Request {
        credential: Some("cr_password".to_owned()),
        ..request("http://x.a.com/f")
    };
    let vault = Arc::new(Vault(Ok(JAR.to_owned()), AtomicUsize::new(0)));
    let source = HttpSource::new().with_secrets(vault.clone() as Arc<dyn Secrets>);
    source.probe(&req, &lane).await.unwrap();
    assert_eq!(vault.1.load(Ordering::SeqCst), 0);
    assert_eq!(cookie_headers(&server), [None]);
}

#[tokio::test]
async fn a_cookie_request_answered_with_401_is_not_signed_in_with_the_file() {
    let (server, lane) = server().await;
    server.script("/f", vec![Act::Status(401)]);
    let req = with_jar("http://x.a.com/f");
    let error = source(Ok(JAR.to_owned()))
        .probe(&req, &lane)
        .await
        .err()
        .unwrap();
    assert!(matches!(error, SourceError::AuthRequired));
    assert_eq!(server.requests.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_locked_store_ends_the_request_without_sending_it() {
    let (server, lane) = server().await;
    let req = with_jar("http://x.a.com/f");
    let result = source(Err(SecretError::Locked)).probe(&req, &lane).await;
    assert!(result.is_err());
    assert!(server.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_credential_without_a_store_sends_no_cookie() {
    let (server, lane) = server().await;
    let req = with_jar("http://x.a.com/f");
    HttpSource::new().probe(&req, &lane).await.unwrap();
    assert_eq!(cookie_headers(&server), [None]);
}

#[tokio::test]
async fn host_content_length_and_range_cannot_be_set_by_the_headers_of_a_request() {
    let (server, lane) = server().await;
    let mut req = request("http://x.a.com/f");
    req.headers = vec![
        ("Host".to_owned(), "evil.test".to_owned()),
        ("Content-Length".to_owned(), "999".to_owned()),
        ("Transfer-Encoding".to_owned(), "chunked".to_owned()),
        ("Range".to_owned(), "bytes=5-".to_owned()),
    ];
    HttpSource::new().probe(&req, &lane).await.unwrap();
    let seen = server.requests.lock().unwrap();
    assert_eq!(sent(&seen[0], "host").as_deref(), Some("x.a.com"));
    assert_eq!(sent(&seen[0], "content-length"), None);
    assert_eq!(sent(&seen[0], "transfer-encoding"), None);
    assert_eq!(sent(&seen[0], "range").as_deref(), Some("bytes=0-0"));
}
