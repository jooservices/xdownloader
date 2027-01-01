//! What the extension sends for a click, and the download that is made of it.
use std::collections::BTreeMap;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use bytes::Bytes;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use utoipa::ToSchema;
use xd_core::control::{Desired, New, Plan, Target};
use xd_core::source::Request;

use super::link::well_formed;
use super::policy::{Seen, seen_from_capture};
use crate::schema::{number, text};

/// A header of the request of the browser.
#[derive(Clone, Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Header {
    /// Header name.
    pub name: String,
    /// Header value.
    pub value: String,
}

/// The kinds of proxy.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum ProxyKind {
    /// HTTP.
    Http,
    /// HTTPS.
    Https,
    /// SOCKS 4.
    Socks4,
    /// SOCKS 5.
    Socks5,
    /// The proxy of the system.
    System,
    /// A script.
    Pac,
}

impl From<ProxyKind> for xd_net_kit::ProxyKind {
    fn from(kind: ProxyKind) -> Self {
        match kind {
            ProxyKind::Http => Self::Http,
            ProxyKind::Https => Self::Https,
            ProxyKind::Socks4 => Self::Socks4,
            ProxyKind::Socks5 => Self::Socks5,
            ProxyKind::System => Self::System,
            ProxyKind::Pac => Self::Pac,
        }
    }
}

/// The proxy that the browser used.
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Proxy {
    #[serde(rename = "type")]
    kind: ProxyKind,
    #[schema(nullable = false)]
    host: Option<String>,
    #[schema(nullable = false)]
    port: Option<u32>,
    #[schema(nullable = false)]
    pac_url: Option<String>,
    #[schema(nullable = false)]
    credential: Option<String>,
    bypass: Vec<String>,
}

impl std::fmt::Debug for Proxy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let host = self
            .host
            .as_deref()
            .map(|h| h.rsplit('@').next().unwrap_or(h));
        f.debug_struct("Proxy")
            .field("kind", &self.kind)
            .field("host", &host)
            .field("port", &self.port)
            .field("has_pac_url", &self.pac_url.is_some())
            .field("has_credential", &self.credential.is_some())
            .field("bypass_len", &self.bypass.len())
            .finish()
    }
}

impl Proxy {
    /// Validates and converts into the network-kit proxy option, scrubbing any inline or
    /// referenced credentials so secrets are never stored in `Request::options`.
    fn into_net_proxy(self) -> Result<(Self, xd_net_kit::Proxy), &'static str> {
        let port = parse_port(self.port)?;
        let has_cred =
            self.credential.is_some() || self.host.as_deref().is_some_and(|h| h.contains('@'));
        let host = clean_host(self.kind, self.host.as_deref(), has_cred)?;
        let pac_url = self.pac_url.filter(|u| !u.contains('@'));
        let sanitized = Self {
            kind: self.kind,
            host: host.clone(),
            port: port.map(u32::from),
            pac_url: pac_url.clone(),
            credential: None,
            bypass: self.bypass.clone(),
        };
        let net = xd_net_kit::Proxy {
            kind: self.kind.into(),
            host,
            port,
            pac_url,
            credential: has_cred.then(String::new),
            bypass: self.bypass,
        };
        Ok((sanitized, net))
    }
}

fn parse_port(port: Option<u32>) -> Result<Option<u16>, &'static str> {
    let Some(raw) = port else {
        return Ok(None);
    };
    let value = u16::try_from(raw).ok().filter(|&p| p > 0).ok_or("proxy")?;
    Ok(Some(value))
}

fn clean_host(
    kind: ProxyKind,
    raw: Option<&str>,
    has_cred: bool,
) -> Result<Option<String>, &'static str> {
    if matches!(kind, ProxyKind::System | ProxyKind::Pac) {
        return Ok(None);
    }
    let host = raw.map(str::trim).unwrap_or_default();
    let bare = host.rsplit('@').next().unwrap_or(host);
    if has_cred {
        return Ok((!bare.is_empty()).then(|| bare.to_owned()));
    }
    let invalid = bare.is_empty()
        || bare
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '/' | '?' | '#'));
    if invalid {
        return Err("proxy");
    }
    Ok(Some(bare.to_owned()))
}

/// Refusal reason when a captured request carries a proxy that cannot be used by the engine
/// (`proxy.refused` for PAC, `proxy.sign_in` for authenticated proxies).
#[must_use]
pub fn proxy_refusal(request: &Request) -> Option<&'static str> {
    match xd_net_kit::proxy_of(request) {
        Ok(None) => None,
        Ok(Some(proxy)) if proxy.kind == xd_net_kit::ProxyKind::Pac => Some("proxy.refused"),
        Ok(Some(proxy)) if proxy.credential.is_some() => Some("proxy.sign_in"),
        Ok(Some(_)) => None,
        Err(_) => Some("proxy.refused"),
    }
}

/// A file that the browser keeps until it is complete.
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Finished {
    path: String,
    size: u64,
}

/// The body of `POST /captures`.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CaptureInput {
    link: String,
    method: String,
    page: String,
    headers: Vec<Header>,
    #[schema(nullable = false)]
    body_base64: Option<String>,
    #[schema(schema_with = number)]
    size: Option<u64>,
    #[schema(schema_with = text)]
    name: Option<String>,
    private: bool,
    #[schema(nullable = false)]
    force: Option<bool>,
    #[schema(nullable = false)]
    proxy: Option<Proxy>,
    #[schema(nullable = false)]
    node: Option<String>,
    #[schema(nullable = false)]
    finished: Option<Finished>,
}

impl CaptureInput {
    /// Returns the policy check input `(Seen, page)` unless the caller explicitly set `force: true`.
    #[must_use]
    pub fn policy_seen(&self) -> Option<(Seen, String)> {
        if self.force == Some(true) {
            return None;
        }
        let seen = seen_from_capture(
            &self.link,
            &self.method,
            self.name.as_deref(),
            self.size,
            self.private,
        );
        Some((seen, self.page.clone()))
    }

    /// The download to add, or the name of the field that is wrong.
    ///
    /// # Errors
    /// `link`, `method` or `body_base64`.
    pub fn into_new(self, owner: &str) -> Result<New, &'static str> {
        if !well_formed(&self.link) {
            return Err("link");
        }
        if self.method.is_empty() {
            return Err("method");
        }
        let body = self
            .body_base64
            .as_deref()
            .map(|text| STANDARD.decode(text))
            .transpose()
            .map_err(|_| "body_base64")?;
        let (safe_proxy, net_proxy) = match self.proxy {
            Some(proxy) => {
                let (safe, net) = proxy.into_net_proxy()?;
                (Some(safe), Some(net))
            }
            None => (None, None),
        };
        let extra = json!({
            "private": self.private, "force": self.force, "proxy": safe_proxy,
            "node": self.node, "finished": self.finished, "size": self.size,
        });
        let mut options = BTreeMap::from([("capture".to_owned(), extra)]);
        if let Some(proxy) = net_proxy {
            options.insert(xd_net_kit::PROXY_OPTION.to_owned(), json!(proxy));
        }
        let request = Request {
            link: self.link,
            method: self.method,
            page: Some(self.page).filter(|page| !page.is_empty()),
            headers: self
                .headers
                .into_iter()
                .map(|h| (h.name, h.value))
                .collect(),
            body: body.map(Bytes::from),
            options,
            ..Request::default()
        };
        Ok(New {
            request,
            target: Target {
                name: self.name,
                ..Target::default()
            },
            desired: Desired::Running,
            owner: owner.to_owned(),
            by: "extension".to_owned(),
            group: None,
            plan: Plan::default(),
        })
    }
}

/// The key of a click when the extension sent none: SHA-256 of method, link and body, in hex.
pub fn key_of(request: &Request) -> String {
    let mut hash = Sha256::new();
    hash.update(format!("{}\n{}\n", request.method, request.link));
    hash.update(request.body.as_deref().unwrap_or_default());
    hash.finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
