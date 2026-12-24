use std::convert::Infallible;

use axum::extract::FromRequestParts;
use axum::http::StatusCode;
use axum::http::header::IF_MATCH;
use axum::http::request::Parts;

use crate::Problem;

/// The revision the client read, from the header `If-Match: "12"`.
///
/// `None` when the header is missing or is not a quoted whole number. A route that needs the
/// revision calls [`IfMatch::required`] or [`IfMatch::check`]; a route that may go without it
/// (the API file says so) reads the field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IfMatch(pub Option<u64>);

impl<S: Send + Sync> FromRequestParts<S> for IfMatch {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Infallible> {
        let revision = parts
            .headers
            .get(IF_MATCH)
            .and_then(|value| value.to_str().ok())
            .and_then(|text| text.strip_prefix('"')?.strip_suffix('"'))
            .and_then(|digits| digits.parse().ok());
        Ok(Self(revision))
    }
}

impl IfMatch {
    /// The revision of the client.
    ///
    /// # Errors
    /// 428 `revision.missing` when there is none.
    pub fn required(self) -> Result<u64, Problem> {
        self.0
            .ok_or_else(|| Problem::new(StatusCode::PRECONDITION_REQUIRED, "revision.missing"))
    }

    /// Is the revision of the client the one that exists now?
    ///
    /// # Errors
    /// 428 `revision.missing` when there is none; 412 `revision.old` when it differs from `current`.
    pub fn check(self, current: u64) -> Result<(), Problem> {
        if self.required()? == current {
            Ok(())
        } else {
            Err(Problem::new(
                StatusCode::PRECONDITION_FAILED,
                "revision.old",
            ))
        }
    }
}

/// The value of the header `ETag`: the revision in quotes.
#[must_use]
pub fn etag(revision: u64) -> String {
    format!("\"{revision}\"")
}
