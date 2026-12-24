//! `GET /api/v1/health`: tells a client that the engine is up. It needs no key. The ticket of the
//! health route (checks of the store and the disk, `engine.not_ready`) replaces this stand-in.
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{Value, json};

/// The path, with the prefix.
pub(super) const PATH: &str = "/api/v1/health";

async fn answer() -> Json<Value> {
    Json(json!({ "status": "ready", "version": env!("CARGO_PKG_VERSION") }))
}

/// The route, to be merged into the router in front of the guard of the key.
pub fn routes() -> Router {
    Router::new().route(PATH, get(answer))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_engine_says_that_it_is_ready() {
        let Json(body) = answer().await;
        assert_eq!(body["status"], "ready");
        assert_eq!(body["version"], env!("CARGO_PKG_VERSION"));
    }
}
