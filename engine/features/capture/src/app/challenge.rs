//! Looks at what a server answers to a failed request, to see whether a person must answer.
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use hyper::Method;
use tokio::time::Instant;
use url::Url;
use xd_core::lane::Lane;
use xd_core::source::Request;

use crate::app::resolve::{fetch_chain, parse_http_url, read_limited, system_client};
use crate::domain::challenge::is_challenge;

/// The most bytes of the page that are read.
pub const LOOK_BYTES: usize = 64 * 1_000;
/// The longest time for one look.
pub const LOOK_LIMIT: Duration = Duration::from_secs(10);

/// Tells whether the answer to a request is a human check.
#[async_trait]
pub trait Challenges: Send + Sync {
    /// True when the server answers `request` with a human check.
    async fn present(&self, request: &Request) -> bool;
}

/// Never sees a check: for a part of the engine that does not look.
pub struct Never;

#[async_trait]
impl Challenges for Never {
    async fn present(&self, _request: &Request) -> bool {
        false
    }
}

/// Asks the server again over a lane and reads the top of the answer.
pub struct Looker {
    lane: Arc<dyn Lane>,
}

impl Looker {
    /// A looker that asks over `lane`.
    pub fn new(lane: Arc<dyn Lane>) -> Self {
        Self { lane }
    }

    async fn peek(&self, request: &Request, start: &Url) -> Option<bool> {
        let deadline = Instant::now() + LOOK_LIMIT;
        let fetched = fetch_chain(
            system_client(),
            self.lane.as_ref(),
            start,
            Method::GET,
            &request.headers,
            request.purpose,
            deadline,
        )
        .await
        .ok()?;
        let status = fetched.response.status().as_u16();
        let headers = fetched.response.headers().clone();
        let first = read_limited(fetched.response.into_body(), LOOK_BYTES, deadline)
            .await
            .unwrap_or_default();
        Some(is_challenge(status, &headers, &first))
    }
}

#[async_trait]
impl Challenges for Looker {
    async fn present(&self, request: &Request) -> bool {
        if request.method != "GET" {
            return false;
        }
        let Ok(start) = parse_http_url(&request.link) else {
            return false;
        };
        self.peek(request, &start).await.unwrap_or(false)
    }
}
