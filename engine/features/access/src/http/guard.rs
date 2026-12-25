//! The guard: a request needs the cookie of an open session, and a change needs an equal `Origin`.

use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::header::{COOKIE, HOST, ORIGIN};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use xd_api_kit::Problem;

use super::COOKIE as NAME;
use crate::sessions::{Accounts, Refused};

/// The only route that needs no session: it opens one.
const SIGN_IN: &str = "/api/v1/sessions";

/// The value of the cookie of a session: the first one of the request.
fn cookie(headers: &HeaderMap) -> Option<&str> {
    let prefix = format!("{NAME}=");
    headers
        .get_all(COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|line| line.split(';'))
        .find_map(|pair| pair.trim().strip_prefix(prefix.as_str()))
}

/// Does the `Origin` of the request equal the address it was sent to? Both must be there exactly
/// once, and an `Origin` that is not there is right only when `required` is false.
fn origin_equal(headers: &HeaderMap, required: bool) -> bool {
    let mut origins = headers.get_all(ORIGIN).iter();
    let (Some(origin), None) = (origins.next(), origins.next()) else {
        return !required && headers.get(ORIGIN).is_none();
    };
    let mut hosts = headers.get_all(HOST).iter();
    let (Some(host), None) = (hosts.next(), hosts.next()) else {
        return false;
    };
    let origin = origin.to_str().ok().and_then(|text| {
        text.strip_prefix("https://")
            .or_else(|| text.strip_prefix("http://"))
    });
    origin.is_some() && origin == host.to_str().ok()
}

fn reads(method: &Method) -> bool {
    matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS)
}

/// Lets a request through when it carries the cookie of an open session: the [`xd_api_kit::Actor`]
/// of the session is put into the request for the routes behind. `POST /api/v1/sessions` needs no
/// cookie. Every other request is refused with 401 `session.refused`.
///
/// A change (anything but GET, HEAD and OPTIONS) needs an `Origin` that equals the `Host`, or
/// 403 `access.origin`; the sign-in may come without an `Origin`, as from a program, but not with
/// another one.
pub async fn guard(
    State(accounts): State<Arc<Accounts>>,
    mut request: Request,
    next: Next,
) -> Response {
    let headers = request.headers();
    let sign_in = request.method() == Method::POST && request.uri().path() == SIGN_IN;
    if !origin_equal(headers, !sign_in && !reads(request.method())) {
        return Problem::new(StatusCode::FORBIDDEN, "access.origin").into_response();
    }
    if sign_in {
        return next.run(request).await;
    }
    let Some(cookie) = cookie(headers) else {
        return Refused::Wrong.into_response();
    };
    match accounts.current(cookie).await {
        Ok(Some((actor, current))) => {
            request.extensions_mut().insert(actor);
            request.extensions_mut().insert(current);
            next.run(request).await
        }
        Ok(None) => Refused::Wrong.into_response(),
        Err(error) => Refused::Store(error).into_response(),
    }
}
