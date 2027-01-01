//! The routes say what `api/openapi.yaml` says.
use std::path::Path;

use serde_json::Value;
use xd_api_kit::{compare, document};
use xd_runtime::http::routes;

use crate::common::rig;

fn approved() -> Value {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../api/openapi.yaml");
    let text = std::fs::read_to_string(file).expect("the approved file");
    serde_yaml_ng::from_str(&text).expect("yaml")
}

#[tokio::test]
async fn every_operation_is_in_the_approved_file_with_the_same_input_output_and_errors() {
    let rig = rig().await;
    let code = serde_json::to_value(document(vec![
        routes(rig.app.clone()),
        xd_feature_library::preferences_routes(),
    ]))
    .unwrap();
    let report = compare(&code, &approved());
    assert!(report.is_empty(), "{}", report.join("\n"));
    let paths = code["paths"].as_object().unwrap();
    let wanted = [
        "/api/v1/probes",
        "/api/v1/downloads",
        "/api/v1/downloads/{id}",
        "/api/v1/storage/roots",
        "/api/v1/notification-tests",
        "/api/v1/operations",
        "/api/v1/operations/{id}",
        "/api/v1/operations/{id}/reversals",
        "/api/v1/summary",
        "/api/v1/downloads/{id}/content",
        "/api/v1/downloads/{id}/openings",
        "/api/v1/me/preferences",
        "/api/v1/queues",
        "/api/v1/queues/{id}",
        "/api/v1/queues/{id}/order",
        "/api/v1/exports",
        "/api/v1/imports",
        "/api/v1/imports/{id}/applications",
    ];
    for path in wanted {
        assert!(paths.contains_key(path), "{path}");
    }
    assert_eq!(paths.len(), wanted.len());
    let methods = |path: &str| {
        let mut all: Vec<_> = paths[path].as_object().unwrap().keys().cloned().collect();
        all.sort();
        all
    };
    assert_eq!(methods("/api/v1/downloads"), ["get", "post"]);
    assert_eq!(
        methods("/api/v1/downloads/{id}"),
        ["delete", "get", "patch"]
    );
    assert_eq!(methods("/api/v1/storage/roots"), ["get"]);
    assert_eq!(methods("/api/v1/probes"), ["post"]);
    assert_eq!(methods("/api/v1/notification-tests"), ["post"]);
    assert_eq!(methods("/api/v1/operations"), ["post"]);
    assert_eq!(methods("/api/v1/operations/{id}"), ["get"]);
    assert_eq!(methods("/api/v1/operations/{id}/reversals"), ["post"]);
    assert_eq!(methods("/api/v1/summary"), ["get"]);
    assert_eq!(methods("/api/v1/downloads/{id}/content"), ["get"]);
    assert_eq!(methods("/api/v1/downloads/{id}/openings"), ["post"]);
    assert_eq!(methods("/api/v1/me/preferences"), ["get", "patch"]);
    assert_eq!(methods("/api/v1/queues"), ["get", "post"]);
    assert_eq!(methods("/api/v1/queues/{id}"), ["delete", "patch"]);
    assert_eq!(methods("/api/v1/queues/{id}/order"), ["put"]);
    assert_eq!(methods("/api/v1/exports"), ["post"]);
    assert_eq!(methods("/api/v1/imports"), ["post"]);
    assert_eq!(methods("/api/v1/imports/{id}/applications"), ["post"]);
}
