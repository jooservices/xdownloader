//! On HTTP 403 (`source.refused`), try other ways in order before returning the link to the browser.
use serde_json::json;
use xd_core::control::{Event, Failure};
use xd_core::source::Request;

/// The error code that starts the 403 fallback ladder.
pub const REFUSED: &str = "source.refused";

/// The module event published when all engine ways are refused and the browser takes over.
pub const RETURN_EVENT: &str = "capture.return";

/// One fallback way after the initial plain request was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Try {
    /// Retry with every header the browser sent, plus `Referer` from the page when missing.
    FullHeaders,
    /// Retry with a connection that sends the handshake of a browser (best effort).
    BrowserLike,
    /// Give the download back to the browser.
    Browser,
}

const ORDER: [Try; 3] = [Try::FullHeaders, Try::BrowserLike, Try::Browser];

impl Try {
    /// The word kept in the database for this way.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::FullHeaders => "full_headers",
            Self::BrowserLike => "browser_like",
            Self::Browser => "browser",
        }
    }

    /// The way named by a word from the database.
    #[must_use]
    pub fn of(name: &str) -> Option<Self> {
        ORDER.into_iter().find(|way| way.name() == name)
    }

    const fn step(self) -> usize {
        match self {
            Self::FullHeaders => 0,
            Self::BrowserLike => 1,
            Self::Browser => 2,
        }
    }
}

/// The next fallback way after `failure`, given the ways already `tried`.
///
/// Only `source.refused` triggers a fallback; any other failure code returns `None`.
#[must_use]
pub fn after(tried: &[Try], failure: &Failure, can_be_like_a_browser: bool) -> Option<Try> {
    if failure.code != REFUSED {
        return None;
    }
    let allowed = |way: Try| way != Try::BrowserLike || can_be_like_a_browser;
    let start = tried.iter().map(|way| way.step() + 1).max().unwrap_or(0);
    ORDER[start..].iter().copied().find(|&way| allowed(way))
}

/// Keeps only the session headers (`Cookie` and `Authorization`) for the first, plain request.
#[must_use]
pub fn plain_headers(headers: &[(String, String)]) -> Vec<(String, String)> {
    headers
        .iter()
        .filter(|(name, _)| is_session(name))
        .cloned()
        .collect()
}

fn is_session(name: &str) -> bool {
    name.eq_ignore_ascii_case("cookie") || name.eq_ignore_ascii_case("authorization")
}

/// Every header the browser sent, plus `Referer` from `page` when the browser did not send one.
#[must_use]
pub fn full_headers(headers: &[(String, String)], page: Option<&str>) -> Vec<(String, String)> {
    let mut out = headers.to_vec();
    let has_referer = headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("referer"));
    if !has_referer && let Some(page) = page.filter(|page| !page.is_empty()) {
        out.push(("Referer".to_owned(), page.to_owned()));
    }
    out
}

/// Strips non-session headers from a browser request for the initial plain attempt.
#[must_use]
pub fn plain_request(mut request: Request) -> Request {
    request.headers = plain_headers(&request.headers);
    request
}

/// Applies every browser header (plus `Referer` from `page` when missing) for [`Try::FullHeaders`].
#[must_use]
pub fn full_request(mut request: Request, browser_headers: &[(String, String)]) -> Request {
    request.headers = full_headers(browser_headers, request.page.as_deref());
    request
}

/// Builds the `capture.return` module event for `capture_id` and `link`. `tried` holds the ways
/// of the engine that were refused, in order; the browser itself is not one of them.
#[must_use]
pub fn return_event(capture_id: &str, link: &str, tried: &[Try]) -> Event {
    let tried: Vec<&str> = tried
        .iter()
        .filter(|way| **way != Try::Browser)
        .map(|way| way.name())
        .collect();
    Event::Module {
        name: RETURN_EVENT.to_owned(),
        version: 1,
        subject: capture_id.to_owned(),
        data: json!({ "link": link, "tried": tried }),
    }
}
