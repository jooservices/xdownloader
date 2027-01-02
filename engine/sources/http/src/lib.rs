//! HTTP and HTTPS source: probes a link with the first byte, then sends ranges, over the stream of a lane,
//! with HTTP/2 when the server offers it. A request with `options["browser_like"] = true` goes
//! through a connection that sends the TLS handshake of Chrome instead; see `browser`.
mod browser;
mod fetch;
mod header;
mod kerberos;
mod name;
mod ntlm;
mod open;
mod probe;
mod sniff;
mod validator;

use browser::Certificates;
pub use name::file_name;
use ntlm::Refused;
pub use open::{ContentRange, content_range};
pub use sniff::is_page_instead;
pub use validator::{modified_at, validator};
pub use xd_net_kit::Client;

use async_trait::async_trait;
use std::sync::Arc;
use url::Url;
use xd_core::{
    control::Secrets,
    lane::Lane,
    source::{Fit, Probe, Request, Source, SourceError, Transfer},
};

/// Loads ordinary web links over one connection per request: HTTP/2 when the server offers it.
pub struct HttpSource {
    client: Client,
    certificates: Certificates,
    secrets: Option<Arc<dyn Secrets>>,
    refused: Refused,
}

impl HttpSource {
    /// Trusts the certificates of the system.
    pub fn new() -> Self {
        Self::with_client(Client::system(), Certificates::system())
    }

    /// Trusts only this certificate (DER), for example the one of a test server.
    ///
    /// # Errors
    /// When the bytes are not a certificate.
    pub fn trusting(certificate: &[u8]) -> Result<Self, rustls::Error> {
        Ok(Self::with_client(
            Client::trusting(certificate)?,
            Certificates::only(certificate),
        ))
    }

    fn with_client(client: Client, certificates: Certificates) -> Self {
        Self {
            client,
            certificates,
            secrets: None,
            refused: Refused::new(),
        }
    }

    /// Gives the source the store of passwords, for a request with a `credential`. Without it
    /// such a request ends with `source.sign_in` when the server asks for a sign-in.
    #[must_use]
    pub fn with_secrets(mut self, secrets: Arc<dyn Secrets>) -> Self {
        self.secrets = Some(secrets);
        self
    }

    /// Turns HTTP/2 on or off, the setting `http2` of the core. It is on at the start.
    #[must_use]
    pub fn with_h2(mut self, on: bool) -> Self {
        self.client = self.client.with_h2(on);
        self
    }
}

impl std::fmt::Debug for HttpSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpSource")
            .field("secrets", &self.secrets.is_some())
            .finish_non_exhaustive()
    }
}

impl Default for HttpSource {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Source for HttpSource {
    fn id(&self) -> &str {
        "http"
    }

    fn fit(&self, req: &Request) -> Fit {
        match Url::parse(&req.link) {
            Ok(url) if matches!(url.scheme(), "http" | "https") => Fit::Generic,
            _ => Fit::No,
        }
    }

    async fn probe(&self, req: &Request, lane: &dyn Lane) -> Result<Probe, SourceError> {
        probe::probe(self, req, lane).await
    }

    fn transfer(&self) -> Transfer<'_> {
        Transfer::Ranged(self)
    }
}
