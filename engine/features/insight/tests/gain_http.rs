use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;
use xd_api_kit::{Actor, ApiState, Role, Via, assemble_guarded};
use xd_core::control::{
    ControlError, Desired, Downloads, Events, Failure, New, Page, Patch, Query, Snapshot,
};
use xd_core::files::Removal;
use xd_insight::domain::gain::LaneShare;
use xd_insight::http::gain::{Measured, Measures, body, routes};

struct Nothing;

#[async_trait]
impl Downloads for Nothing {
    async fn add(&self, _new: New) -> Result<String, ControlError> {
        Err(ControlError::NotFound)
    }
    async fn set(&self, _id: &str, _d: Desired, _rev: Option<u64>) -> Result<(), ControlError> {
        Err(ControlError::NotFound)
    }
    async fn hold(&self, _id: &str, _why: Failure) -> Result<(), ControlError> {
        Err(ControlError::NotFound)
    }
    async fn clear(&self, _id: &str, _code: &str) -> Result<(), ControlError> {
        Err(ControlError::NotFound)
    }
    async fn patch(&self, _id: &str, _p: Patch, _rev: Option<u64>) -> Result<(), ControlError> {
        Err(ControlError::NotFound)
    }
    async fn remove(
        &self,
        _id: &str,
        _files: Option<Removal>,
        _rev: Option<u64>,
    ) -> Result<(), ControlError> {
        Err(ControlError::NotFound)
    }
    async fn get(&self, _id: &str) -> Option<Snapshot> {
        None
    }
    async fn list(&self, _query: Query) -> Page {
        Page::default()
    }
}

fn share(lane: &str, bytes: u64, secs: u64) -> LaneShare {
    LaneShare {
        lane: lane.to_string(),
        bytes,
        active: Duration::from_secs(secs),
    }
}

fn measured(shares: Vec<LaneShare>) -> Measured {
    Measured {
        owner: "local".to_string(),
        shares,
        main: "main".to_string(),
        total: Duration::from_secs(100),
    }
}

struct Fixed;

#[async_trait]
impl Measures for Fixed {
    async fn measured(&self, id: &str) -> Option<Measured> {
        match id {
            "two" => Some(measured(vec![
                share("main", 4_800_000_000, 100),
                share("second", 2_300_000_000, 100),
            ])),
            "one" => Some(measured(vec![share("main", 4_800_000_000, 100)])),
            "other" => Some(Measured {
                owner: "someone".to_string(),
                ..measured(vec![share("main", 1, 1), share("b", 1, 1)])
            }),
            _ => None,
        }
    }
}

async fn router() -> (TempDir, Router) {
    let dir = TempDir::new().expect("temp dir");
    let pool = xd_store_kit::open(&dir.path().join("xd.db"))
        .await
        .expect("open");
    let (sender, _) = tokio::sync::broadcast::channel(4);
    let state = ApiState {
        downloads: Arc::new(Nothing),
        pool,
        events: Events(sender),
    };
    let (router, _) = assemble_guarded(vec![routes(Arc::new(Fixed))], state);
    (dir, router)
}

async fn get(router: &Router, id: &str, actor: Option<Actor>) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .uri(format!("/api/v1/downloads/{id}/gain"))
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

#[tokio::test]
async fn a_download_over_two_lines_states_the_gain_ac1() {
    let (_dir, router) = router().await;
    let (status, json) = get(&router, "two", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        json,
        json!({"main_bytes_per_sec": 48_000_000, "all_bytes_per_sec": 71_000_000, "saved_seconds": 48})
    );
}

#[tokio::test]
async fn a_download_over_one_line_states_no_gain_ac2() {
    let (_dir, router) = router().await;
    let (status, json) = get(&router, "one", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(json["code"], "gain.one_lane");
}

#[tokio::test]
async fn an_unknown_download_is_missing() {
    let (_dir, router) = router().await;
    let (status, json) = get(&router, "none", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(json["code"], "download.missing");
}

#[tokio::test]
async fn the_download_of_another_user_is_missing_for_a_member() {
    let (_dir, router) = router().await;
    let member = Actor {
        user: "me".to_string(),
        role: Role::Member,
        via: Via::Web,
    };
    let (status, json) = get(&router, "other", Some(member)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(json["code"], "download.missing");
    let (status, _) = get(&router, "other", None).await;
    assert_eq!(status, StatusCode::OK);
}

#[test]
fn body_is_the_pure_part_of_the_route() {
    let answer = body(&measured(vec![share("main", 10, 1), share("b", 10, 1)])).expect("body");
    assert_eq!(answer.main_bytes_per_sec, 10);
    assert!(body(&measured(vec![])).is_err());
}
