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
#[derive(Clone, Copy, Serialize, Deserialize, ToSchema)]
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
        let extra = json!({
            "private": self.private, "force": self.force, "proxy": self.proxy,
            "node": self.node, "finished": self.finished, "size": self.size,
        });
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
            options: BTreeMap::from([("capture".to_owned(), extra)]),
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
