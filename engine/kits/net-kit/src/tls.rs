//! Per-download opt-in TLS verification bypass for explicitly consented cURL `-k` requests.
//!
//! Certificate verification is strictly on by default for every connection. Only an individual
//! request that carries [`InsecureTls`] in its `hyper::Request` extensions uses
//! [`insecure_config`]; the shared [`crate::Client`] never stores or defaults to it.
use std::sync::Arc;

use rustls::{
    ClientConfig, DigitallySignedStruct, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{WebPkiSupportedAlgorithms, verify_tls12_signature, verify_tls13_signature},
    pki_types::{CertificateDer, ServerName, UnixTime},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use xd_core::source::Request;

/// Key in `Request::options` that holds per-download TLS options.
pub const TLS_OPTION: &str = "tls";

/// Per-download TLS options stored in `Request::options["tls"]`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TlsOptions {
    /// Skips certificate verification for this download's initial origin only.
    #[serde(default)]
    pub insecure: bool,
}

/// Marker extension placed on a single `hyper::Request` to skip server certificate verification
/// for that request's target connection only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InsecureTls;

/// Returns `true` only when `request.options["tls"]` explicitly opts in with `{"insecure": true}`.
///
/// Missing, `null`, or malformed values fail closed (`false`) so certificate verification stays on.
#[must_use]
pub fn insecure_tls_of(request: &Request) -> bool {
    request
        .options
        .get(TLS_OPTION)
        .and_then(|value| serde_json::from_value::<TlsOptions>(value.clone()).ok())
        .is_some_and(|opts| opts.insecure)
}

/// Canonical JSON value stored under [`TLS_OPTION`] when per-download consent is granted.
#[must_use]
pub fn insecure_tls_value() -> Value {
    json!(TlsOptions { insecure: true })
}

/// Builds a one-off `rustls::ClientConfig` that skips certificate chain and hostname checks while
/// keeping TLS handshake signature verification intact.
pub(crate) fn insecure_config(protocols: &[&[u8]]) -> Arc<ClientConfig> {
    let builder = ClientConfig::builder();
    let verifier = Arc::new(SkipCertVerification::new(
        builder.crypto_provider().signature_verification_algorithms,
    ));
    let mut config = builder
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    config.alpn_protocols = protocols.iter().map(|name| name.to_vec()).collect();
    Arc::new(config)
}

#[derive(Debug)]
struct SkipCertVerification {
    algorithms: WebPkiSupportedAlgorithms,
}

impl SkipCertVerification {
    fn new(algorithms: WebPkiSupportedAlgorithms) -> Self {
        Self { algorithms }
    }
}

impl ServerCertVerifier for SkipCertVerification {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, cert, dss, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, dss, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}
