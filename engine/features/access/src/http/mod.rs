//! The routes `/sessions`, `/sessions/current` and `/me/password`, and the guard in front of
//! every route of the engine.

mod guard;
mod password;
mod sessions;

use std::sync::Arc;

use axum::Extension;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use xd_api_kit::{Problem, Routes};

use crate::sessions::{Accounts, Refused};

pub use guard::guard;

/// The name of the cookie of a session.
pub(crate) const COOKIE: &str = "xdl_session";

/// The routes of the module `access`, without the `/api/v1` prefix.
#[must_use]
pub fn routes(accounts: Arc<Accounts>) -> Routes {
    Routes {
        module: crate::MODULE,
        router: OpenApiRouter::new()
            .routes(routes!(sessions::sign_in))
            .routes(routes!(sessions::sign_out))
            .routes(routes!(password::change))
            .layer(Extension(accounts)),
    }
}

impl IntoResponse for Refused {
    fn into_response(self) -> Response {
        match self {
            Self::Wrong => {
                Problem::new(StatusCode::UNAUTHORIZED, "session.refused").into_response()
            }
            Self::Weak => {
                Problem::new(StatusCode::UNPROCESSABLE_ENTITY, "password.weak").into_response()
            }
            Self::Store(error) => Problem::from(error).into_response(),
            Self::Hash(code) => Problem::from_failure(
                StatusCode::INTERNAL_SERVER_ERROR,
                xd_core::control::Failure::new(&code),
            )
            .into_response(),
            Self::Wait(seconds) => {
                let mut response = Problem::new(StatusCode::TOO_MANY_REQUESTS, "session.wait")
                    .with("seconds", seconds)
                    .into_response();
                response
                    .headers_mut()
                    .insert(header::RETRY_AFTER, HeaderValue::from(seconds));
                response
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hash_that_cannot_be_made_is_a_server_error_with_its_code() {
        let answer = Refused::Hash("store.failed".to_string()).into_response();
        assert_eq!(answer.status(), StatusCode::INTERNAL_SERVER_ERROR);
    }
}
