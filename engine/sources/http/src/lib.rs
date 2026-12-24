//! HTTP and HTTPS source: probes a link with the first byte, then sends ranges, over the stream of a lane.
mod fetch;
mod header;
mod name;
mod open;
mod probe;
mod validator;

pub use name::file_name;
pub use open::{ContentRange, content_range};
pub use validator::{modified_at, validator};

use async_trait::async_trait;
use rustls::{ClientConfig, RootCertStore, pki_types::CertificateDer};
use std::sync::Arc;
use url::Url;
use xd_core::{
    lane::Lane,
    source::{Fit, Probe, Request, Source, SourceError, Transfer},
};

/// Loads ordinary web links over one connection per request.
pub struct HttpSource {
    tls: Arc<ClientConfig>,
}

impl HttpSource {
    /// Trusts the certificates of the system.
    pub fn new() -> Self {
        let mut roots = RootCertStore::empty();
        roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
        Self::with_roots(roots)
    }

    /// Trusts only this certificate (DER), for example the one of a test server.
    ///
    /// # Errors
    /// When the bytes are not a certificate.
    pub fn trusting(certificate: &[u8]) -> Result<Self, rustls::Error> {
        let mut roots = RootCertStore::empty();
        roots.add(CertificateDer::from(certificate.to_vec()))?;
        Ok(Self::with_roots(roots))
    }

    fn with_roots(roots: RootCertStore) -> Self {
        let mut config = ClientConfig::builder()
            .with_root_certificates(roots)
            .with_no_client_auth();
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        Self {
            tls: Arc::new(config),
        }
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
