//! One request with its redirects: the request is built here, the connection is the client's.
use crate::h3;
use crate::{
    HttpSource, auth,
    auth::{basic::Basic, digest::Digest},
    browser,
    cookies::with_cookies,
    kerberos::{offers_negotiate, settings},
    ntlm::offers_ntlm,
};
use bytes::Bytes;
use futures_util::StreamExt;
use http_body_util::BodyStream;
use hyper::{
    HeaderMap, Method, Request as HttpRequest, Response, StatusCode, Uri,
    body::Incoming,
    header::{
        ACCEPT_ENCODING, HeaderName, HeaderValue, IF_RANGE, LOCATION, RANGE, RETRY_AFTER,
        USER_AGENT,
    },
};
use std::time::Duration;
use std::time::SystemTime;
use url::Url;
use xd_core::{
    control::Failure,
    lane::Lane,
    source::{ByteStream, Purpose, Request, SourceError, TransientReason},
};
use xd_net_kit::{
    InsecureTls, Proxy, bad_link, insecure_tls_of, interrupted, is_browser_like, next_hop, proxy_of,
};

const H3_CONNECT_LIMIT: Duration = Duration::from_secs(1);

/// What one request got, whichever connection it used: the head, and the body as it arrives.
pub(crate) struct Answer {
    pub(crate) status: StatusCode,
    pub(crate) headers: HeaderMap,
    pub(crate) body: ByteStream,
}

impl Answer {
    fn of_hyper(response: Response<Incoming>) -> Self {
        let (head, body) = response.into_parts();
        let body = BodyStream::new(body)
            .filter_map(|frame| async move {
                match frame {
                    Ok(frame) => frame.into_data().ok().map(Ok),
                    Err(_) => Some(Err(interrupted())),
                }
            })
            .boxed();
        Self {
            status: head.status,
            headers: head.headers,
            body,
        }
    }

    fn of_h3(response: Response<ByteStream>) -> Self {
        let (head, body) = response.into_parts();
        Self {
            status: head.status,
            headers: head.headers,
            body,
        }
    }
}

/// The answer that ended the redirects, and the address it came from.
pub(crate) struct Fetched {
    pub(crate) answer: Answer,
    pub(crate) url: Url,
}

/// What is sent to one address.
pub(crate) struct Plan<'a> {
    pub(crate) url: &'a Url,
    pub(crate) method: &'a Method,
    pub(crate) headers: &'a [(String, String)],
    pub(crate) body: &'a Bytes,
    pub(crate) range: &'a str,
    pub(crate) if_range: Option<&'a str>,
    pub(crate) purpose: Purpose,
    pub(crate) proxy: Option<&'a Proxy>,
    pub(crate) insecure_tls: bool,
}

/// Headers the source sets itself, so the ones of the browser never replace them.
const OWN_HEADERS: [&str; 7] = [
    "host",
    "range",
    "if-range",
    "accept-encoding",
    "connection",
    "content-length",
    "transfer-encoding",
];

impl HttpSource {
    /// Sends `req` with `Range: range` and, when there is one, `If-Range: if_range`. Follows
    /// redirects, at most ten.
    pub(crate) async fn fetch(
        &self,
        req: &Request,
        range: &str,
        if_range: Option<&str>,
        lane: &dyn Lane,
    ) -> Result<Fetched, SourceError> {
        let jar = self.cookie_jar(req).await?;
        // A cookie file is not a password: without it the sign-in path has nothing to answer.
        let without_credential;
        let req = if jar.is_some() {
            without_credential = Request {
                credential: None,
                ..req.clone()
            };
            &without_credential
        } else {
            req
        };
        let mut url = Url::parse(&req.link).map_err(|_| bad_link())?;
        let proxy = proxy_of(req).map_err(SourceError::Permanent)?;
        let mut insecure_tls = insecure_tls_of(req);
        let mut method = Method::from_bytes(req.method.as_bytes()).unwrap_or(Method::GET);
        let mut headers = req.headers.clone();
        let mut body = req.body.clone().unwrap_or_default();
        let mut hop = 0;
        loop {
            let sent = jar
                .as_deref()
                .map_or_else(|| headers.clone(), |jar| with_cookies(&headers, jar, &url));
            let plan = Plan {
                url: &url,
                method: &method,
                headers: &sent,
                body: &body,
                range,
                if_range,
                purpose: req.purpose,
                proxy: proxy.as_ref(),
                insecure_tls,
            };
            let answer = self.exchange(req, &plan, lane).await?;
            let status = answer.status;
            let Some(location) = redirect_location(status, &answer.headers) else {
                return Ok(Fetched { answer, url });
            };
            let (next, kept) =
                next_hop(&url, &location, &headers, hop).map_err(SourceError::Permanent)?;
            if url.origin() != next.origin() {
                insecure_tls = false;
            }
            if !keeps_method(status) {
                method = Method::GET;
                body = Bytes::new();
            }
            (url, headers, hop) = (next, kept, hop + 1);
        }
    }
}

impl HttpSource {
    /// Sends one plan over the connection that the request asks for: the normal one, or the one
    /// that sends the handshake of a browser. This is the one place that chooses.
    async fn exchange(
        &self,
        req: &Request,
        plan: &Plan<'_>,
        lane: &dyn Lane,
    ) -> Result<Answer, SourceError> {
        if is_browser_like(req) {
            return browser::send(&self.certificates, lane, plan).await;
        }
        if self.can_try_h3(req, plan, lane)
            && let Some(answer) = self.try_h3(plan, lane).await
        {
            return Ok(answer);
        }
        let response = self.client.send(lane, build_request(plan)).await?;
        self.remember_offer(req, plan, &response);
        let response = self.signed_in(req, plan, response, lane).await?;
        Ok(Answer::of_hyper(response))
    }

    fn can_try_h3(&self, req: &Request, plan: &Plan<'_>, lane: &dyn Lane) -> bool {
        self.h3_enabled
            && plan.url.scheme() == "https"
            && plan.method.is_idempotent()
            && !is_browser_like(req)
            && req.credential.is_none()
            && plan.proxy.is_none()
            && !plan.insecure_tls
            && !plan
                .headers
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case("authorization"))
            && lane.binding().is_some()
    }

    async fn try_h3(&self, plan: &Plan<'_>, lane: &dyn Lane) -> Option<Answer> {
        let host = plan.url.host_str()?;
        let key = origin_key(plan.url);
        let port = self.h3_offers.port(&key)?;
        if self.h3_memory.result(&key) == Some(false) {
            return None;
        }
        let endpoint = xd_core::lane::Endpoint {
            host: host.to_owned(),
            port,
        };
        let client = h3::connect_on_lane(
            &endpoint,
            lane.binding(),
            lane,
            plan.purpose,
            H3_CONNECT_LIMIT,
            self.h3_certificate.as_deref(),
        )
        .await;
        let Some(client) = client else {
            self.h3_memory.remember(&key, false);
            return None;
        };
        match client.send(build_request(plan)).await {
            Ok(response) => {
                self.h3_memory.remember(&key, true);
                Some(Answer::of_h3(response))
            }
            Err(_) => {
                self.h3_memory.remember(&key, false);
                None
            }
        }
    }

    fn remember_offer(&self, req: &Request, plan: &Plan<'_>, response: &Response<Incoming>) {
        if !self.h3_enabled || req.credential.is_some() || plan.proxy.is_some() || plan.insecure_tls
        {
            return;
        }
        let Some(port) = response
            .headers()
            .get("alt-svc")
            .and_then(|value| value.to_str().ok())
            .and_then(h3::offers_h3)
        else {
            return;
        };
        self.h3_offers.remember(&origin_key(plan.url), port);
    }

    /// A same-origin `401` with an offered sign-in is answered here. This is the one place that
    /// chooses Kerberos, NTLM, Digest, or Basic; every other answer goes on as it is.
    async fn signed_in(
        &self,
        req: &Request,
        plan: &Plan<'_>,
        response: Response<Incoming>,
        lane: &dyn Lane,
    ) -> Result<Response<Incoming>, SourceError> {
        let Some(reference) = req.credential.as_deref() else {
            return Ok(response);
        };
        if response.status() != StatusCode::UNAUTHORIZED || !is_home(req, plan.url) {
            return Ok(response);
        }
        let headers = response.headers();
        if offers_negotiate(headers)
            && let Some(found) = settings(&req.options)?
        {
            return self.sign_in_kerberos(reference, &found, plan, lane).await;
        }
        if offers_ntlm(headers) {
            return self.sign_in_ntlm(reference, plan, lane).await;
        }
        let digest = auth::challenges(headers, "Digest")
            .into_iter()
            .find(|challenge| Digest::supports(challenge));
        if let Some(challenge) = digest {
            let mut authenticator = Digest::for_origin(
                self.digest_counts.clone(),
                plan.url.origin().ascii_serialization(),
            );
            return self
                .sign_in_password(
                    reference,
                    "Digest",
                    &challenge,
                    &mut authenticator,
                    plan,
                    lane,
                )
                .await;
        }
        if let Some(challenge) = auth::challenge(headers, "Basic") {
            if plan.url.scheme() != "https" && !auth::allow_basic_over_http(req) {
                return Err(SourceError::Permanent(Failure::new("source.basic_refused")));
            }
            let mut authenticator = Basic::new();
            return self
                .sign_in_password(
                    reference,
                    "Basic",
                    &challenge,
                    &mut authenticator,
                    plan,
                    lane,
                )
                .await;
        }
        Ok(response)
    }
}

fn origin_key(url: &Url) -> String {
    format!(
        "{}:{}",
        url.host_str().unwrap_or_default().to_ascii_lowercase(),
        url.port_or_known_default().unwrap_or_default()
    )
}

/// The password goes only to the origin of the link of the request, never after a redirect.
fn is_home(req: &Request, url: &Url) -> bool {
    Url::parse(&req.link).is_ok_and(|home| home.origin() == url.origin())
}

pub(crate) fn build_request(plan: &Plan<'_>) -> HttpRequest<Bytes> {
    let mut request = HttpRequest::new(plan.body.clone());
    *request.method_mut() = plan.method.clone();
    // The address of `Url` is already encoded, so the parser of `Uri` never refuses it.
    *request.uri_mut() = address(plan.url).parse::<Uri>().unwrap_or_default();
    *request.headers_mut() = request_headers(plan);
    request.extensions_mut().insert(plan.purpose);
    if let Some(proxy) = plan.proxy {
        request.extensions_mut().insert(proxy.clone());
    }
    if plan.insecure_tls {
        request.extensions_mut().insert(InsecureTls);
    }
    request
}

/// The whole address without name and password, which never leave with a request.
fn address(url: &Url) -> String {
    let port = url
        .port()
        .map_or_else(String::new, |port| format!(":{port}"));
    let query = url
        .query()
        .map_or_else(String::new, |query| format!("?{query}"));
    format!(
        "{}://{}{port}{}{query}",
        url.scheme(),
        url.host_str().unwrap_or_default(),
        url.path()
    )
}

fn request_headers(plan: &Plan<'_>) -> HeaderMap {
    let mut headers = own_headers(plan);
    let agent = concat!("xdownloader/", env!("CARGO_PKG_VERSION"));
    headers
        .entry(USER_AGENT)
        .or_insert(HeaderValue::from_static(agent));
    headers
}

/// The headers of the request, without the ones the source sets itself, and with those: the
/// encoding `identity` so a range is always bytes of the file, `Range` and `If-Range`. No
/// `User-Agent` is added.
pub(crate) fn own_headers(plan: &Plan<'_>) -> HeaderMap {
    let mut headers = HeaderMap::new();
    for (name, value) in plan.headers {
        if OWN_HEADERS.contains(&name.to_ascii_lowercase().as_str()) {
            continue;
        }
        let name = HeaderName::from_bytes(name.as_bytes());
        let value = HeaderValue::from_str(value);
        if let (Ok(name), Ok(value)) = (name, value) {
            headers.append(name, value);
        }
    }
    headers.insert(ACCEPT_ENCODING, HeaderValue::from_static("identity"));
    headers.extend(header_of(RANGE, Some(plan.range)));
    headers.extend(header_of(IF_RANGE, plan.if_range));
    headers
}

/// The header, unless there is no value or the value cannot be written in a header.
fn header_of(name: HeaderName, value: Option<&str>) -> Option<(HeaderName, HeaderValue)> {
    let value = HeaderValue::from_str(value?).ok()?;
    Some((name, value))
}

fn redirect_location(status: StatusCode, headers: &HeaderMap) -> Option<String> {
    let redirect = matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308);
    let location = headers.get(LOCATION)?;
    redirect.then(|| String::from_utf8_lossy(location.as_bytes()).into_owned())
}

/// 307 and 308 send the same request again; the others ask again with `GET`.
fn keeps_method(status: StatusCode) -> bool {
    matches!(status.as_u16(), 307 | 308)
}

/// What a status means to a download.
pub(crate) fn check_status(status: StatusCode, headers: &HeaderMap) -> Result<(), SourceError> {
    match status.as_u16() {
        200 | 206 => Ok(()),
        401 => Err(SourceError::AuthRequired),
        404 | 410 => Err(SourceError::Permanent(Failure::new("source.missing"))),
        429 | 503 => Err(SourceError::Transient {
            reason: TransientReason::ServerBusy,
            retry_after_secs: retry_after(headers),
        }),
        other => Err(SourceError::Permanent(
            Failure::new("source.refused").with("status", other),
        )),
    }
}

/// `Retry-After` as seconds: a number, or a date counted from now.
fn retry_after(headers: &HeaderMap) -> Option<u64> {
    let raw = headers.get(RETRY_AFTER)?;
    let value = String::from_utf8_lossy(raw.as_bytes());
    let value = value.trim();
    value.parse().ok().or_else(|| {
        let date = httpdate::parse_http_date(value).ok()?;
        Some(
            date.duration_since(SystemTime::now())
                .map_or(0, |wait| wait.as_secs()),
        )
    })
}

/// The server answered something that cannot be right, for example `206` without a range.
pub(crate) fn bad_response() -> SourceError {
    SourceError::Permanent(Failure::new("source.bad_response"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ntlm::authorized;
    use std::net::IpAddr;
    use xd_core::lane::{Binding, Endpoint, LaneError, Stream};
    use xd_net_kit::{Proxy, ProxyKind};

    #[test]
    fn busy_statuses_are_marked_server_busy() {
        for status in [
            StatusCode::TOO_MANY_REQUESTS,
            StatusCode::SERVICE_UNAVAILABLE,
        ] {
            assert!(matches!(
                check_status(status, &HeaderMap::new()),
                Err(SourceError::Transient {
                    reason: TransientReason::ServerBusy,
                    ..
                })
            ));
        }
    }

    struct Bound;

    struct Unbound;

    #[async_trait::async_trait]
    impl Lane for Bound {
        fn id(&self) -> &str {
            "bound"
        }

        async fn lookup(&self, _host: &str) -> Result<Option<Vec<IpAddr>>, LaneError> {
            Ok(Some(vec![IpAddr::from([127, 0, 0, 1])]))
        }

        async fn connect(&self, _to: &Endpoint) -> Result<Box<dyn Stream>, LaneError> {
            Err(LaneError::Unreachable)
        }

        fn binding(&self) -> Option<Binding> {
            Some(Binding {
                device: None,
                address: Some(IpAddr::from([127, 0, 0, 1])),
            })
        }
    }

    #[async_trait::async_trait]
    impl Lane for Unbound {
        fn id(&self) -> &str {
            "unbound"
        }

        async fn lookup(&self, _host: &str) -> Result<Option<Vec<IpAddr>>, LaneError> {
            Ok(None)
        }

        async fn connect(&self, _to: &Endpoint) -> Result<Box<dyn Stream>, LaneError> {
            Err(LaneError::Unreachable)
        }
    }

    fn h3_plan<'a>(
        url: &'a Url,
        method: &'a Method,
        headers: &'a [(String, String)],
        body: &'a Bytes,
    ) -> Plan<'a> {
        Plan {
            url,
            method,
            headers,
            body,
            range: "bytes=0-0",
            if_range: None,
            purpose: Purpose::User,
            proxy: None,
            insecure_tls: false,
        }
    }

    #[test]
    fn h3_requires_the_switch_https_an_idempotent_method_and_a_bound_lane_ac1() {
        let source = HttpSource::new().with_h3(true);
        let url = Url::parse("https://files.test/a").unwrap();
        let plain = Url::parse("http://files.test/a").unwrap();
        let method = Method::GET;
        let post = Method::POST;
        let headers = vec![];
        let body = Bytes::new();
        let request = Request::default();
        let mut plan = h3_plan(&url, &method, &headers, &body);
        assert!(source.can_try_h3(&request, &plan, &Bound));
        assert!(!HttpSource::new().can_try_h3(&request, &plan, &Bound));
        assert!(!source.can_try_h3(&request, &plan, &Unbound));
        plan.url = &plain;
        assert!(!source.can_try_h3(&request, &plan, &Bound));
        plan.url = &url;
        plan.method = &post;
        assert!(!source.can_try_h3(&request, &plan, &Bound));
    }

    #[test]
    fn h3_uses_http2_for_browser_proxy_tls_consent_and_connection_auth_ac1() {
        let source = HttpSource::new().with_h3(true);
        let url = Url::parse("https://files.test/a").unwrap();
        let method = Method::GET;
        let headers = vec![];
        let body = Bytes::new();
        let mut request = Request::default();
        let mut plan = h3_plan(&url, &method, &headers, &body);
        request.options.insert(
            xd_net_kit::BROWSER_LIKE_OPTION.to_owned(),
            serde_json::json!(true),
        );
        assert!(!source.can_try_h3(&request, &plan, &Bound));
        request.options.clear();
        request.credential = Some("credential-ref".to_owned());
        assert!(!source.can_try_h3(&request, &plan, &Bound));
        request.credential = None;
        plan.insecure_tls = true;
        assert!(!source.can_try_h3(&request, &plan, &Bound));
        plan.insecure_tls = false;
        let proxy = Proxy {
            kind: ProxyKind::Http,
            host: Some("proxy.test".to_owned()),
            port: Some(8080),
            pac_url: None,
            credential: None,
            bypass: Vec::new(),
        };
        plan.proxy = Some(&proxy);
        assert!(!source.can_try_h3(&request, &plan, &Bound));
        plan.proxy = None;
        let authorization = vec![("Authorization".to_owned(), "Negotiate token".to_owned())];
        plan.headers = &authorization;
        assert!(!source.can_try_h3(&request, &plan, &Bound));
    }

    #[test]
    fn a_signed_request_holds_the_header_but_the_plan_and_the_request_never_do_ac3() {
        let url = Url::parse("http://web.xdl.test/krb/secret.bin").unwrap();
        let (method, body) = (Method::GET, Bytes::new());
        let headers = vec![("X-Own".to_owned(), "1".to_owned())];
        let plan = Plan {
            url: &url,
            method: &method,
            headers: &headers,
            body: &body,
            range: "bytes=0-0",
            if_range: None,
            purpose: Purpose::User,
            proxy: None,
            insecure_tls: false,
        };
        let signed = authorized(&plan, "Negotiate", "dG9rZW4=").unwrap();
        assert_eq!(signed.headers()["authorization"], "Negotiate dG9rZW4=");
        assert!(
            build_request(&plan)
                .headers()
                .get("authorization")
                .is_none()
        );
        assert!(
            headers
                .iter()
                .all(|(name, _)| !name.eq_ignore_ascii_case("authorization"))
        );
        assert!(authorized(&plan, "Negotiate", "bad\ntoken").is_err());
    }
}
