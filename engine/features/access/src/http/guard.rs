//! The guard: a request needs the cookie of an open session, or the key of a client as a Bearer;
//! a change with a cookie needs an equal `Origin`.

use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::header::{AUTHORIZATION, COOKIE, HOST, ORIGIN};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use futures_util::stream::unfold;
use http_body_util::{BodyExt, StreamBody};
use tokio::sync::broadcast::Receiver;
use xd_api_kit::Problem;

use super::COOKIE as NAME;
use crate::clients::{KeyId, gone};
use crate::sessions::{Accounts, Refused};

/// The route that opens a session.
const SIGN_IN: &str = "/api/v1/sessions";
/// The route that creates the first user. There is no session yet.
const SETUP: &str = "/api/v1/setup";

/// Sign-in and the first-user setup need no cookie: nothing else can run before them.
fn open_to_guests(method: &Method, path: &str) -> bool {
    *method == Method::POST && (path == SIGN_IN || path == SETUP)
}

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

/// The key of `Authorization: Bearer <key>`. `None` when the request has no `Authorization`; `Some(None)`
/// when it has one that is not a Bearer.
fn bearer(headers: &HeaderMap) -> Option<Option<String>> {
    let value = headers.get(AUTHORIZATION)?;
    let key = value
        .to_str()
        .ok()
        .and_then(|text| text.strip_prefix("Bearer "))
        .map(|key| key.trim().to_string());
    Some(key)
}

/// The response, with a body that ends when the client `id` is deleted. A stream of events of a
/// key that is taken away must not go on.
fn ends_with(response: Response, id: String, revoked: Receiver<String>) -> Response {
    let (parts, body) = response.into_parts();
    let frames = unfold(
        (body, revoked, id),
        |(mut body, mut revoked, id)| async move {
            let next = tokio::select! {
                frame = body.frame() => frame,
                () = gone(&mut revoked, &id) => None,
            };
            next.map(|frame| (frame.map_err(axum::Error::new), (body, revoked, id)))
        },
    );
    Response::from_parts(parts, Body::new(StreamBody::<_>::new(frames)))
}

/// A request with a key: no cookie, no `Origin` (a program sends none, and a key is never sent by
/// a browser by itself). The actor is the client.
async fn with_key(
    accounts: &Accounts,
    key: Option<String>,
    mut request: Request,
    next: Next,
) -> Response {
    let revoked = accounts.watch();
    let found = match key {
        Some(key) => accounts.by_key(&key).await,
        None => Ok(None),
    };
    match found {
        Ok(Some(found)) if !found.scope.allows(request.method(), request.uri().path()) => {
            Refused::Denied.into_response()
        }
        Ok(Some(found)) => {
            request.extensions_mut().insert(found.actor);
            request.extensions_mut().insert(KeyId(found.id.clone()));
            ends_with(next.run(request).await, found.id, revoked)
        }
        Ok(None) => Refused::NoKey.into_response(),
        Err(error) => Refused::Store(error).into_response(),
    }
}

fn reads(method: &Method) -> bool {
    matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS)
}

/// Lets a request through when it carries the key of a client (`Authorization: Bearer xdl_...`; a
/// key that is not known is 401 `access.no_key`), or the cookie of an open session: the [`xd_api_kit::Actor`]
/// of the session is put into the request for the routes behind. `POST /api/v1/sessions` and
/// `POST /api/v1/setup` need no cookie. Every other request is refused with 401 `session.refused`.
///
/// A change (anything but GET, HEAD and OPTIONS) needs an `Origin` that equals the `Host`, or
/// 403 `access.origin`; sign-in and the first-user setup may come without an `Origin`, as from a
/// program, but not with another one.
pub async fn guard(
    State(accounts): State<Arc<Accounts>>,
    mut request: Request,
    next: Next,
) -> Response {
    if let Some(key) = bearer(request.headers()) {
        return with_key(&accounts, key, request, next).await;
    }
    let headers = request.headers();
    let guest = open_to_guests(request.method(), request.uri().path());
    if !origin_equal(headers, !guest && !reads(request.method())) {
        return Problem::new(StatusCode::FORBIDDEN, "access.origin").into_response();
    }
    if guest {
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
