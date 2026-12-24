//! Asks the router for a path and returns the status and the JSON of the answer.
use axum::Router;
use axum::body::Body;
use axum::http::{Request as HttpRequest, StatusCode};
use http_body_util::BodyExt;
use serde_json::Value;
use tower::ServiceExt;
use xd_api_kit::Actor;

/// Asks `uri` and returns the status and the JSON of the answer.
pub async fn fetch(router: &Router, uri: &str, actor: Option<Actor>) -> (StatusCode, Value) {
    let mut request = HttpRequest::builder()
        .uri(uri)
        .body(Body::empty())
        .expect("request");
    if let Some(actor) = actor {
        request.extensions_mut().insert(actor);
    }
    let response = router.clone().oneshot(request).await.expect("response");
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}
