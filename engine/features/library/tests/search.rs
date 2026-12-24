use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;
use xd_api_kit::{ApiState, assemble};
use xd_core::control::Events;
use xd_feature_library::{prepare, saved_filter_routes};

mod common;

struct Setup {
    _directory: TempDir,
    router: Router,
}

async fn setup() -> Setup {
    let directory = TempDir::new().expect("temporary database folder");
    let pool = xd_store_kit::open(&directory.path().join("engine.db"))
        .await
        .unwrap();
    prepare(&pool).await.unwrap();
    let (sender, _) = tokio::sync::broadcast::channel(4);
    let api = ApiState {
        downloads: std::sync::Arc::new(crate::common::Fake::default()),
        pool,
        events: Events(sender),
    };
    let (router, _) = assemble(vec![saved_filter_routes()], api);
    Setup {
        _directory: directory,
        router,
    }
}

async fn call(app: &Setup, method: Method, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(method)
        .uri(format!("/api/v1{uri}"))
        .header("content-type", "application/json")
        .body(Body::from(body.unwrap_or(Value::Null).to_string()))
        .unwrap();
    let response = app.router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn saved_filters_can_be_created_listed_changed_and_removed() {
    let app = setup().await;
    assert_eq!(
        call(&app, Method::GET, "/saved-filters", None).await.1,
        json!([])
    );
    let (status, created) = call(
        &app,
        Method::POST,
        "/saved-filters",
        Some(json!({"name":"Site","filter":"site:example","pinned":false})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(created["name"], "Site");
    assert_eq!(created["filter"], "site:example");
    assert_eq!(created["pinned"], false);
    let id = created["id"].as_str().unwrap();
    assert_eq!(
        call(&app, Method::GET, "/saved-filters", None).await.1[0],
        created
    );
    let (status, changed) = call(
        &app,
        Method::PATCH,
        &format!("/saved-filters/{id}"),
        Some(json!({"name":"Changed","filter":"site:changed","pinned":true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(changed["name"], "Changed");
    assert_eq!(changed["filter"], "site:changed");
    assert_eq!(changed["pinned"], true);
    assert_eq!(
        call(&app, Method::DELETE, &format!("/saved-filters/{id}"), None)
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        call(&app, Method::GET, "/saved-filters", None).await.1,
        json!([])
    );
}

#[tokio::test]
async fn saved_filter_creation_rejects_an_unknown_field_by_name() {
    let app = setup().await;
    let (status, problem) = call(
        &app,
        Method::POST,
        "/saved-filters",
        Some(json!({"name":"Bad","filter":"colour:red","pinned":false})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(problem["code"], "filter.invalid");
    assert_eq!(problem["values"]["field"], "colour");
}

#[tokio::test]
async fn saved_filter_creation_refuses_a_damaged_body() {
    let app = setup().await;
    let (status, problem) = call(
        &app,
        Method::POST,
        "/saved-filters",
        Some(json!({"name":"Missing fields"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(problem["code"], "filter.invalid");
    assert_eq!(problem["values"]["field"], "filter");
}

#[tokio::test]
async fn absent_saved_filters_answer_missing() {
    let app = setup().await;
    for (method, body) in [
        (Method::PATCH, Some(json!({"name":"Missing"}))),
        (Method::DELETE, None),
    ] {
        let (status, problem) = call(&app, method, "/saved-filters/sf_missing", body).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(problem["code"], "filter.missing");
    }
}

#[tokio::test]
async fn filters_without_backing_data_are_rejected_by_name() {
    let app = setup().await;
    for field in ["tag:x", "kind:video", "missing:true", "meaning:video"] {
        let (status, problem) = call(
            &app,
            Method::POST,
            "/saved-filters",
            Some(json!({"name":"Unsupported","filter":field,"pinned":false})),
        )
        .await;
        let name = field.split(':').next().unwrap();
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(problem["values"]["name"], name);
    }
}

#[tokio::test]
async fn saved_filter_changes_validate_filters_before_writing() {
    let app = setup().await;
    let (_, created) = call(
        &app,
        Method::POST,
        "/saved-filters",
        Some(json!({"name":"Supported","filter":"site:example","pinned":false})),
    )
    .await;
    let id = created["id"].as_str().unwrap();
    for (filter, field) in [("tag:x", "tag"), ("unknown:value", "unknown")] {
        let (status, problem) = call(
            &app,
            Method::PATCH,
            &format!("/saved-filters/{id}"),
            Some(json!({"filter":filter})),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(problem["code"], "filter.invalid");
        assert_eq!(problem["values"]["name"], field);
    }
    let (_, unchanged) = call(&app, Method::GET, "/saved-filters", None).await;
    assert_eq!(unchanged[0]["filter"], "site:example");
}

#[tokio::test]
async fn saved_filter_changes_refuse_a_damaged_body() {
    let app = setup().await;
    let (status, problem) = call(
        &app,
        Method::PATCH,
        "/saved-filters/sf_missing",
        Some(json!({"pinned":"yes"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(problem["values"]["field"], "filter");
}
