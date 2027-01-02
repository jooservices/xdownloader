//! Basic authentication. The password is encoded directly into the one request header.
use super::Authenticate;
use base64::{Engine, engine::general_purpose::STANDARD};
use xd_core::control::Secret;

/// Answers one Basic challenge.
#[derive(Default)]
pub struct Basic {
    answered: bool,
}

impl Basic {
    /// Starts a fresh one-answer authenticator.
    pub fn new() -> Self {
        Self::default()
    }
}

impl Authenticate for Basic {
    fn answer(
        &mut self,
        challenge: &str,
        _method: &str,
        _uri: &str,
        user: &str,
        secret: &Secret,
    ) -> Option<String> {
        if self.answered {
            return None;
        }
        self.answered = true;
        if !has_scheme(challenge, "Basic") || user.is_empty() {
            return None;
        }
        Some(format!(
            "Basic {}",
            STANDARD.encode(format!("{user}:{}", secret.0))
        ))
    }
}

fn has_scheme(challenge: &str, wanted: &str) -> bool {
    challenge
        .split_once(char::is_whitespace)
        .is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case(wanted))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_user_and_password_once() {
        let mut auth = Basic::new();
        let secret = Secret("p:a:ss".to_owned());
        let header = auth
            .answer("Basic realm=\"x\"", "GET", "/file", "alice", &secret)
            .unwrap();
        assert_eq!(header, "Basic YWxpY2U6cDphOnNz");
        assert!(
            auth.answer("Basic realm=\"x\"", "GET", "/file", "alice", &secret)
                .is_none()
        );
    }

    #[test]
    fn ignores_another_scheme_or_empty_user() {
        let secret = Secret("pass".to_owned());
        assert!(
            Basic::new()
                .answer("Digest realm=\"x\"", "GET", "/", "alice", &secret)
                .is_none()
        );
        assert!(
            Basic::new()
                .answer("Basic realm=\"x\"", "GET", "/", "", &secret)
                .is_none()
        );
    }
}
