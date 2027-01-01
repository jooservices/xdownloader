//! NTLM sign-in of one connection with `sspi`: three steps over the same HTTP/1.1 connection.
//!
//! 1. The request with `Authorization: NTLM <negotiate>`; the answer is `401` with
//!    `WWW-Authenticate: NTLM <challenge>`.
//! 2. The same request with `Authorization: NTLM <authenticate>`. This is the only message that
//!    holds proof of the password. `401` here is a refusal, and the source never tries the same
//!    password at the same origin again.
//! 3. The answer is the real one; its body is read on the same connection.
//!
//! The password lives in the [`Secret`] and in the handshake of `sspi` only. It is never in a
//! header kept anywhere, an error, a `Debug` text or a log.
use crate::{
    HttpSource,
    fetch::{Plan, build_request},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use bytes::Bytes;
use http_body_util::BodyExt;
use hyper::{
    Request as HttpRequest, Response, StatusCode,
    body::Incoming,
    header::{AUTHORIZATION, HeaderMap, HeaderValue, WWW_AUTHENTICATE},
};
use sspi::{
    AuthIdentity, BufferType, ClientRequestFlags, CredentialUse, DataRepresentation, Ntlm,
    SecurityBuffer, SecurityStatus, Sspi, SspiImpl, Username,
};
use std::{
    collections::{HashSet, hash_map::RandomState},
    hash::BuildHasher,
    sync::Mutex,
};
use xd_core::{
    control::{Failure, Secret, SecretError},
    lane::Lane,
    source::SourceError,
};
use xd_net_kit::{Session, interrupted};

/// Who signs in. `domain` is empty when the text has none.
pub(crate) struct Identity {
    pub domain: String,
    pub user: String,
    pub password: Secret,
}

/// Cuts `user:password` or `DOMAIN\user:password`: at the first `:` (the password may hold more),
/// and the account at its first `\`.
pub(crate) fn identity(secret: &Secret) -> Result<Identity, SourceError> {
    let (account, password) = secret.0.split_once(':').ok_or_else(bad_credential)?;
    let (domain, user) = account.split_once('\\').unwrap_or(("", account));
    if user.is_empty() || password.is_empty() {
        return Err(bad_credential());
    }
    Ok(Identity {
        domain: domain.to_owned(),
        user: user.to_owned(),
        password: Secret(password.to_owned()),
    })
}

fn bad_credential() -> SourceError {
    SourceError::Permanent(Failure::new("source.credential"))
}

/// What `sspi` keeps between the messages of one sign-in.
pub(crate) struct Handshake {
    ntlm: Ntlm,
    credentials: <Ntlm as SspiImpl>::CredentialsHandle,
    target: String,
}

impl Handshake {
    /// `host` is the server, for the name of its service.
    pub(crate) fn new(identity: &Identity, host: &str) -> Result<Self, SourceError> {
        let domain = Some(identity.domain.as_str());
        let auth = AuthIdentity {
            username: Username::new(&identity.user, domain).map_err(|_| bad_credential())?,
            password: identity.password.0.clone().into(),
        };
        let mut ntlm = Ntlm::new();
        let credentials = ntlm
            .acquire_credentials_handle()
            .with_credential_use(CredentialUse::Outbound)
            .with_auth_data(&auth)
            .execute(&mut ntlm)
            .map_err(|_| bad_credential())?
            .credentials_handle;
        Ok(Self {
            ntlm,
            credentials,
            target: format!("HTTP/{host}"),
        })
    }

    /// The value after `NTLM ` of the first message.
    pub(crate) fn negotiate(&mut self) -> Result<String, SourceError> {
        self.step(&[])
    }

    /// The value after `NTLM ` of the answer to the challenge of the server (the value after
    /// `NTLM ` of its header).
    pub(crate) fn authenticate(&mut self, challenge: &str) -> Result<String, SourceError> {
        let token = STANDARD.decode(challenge).map_err(|_| bad_response())?;
        self.step(&token)
    }

    fn step(&mut self, token: &[u8]) -> Result<String, SourceError> {
        let mut input = [SecurityBuffer::new(token.to_vec(), BufferType::Token)];
        let mut output = [SecurityBuffer::new(Vec::new(), BufferType::Token)];
        let mut builder = self
            .ntlm
            .initialize_security_context()
            .with_credentials_handle(&mut self.credentials)
            .with_context_requirements(
                ClientRequestFlags::CONFIDENTIALITY | ClientRequestFlags::ALLOCATE_MEMORY,
            )
            .with_target_data_representation(DataRepresentation::Native)
            .with_target_name(&self.target)
            .with_input(&mut input)
            .with_output(&mut output);
        let status = self
            .ntlm
            .initialize_security_context_impl(&mut builder)
            .and_then(|mut generator| generator.resolve_to_result())
            .map_err(|_| bad_response())?
            .status;
        if matches!(
            status,
            SecurityStatus::CompleteAndContinue | SecurityStatus::CompleteNeeded
        ) {
            self.ntlm
                .complete_auth_token(&mut output)
                .map_err(|_| bad_response())?;
        }
        Ok(STANDARD.encode(&output[0].buffer))
    }
}

/// The server sent something that is not a challenge.
fn bad_response() -> SourceError {
    SourceError::Permanent(Failure::new("source.bad_response"))
}

/// Which (sign-in, origin, secret, realm, KDC) a server or a KDC has refused. Only hashes are kept, with a key that
/// exists only in this process, so nothing of a password can be read from it.
pub(crate) struct Refused {
    state: RandomState,
    seen: Mutex<HashSet<u64>>,
}

impl Refused {
    pub(crate) fn new() -> Self {
        Self {
            state: RandomState::new(),
            seen: Mutex::new(HashSet::new()),
        }
    }

    /// `scheme` is the sign-in (`NTLM`, `Negotiate`); `realm` and `kdc` are empty for NTLM.
    pub(crate) fn key(
        &self,
        scheme: &str,
        origin: &str,
        secret: &Secret,
        (realm, kdc): (&str, &str),
    ) -> u64 {
        self.state.hash_one((scheme, origin, &secret.0, realm, kdc))
    }

    pub(crate) fn has(&self, key: u64) -> bool {
        self.seen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(&key)
    }

    pub(crate) fn add(&self, key: u64) {
        self.seen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(key);
    }
}

/// Whether the server offers the scheme `NTLM` (alone, or in a list of challenges).
pub(crate) fn offers_ntlm(headers: &HeaderMap) -> bool {
    offers(headers, "NTLM")
}

/// Whether the server offers `scheme` (alone, or in a list of challenges).
pub(crate) fn offers(headers: &HeaderMap, scheme: &str) -> bool {
    challenges(headers).any(|challenge| token_after(challenge, scheme).is_some())
}

fn challenges(headers: &HeaderMap) -> impl Iterator<Item = &str> {
    headers
        .get_all(WWW_AUTHENTICATE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
}

/// The token after `scheme `, or an empty text for the scheme alone. `None` for any other scheme.
fn token_after<'a>(challenge: &'a str, scheme: &str) -> Option<&'a str> {
    let challenge = challenge.trim();
    let (name, token) = challenge.split_once(' ').unwrap_or((challenge, ""));
    name.eq_ignore_ascii_case(scheme).then(|| token.trim())
}

/// The message of the server: `<scheme> <token>`; the token.
pub(crate) fn challenge_of(headers: &HeaderMap, scheme: &str) -> Option<String> {
    challenges(headers)
        .filter_map(|challenge| token_after(challenge, scheme))
        .find(|token| !token.is_empty())
        .map(str::to_owned)
}

impl HttpSource {
    /// Signs in the connection of `plan` with the secret `reference` and returns the real answer.
    /// `plan` is the request the server answered with `401 NTLM`.
    pub(crate) async fn sign_in_ntlm(
        &self,
        reference: &str,
        plan: &Plan<'_>,
        lane: &dyn Lane,
    ) -> Result<Response<Incoming>, SourceError> {
        let store = self.secrets.as_ref().ok_or(SourceError::AuthRequired)?;
        let secret = store.open(reference).await.map_err(secret_failure)?;
        let origin = plan.url.origin().ascii_serialization();
        let key = self.refused.key("NTLM", &origin, &secret, ("", ""));
        if self.refused.has(key) {
            return Err(SourceError::AuthRequired);
        }
        let identity = identity(&secret)?;
        let mut handshake = Handshake::new(&identity, plan.url.host_str().unwrap_or_default())?;
        let mut session = self.client.session(lane, &build_request(plan)).await?;
        let first = signed(&mut session, plan, &handshake.negotiate()?).await?;
        if first.status() != StatusCode::UNAUTHORIZED {
            return Ok(first);
        }
        let challenge = challenge_of(first.headers(), "NTLM");
        read_to_end(first).await?;
        let challenge = challenge.ok_or(SourceError::AuthRequired)?;
        let answer = signed(&mut session, plan, &handshake.authenticate(&challenge)?).await?;
        if answer.status() == StatusCode::UNAUTHORIZED {
            self.refused.add(key);
            return Err(SourceError::AuthRequired);
        }
        Ok(answer)
    }
}

/// One request of the sign-in. The header lives only in this request.
async fn signed(
    session: &mut Session,
    plan: &Plan<'_>,
    token: &str,
) -> Result<Response<Incoming>, SourceError> {
    session.send(authorized(plan, "NTLM", token)?).await
}

/// The request of `plan` with `Authorization: <scheme> <token>`, for this one request.
pub(crate) fn authorized(
    plan: &Plan<'_>,
    scheme: &str,
    token: &str,
) -> Result<HttpRequest<Bytes>, SourceError> {
    let mut request: HttpRequest<Bytes> = build_request(plan);
    let value = HeaderValue::from_str(&format!("{scheme} {token}")).map_err(|_| bad_response())?;
    request.headers_mut().insert(AUTHORIZATION, value);
    Ok(request)
}

/// The connection takes the next request only when the body of this answer is gone.
async fn read_to_end(response: Response<Incoming>) -> Result<(), SourceError> {
    response
        .into_body()
        .collect()
        .await
        .map(|_| ())
        .map_err(|_| interrupted())
}

pub(crate) fn secret_failure(error: SecretError) -> SourceError {
    let code = match error {
        SecretError::Locked => "secrets.locked",
        SecretError::Missing => "secrets.missing",
        SecretError::Denied => "secrets.denied",
    };
    SourceError::Permanent(Failure::new(code))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cut(text: &str) -> (String, String, String) {
        let id = identity(&Secret(text.to_owned())).unwrap();
        (id.domain, id.user, id.password.0)
    }

    fn triple(domain: &str, user: &str, password: &str) -> (String, String, String) {
        (domain.to_owned(), user.to_owned(), password.to_owned())
    }

    #[test]
    fn the_text_is_cut_at_the_first_colon_and_the_first_backslash_ac1() {
        assert_eq!(cut("alice:Passw0rd!x1"), triple("", "alice", "Passw0rd!x1"));
        assert_eq!(
            cut("XDL\\alice:Passw0rd!x1"),
            triple("XDL", "alice", "Passw0rd!x1")
        );
        assert_eq!(cut("XDL\\alice:pa:ss"), triple("XDL", "alice", "pa:ss"));
        assert_eq!(cut("alice:pa\\ss"), triple("", "alice", "pa\\ss"));
    }

    #[test]
    fn a_bad_text_is_source_credential_ac1() {
        for text in ["alice", ":pw", "alice:", "XDL\\:pw", "", ":"] {
            match identity(&Secret(text.to_owned())) {
                Err(SourceError::Permanent(failure)) => {
                    assert_eq!(failure.code, "source.credential", "{text}");
                }
                _ => panic!("{text} must be refused"),
            }
        }
    }

    #[test]
    fn a_user_that_sspi_cannot_name_is_source_credential() {
        let id = identity(&Secret("XDL\\a\\b:pw".to_owned())).unwrap();
        match Handshake::new(&id, "host") {
            Err(SourceError::Permanent(failure)) => assert_eq!(failure.code, "source.credential"),
            _ => panic!("must be refused"),
        }
    }

    #[test]
    fn the_first_message_is_a_negotiate_message_and_a_bad_challenge_is_refused() {
        let id = identity(&Secret("XDL\\alice:Passw0rd!x1".to_owned())).unwrap();
        let mut handshake = Handshake::new(&id, "dc.xdl.test").unwrap();
        let negotiate = STANDARD.decode(handshake.negotiate().unwrap()).unwrap();
        assert_eq!(&negotiate[..8], b"NTLMSSP\0");
        assert_eq!(negotiate[8], 1);
        for challenge in ["***not base64***", "AAAA"] {
            match handshake.authenticate(challenge) {
                Err(SourceError::Permanent(failure)) => {
                    assert_eq!(failure.code, "source.bad_response");
                }
                _ => panic!("{challenge} must be refused"),
            }
        }
    }

    #[test]
    fn the_schemes_of_the_server_are_read_from_every_header_and_list() {
        let mut headers = HeaderMap::new();
        assert!(!offers_ntlm(&headers));
        for value in ["Basic realm=\"a, ntlm\"", "Negotiate", "Digest realm=\"x\""] {
            headers.append(WWW_AUTHENTICATE, HeaderValue::from_static(value));
        }
        assert!(!offers_ntlm(&headers));
        assert_eq!(challenge_of(&headers, "NTLM"), None);
        headers.append(
            WWW_AUTHENTICATE,
            HeaderValue::from_static("Negotiate, nTlM"),
        );
        assert!(offers_ntlm(&headers));
        assert_eq!(challenge_of(&headers, "NTLM"), None);
        headers.append(
            WWW_AUTHENTICATE,
            HeaderValue::from_static("NTLM  TlRMTVNTUA== "),
        );
        assert_eq!(
            challenge_of(&headers, "NTLM").as_deref(),
            Some("TlRMTVNTUA==")
        );
    }

    #[test]
    fn a_refusal_is_kept_for_the_same_origin_and_secret_only() {
        let refused = Refused::new();
        let (secret, other) = (Secret("a:b".to_owned()), Secret("a:c".to_owned()));
        let none = ("", "");
        let key = refused.key("NTLM", "http://h:1", &secret, none);
        assert!(!refused.has(key));
        refused.add(key);
        assert!(refused.has(refused.key("NTLM", "http://h:1", &secret, none)));
        assert!(!refused.has(refused.key("NTLM", "http://h:2", &secret, none)));
        assert!(!refused.has(refused.key("NTLM", "http://h:1", &other, none)));
        assert!(!refused.has(refused.key("Negotiate", "http://h:1", &secret, none)));
        assert!(!refused.has(refused.key("NTLM", "http://h:1", &secret, ("R", "k:88"))));
    }
}
