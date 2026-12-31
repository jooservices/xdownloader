//! Mounted tag routes: OpenAPI contract and role checks.
use std::path::Path;

use axum::http::{Method, StatusCode};
use serde_json::Value;
use xd_api_kit::{Actor, Role, Via, assemble, compare, document};
use xd_runtime::http::tags;

use crate::common::{Answer, answer, request, rig};

fn approved_spec() -> Value {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../api/openapi.yaml");
    let text = std::fs::read_to_string(file).expect("approved openapi");
    serde_yaml_ng::from_str(&text).expect("valid yaml")
}

async fn send_as(router: &axum::Router, method: Method, uri: &str, role: Role) -> Answer {
    let mut req = request(method, uri, &[], None);
    req.extensions_mut().insert(Actor {
        user: "alice".to_owned(),
        role,
        via: Via::Web,
    });
    answer(router, req).await
}

#[tokio::test]
async fn mounted_tag_routes_match_openapi_yaml() {
    let code = serde_json::to_value(document(tags())).unwrap();
    let ours: Vec<_> = compare(&code, &approved_spec())
        .into_iter()
        .filter(|line| line.contains("/tags"))
        .collect();
    assert_eq!(ours, Vec::<String>::new());
}

#[tokio::test]
async fn a_viewer_reads_tags_and_only_an_admin_takes_one_off() {
    let rig = rig().await;
    xd_feature_library::prepare(&rig.state.pool).await.unwrap();
    let (router, _) = assemble(tags(), rig.state.clone());
    let read = send_as(&router, Method::GET, "/api/v1/tags", Role::Viewer).await;
    assert_eq!(read.status, StatusCode::OK, "{}", read.body);
    let refused = send_as(&router, Method::DELETE, "/api/v1/tags/a", Role::Member).await;
    refused.problem(403, "access.denied");
    let missing = send_as(&router, Method::DELETE, "/api/v1/tags/a", Role::Admin).await;
    missing.problem(404, "tag.missing");
}
