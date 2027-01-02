//! One request through `wreq`, which sends the TLS handshake of Chrome (the profile
//! `Chrome142`). This is a best effort and nothing more: the newest profile of the library is
//! older than the newest Chrome, so a site that demands the exact newest hello still refuses it.
//!
//! `wreq` opens its own sockets, so `Lane::connect` is never called here. The contract of the
//! lane for this source is the settings of `wreq`: the address and the card of
//! `Lane::binding()`, the name looked up through the lane, and the proxy of the request. The
//! quota of a lane is not counted. One client is built for each request, so no connection is
//! shared between two requests.
use crate::fetch::{Answer, Plan, own_headers};
use futures_util::StreamExt;
use std::{
    net::{IpAddr, SocketAddr},
    sync::OnceLock,
};
use url::Url;
use wreq::{Client, ClientBuilder, Proxy, Response, redirect::Policy, tls::trust::CertStore};
use wreq_util::Emulation;
use xd_core::{
    control::Failure,
    lane::{Binding, Endpoint, Lane},
    source::{Purpose, SourceError},
};
use xd_net_kit::{
    Proxy as RequestProxy, ProxyKind, bad_link, connect_error, interrupted, is_bypassed,
    refuse_private_host, resolve, system_certificates,
};

/// The certificates this source trusts when it connects like a browser: the ones of the system,
/// or only one, like the normal connection of the same source.
pub(crate) struct Certificates {
    only: Option<Vec<u8>>,
    store: OnceLock<Option<CertStore>>,
}

impl Certificates {
    pub(crate) fn system() -> Self {
        Self {
            only: None,
            store: OnceLock::new(),
        }
    }

    pub(crate) fn only(certificate: &[u8]) -> Self {
        Self {
            only: Some(certificate.to_vec()),
            store: OnceLock::new(),
        }
    }

    fn store(&self) -> Result<CertStore, SourceError> {
        self.store
            .get_or_init(|| {
                let found = self
                    .only
                    .as_ref()
                    .map_or_else(system_certificates, |one| vec![one.clone()]);
                CertStore::from_der_certs(found.iter().map(Vec::as_slice)).ok()
            })
            .clone()
            .ok_or_else(|| failure("tls.failed"))
    }
}

/// Where the request goes: the site, or the proxy that carries it.
struct Route {
    /// The name or address of the site, and its port.
    site: Endpoint,
    proxy: Option<Through>,
}

/// A proxy that `wreq` may use: `http` or `socks5`, without a credential.
struct Through {
    uri: String,
    at: Endpoint,
}

/// Sends the plan with the handshake of Chrome and returns the head and the body stream.
///
/// # Errors
/// `network.refused` for a lane without a binding, a card that this system cannot bind, or a
/// proxy that this connection does not use; `network.private_address` for a page; the codes of
/// the normal connection for a status and for a failed connection or handshake.
pub(crate) async fn send(
    certificates: &Certificates,
    lane: &dyn Lane,
    plan: &Plan<'_>,
) -> Result<Answer, SourceError> {
    let binding = lane.binding().ok_or_else(refused)?;
    let route = route_of(plan)?;
    let names = names_of(lane, plan.purpose, &route).await?;
    let client = build(certificates, binding, &route, names, plan.insecure_tls)?;
    let response = request(&client, plan)?.send().await.map_err(failed)?;
    Ok(answer(client, response))
}

fn refused() -> SourceError {
    failure("network.refused")
}

fn failure(code: &'static str) -> SourceError {
    SourceError::Permanent(Failure::new(code))
}

fn route_of(plan: &Plan<'_>) -> Result<Route, SourceError> {
    let site = endpoint_of(plan.url)?;
    let proxy = match plan.proxy {
        Some(proxy) => through(proxy, plan.url.scheme(), &site)?,
        None => None,
    };
    Ok(Route { site, proxy })
}

fn endpoint_of(url: &Url) -> Result<Endpoint, SourceError> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err(bad_link());
    }
    let host = url.host_str().unwrap_or_default();
    Ok(Endpoint {
        host: host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_owned(),
        port: url.port_or_known_default().unwrap_or_default(),
    })
}

/// The proxy for this site, `None` when the bypass list names the site. A kind that `wreq` is
/// not asked to use here, and a proxy with a credential, are refused and nothing is sent.
fn through(
    proxy: &RequestProxy,
    scheme: &str,
    site: &Endpoint,
) -> Result<Option<Through>, SourceError> {
    let kind = match proxy.kind {
        ProxyKind::Http => "http",
        ProxyKind::Socks5 => "socks5h",
        ProxyKind::Https | ProxyKind::Socks4 | ProxyKind::System | ProxyKind::Pac => {
            return Err(refused());
        }
    };
    let host = proxy
        .host
        .as_deref()
        .map(str::trim)
        .filter(|host| !host.is_empty())
        .ok_or_else(refused)?;
    if proxy.credential.is_some() {
        return Err(refused());
    }
    if is_bypassed(scheme, &site.host, site.port, &proxy.bypass) {
        return Ok(None);
    }
    let at = Endpoint {
        host: host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_owned(),
        port: proxy
            .port
            .filter(|port| *port != 0)
            .unwrap_or(if kind == "http" { 80 } else { 1080 }),
    };
    let shown = if at.host.contains(':') {
        format!("[{}]", at.host)
    } else {
        at.host.clone()
    };
    Ok(Some(Through {
        uri: format!("{kind}://{shown}:{}", at.port),
        at,
    }))
}

/// The addresses of the names that `wreq` will connect to, looked up through the lane, so `wreq`
/// never looks a name up itself. With a proxy the site is not looked up here: the proxy does it.
async fn names_of(
    lane: &dyn Lane,
    purpose: Purpose,
    route: &Route,
) -> Result<Vec<(String, Vec<SocketAddr>)>, SourceError> {
    let Some(proxy) = &route.proxy else {
        return Ok(looked_up(lane, &route.site, purpose)
            .await?
            .into_iter()
            .collect());
    };
    refuse_private_host(&route.site.host, purpose).map_err(SourceError::Permanent)?;
    Ok(looked_up(lane, &proxy.at, Purpose::User)
        .await?
        .into_iter()
        .collect())
}

/// `None` for an address, which needs no lookup; the name with its addresses otherwise.
async fn looked_up(
    lane: &dyn Lane,
    to: &Endpoint,
    purpose: Purpose,
) -> Result<Option<(String, Vec<SocketAddr>)>, SourceError> {
    let found = resolve(lane, to, purpose).await.map_err(connect_error)?;
    if to.host.parse::<IpAddr>().is_ok() {
        return Ok(None);
    }
    if found.is_empty() {
        return Err(refused());
    }
    let addresses = found
        .into_iter()
        .map(|address| SocketAddr::new(address, to.port))
        .collect();
    Ok(Some((to.host.clone(), addresses)))
}

fn build(
    certificates: &Certificates,
    binding: Binding,
    route: &Route,
    names: Vec<(String, Vec<SocketAddr>)>,
    insecure_tls: bool,
) -> Result<Client, SourceError> {
    let mut builder = Client::builder()
        .emulation(Emulation::Chrome142)
        .redirect(Policy::none())
        .tls_cert_store(certificates.store()?)
        .tls_cert_verification(!insecure_tls)
        .local_address(binding.address)
        .no_proxy();
    builder = bound_to_card(builder, binding.device)?;
    for (name, addresses) in names {
        builder = builder.resolve_to_addrs(name, addresses);
    }
    if let Some(proxy) = &route.proxy {
        let proxy = Proxy::all(proxy.uri.as_str()).map_err(|_| refused())?;
        builder = builder.proxy(proxy);
    }
    builder.build().map_err(failed)
}

#[cfg(any(target_os = "android", target_os = "linux", target_os = "macos"))]
fn bound_to_card(
    builder: ClientBuilder,
    device: Option<String>,
) -> Result<ClientBuilder, SourceError> {
    Ok(match device {
        Some(device) => builder.interface(device),
        None => builder,
    })
}

/// This system cannot bind a socket to a card by its name.
#[cfg(not(any(target_os = "android", target_os = "linux", target_os = "macos")))]
fn bound_to_card(
    builder: ClientBuilder,
    device: Option<String>,
) -> Result<ClientBuilder, SourceError> {
    match device {
        Some(_) => Err(refused()),
        None => Ok(builder),
    }
}

fn request(client: &Client, plan: &Plan<'_>) -> Result<wreq::RequestBuilder, SourceError> {
    let builder = client
        .request(plan.method.clone(), plan.url.as_str())
        .headers(own_headers(plan));
    Ok(if plan.body.is_empty() {
        builder
    } else {
        builder.body(plan.body.clone())
    })
}

/// The head, and the body as a stream that owns the client: when the stream is dropped the
/// connection is dropped with it.
fn answer(client: Client, response: Response) -> Answer {
    let status = response.status();
    let headers = response.headers().clone();
    let body = response
        .bytes_stream()
        .map(move |part| {
            let _connection = &client;
            part.map_err(|_| interrupted())
        })
        .boxed();
    Answer {
        status,
        headers,
        body,
    }
}

/// What the normal connection would say for the same trouble. `wreq` reports a failed handshake
/// as a failed connection and names the reason of BoringSSL in the text of the error.
fn failed(error: wreq::Error) -> SourceError {
    if error.is_proxy_auth() {
        return failure("proxy.sign_in");
    }
    let text = format!("{error:?}");
    if text.contains("CERTIFICATE_VERIFY_FAILED") {
        failure("tls.invalid")
    } else if text.contains("SSL routines") {
        failure("tls.failed")
    } else {
        interrupted()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proxy(kind: ProxyKind, host: &str, port: Option<u16>) -> RequestProxy {
        RequestProxy {
            kind,
            host: Some(host.to_owned()),
            port,
            pac_url: None,
            credential: None,
            bypass: Vec::new(),
        }
    }

    fn site() -> Endpoint {
        Endpoint {
            host: "files.test".to_owned(),
            port: 443,
        }
    }

    fn uri(proxy: &RequestProxy) -> String {
        through(proxy, "https", &site()).unwrap().unwrap().uri
    }

    #[test]
    fn a_proxy_without_a_port_has_the_port_of_its_kind_ac3() {
        assert_eq!(
            uri(&proxy(ProxyKind::Http, "p.test", None)),
            "http://p.test:80"
        );
        assert_eq!(
            uri(&proxy(ProxyKind::Socks5, "p.test", None)),
            "socks5h://p.test:1080"
        );
    }

    #[test]
    fn an_address_of_the_sixth_kind_is_written_in_brackets_ac3() {
        let found = uri(&proxy(ProxyKind::Http, "[::1]", Some(3128)));
        assert_eq!(found, "http://[::1]:3128");
    }

    #[test]
    fn the_certificates_of_the_system_are_read_once() {
        let certificates = Certificates::system();
        assert!(certificates.store().is_ok());
        assert!(certificates.store().is_ok());
    }
}
