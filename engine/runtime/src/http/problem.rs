//! Every error leaves the engine as a Problem document.
use std::collections::BTreeMap;

use axum::Json;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use xd_core::control::ControlError;

use super::wire::Problem;

/// An error of a route: a status, a code with a dot, and its values.
#[derive(Debug)]
pub struct ApiError {
    status: StatusCode,
    code: String,
    values: BTreeMap<String, String>,
}

impl ApiError {
    pub(super) fn new(status: StatusCode, code: &str) -> Self {
        Self {
            status,
            code: code.to_owned(),
            values: BTreeMap::new(),
        }
    }

    pub(super) fn with(mut self, key: &str, value: impl ToString) -> Self {
        self.values.insert(key.to_owned(), value.to_string());
        self
    }

    /// The link, or the body that carries it, is not usable.
    pub(super) fn invalid() -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, "link.invalid")
    }

    pub(super) fn missing() -> Self {
        Self::new(StatusCode::NOT_FOUND, "download.missing")
    }

    pub(super) fn not_allowed(reason: &str) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, "folder.not_allowed").with("reason", reason)
    }

    pub(super) fn filter(field: &str, name: &str) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, "filter.invalid")
            .with("field", field)
            .with("name", name)
    }

    pub(super) fn revision_missing() -> Self {
        Self::new(StatusCode::PRECONDITION_REQUIRED, "revision.missing")
    }

    pub(super) fn revision_old() -> Self {
        Self::new(StatusCode::PRECONDITION_FAILED, "revision.old")
    }

    /// The failure a source reported, with its own code and values.
    pub(super) fn failure(status: StatusCode, failure: &xd_core::control::Failure) -> Self {
        Self {
            status,
            code: failure.code.clone(),
            values: failure.values.clone(),
        }
    }

    pub(super) fn unreachable() -> Self {
        Self::new(StatusCode::BAD_GATEWAY, "source.unreachable")
    }
}

impl From<ControlError> for ApiError {
    fn from(error: ControlError) -> Self {
        match error {
            ControlError::NotFound => Self::missing(),
            ControlError::NotResumable => Self::new(StatusCode::CONFLICT, "download.not_resumable"),
            ControlError::Conflict { current } => Self::revision_old().with("current", current),
            ControlError::Denied { code } => {
                Self::new(StatusCode::FORBIDDEN, "gate.denied").with("code", code)
            }
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = Problem {
            kind: "about:blank",
            status: self.status.as_u16(),
            code: self.code,
            values: self.values,
            request_id: format!("req_{}", &crate::new_key()[..16]),
        };
        let mut response = (self.status, Json(body)).into_response();
        response.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/problem+json"),
        );
        response
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_four_errors_of_the_core_have_their_codes() {
        let cases = [
            (ControlError::NotFound, 404, "download.missing"),
            (ControlError::NotResumable, 409, "download.not_resumable"),
            (ControlError::Conflict { current: 7 }, 412, "revision.old"),
            (
                ControlError::Denied { code: "x.y".into() },
                403,
                "gate.denied",
            ),
        ];
        for (error, status, code) in cases {
            let made = ApiError::from(error);
            assert_eq!((made.status.as_u16(), made.code.as_str()), (status, code));
        }
        assert_eq!(
            ApiError::from(ControlError::Conflict { current: 7 }).values["current"],
            "7"
        );
        assert_eq!(
            ApiError::from(ControlError::Denied { code: "x.y".into() }).values["code"],
            "x.y"
        );
    }
}
