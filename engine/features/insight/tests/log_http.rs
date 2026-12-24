use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;
use xd_api_kit::{Actor, ApiState, Role, Via, assemble_guarded};
use xd_core::control::Events;
use xd_insight::store::log::{note, note_at};

mod common;

async fn router() -> (TempDir, Router, xd_store_kit::Pool) {
    let dir = TempDir::new().expect("temp dir");
    let pool = xd_store_kit::open(&dir.path().join("xd.db"))
        .await
        .expect("open");
    xd_insight::prepare(&pool).await.expect("prepare");
    let (sender, _) = tokio::sync::broadcast::channel(4);
    let state = ApiState {
        downloads: Arc::new(common::Known),
        pool: pool.clone(),
        events: Events(sender),
    };
    let (router, _) = assemble_guarded(vec![xd_insight::http::log::routes()], state);
    (dir, router, pool)
}

async fn get(router: &Router, uri: &str, actor: Option<Actor>) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .uri(format!("/api/v1/downloads/{uri}"))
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
async fn the_log_is_read_with_its_entries() {
    let (_dir, router, pool) = router().await;
    let values = [("link", "https://a.com/x?token=TOKEN".to_string())];
    note_at(&pool, "mine", "source.failed", &values, 1_000)
        .await
        .expect("note");
    let (status, json) = get(&router, "mine/log", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        json,
        json!({"items": [{"at": "1970-01-01T00:00:01Z", "count": 1, "code": "source.failed",
            "values": {"link": "https://a.com/…"}}], "next": null})
    );
}

#[tokio::test]
async fn the_next_page_comes_with_the_cursor() {
    let (_dir, router, pool) = router().await;
    for n in 0..101 {
        note(&pool, "mine", &format!("c.{n}"), &[])
            .await
            .expect("note");
    }
    let (_, first) = get(&router, "mine/log", None).await;
    assert_eq!(first["items"].as_array().expect("items").len(), 100);
    let cursor = first["next"].as_str().expect("cursor");
    let (_, second) = get(&router, &format!("mine/log?cursor={cursor}"), None).await;
    assert_eq!(second["items"][0]["code"], "c.100");
    assert_eq!(second["next"], Value::Null);
}

#[tokio::test]
async fn an_unknown_download_is_missing_and_a_foreign_one_too() {
    let (_dir, router, _pool) = router().await;
    let (status, json) = get(&router, "none/log", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(json["code"], "download.missing");
    let member = Actor {
        user: "me".to_string(),
        role: Role::Member,
        via: Via::Web,
    };
    let (status, json) = get(&router, "other/log", Some(member)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(json["code"], "download.missing");
}

#[tokio::test]
async fn a_store_that_fails_answers_with_its_code() {
    let (_dir, router, pool) = router().await;
    pool.write(|tx| {
        tx.execute("DROP TABLE insight_log", [])?;
        Ok(())
    })
    .await
    .expect("drop");
    let (status, json) = get(&router, "mine/log", None).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(json["code"], "store.failed");
}
