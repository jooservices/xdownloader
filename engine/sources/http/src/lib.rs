//! HTTP and HTTPS source: probes a link with the first byte, then sends ranges, over the stream of a lane,
//! with HTTP/2 when the server offers it.
mod client;
mod fetch;
mod header;
mod name;
mod open;
mod probe;
mod sniff;
mod validator;

pub use client::Client;
pub use name::file_name;
pub use open::{ContentRange, content_range};
pub use sniff::is_page_instead;
pub use validator::{modified_at, validator};

use async_trait::async_trait;
use url::Url;
use xd_core::{
    lane::Lane,
    source::{Fit, Probe, Request, Source, SourceError, Transfer},
};

/// Loads ordinary web links over one connection per request: HTTP/2 when the server offers it.
pub struct HttpSource {
    client: Client,
}

impl HttpSource {
    /// Trusts the certificates of the system.
    pub fn new() -> Self {
        Self {
            client: Client::system(),
        }
    }

    /// Trusts only this certificate (DER), for example the one of a test server.
    ///
    /// # Errors
    /// When the bytes are not a certificate.
    pub fn trusting(certificate: &[u8]) -> Result<Self, rustls::Error> {
        Ok(Self {
            client: Client::trusting(certificate)?,
        })
    }

    /// Turns HTTP/2 on or off, the setting `http2` of the core. It is on at the start.
    #[must_use]
    pub fn with_h2(mut self, on: bool) -> Self {
        self.client = self.client.with_h2(on);
        self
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
