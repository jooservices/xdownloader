//! The start code: how the Web UI gets its cookie without ever reading the key file.
//!
//! The browser cannot read `engine.key`. So the engine makes a code and opens
//! `http://127.0.0.1:<port>/start?code=<code>` in the browser. The code works once and for 30
//! seconds; it sets the cookie `xdl_session` and leads to `/`. Every later request of the page
//! carries the cookie by itself, an `EventSource` too.
//!
//! This route is not part of the API under `/api/v1`: it is the address a person's browser is sent to.
use std::sync::{Arc, Weak};
use std::time::Duration;

use axum::Router;
use axum::extract::{Query, State};
use axum::http::{StatusCode, Uri, header};
use axum::response::{AppendHeaders, IntoResponse, Redirect, Response};
use axum::routing::get;
use serde::Deserialize;
use tokio::time::Instant;
use xd_api_kit::Problem;
use xd_feature_access::StartCodes;

use super::local_auth::{Access, held, random_hex};

/// The address that the browser is sent to.
pub(super) const PATH: &str = "/start";
/// The name of the cookie of a session.
pub(super) const SESSION: &str = "xdl_session";
/// How long a start code works.
const LIFE: Duration = Duration::from_secs(30);
/// 16 random bytes: 32 characters.
const CODE_BYTES: usize = 16;

impl Access {
    /// Makes a start code: 32 random hexadecimal characters that work once and for 30 seconds. Codes
    /// that have ended are forgotten at the same time.
    #[must_use]
    pub fn issue_code(&self) -> String {
        let code = random_hex(CODE_BYTES);
        let mut codes = held(&self.codes);
        codes.retain(|_, made| made.elapsed() < LIFE);
        codes.insert(code.clone(), Instant::now());
        code
    }

    /// The address that the engine opens in the browser, with a new start code.
    #[must_use]
    pub fn start_address(&self) -> String {
        let code = self.issue_code();
        format!("http://127.0.0.1:{}{PATH}?code={code}", self.port)
    }

    /// Spends the code. It is true when the code was made here and is not 30 seconds old; a code
    /// that came too late is spent as well.
    fn redeem(&self, code: &str) -> bool {
        held(&self.codes)
            .remove(code)
            .is_some_and(|made| made.elapsed() < LIFE)
    }
}

/// The start codes that the engine makes are the ones that sign-in accepts. The engine holds the
/// guard and the guard holds the accounts, so the accounts hold it only weakly.
pub(super) struct Codes(pub(super) Weak<Access>);

impl StartCodes for Codes {
    fn redeem(&self, code: &str) -> bool {
        self.0.upgrade().is_some_and(|access| access.redeem(code))
    }
}

#[derive(Deserialize)]
struct Asked {
    code: String,
}

/// `GET /start?code=...`: a good code buys a session. Without one, or with a code that is wrong,
/// used or old, the answer is 401 `session.refused` and no cookie is set.
async fn start(State(access): State<Arc<Access>>, uri: Uri) -> Response {
    let spent = Query::<Asked>::try_from_uri(&uri).is_ok_and(|asked| access.redeem(&asked.0.code));
    if !spent {
        return Problem::new(StatusCode::UNAUTHORIZED, "session.refused").into_response();
    }
    let secure = if access.is_https() { "; Secure" } else { "" };
    let cookie = format!(
        "{SESSION}={}; HttpOnly; SameSite=Strict; Path=/{secure}",
        access.open_session()
    );
    (
        AppendHeaders([(header::SET_COOKIE, cookie)]),
        Redirect::to("/"),
    )
        .into_response()
}

/// The route of the start address.
pub(super) fn route(access: Arc<Access>) -> Router {
    Router::new().route(PATH, get(start)).with_state(access)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_start_code_is_refused_when_the_engine_is_gone() {
        assert!(!Codes(Weak::new()).redeem("anything"));
    }
}
