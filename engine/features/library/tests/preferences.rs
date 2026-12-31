//! `/me/preferences` through the real router: start values, a change, and what another browser sees.

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;
use xd_api_kit::{ApiState, assemble};
use xd_core::control::Events;
use xd_feature_library::{preferences_routes, prepare};

mod common;
use common::Fake;

struct Setup {
    _dir: TempDir,
    router: Router,
}

async fn setup_in(dir: TempDir) -> Setup {
    let pool = xd_store_kit::open(&dir.path().join("xd.db")).await.unwrap();
    prepare(&pool).await.unwrap();
    let (sender, _) = tokio::sync::broadcast::channel(4);
    let api = ApiState {
        downloads: Arc::new(Fake::default()),
        pool,
        events: Events(sender),
    };
    let (router, _) = assemble(vec![preferences_routes()], api);
    Setup { _dir: dir, router }
}

async fn setup() -> Setup {
    setup_in(TempDir::new().unwrap()).await
}

async fn call(app: &Setup, method: Method, body: Option<&str>) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(method)
        .uri("/api/v1/me/preferences")
        .body(Body::from(body.unwrap_or_default().to_owned()))
        .unwrap();
    let answer = app.router.clone().oneshot(request).await.unwrap();
    let status = answer.status();
    let bytes = answer.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn patch(app: &Setup, body: &Value) -> (StatusCode, Value) {
    call(app, Method::PATCH, Some(&body.to_string())).await
}

fn start_values() -> Value {
    json!({
        "language": "vi",
        "theme": "system",
        "accent": "teal",
        "text_size": "normal",
        "speed_unit": "MB/s",
        "mode": "simple",
        "columns": ["name", "progress", "size", "speed", "left", "added", "site"],
        "toolbar": ["add", "pause_all", "resume_all", "stop_after", "schedule"],
        "sound": false,
        "ask_before_adding": true,
        "notify_when_done": true,
        "ask_before_removing": true,
    })
}

#[tokio::test]
async fn a_user_who_chose_nothing_gets_the_start_values() {
    let app = setup().await;
    let (status, body) = call(&app, Method::GET, None).await;
    assert_eq!(status, 200);
    assert_eq!(body, start_values());
}

#[tokio::test]
async fn ac5_a_change_is_seen_by_every_browser_and_the_rest_stays() {
    let app = setup().await;
    let (status, body) = patch(&app, &json!({"theme": "dark"})).await;
    assert_eq!(status, 200);
    assert_eq!(body["theme"], "dark");
    let (_, other) = call(&app, Method::GET, None).await;
    assert_eq!(other["theme"], "dark");
    assert_eq!(other["language"], "vi");
    let mut expected = start_values();
    expected["theme"] = json!("dark");
    assert_eq!(other, expected);
}

#[tokio::test]
async fn several_fields_change_together_and_every_kind_of_value_is_taken() {
    let app = setup().await;
    let change = json!({
        "language": "en", "accent": "orange", "text_size": "large", "speed_unit": "Mbit/s",
        "mode": "full", "columns": ["name", "site"], "toolbar": ["add"], "sound": true,
        "ask_before_adding": false, "notify_when_done": false, "ask_before_removing": false,
        "theme": "light",
    });
    let (status, body) = patch(&app, &change).await;
    assert_eq!(status, 200);
    assert_eq!(body, change);
    assert_eq!(call(&app, Method::GET, None).await.1, change);
    patch(&app, &json!({"columns": [], "sound": false})).await;
    let (_, now) = call(&app, Method::GET, None).await;
    assert_eq!(
        (now["columns"].clone(), now["sound"].clone()),
        (json!([]), json!(false))
    );
    assert_eq!(now["language"], "en");
}

#[tokio::test]
async fn ac5_a_value_that_is_not_allowed_is_422_setting_invalid_and_changes_nothing() {
    let app = setup().await;
    let bad = [
        (json!({"theme": "pink"}), "theme"),
        (json!({"sound": "loud"}), "sound"),
        (json!({"columns": ["name", "colour"]}), "columns"),
        (json!({"language": null}), "language"),
        (json!({"colour": "red"}), "colour"),
        (json!({"theme": "dark", "accent": "pink"}), "accent"),
    ];
    for (body, field) in bad {
        let (status, problem) = patch(&app, &body).await;
        assert_eq!(status, 422, "{body}");
        assert_eq!(problem["code"], "setting.invalid");
        assert_eq!(problem["values"]["field"], field);
    }
    assert_eq!(call(&app, Method::GET, None).await.1, start_values());
}

#[tokio::test]
async fn a_body_that_is_no_object_is_422_with_the_field_body() {
    let app = setup().await;
    for body in ["", "[1]", "{", "\"dark\""] {
        let (status, problem) = call(&app, Method::PATCH, Some(body)).await;
        assert_eq!(status, 422, "{body}");
        assert_eq!(problem["values"]["field"], "body");
    }
}

#[tokio::test]
async fn an_empty_change_returns_what_is_there() {
    let app = setup().await;
    let (status, body) = patch(&app, &json!({})).await;
    assert_eq!((status.as_u16(), body), (200, start_values()));
}

#[tokio::test]
async fn the_choices_survive_a_restart_and_a_damaged_row_is_a_store_problem() {
    let first = setup().await;
    patch(&first, &json!({"accent": "blue"})).await;
    let Setup { _dir, router } = first;
    drop(router);
    let path = _dir.path().join("xd.db");
    let second = setup_in(_dir).await;
    assert_eq!(call(&second, Method::GET, None).await.1["accent"], "blue");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute("UPDATE library_preference SET json = 'not json'", [])
        .unwrap();
    let (status, problem) = call(&second, Method::GET, None).await;
    assert_eq!(status, 500);
    assert_eq!(problem["code"], "store.damaged");
}

#[tokio::test]
async fn toolbar_accepts_remove_keeps_old_saved_values_and_leaves_default_unchanged() {
    let app = setup().await;
    let (_, initial) = call(&app, Method::GET, None).await;
    assert_eq!(
        initial["toolbar"],
        json!(["add", "pause_all", "resume_all", "stop_after", "schedule"])
    );

    let (status, patched) = patch(&app, &json!({"toolbar": ["add", "remove"]})).await;
    assert_eq!(status, 200);
    assert_eq!(patched["toolbar"], json!(["add", "remove"]));
    assert_eq!(
        call(&app, Method::GET, None).await.1["toolbar"],
        json!(["add", "remove"])
    );

    let (bad_status, bad_problem) = patch(&app, &json!({"toolbar": ["add", "bogus"]})).await;
    assert_eq!(bad_status, 422);
    assert_eq!(bad_problem["code"], "setting.invalid");
    assert_eq!(bad_problem["values"]["field"], "toolbar");

    let Setup { _dir, router } = app;
    drop(router);
    let path = _dir.path().join("xd.db");
    let mut legacy = start_values();
    legacy["toolbar"] = json!(["add", "pause_all"]);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute(
        "UPDATE library_preference SET json = ?1",
        [legacy.to_string()],
    )
    .unwrap();
    drop(db);
    let reloaded = setup_in(_dir).await;
    let (status, read) = call(&reloaded, Method::GET, None).await;
    assert_eq!(status, 200);
    assert_eq!(read["toolbar"], json!(["add", "pause_all"]));
}
