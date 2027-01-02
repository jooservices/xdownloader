//! HTTP password sign-in. The fetcher chooses one scheme after a same-origin 401.
use crate::{
    HttpSource,
    fetch::{Plan, build_request},
    ntlm::{identity, secret_failure},
};
use hyper::{
    HeaderMap, Response, StatusCode,
    body::Incoming,
    header::{AUTHORIZATION, HeaderValue, WWW_AUTHENTICATE},
};
use xd_core::{
    control::{Failure, Secret},
    lane::Lane,
    source::{Request, SourceError},
};

pub mod basic;
pub mod digest;

/// Builds the value of one `Authorization` header from a server challenge.
pub trait Authenticate: Send {
    /// Returns one header value, or `None` when the challenge cannot be answered or this
    /// authenticator has already answered once.
    fn answer(
        &mut self,
        challenge: &str,
        method: &str,
        uri: &str,
        user: &str,
        secret: &Secret,
    ) -> Option<String>;
}

impl HttpSource {
    /// Answers a Basic or Digest challenge with one secret-bearing request to the link's origin.
    pub(crate) async fn sign_in_password(
        &self,
        reference: &str,
        scheme: &str,
        challenge: &str,
        authenticator: &mut dyn Authenticate,
        plan: &Plan<'_>,
        lane: &dyn Lane,
    ) -> Result<Response<Incoming>, SourceError> {
        let store = self.secrets.as_ref().ok_or(SourceError::AuthRequired)?;
        let secret = store.open(reference).await.map_err(secret_failure)?;
        let origin = plan.url.origin().ascii_serialization();
        let key = self.refused.key(scheme, &origin, &secret, ("", ""));
        if self.refused.has(key) {
            return Err(SourceError::AuthRequired);
        }
        let identity = identity(&secret)?;
        let user = if identity.domain.is_empty() {
            identity.user
        } else {
            format!("{}\\{}", identity.domain, identity.user)
        };
        let uri = request_uri(plan.url);
        let answer = authenticator
            .answer(
                challenge,
                plan.method.as_str(),
                &uri,
                &user,
                &identity.password,
            )
            .ok_or(SourceError::AuthRequired)?;
        let mut request = build_request(plan);
        let value = HeaderValue::from_str(&answer).map_err(|_| bad_answer())?;
        request.headers_mut().insert(AUTHORIZATION, value);
        let response = self.client.send(lane, request).await?;
        if response.status() == StatusCode::UNAUTHORIZED {
            self.refused.add(key);
            return Err(SourceError::AuthRequired);
        }
        Ok(response)
    }
}

/// `SiteRule.allow_basic_over_http`, carried as a bool in the HTTP request options.
pub(crate) fn allow_basic_over_http(req: &Request) -> bool {
    req.options
        .get("allow_basic_over_http")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
}

fn request_uri(url: &url::Url) -> String {
    let mut uri = if url.path().is_empty() {
        "/".to_owned()
    } else {
        url.path().to_owned()
    };
    if let Some(query) = url.query() {
        uri.push('?');
        uri.push_str(query);
    }
    uri
}

fn bad_answer() -> SourceError {
    SourceError::Permanent(Failure::new("source.bad_response"))
}

/// The first challenge for `scheme`, including its parameters.
pub(crate) fn challenge(headers: &HeaderMap, scheme: &str) -> Option<String> {
    challenges(headers, scheme).into_iter().next()
}

/// Every challenge for `scheme`, preserving parameters across comma-separated values.
pub(crate) fn challenges(headers: &HeaderMap, scheme: &str) -> Vec<String> {
    headers
        .get_all(WWW_AUTHENTICATE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| challenges_in(value, scheme))
        .collect()
}

fn challenges_in(value: &str, wanted: &str) -> Vec<String> {
    let mut selected = false;
    let mut answer = String::new();
    let mut found = Vec::new();
    for part in comma_parts(value) {
        if let Some(name) = scheme_name(part) {
            if selected {
                found.push(std::mem::take(&mut answer));
            }
            selected = name.eq_ignore_ascii_case(wanted);
            if selected {
                answer.push_str(part.trim());
            }
        } else if selected {
            answer.push(',');
            answer.push_str(part.trim());
        }
    }
    if selected {
        found.push(answer);
    }
    found
}

/// A challenge starts with a scheme token; parameters start with a name and `=`.
fn scheme_name(part: &str) -> Option<&str> {
    let part = part.trim();
    let end = part.find([' ', '\t', '=']).unwrap_or(part.len());
    let name = &part[..end];
    (!name.is_empty() && !part[end..].trim_start().starts_with('=')).then_some(name)
}

/// Splits a challenge at commas outside quoted parameter values.
fn comma_parts(value: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut quoted = false;
    let mut escaped = false;
    for (index, character) in value.char_indices() {
        if quoted && escaped {
            escaped = false;
        } else if quoted && character == '\\' {
            escaped = true;
        } else if character == '"' {
            quoted = !quoted;
        } else if character == ',' && !quoted {
            parts.push(&value[start..index]);
            start = index + 1;
        }
    }
    parts.push(&value[start..]);
    parts
}

/// Parses auth parameters and rejects duplicate keys or malformed quoted values.
pub(crate) fn parameters(value: &str) -> Option<std::collections::BTreeMap<String, String>> {
    let mut found = std::collections::BTreeMap::new();
    for part in comma_parts(value) {
        let (name, value) = part.trim().split_once('=')?;
        let name = name.trim().to_ascii_lowercase();
        if name.is_empty() {
            return None;
        }
        let value = parameter_value(value.trim())?;
        if found.insert(name, value).is_some() {
            return None;
        }
    }
    Some(found)
}

fn parameter_value(value: &str) -> Option<String> {
    if !value.starts_with('"') {
        return (!value.is_empty() && !value.contains('"')).then(|| value.to_owned());
    }
    let interior = value.strip_prefix('"')?.strip_suffix('"')?;
    let mut parsed = String::new();
    let mut characters = interior.chars();
    while let Some(character) = characters.next() {
        match character {
            '\\' => parsed.push(characters.next()?),
            '"' => return None,
            other => parsed.push(other),
        }
    }
    Some(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyper::header::{HeaderValue, WWW_AUTHENTICATE};

    #[test]
    fn finds_a_digest_challenge_after_other_schemes_and_keeps_quoted_commas() {
        let mut headers = HeaderMap::new();
        headers.append(
            WWW_AUTHENTICATE,
            HeaderValue::from_static(
                "Basic realm=\"old\", Digest realm=\"a,b\", nonce=\"n\", qop=\"auth,auth-int\"",
            ),
        );
        let found = challenge(&headers, "digest").unwrap();
        let params = parameters(found.split_once(' ').unwrap().1).unwrap();
        assert_eq!(params["realm"], "a,b");
        assert_eq!(params["qop"], "auth,auth-int");
    }

    #[test]
    fn rejects_duplicate_or_malformed_parameters() {
        assert!(parameters("realm=one, realm=two").is_none());
        assert!(parameters("realm=\"unterminated").is_none());
        assert!(parameters("=empty").is_none());
    }

    #[test]
    fn keeps_multiple_digest_challenges_available_for_algorithm_selection() {
        let mut headers = HeaderMap::new();
        headers.append(
            WWW_AUTHENTICATE,
            HeaderValue::from_static(
                "Digest realm=\"x\", nonce=\"n1\", algorithm=SHA-512, Digest realm=\"x\", nonce=\"n2\", algorithm=SHA-256",
            ),
        );
        let found = challenges(&headers, "Digest");
        assert_eq!(found.len(), 2);
        assert!(found[0].contains("SHA-512"));
        assert!(found[1].contains("SHA-256"));
    }
}
