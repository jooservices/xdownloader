//! Which requests come from the computer of the engine itself.
use std::net::SocketAddr;

use axum::extract::{ConnectInfo, Request};
use axum::http::HeaderMap;
use axum::middleware::Next;
use axum::response::Response;
use xd_feature_library::Local;

/// A proxy in front of the engine makes every request look as if it came from this computer.
const FORWARDED: [&str; 3] = ["forwarded", "x-forwarded-for", "x-real-ip"];

fn forwarded(headers: &HeaderMap) -> bool {
    FORWARDED.iter().any(|name| headers.contains_key(*name))
}

/// Marks the request with [`Local`] when its connection comes from this computer and no proxy
/// says it comes from elsewhere. A request without a known address is not local.
pub(super) async fn mark(mut request: Request, next: Next) -> Response {
    let peer = request.extensions().get::<ConnectInfo<SocketAddr>>();
    let here = peer.is_some_and(|peer| peer.0.ip().is_loopback());
    if here && !forwarded(request.headers()) {
        request.extensions_mut().insert(Local);
    }
    next.run(request).await
}
