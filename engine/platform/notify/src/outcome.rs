//! What the answer of a service means, and what must never be in it.
use crate::NotifyError;
use xd_core::control::{Secret, SecretError, Secrets};

const HIDDEN: &str = "…";

/// What a service answered: the status and the text.
pub(crate) struct Answer {
    pub(crate) status: u16,
    pub(crate) body: String,
}

/// Opens a secret; a store that does not give it is a refusal with the code of the store.
pub(crate) async fn secret(secrets: &dyn Secrets, reference: &str) -> Result<String, NotifyError> {
    secrets
        .open(reference)
        .await
        .map(|Secret(value)| value)
        .map_err(|error| NotifyError::Blocked {
            detail: Some(
                match error {
                    SecretError::Locked => "secrets.locked",
                    SecretError::Missing => "secrets.missing",
                    SecretError::Denied => "secrets.denied",
                }
                .to_owned(),
            ),
        })
}

/// The text with every secret value replaced.
pub(crate) fn hide(text: &str, secrets: &[&str]) -> String {
    secrets
        .iter()
        .filter(|secret| !secret.is_empty())
        .fold(text.to_owned(), |text, secret| text.replace(secret, HIDDEN))
}

/// The error with the secrets taken out of what the service said.
pub(crate) fn hidden(error: NotifyError, secrets: &[&str]) -> NotifyError {
    let clean = |detail: Option<String>| detail.map(|text| hide(&text, secrets));
    match error {
        NotifyError::Blocked { detail } => NotifyError::Blocked {
            detail: clean(detail),
        },
        NotifyError::Unavailable { detail } => NotifyError::Unavailable {
            detail: clean(detail),
        },
    }
}

/// The service refuses us, as opposed to being too busy or away. 408 and 429 pass with time.
fn refuses(status: u16) -> bool {
    (400..500).contains(&status) && status != 408 && status != 429
}

/// Done when the service said 2xx. Otherwise the error carries what the service said (`said` picks it
/// from the body), without the secrets.
pub(crate) fn verdict(
    result: Result<Answer, NotifyError>,
    secrets: &[&str],
    said: fn(&str) -> Option<String>,
) -> Result<(), NotifyError> {
    let answer = result.map_err(|error| hidden(error, secrets))?;
    if (200..300).contains(&answer.status) {
        return Ok(());
    }
    let detail = said(&answer.body).unwrap_or_else(|| format!("http.{}", answer.status));
    let detail = Some(hide(&detail, secrets));
    Err(if refuses(answer.status) {
        NotifyError::Blocked { detail }
    } else {
        NotifyError::Unavailable { detail }
    })
}
