//! Mounted routes of the files of a ZIP: OpenAPI contract and role checks.
use std::path::Path;

use axum::http::{Method, StatusCode};
use bytes::Bytes;
use serde_json::Value;
use xd_api_kit::{Actor, Role, Via, assemble, compare, document};
use xd_runtime::http::zip_files;

use crate::common::{Answer, answer, request, rig};

fn approved_spec() -> Value {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../api/openapi.yaml");
    let text = std::fs::read_to_string(file).expect("approved openapi");
    serde_yaml_ng::from_str(&text).expect("valid yaml")
}

async fn send_as(router: &axum::Router, method: Method, role: Role) -> Answer {
    let body = Bytes::from_static(br#"{"paths":["a"],"selected":true}"#);
    let mut req = request(method, "/api/v1/downloads/dl_none/files", &[], Some(body));
    req.extensions_mut().insert(Actor {
        user: "alice".to_owned(),
        role,
        via: Via::Web,
    });
    answer(router, req).await
}

#[tokio::test]
async fn mounted_file_routes_match_openapi_yaml() {
    let rig = rig().await;
    let code = serde_json::to_value(document(zip_files(rig.app.clone()))).unwrap();
    let ours: Vec<_> = compare(&code, &approved_spec())
        .into_iter()
        .filter(|line| line.contains("/files"))
        .collect();
    assert_eq!(ours, Vec::<String>::new());
    let methods: Vec<_> = code["paths"]["/api/v1/downloads/{id}/files"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    assert_eq!(methods, ["get", "patch"]);
}

#[tokio::test]
async fn a_viewer_reads_the_files_and_only_a_member_chooses() {
    let rig = rig().await;
    let (router, _) = assemble(zip_files(rig.app.clone()), rig.state.clone());
    let read = send_as(&router, Method::GET, Role::Viewer).await;
    read.problem(404, "download.missing");
    let refused = send_as(&router, Method::PATCH, Role::Viewer).await;
    refused.problem(403, "access.denied");
    let missing = send_as(&router, Method::PATCH, Role::Member).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    missing.problem(404, "download.missing");
}
