//! The routes `/sessions`, `/sessions/current`, `/me/password`, `/clients` and `/setup`, and the guard
//! in front of every route of the engine.

mod clients;
mod guard;
mod password;
mod sessions;
pub(crate) mod setup;

use std::sync::Arc;

use axum::Extension;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use xd_api_kit::{Problem, Routes};

use crate::sessions::{Accounts, Current, Refused};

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
            .routes(routes!(clients::list, clients::create))
            .routes(routes!(clients::delete))
            .routes(routes!(setup::create))
            .layer(Extension(accounts)),
    }
}

/// The session of the request. A request with a key has none: what needs a session is not for it.
pub(crate) fn session(current: Option<Extension<Current>>) -> Result<Current, Refused> {
    current
        .map(|Extension(current)| current)
        .ok_or(Refused::Denied)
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
            Self::NoKey => Problem::new(StatusCode::UNAUTHORIZED, "access.no_key").into_response(),
            Self::Denied => Problem::new(StatusCode::FORBIDDEN, "access.denied").into_response(),
            Self::Invalid => {
                Problem::new(StatusCode::UNPROCESSABLE_ENTITY, "configuration.invalid")
                    .into_response()
            }
            Self::Missing => Problem::new(StatusCode::NOT_FOUND, "client.missing").into_response(),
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
