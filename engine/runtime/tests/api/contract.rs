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

/// The answers and bodies of `/exports` and `/imports` that the code gives, each in both files.
#[tokio::test]
async fn exports_and_imports_list_every_answer_and_body_of_the_code_in_the_approved_file() {
    let rig = rig().await;
    let code = serde_json::to_value(document(vec![routes(rig.app.clone())])).unwrap();
    let file = approved();
    let errors = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../api/errors.toml"),
    )
    .expect("the codes");
    for (name, root, path) in [
        ("code", &code, "/api/v1/"),
        ("api/openapi.yaml", &file, "/"),
    ] {
        let export = &root["paths"][format!("{path}exports")]["post"]["responses"];
        for (status, word) in [("507", "disk.full"), ("500", "disk.failed")] {
            let text = export[status]["description"].as_str().unwrap_or_default();
            assert!(text.contains(word), "{name}: POST /exports {status} {text}");
            assert!(
                export[status]["content"]["application/problem+json"].is_object(),
                "{name}: POST /exports {status} is a problem"
            );
            for each in text.split(", ") {
                assert!(errors.contains(&format!("[\"{each}\"]")), "{each}");
            }
        }
        let bodies = &root["paths"][format!("{path}imports")]["post"]["requestBody"]["content"];
        for kind in ["application/json", "text/csv", "text/plain"] {
            assert!(
                bodies[kind].is_object(),
                "{name}: POST /imports body {kind}"
            );
        }
        assert!(
            bodies["multipart/form-data"].is_object(),
            "{name}: POST /imports body multipart/form-data"
        );
    }
}

/// `/credentials`, `/credentials/{id}` and `/cookies` match `api/openapi.yaml` in every method,
/// request body, response schema and error code.
#[tokio::test]
async fn credentials_and_cookies_match_the_approved_file() {
    let vault: std::sync::Arc<dyn xd_core::control::Secrets> =
        std::sync::Arc::new(xd_platform_secrets::MemoryVault::new());
    let code = serde_json::to_value(document(xd_runtime::http::credentials_routes(vault))).unwrap();
    let file = approved();
    let report = compare(&code, &file);
    assert!(report.is_empty(), "{}", report.join("\n"));

    let paths = code["paths"].as_object().unwrap();
    assert_eq!(paths.len(), 3);
    for (path, wanted_methods) in [
        ("/api/v1/credentials", vec!["get", "post"]),
        ("/api/v1/credentials/{id}", vec!["delete"]),
        ("/api/v1/cookies", vec!["post"]),
    ] {
        let mut actual: Vec<_> = paths[path].as_object().unwrap().keys().cloned().collect();
        actual.sort();
        assert_eq!(actual, wanted_methods, "{path}");
    }

    let errors = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../api/errors.toml"),
    )
    .expect("the codes");
    for (path, method, status, expected) in [
        ("credentials", "post", "503", "secrets.locked"),
        ("credentials", "post", "503", "secrets.denied"),
        ("credentials/{id}", "delete", "404", "credential.missing"),
        ("cookies", "post", "422", "cookies.invalid"),
        ("cookies", "post", "503", "secrets.locked"),
        ("cookies", "post", "503", "secrets.denied"),
    ] {
        let desc =
            code["paths"][format!("/api/v1/{path}")][method]["responses"][status]["description"]
                .as_str()
                .unwrap_or_default();
        assert!(desc.contains(expected), "{path} {method} {status}: {desc}");
        assert!(errors.contains(&format!("[\"{expected}\"]")), "{expected}");
    }
    assert!(
        code["paths"]["/api/v1/cookies"]["post"]["requestBody"]["content"]["multipart/form-data"]
            .is_object()
    );
}
