//! Helpers for the tests of the routes below `/downloads`.
use axum::Router;
use axum::http::StatusCode;
use serde_json::Value;
use xd_api_kit::Actor;

mod fetch;
mod known;
pub use known::Known;

/// Asks `/api/v1/downloads/{path}` and returns the status and the JSON of the answer.
pub async fn get(router: &Router, path: &str, actor: Option<Actor>) -> (StatusCode, Value) {
    fetch::fetch(router, &format!("/api/v1/downloads/{path}"), actor).await
}
