use crate::common::{TcpLane, collect, only_item, open_with, request};
use async_trait::async_trait;
use base64::{Engine, engine::general_purpose::STANDARD};
use bytes::Bytes;
use http_body_util::Full;
use hyper::{
    Request as HttpRequest, Response, StatusCode,
    body::Incoming,
    header::{AUTHORIZATION, CONTENT_RANGE, HeaderValue, RANGE, WWW_AUTHENTICATE},
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::TokioIo;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    convert::Infallible,
    sync::{Arc, Mutex},
};
use tokio::net::{TcpListener, TcpStream};
use xd_core::{
    control::{Secret, SecretError, Secrets},
    source::{Request, Source, SourceError},
};
use xd_source_http::HttpSource;
use xd_test_kit::{Act, FakeServer};

const GOOD: &str = "alice:s3cret";
const WRONG: &str = "alice:not-the-password";

#[derive(Clone, Copy)]
enum Method {
    Basic,
    DigestSha256,
}

struct AuthServer {
    url: String,
    seen: Arc<Mutex<Vec<Option<String>>>>,
    task: tokio::task::JoinHandle<()>,
}

impl AuthServer {
    async fn start(method: Method) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let task_seen = Arc::clone(&seen);
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(serve(stream, method, Arc::clone(&task_seen)));
            }
        });
        Self { url, seen, task }
    }

    fn link(&self) -> String {
        format!("{}/file", self.url)
    }

    fn authorization_count(&self) -> usize {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|seen| seen.is_some())
            .count()
    }

    fn nonce_counts(&self) -> Vec<String> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter_map(Option::as_deref)
            .filter_map(|value| value.strip_prefix("Digest "))
            .filter_map(|value| directives(value).get("nc").cloned())
            .collect()
    }
}

impl Drop for AuthServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn serve(stream: TcpStream, method: Method, seen: Arc<Mutex<Vec<Option<String>>>>) {
    let service = service_fn(move |request| {
        let seen = Arc::clone(&seen);
        async move { Ok::<_, Infallible>(answer(request, method, &seen)) }
    });
    let _ = http1::Builder::new()
        .serve_connection(TokioIo::new(stream), service)
        .await;
}

fn answer(
    request: HttpRequest<Incoming>,
    method: Method,
    seen: &Mutex<Vec<Option<String>>>,
) -> Response<Full<Bytes>> {
    let authorization = request
        .headers()
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    seen.lock().unwrap().push(authorization.clone());
    if !authorized(
        method,
        authorization.as_deref(),
        request.method().as_str(),
        &request.uri().to_string(),
    ) {
        return challenge(method);
    }
    file(
        request
            .headers()
            .get(RANGE)
            .and_then(|value| value.to_str().ok()),
    )
}

fn authorized(method: Method, value: Option<&str>, http_method: &str, uri: &str) -> bool {
    match (method, value) {
        (Method::Basic, Some(value)) => value == format!("Basic {}", STANDARD.encode(GOOD)),
        (Method::DigestSha256, Some(value)) => digest_is_right(value, http_method, uri),
        (_, None) => false,
    }
}

fn digest_is_right(value: &str, method: &str, uri: &str) -> bool {
    let Some(params) = value.strip_prefix("Digest ") else {
        return false;
    };
    let params = directives(params);
    let get = |name: &str| params.get(name).map(String::as_str);
    let (Some(user), Some(realm), Some(nonce), Some(nc), Some(cnonce), Some(qop), Some(response)) = (
        get("username"),
        get("realm"),
        get("nonce"),
        get("nc"),
        get("cnonce"),
        get("qop"),
        get("response"),
    ) else {
        return false;
    };
    let ha1 = hash(&format!("{user}:{realm}:s3cret"));
    let ha2 = hash(&format!("{method}:{uri}"));
    let expected = hash(&format!("{ha1}:{nonce}:{nc}:{cnonce}:{qop}:{ha2}"));
    user == "alice"
        && realm == "xd"
        && nonce == "nonce-1"
        && u32::from_str_radix(nc, 16).is_ok_and(|count| count > 0)
        && qop == "auth"
        && get("algorithm") == Some("SHA-256")
        && expected == response
}

fn directives(text: &str) -> std::collections::BTreeMap<String, String> {
    text.split(',')
        .filter_map(|part| part.trim().split_once('='))
        .map(|(name, value)| {
            (
                name.trim().to_owned(),
                value.trim().trim_matches('"').to_owned(),
            )
        })
        .collect()
}

fn hash(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn challenge(method: Method) -> Response<Full<Bytes>> {
    let value = match method {
        Method::Basic => {
            "Digest realm=\"other\", nonce=\"n\", algorithm=SHA-512, Basic realm=\"xd\""
        }
        Method::DigestSha256 => {
            "Digest realm=\"xd\", nonce=\"nonce-1\", qop=\"auth\", algorithm=SHA-256, opaque=\"o\""
        }
    };
    let mut response = Response::new(Full::new(Bytes::from_static(b"sign in")));
    *response.status_mut() = StatusCode::UNAUTHORIZED;
    response
        .headers_mut()
        .insert(WWW_AUTHENTICATE, HeaderValue::from_static(value));
    response
}

fn file(range: Option<&str>) -> Response<Full<Bytes>> {
    let body = Bytes::from_static(b"ok");
    let mut response = Response::new(Full::new(body));
    if let Some(range) = range {
        let (start, end) = range
            .strip_prefix("bytes=")
            .and_then(|range| range.split_once('-'))
            .and_then(|(start, end)| {
                Some((start.parse::<usize>().ok()?, end.parse::<usize>().ok()?))
            })
            .unwrap();
        let bytes = Bytes::from_static(b"ok").slice(start..=end);
        *response.body_mut() = Full::new(bytes);
        *response.status_mut() = StatusCode::PARTIAL_CONTENT;
        response.headers_mut().insert(
            CONTENT_RANGE,
            HeaderValue::from_str(&format!("bytes {start}-{end}/2")).unwrap(),
        );
    }
    response
}

struct Vault(String);

#[async_trait]
impl Secrets for Vault {
    async fn open(&self, _: &str) -> Result<Secret, SecretError> {
        Ok(Secret(self.0.clone()))
    }

    async fn put(&self, _: &str, _: Secret) -> Result<String, SecretError> {
        unreachable!()
    }

    async fn remove(&self, _: &str) -> Result<(), SecretError> {
        unreachable!()
    }
}

fn source(secret: &str) -> HttpSource {
    HttpSource::new().with_secrets(Arc::new(Vault(secret.to_owned())) as Arc<dyn Secrets>)
}

fn credentialed(link: &str, allow_basic_over_http: bool) -> Request {
    let mut req = Request {
        credential: Some("site/account".to_owned()),
        ..request(link)
    };
    req.options.insert(
        "allow_basic_over_http".to_owned(),
        json!(allow_basic_over_http),
    );
    req
}

fn error_code(error: SourceError) -> String {
    match error {
        SourceError::AuthRequired => "source.sign_in".to_owned(),
        SourceError::Permanent(failure) => failure.code,
        other => panic!("unexpected source error: {other:?}"),
    }
}

#[tokio::test]
async fn basic_with_a_site_rule_downloads_and_rejects_a_wrong_password_ac1() {
    for secret in [GOOD, WRONG] {
        let server = AuthServer::start(Method::Basic).await;
        let req = credentialed(&server.link(), true);
        let source = source(secret);
        let result = source.probe(&req, &TcpLane).await;
        if secret == GOOD {
            let item = only_item(result.unwrap());
            let opened = open_with(&source, &req, &item, 0..2).await.unwrap();
            assert_eq!(collect(opened).await, b"ok");
        } else {
            assert_eq!(
                error_code(result.err().expect("wrong password is refused")),
                "source.sign_in"
            );
            assert_eq!(server.authorization_count(), 1);
        }
    }
}

#[tokio::test]
async fn digest_sha256_downloads_and_rejects_a_wrong_password_ac1() {
    for secret in [GOOD, WRONG] {
        let server = AuthServer::start(Method::DigestSha256).await;
        let req = credentialed(&server.link(), false);
        let source = source(secret);
        let result = source.probe(&req, &TcpLane).await;
        if secret == GOOD {
            let item = only_item(result.unwrap());
            let opened = open_with(&source, &req, &item, 0..2).await.unwrap();
            assert_eq!(collect(opened).await, b"ok");
            assert_eq!(server.nonce_counts(), ["00000001", "00000002"]);
        } else {
            assert_eq!(
                error_code(result.err().expect("wrong password is refused")),
                "source.sign_in"
            );
            assert_eq!(server.authorization_count(), 1);
            assert_eq!(server.nonce_counts(), ["00000001"]);
        }
    }
}

#[tokio::test]
async fn basic_over_http_without_a_site_rule_sends_no_authorization_ac2() {
    let server = AuthServer::start(Method::Basic).await;
    let req = credentialed(&server.link(), false);
    let error = source(GOOD)
        .probe(&req, &TcpLane)
        .await
        .err()
        .expect("Basic over HTTP is refused without the rule");
    assert_eq!(error_code(error), "source.basic_refused");
    assert_eq!(server.authorization_count(), 0);
}

#[tokio::test]
async fn a_refused_password_is_sent_once_per_source_ac3() {
    let server = AuthServer::start(Method::Basic).await;
    let req = credentialed(&server.link(), true);
    let source = source(WRONG);
    assert_eq!(
        error_code(
            source
                .probe(&req, &TcpLane)
                .await
                .err()
                .expect("password is refused")
        ),
        "source.sign_in"
    );
    assert_eq!(
        error_code(
            source
                .probe(&req, &TcpLane)
                .await
                .err()
                .expect("refusal is remembered")
        ),
        "source.sign_in"
    );
    assert_eq!(server.authorization_count(), 1);
}

#[tokio::test]
async fn basic_credentials_do_not_follow_a_redirect_to_another_origin_ac3() {
    let origin = FakeServer::start(1).await;
    let target = AuthServer::start(Method::Basic).await;
    origin.script("/redirect", vec![Act::Redirect(target.link())]);
    let req = credentialed(&format!("{}/redirect", origin.url), true);
    let error = source(GOOD)
        .probe(&req, &TcpLane)
        .await
        .err()
        .expect("a different origin gets no password");
    assert_eq!(error_code(error), "source.sign_in");
    assert_eq!(target.authorization_count(), 0);
}
