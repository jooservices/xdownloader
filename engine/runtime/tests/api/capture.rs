//! Mounted capture routes: OpenAPI contract, role checks and store errors.
use std::path::Path;

use axum::Router;
use axum::http::{Method, StatusCode};
use bytes::Bytes;
use serde_json::{Value, json};
use xd_api_kit::{Actor, Role, Via, assemble, compare, document};
use xd_runtime::http::capture;

use crate::common::{Answer, answer, request, rig};

fn approved_spec() -> Value {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../api/openapi.yaml");
    let text = std::fs::read_to_string(file).expect("approved openapi");
    serde_yaml_ng::from_str(&text).expect("valid yaml")
}

fn capture_payload(link: &str) -> Bytes {
    Bytes::from(
        json!({
            "link": link,
            "method": "GET",
            "page": "https://example.test/page",
            "headers": [],
            "private": false
        })
        .to_string(),
    )
}

async fn send_as(
    router: &Router,
    method: Method,
    uri: &str,
    body: Option<Bytes>,
    user: &str,
    role: Role,
    via: Via,
) -> Answer {
    let mut req = request(method, uri, &[("content-type", "application/json")], body);
    req.extensions_mut().insert(Actor {
        user: user.to_owned(),
        role,
        via,
    });
    answer(router, req).await
}

#[tokio::test]
async fn mounted_capture_routes_match_openapi_yaml() {
    let rig = rig().await;
    let routes = capture(&rig.state.pool, &rig.registry).await.unwrap();
    let code = serde_json::to_value(document(routes)).unwrap();
    assert_eq!(compare(&code, &approved_spec()), Vec::<String>::new());
    let paths = code["paths"].as_object().unwrap();
    for path in [
        "/api/v1/captures",
        "/api/v1/captures/{id}",
        "/api/v1/resolutions",
        "/api/v1/resolutions/{id}",
        "/api/v1/link-checks",
    ] {
        assert!(paths.contains_key(path), "{path}");
    }
}

#[tokio::test]
async fn roles_are_enforced_on_mounted_capture_routes() {
    let rig = rig().await;
    let (router, _) = assemble(
        capture(&rig.state.pool, &rig.registry).await.unwrap(),
        rig.state.clone(),
    );

    let refused_post = send_as(
        &router,
        Method::POST,
        "/api/v1/captures",
        Some(capture_payload("https://example.test/a.bin")),
        "alice",
        Role::Viewer,
        Via::Web,
    )
    .await;
    refused_post.problem(403, "access.denied");

    let created = send_as(
        &router,
        Method::POST,
        "/api/v1/captures",
        Some(capture_payload("https://example.test/a.bin")),
        "bob",
        Role::Member,
        Via::Extension,
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    let id = created.body["id"].as_str().expect("capture id");
    let item_uri = format!("/api/v1/captures/{id}");

    let read_viewer = send_as(
        &router,
        Method::GET,
        &item_uri,
        None,
        "alice",
        Role::Viewer,
        Via::Web,
    )
    .await;
    assert_eq!(read_viewer.status, StatusCode::OK, "{}", read_viewer.body);
    assert_eq!(read_viewer.body["id"], id);

    let refused_delete = send_as(
        &router,
        Method::DELETE,
        &item_uri,
        None,
        "alice",
        Role::Viewer,
        Via::Web,
    )
    .await;
    refused_delete.problem(403, "access.denied");

    let dropped = send_as(
        &router,
        Method::DELETE,
        &item_uri,
        None,
        "bob",
        Role::Member,
        Via::Extension,
    )
    .await;
    assert_eq!(dropped.status, StatusCode::NO_CONTENT, "{}", dropped.body);

    let res_body = Bytes::from(json!({ "links": ["https://example.test/page"] }).to_string());
    let refused_res = send_as(
        &router,
        Method::POST,
        "/api/v1/resolutions",
        Some(res_body),
        "alice",
        Role::Viewer,
        Via::Web,
    )
    .await;
    refused_res.problem(403, "access.denied");

    let missing_res = send_as(
        &router,
        Method::GET,
        "/api/v1/resolutions/res_none",
        None,
        "alice",
        Role::Viewer,
        Via::Web,
    )
    .await;
    missing_res.problem(404, "resolution.missing");

    let check_body = Bytes::from(json!({ "links": ["http://127.0.0.1:17999/a.bin"] }).to_string());
    let refused_check = send_as(
        &router,
        Method::POST,
        "/api/v1/link-checks",
        Some(check_body.clone()),
        "alice",
        Role::Viewer,
        Via::Web,
    )
    .await;
    refused_check.problem(403, "access.denied");

    let checked = send_as(
        &router,
        Method::POST,
        "/api/v1/link-checks",
        Some(check_body),
        "bob",
        Role::Member,
        Via::Web,
    )
    .await;
    assert_eq!(checked.status, StatusCode::OK, "{}", checked.body);
    assert_eq!(checked.body[0]["alive"], true);
    assert_eq!(checked.body[0]["size"], 1000);
}

#[tokio::test]
async fn mount_returns_store_error_when_capture_schema_is_newer() {
    let dir = tempfile::tempdir().unwrap();
    let pool = xd_store_kit::open(&dir.path().join("xd.db")).await.unwrap();
    xd_store_kit::prepare(&pool).await.unwrap();
    pool.write(|tx| {
        tx.execute(
            "INSERT INTO kit_migration(module, version, applied_at) VALUES ('capture', 99, 1)",
            [],
        )?;
        Ok(())
    })
    .await
    .unwrap();
    let registry = tokio::sync::RwLock::new(xd_core::module::Registry::default());
    let error = capture(&pool, &registry).await.err().expect("newer schema");
    assert_eq!(error.code(), "store.newer");
}
