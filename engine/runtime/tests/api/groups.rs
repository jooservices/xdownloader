//! Mounted group routes: OpenAPI contract and role checks.
use std::path::Path;

use axum::Router;
use axum::http::{Method, StatusCode};
use bytes::Bytes;
use serde_json::{Value, json};
use xd_api_kit::{Actor, Role, Via, assemble, compare, document};
use xd_runtime::http::groups;

use crate::common::{Answer, answer, request, rig};

async fn call_group(
    router: &Router,
    method: Method,
    uri: &str,
    body: Option<Value>,
    role: Role,
) -> Answer {
    let payload = body.map(|value| Bytes::from(value.to_string()));
    let mut req = request(
        method,
        uri,
        &[("content-type", "application/json")],
        payload,
    );
    req.extensions_mut().insert(Actor {
        user: "local".to_owned(),
        role,
        via: Via::Web,
    });
    answer(router, req).await
}

#[tokio::test]
async fn test_mounted_group_routes_match_openapi_yaml() {
    let spec_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../api/openapi.yaml");
    let approved: Value =
        serde_yaml_ng::from_str(&std::fs::read_to_string(spec_path).unwrap()).unwrap();
    let code = serde_json::to_value(document(groups())).unwrap();
    assert_eq!(compare(&code, &approved), Vec::<String>::new());
    let paths = code["paths"].as_object().unwrap();
    assert!(paths.contains_key("/api/v1/groups"));
    assert!(paths.contains_key("/api/v1/groups/{id}"));
}

#[tokio::test]
async fn test_roles_are_enforced_on_mounted_group_routes() {
    let rig = rig().await;
    xd_feature_library::prepare(&rig.state.pool).await.unwrap();
    let (router, _) = assemble(groups(), rig.state.clone());

    let read = call_group(&router, Method::GET, "/api/v1/groups", None, Role::Viewer).await;
    assert_eq!(read.status, StatusCode::OK, "{}", read.body);

    let create_body = json!({ "name": "Pack", "ids": [] });
    let refused_post = call_group(
        &router,
        Method::POST,
        "/api/v1/groups",
        Some(create_body.clone()),
        Role::Viewer,
    )
    .await;
    refused_post.problem(403, "access.denied");

    let created = call_group(
        &router,
        Method::POST,
        "/api/v1/groups",
        Some(create_body),
        Role::Member,
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    let id = created.body["id"].as_str().expect("group id");
    let item_uri = format!("/api/v1/groups/{id}");

    let rename_body = json!({ "name": "Renamed" });
    let refused_patch = call_group(
        &router,
        Method::PATCH,
        &item_uri,
        Some(rename_body.clone()),
        Role::Viewer,
    )
    .await;
    refused_patch.problem(403, "access.denied");

    let renamed = call_group(
        &router,
        Method::PATCH,
        &item_uri,
        Some(rename_body),
        Role::Member,
    )
    .await;
    assert_eq!(renamed.status, StatusCode::OK, "{}", renamed.body);
    assert_eq!(renamed.body["name"], "Renamed");

    let refused_delete = call_group(&router, Method::DELETE, &item_uri, None, Role::Viewer).await;
    refused_delete.problem(403, "access.denied");

    let deleted = call_group(&router, Method::DELETE, &item_uri, None, Role::Member).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT, "{}", deleted.body);
}
