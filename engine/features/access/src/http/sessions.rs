//! `POST /sessions` and `DELETE /sessions/current`.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::Extension;
use axum::body::Bytes;
use axum::extract::ConnectInfo;
use axum::http::request::Parts;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use utoipa::ToSchema;
use xd_api_kit::Problem;
use xd_core::control::Secret;

use super::{COOKIE, session};
use crate::sessions::{Accounts, Current, Refused};

/// A name and a password.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct Credentials {
    user: String,
    password: String,
}

/// The code that the engine made.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct Start {
    start_code: String,
}

/// What a person sends to sign in.
#[derive(Deserialize, ToSchema)]
#[serde(untagged)]
enum SignIn {
    Credentials(Credentials),
    Start(Start),
}

/// The header that sets the cookie, or ends it with `Max-Age=0`.
fn set_cookie(accounts: &Accounts, value: &str, ending: bool) -> (header::HeaderName, HeaderValue) {
    let secure = if accounts.secure() { "; Secure" } else { "" };
    let age = if ending { "; Max-Age=0" } else { "" };
    let text = format!("{COOKIE}={value}; HttpOnly; SameSite=Strict; Path=/{secure}{age}");
    (
        header::SET_COOKIE,
        HeaderValue::from_str(&text).expect("a cookie is plain ASCII"),
    )
}

/// Signs in with a name and a password, or with the start code of the engine. The answer sets the
/// cookie `xdl_session`. A body that is neither is refused like a wrong password.
#[utoipa::path(
    post,
    path = "/sessions",
    request_body = SignIn,
    responses(
        (status = 201, description = "Created"),
        (status = 401, description = "session.refused", body = Problem),
        (status = 429, description = "session.wait {seconds}", body = Problem),
    ),
)]
pub(super) async fn sign_in(
    Extension(accounts): Extension<Arc<Accounts>>,
    parts: Parts,
    body: Bytes,
) -> Result<Response, Refused> {
    let cookie = match serde_json::from_slice::<SignIn>(&body) {
        Ok(SignIn::Credentials(Credentials { user, password })) => {
            let address = parts
                .extensions
                .get::<ConnectInfo<SocketAddr>>()
                .map(|ConnectInfo(address)| address.ip());
            accounts.sign_in(&user, Secret(password), address).await?
        }
        Ok(SignIn::Start(Start { start_code })) => accounts.start(&start_code).await?,
        Err(_) => return Err(Refused::Wrong),
    };
    let header = set_cookie(&accounts, &cookie, false);
    Ok((StatusCode::CREATED, [header]).into_response())
}

/// Ends the session of the cookie and the cookie with it.
#[utoipa::path(
    delete,
    path = "/sessions/current",
    responses(
        (status = 204, description = "Done"),
        (status = 401, description = "access.no_key", body = Problem),
        (status = 403, description = "access.denied", body = Problem),
    ),
)]
pub(super) async fn sign_out(
    Extension(accounts): Extension<Arc<Accounts>>,
    current: Option<Extension<Current>>,
) -> Result<Response, Refused> {
    accounts.close(&session(current)?).await?;
    let header = set_cookie(&accounts, "", true);
    Ok((StatusCode::NO_CONTENT, [header]).into_response())
}
