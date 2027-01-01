//! Kerberos sign-in with `sspi::Negotiate` (SPNEGO), for a request with a domain account and its
//! password.
//!
//! 1. The unsigned request was answered `401` with `WWW-Authenticate: Negotiate` (`fetch.rs`).
//! 2. The KDC gives a ticket for `HTTP/<host>`; every message goes through the lane. The same
//!    request is sent with `Authorization: Negotiate <token>`.
//! 3. Every answer other than `401` must carry the final token of the server (mutual
//!    authentication) that `sspi` accepts; without it the body is never used.
//!
//! There is no connection state, so no session: every request signs in on its own and nothing is
//! cached. The password lives in the [`Secret`] and in `sspi` only; it reaches the KDC inside the
//! proof `sspi` builds, never in clear.
use crate::{
    HttpSource,
    fetch::{Plan, bad_response},
    ntlm::{authorized, challenge_of, identity, offers, secret_failure},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use hyper::{Response, StatusCode, body::Incoming, header::HeaderMap};
use sspi::{
    AuthIdentity, BufferType, ClientRequestFlags, CredentialUse, DataRepresentation, Error,
    ErrorKind, Negotiate, NegotiateConfig, SecurityBuffer, SecurityStatus, Sspi, SspiImpl,
    Username,
    generator::{GeneratorState, NetworkRequest},
    network_client::NetworkProtocol,
};
use std::collections::BTreeMap;
use url::{Host, Url};
use xd_core::{
    control::{Failure, Secret},
    lane::{Endpoint, Lane},
    source::SourceError,
};
use xd_net_kit::exchange;

/// The key of `Request::options` that holds the settings.
pub(crate) const KERBEROS_OPTION: &str = "kerberos";

/// The name the client gives to its computer in the messages to the KDC.
const COMPUTER: &str = "xdownloader";

/// What the domain needs to know: the realm as the KDC knows it, and where the KDC is.
pub(crate) struct Settings {
    pub realm: String,
    pub kdc: Endpoint,
}

/// The settings of `options["kerberos"]`. `None`: there are none.
///
/// # Errors
/// `source.credential` when the value is not `{"realm": text, "kdc": "tcp://host[:port]"}`.
pub(crate) fn settings(
    options: &BTreeMap<String, serde_json::Value>,
) -> Result<Option<Settings>, SourceError> {
    let Some(value) = options.get(KERBEROS_OPTION) else {
        return Ok(None);
    };
    let read = |key: &str| {
        let text = value.get(key)?.as_str()?;
        (!text.is_empty()).then_some(text)
    };
    let parsed = read("realm").zip(read("kdc")).and_then(|(realm, kdc)| {
        Some(Settings {
            realm: realm.to_owned(),
            kdc: endpoint(kdc)?,
        })
    });
    parsed.map(Some).ok_or_else(bad_credential)
}

/// `tcp://host` or `tcp://host:port`, port 88 when there is none. Nothing else.
fn endpoint(text: &str) -> Option<Endpoint> {
    let url = Url::parse(text).ok()?;
    let plain = url.scheme() == "tcp"
        && matches!(url.path(), "" | "/")
        && url.query().is_none()
        && url.fragment().is_none()
        && url.username().is_empty()
        && url.password().is_none();
    let host = match url.host()? {
        Host::Domain(name) => name.to_owned(),
        Host::Ipv4(address) => address.to_string(),
        Host::Ipv6(address) => address.to_string(),
    };
    (plain && !host.is_empty()).then(|| Endpoint {
        host,
        port: url.port().unwrap_or(88),
    })
}

fn bad_credential() -> SourceError {
    SourceError::Permanent(Failure::new("source.credential"))
}

/// Whether the server offers the scheme `Negotiate`.
pub(crate) fn offers_negotiate(headers: &HeaderMap) -> bool {
    offers(headers, "Negotiate")
}

/// Carries the messages of `sspi` to the KDC through the lane, and keeps the error of the
/// transport, which `sspi` cannot carry.
struct Kdc<'a> {
    lane: &'a dyn Lane,
    endpoint: &'a Endpoint,
    failed: Option<SourceError>,
}

impl Kdc<'_> {
    async fn send(&mut self, request: &NetworkRequest) -> sspi::Result<Vec<u8>> {
        let answer = if request.protocol == NetworkProtocol::Tcp {
            exchange(self.lane, self.endpoint, &request.data).await
        } else {
            Err(bad_response())
        };
        answer.map_err(|error| {
            self.failed = Some(error);
            Error::new(
                ErrorKind::NoAuthenticatingAuthority,
                "the KDC is not reachable",
            )
        })
    }
}

/// What `sspi` keeps between the messages of one sign-in.
struct Handshake {
    negotiate: Negotiate,
    credentials: <Negotiate as SspiImpl>::CredentialsHandle,
    target: String,
}

impl Handshake {
    fn new(
        user: &str,
        password: &Secret,
        settings: &Settings,
        host: &str,
    ) -> Result<Self, SourceError> {
        let auth = AuthIdentity {
            username: Username::new_upn(user, &settings.realm).map_err(|_| bad_credential())?,
            password: password.0.clone().into(),
        };
        let kerberos = sspi::KerberosConfig::new_with_kdc_url(
            &format!("tcp://{}:{}", settings.kdc.host, settings.kdc.port),
            COMPUTER.to_owned(),
        );
        let config = NegotiateConfig::new(
            Box::new(kerberos),
            Some("kerberos,!ntlm".to_owned()),
            COMPUTER.to_owned(),
        );
        let mut negotiate = Negotiate::new_client(config).map_err(|_| bad_credential())?;
        let credentials = negotiate
            .acquire_credentials_handle()
            .with_credential_use(CredentialUse::Outbound)
            .with_auth_data(&auth.into())
            .execute(&mut negotiate)
            .map_err(|_| bad_credential())?
            .credentials_handle;
        Ok(Self {
            negotiate,
            credentials,
            target: format!("HTTP/{}", host.to_ascii_lowercase()),
        })
    }

    /// One step: what the server sent (nothing at the start) in, the token for the server and
    /// the status out. An error is a refusal of `sspi`, which the KDC or the token caused.
    async fn step(
        &mut self,
        token: &[u8],
        kdc: &mut Kdc<'_>,
    ) -> sspi::Result<(Vec<u8>, SecurityStatus)> {
        let mut input = [SecurityBuffer::new(token.to_vec(), BufferType::Token)];
        let mut output = [SecurityBuffer::new(Vec::new(), BufferType::Token)];
        let status = self.run(&mut input, &mut output, kdc).await?;
        Ok((std::mem::take(&mut output[0].buffer), status))
    }

    async fn run(
        &mut self,
        input: &mut [SecurityBuffer],
        output: &mut [SecurityBuffer],
        kdc: &mut Kdc<'_>,
    ) -> sspi::Result<SecurityStatus> {
        let mut builder = self
            .negotiate
            .initialize_security_context()
            .with_credentials_handle(&mut self.credentials)
            .with_context_requirements(ClientRequestFlags::MUTUAL_AUTH)
            .with_target_data_representation(DataRepresentation::Native)
            .with_target_name(&self.target)
            .with_input(input)
            .with_output(output);
        let mut generator = self
            .negotiate
            .initialize_security_context_impl(&mut builder)?;
        let mut state = generator.start();
        loop {
            match state {
                GeneratorState::Suspended(request) => {
                    state = generator.resume(kdc.send(&request).await);
                }
                GeneratorState::Completed(result) => return Ok(result?.status),
            }
        }
    }
}

impl HttpSource {
    /// Signs in the request of `plan` with the secret `reference` and returns the real answer.
    /// `plan` is the request the server answered with `401 Negotiate`.
    pub(crate) async fn sign_in_kerberos(
        &self,
        reference: &str,
        settings: &Settings,
        plan: &Plan<'_>,
        lane: &dyn Lane,
    ) -> Result<Response<Incoming>, SourceError> {
        let store = self.secrets.as_ref().ok_or(SourceError::AuthRequired)?;
        let secret = store.open(reference).await.map_err(secret_failure)?;
        let origin = plan.url.origin().ascii_serialization();
        let kdc_text = format!("{}:{}", settings.kdc.host, settings.kdc.port);
        let key = self
            .refused
            .key("Negotiate", &origin, &secret, (&settings.realm, &kdc_text));
        if self.refused.has(key) {
            return Err(SourceError::AuthRequired);
        }
        let identity = identity(&secret)?;
        let host = plan.url.host_str().unwrap_or_default();
        let mut handshake = Handshake::new(&identity.user, &identity.password, settings, host)?;
        let mut kdc = Kdc {
            lane,
            endpoint: &settings.kdc,
            failed: None,
        };
        let ticket = match handshake.step(&[], &mut kdc).await {
            Ok((token, _)) if !token.is_empty() => token,
            Ok(_) => return Err(bad_response()),
            Err(_) => {
                let error = kdc.failed.take().unwrap_or_else(|| {
                    self.refused.add(key);
                    SourceError::AuthRequired
                });
                return Err(error);
            }
        };
        let request = authorized(plan, "Negotiate", &STANDARD.encode(ticket))?;
        let response = self.client.send(lane, request).await?;
        if response.status() == StatusCode::UNAUTHORIZED {
            self.refused.add(key);
            return Err(SourceError::AuthRequired);
        }
        finish(&mut handshake, &mut kdc, &response).await?;
        Ok(response)
    }
}

/// Mutual authentication: the answer must hold the final token, and `sspi` must accept it as the
/// last message.
async fn finish(
    handshake: &mut Handshake,
    kdc: &mut Kdc<'_>,
    response: &Response<Incoming>,
) -> Result<(), SourceError> {
    let token = challenge_of(response.headers(), "Negotiate")
        .and_then(|text| STANDARD.decode(text).ok())
        .ok_or_else(bad_response)?;
    match handshake.step(&token, kdc).await {
        Ok((_, SecurityStatus::Ok)) => Ok(()),
        _ => Err(bad_response()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyper::header::{HeaderValue, WWW_AUTHENTICATE};
    use serde_json::json;

    fn read(value: serde_json::Value) -> Result<Option<(String, String, u16)>, String> {
        let mut options = BTreeMap::new();
        options.insert(KERBEROS_OPTION.to_owned(), value);
        settings(&options)
            .map(|found| found.map(|s| (s.realm, s.kdc.host, s.kdc.port)))
            .map_err(|error| match error {
                SourceError::Permanent(failure) => failure.code,
                other => format!("{other:?}"),
            })
    }

    fn found(realm: &str, host: &str, port: u16) -> Result<Option<(String, String, u16)>, String> {
        Ok(Some((realm.to_owned(), host.to_owned(), port)))
    }

    #[test]
    fn the_settings_are_read_with_the_default_port_ac1() {
        let kdc = |text: &str| json!({"realm": "XDL.TEST", "kdc": text});
        assert_eq!(
            read(kdc("tcp://dc.xdl.test:88")),
            found("XDL.TEST", "dc.xdl.test", 88)
        );
        assert_eq!(
            read(kdc("tcp://10.0.0.5")),
            found("XDL.TEST", "10.0.0.5", 88)
        );
        assert_eq!(
            read(kdc("tcp://[::1]:8888")),
            found("XDL.TEST", "::1", 8888)
        );
        assert_eq!(read(kdc("tcp://dc/")), found("XDL.TEST", "dc", 88));
        let none = settings(&BTreeMap::new()).unwrap_or_else(|_| panic!("no option is fine"));
        assert!(none.is_none());
    }

    #[test]
    fn a_bad_value_is_source_credential_ac1() {
        let bad = [
            json!({"realm": "XDL.TEST", "kdc": "udp://dc:88"}),
            json!({"realm": "XDL.TEST", "kdc": "dc.xdl.test:88"}),
            json!({"realm": "XDL.TEST", "kdc": "tcp://"}),
            json!({"realm": "XDL.TEST", "kdc": "tcp://dc/path"}),
            json!({"realm": "XDL.TEST", "kdc": "tcp://dc?x=1"}),
            json!({"realm": "XDL.TEST", "kdc": "tcp://dc#x"}),
            json!({"realm": "XDL.TEST", "kdc": "tcp://user:pw@dc"}),
            json!({"realm": "XDL.TEST", "kdc": "tcp://dc:0x"}),
            json!({"realm": "", "kdc": "tcp://dc"}),
            json!({"realm": "XDL.TEST", "kdc": ""}),
            json!({"realm": "XDL.TEST"}),
            json!({"kdc": "tcp://dc"}),
            json!({"realm": 1, "kdc": "tcp://dc"}),
            json!("tcp://dc"),
            json!(null),
            json!([]),
        ];
        for value in bad {
            assert_eq!(
                read(value.clone()),
                Err("source.credential".to_owned()),
                "{value}"
            );
        }
    }

    #[test]
    fn negotiate_is_found_in_any_header_and_list() {
        let mut headers = HeaderMap::new();
        assert!(!offers_negotiate(&headers));
        headers.append(
            WWW_AUTHENTICATE,
            HeaderValue::from_static("Basic realm=\"x\""),
        );
        headers.append(WWW_AUTHENTICATE, HeaderValue::from_static("NTLM"));
        assert!(!offers_negotiate(&headers));
        headers.append(
            WWW_AUTHENTICATE,
            HeaderValue::from_static("Digest, negotiate"),
        );
        assert!(offers_negotiate(&headers));
    }

    struct NoLane;

    #[async_trait::async_trait]
    impl Lane for NoLane {
        fn id(&self) -> &str {
            "none"
        }

        async fn lookup(
            &self,
            _host: &str,
        ) -> Result<Option<Vec<std::net::IpAddr>>, xd_core::lane::LaneError> {
            Ok(None)
        }

        async fn connect(
            &self,
            _to: &Endpoint,
        ) -> Result<Box<dyn xd_core::lane::Stream>, xd_core::lane::LaneError> {
            panic!("a protocol other than TCP must not open a connection");
        }
    }

    #[tokio::test]
    async fn a_protocol_other_than_tcp_is_bad_response_and_opens_no_connection() {
        let endpoint = Endpoint {
            host: "dc.xdl.test".to_owned(),
            port: 88,
        };
        let mut kdc = Kdc {
            lane: &NoLane,
            endpoint: &endpoint,
            failed: None,
        };
        let request = NetworkRequest {
            protocol: NetworkProtocol::Udp,
            url: Url::parse("udp://dc.xdl.test:88").unwrap(),
            data: vec![0, 0, 0, 0],
        };
        assert!(kdc.send(&request).await.is_err());
        match kdc.failed {
            Some(SourceError::Permanent(failure)) => {
                assert_eq!(failure.code, "source.bad_response")
            }
            other => panic!("{other:?}"),
        }
    }
}
