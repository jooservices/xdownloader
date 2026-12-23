use std::sync::Arc;

use async_trait::async_trait;
use axum::Json;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;
use xd_api_kit::{ApiState, Routes, Switch, assemble, assemble_with, compare, document, run};
use xd_core::control::{
    ControlError, Desired, Downloads, Events, Failure, New, Page, Patch, Query, Snapshot,
};
use xd_core::files::Removal;

use axum::Router;
use utoipa::ToSchema;
use utoipa::openapi::OpenApi;
use utoipa_axum::{router::OpenApiRouter, routes};

struct Nothing;

const GONE: ControlError = ControlError::NotFound;

#[async_trait]
impl Downloads for Nothing {
    async fn add(&self, _new: New) -> Result<String, ControlError> {
        Err(GONE)
    }
    async fn set(&self, _id: &str, _d: Desired, _rev: Option<u64>) -> Result<(), ControlError> {
        Err(GONE)
    }
    async fn hold(&self, _id: &str, _why: Failure) -> Result<(), ControlError> {
        Err(GONE)
    }
    async fn clear(&self, _id: &str, _code: &str) -> Result<(), ControlError> {
        Err(GONE)
    }
    async fn patch(&self, _id: &str, _p: Patch, _rev: Option<u64>) -> Result<(), ControlError> {
        Err(GONE)
    }
    async fn remove(
        &self,
        _id: &str,
        _files: Option<Removal>,
        _rev: Option<u64>,
    ) -> Result<(), ControlError> {
        Err(GONE)
    }
    async fn get(&self, _id: &str) -> Option<Snapshot> {
        None
    }
    async fn list(&self, _query: Query) -> Page {
        Page::default()
    }
}

async fn state() -> (TempDir, ApiState) {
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
    (dir, state)
}

#[derive(serde::Serialize, ToSchema)]
struct Demo {
    n: i64,
}

#[derive(serde::Serialize, ToSchema)]
struct DemoMore {
    n: i64,
    extra: String,
}

#[utoipa::path(get, path = "/demo", responses((status = 200, body = Demo)))]
async fn demo() -> Json<Demo> {
    Json(Demo { n: 7 })
}

#[utoipa::path(get, path = "/demo", responses((status = 200, body = DemoMore)))]
async fn demo_more() -> Json<DemoMore> {
    Json(DemoMore {
        n: 7,
        extra: String::new(),
    })
}

#[utoipa::path(post, path = "/other", responses((status = 200, body = Demo)))]
async fn other() -> Json<Demo> {
    Json(Demo { n: 1 })
}

fn demo_routes() -> Routes {
    Routes {
        module: "demo",
        router: OpenApiRouter::new().routes(routes!(demo)),
    }
}

fn more_routes() -> Routes {
    Routes {
        module: "demo",
        router: OpenApiRouter::new().routes(routes!(demo_more)),
    }
}

fn other_routes(module: &'static str) -> Routes {
    Routes {
        module,
        router: OpenApiRouter::new().routes(routes!(other)),
    }
}

async fn call(router: &Router, method: &str, uri: &str) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .body(Body::empty())
        .expect("request");
    let response = router.clone().oneshot(request).await.expect("response");
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, body)
}

fn doc_json(document: &OpenApi) -> Value {
    serde_json::to_value(document).expect("json")
}

#[tokio::test]
async fn test_route_and_its_type_are_in_the_description_ac1() {
    let (_dir, state) = state().await;
    let (router, api) = assemble(vec![demo_routes()], state);
    let json = doc_json(&api);
    let schema = &json["paths"]["/api/v1/demo"]["get"]["responses"]["200"]["content"]["application/json"]
        ["schema"];
    assert_eq!(schema["$ref"], "#/components/schemas/Demo");
    assert_eq!(
        json["components"]["schemas"]["Demo"]["properties"]["n"]["type"],
        "integer"
    );
    let (status, body) = call(&router, "GET", "/api/v1/demo").await;
    assert_eq!((status, body), (StatusCode::OK, json!({"n": 7})));
}

#[tokio::test]
async fn test_module_that_is_off_answers_404_module_off_ac2() {
    let (_dir, state) = state().await;
    let switch = Switch::new(["demo"]);
    let (router, _) = assemble_with(vec![demo_routes()], state, switch.clone());
    assert_eq!(call(&router, "GET", "/api/v1/demo").await.0, StatusCode::OK);
    switch.set("demo", false);
    let (status, body) = call(&router, "GET", "/api/v1/demo").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["code"], "module.off");
    assert_eq!(body["status"], 404);
    assert_eq!(body["type"], "about:blank");
    assert_eq!(body["values"], json!({}));
    switch.set("demo", true);
    assert_eq!(call(&router, "GET", "/api/v1/demo").await.0, StatusCode::OK);
}

#[tokio::test]
async fn test_a_module_that_is_not_in_the_switch_is_off_ac2() {
    let (_dir, state) = state().await;
    let (router, _) = assemble_with(vec![demo_routes()], state, Switch::new(Vec::<&str>::new()));
    assert_eq!(
        call(&router, "GET", "/api/v1/demo").await.0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn test_switch_answers_per_module() {
    let switch = Switch::new(["a"]);
    assert!(switch.is_on("a"));
    assert!(!switch.is_on("b"));
    let copy = switch.clone();
    copy.set("b", true);
    copy.set("a", false);
    assert!(switch.is_on("b"));
    assert!(!switch.is_on("a"));
}

#[tokio::test]
async fn test_two_modules_with_different_paths_work_side_by_side() {
    let (_dir, state) = state().await;
    let (router, api) = assemble(vec![demo_routes(), other_routes("other")], state);
    assert_eq!(doc_json(&api)["paths"].as_object().expect("paths").len(), 2);
    assert_eq!(
        call(&router, "POST", "/api/v1/other").await.0,
        StatusCode::OK
    );
    assert_eq!(
        call(&router, "GET", "/api/v1/missing").await.0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
#[should_panic(expected = "path /demo is in modules demo and other")]
async fn test_a_path_that_exists_twice_is_refused() {
    let (_dir, state) = state().await;
    let twice = Routes {
        module: "other",
        router: OpenApiRouter::new().routes(routes!(demo)),
    };
    let _ = assemble(vec![demo_routes(), twice], state);
}

fn code_of(routes: Vec<Routes>) -> Value {
    doc_json(&document(routes))
}

/// The approved file of the same routes: its paths are relative to the server `/api/v1`.
fn approved_of(routes: Vec<Routes>) -> Value {
    let mut json = code_of(routes);
    let paths = json["paths"].as_object().expect("paths").clone();
    json["paths"] = paths
        .into_iter()
        .map(|(path, item)| (path.replacen("/api/v1", "", 1), item))
        .collect();
    json
}

#[test]
fn test_document_of_no_routes_has_the_title() {
    let json = approved_of(vec![]);
    assert_eq!(json["info"]["title"], "xDownloader");
    assert_eq!(json["paths"], json!({}));
}

#[test]
fn test_same_code_and_file_have_no_difference_ac3() {
    let approved = approved_of(vec![demo_routes()]);
    assert!(compare(&code_of(vec![demo_routes()]), &approved).is_empty());
}

#[test]
fn test_extra_field_names_the_path_and_the_field_ac3() {
    let approved = approved_of(vec![demo_routes()]);
    let code = code_of(vec![more_routes()]);
    let found = compare(&code, &approved);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].contains("GET /api/v1/demo"), "{}", found[0]);
    assert!(found[0].contains("extra"), "{}", found[0]);
}

#[test]
fn test_path_without_the_prefix_is_found_in_the_approved_file() {
    let approved =
        json!({"paths": {"/demo": {"get": {"responses": {"200": {"description": "x"}}}}}});
    let code = code_of(vec![demo_routes()]);
    let found = compare(&code, &approved);
    assert_eq!(found.len(), 1);
    assert!(found[0].contains("field n"), "{}", found[0]);
}

#[test]
fn test_path_and_method_that_are_not_approved_are_named() {
    let approved = approved_of(vec![demo_routes()]);
    let code = code_of(vec![demo_routes(), other_routes("other")]);
    assert_eq!(
        compare(&code, &approved),
        ["POST /api/v1/other: not in api/openapi.yaml"]
    );
    let approved_other = json!({"paths": {"/demo": {"post": {}}}});
    assert_eq!(
        compare(&code_of(vec![demo_routes()]), &approved_other),
        ["GET /api/v1/demo: not in api/openapi.yaml"]
    );
}

fn approved_with(operation: &Value) -> Value {
    json!({
        "paths": {"/things": {"get": operation}},
        "components": {"schemas": {
            "Thing": {"type": "object", "properties": {
                "id": {"type": "string"},
                "tags": {"type": "array", "items": {"type": "string"}},
                "next": {"$ref": "#/components/schemas/Thing"},
                "size": {"type": ["integer", "null"]},
                "any": {"enum": [1, 2]}
            }},
            "Pair": {"allOf": [{"$ref": "#/components/schemas/Thing"}, {"type": "object", "properties": {"b": {"type": "boolean"}}}]}
        }},
        "parameters": {"Limit": {"name": "limit", "in": "query"}}
    })
}

fn code_with(operation: &Value) -> Value {
    json!({"paths": {"/api/v1/things": {"get": operation}}, "components": approved_with(&json!({}))["components"], "parameters": approved_with(&json!({}))["parameters"]})
}

#[test]
fn test_parameters_bodies_and_responses_are_compared_with_their_references() {
    let rich = json!({
        "parameters": [{"$ref": "#/parameters/Limit"}, {"name": "q", "in": "query"}],
        "requestBody": {"content": {"application/json": {"schema": {"$ref": "#/components/schemas/Pair"}}}},
        "responses": {
            "200": {"content": {"application/json": {"schema": {"$ref": "#/components/schemas/Thing"}}}},
            "404": {"description": "none"},
            "400": {"content": {"text/plain": {"schema": {"type": "string"}}}}
        }
    });
    let same = compare(&code_with(&rich), &approved_with(&rich));
    assert!(same.is_empty(), "{same:?}");
    let narrower = json!({"parameters": [{"name": "q", "in": "query"}], "responses": {"200": {"description": "x"}}});
    let found = compare(&code_with(&rich), &approved_with(&narrower));
    let text = found.join("\n");
    for expected in [
        "parameter query limit",
        "request field b: boolean",
        "request field id: string",
        "request field size: integer|null",
        "request field tags[]: string",
        "response 200 field next.id: string",
        "response 400 field value: string",
        "response 404",
        "response 200 field any: any",
    ] {
        assert!(text.contains(expected), "{expected} in {text}");
    }
}

#[test]
fn test_a_schema_that_refers_to_itself_ends() {
    let schema = json!({"$ref": "#/components/schemas/Thing"});
    let operation =
        json!({"responses": {"200": {"content": {"application/json": {"schema": schema}}}}});
    let found = compare(&code_with(&operation), &approved_with(&json!({})));
    assert!(
        found.iter().any(|f| f.contains("next.next.next")),
        "{found:?}"
    );
    assert!(
        found
            .iter()
            .all(|f| !f.contains("next.next.next.next.next.next.next.next.next"))
    );
}

#[test]
fn test_a_reference_that_does_not_exist_gives_a_fact_of_its_own() {
    let operation = json!({"parameters": [{"$ref": "#/parameters/Nope"}], "responses": {"200": {"$ref": "#/responses/Nope"}}});
    let found = compare(&code_with(&operation), &approved_with(&json!({})));
    let text = found.join("\n");
    assert!(text.contains("unresolved #/parameters/Nope"), "{text}");
    assert!(text.contains("unresolved #/responses/Nope"), "{text}");
}

#[test]
fn test_a_document_without_paths_has_nothing_to_compare() {
    assert!(compare(&json!({}), &json!({})).is_empty());
    assert!(compare(&json!({"paths": {"/a": {"summary": "x"}}}), &json!({})).is_empty());
}

fn run_with(args: &[&str], routes: Vec<Routes>) -> (u8, String, String) {
    let args: Vec<String> = args.iter().map(|a| (*a).to_string()).collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = run(&args, routes, &mut out, &mut err);
    (
        code,
        String::from_utf8(out).expect("utf8"),
        String::from_utf8(err).expect("utf8"),
    )
}

fn write_approved(dir: &TempDir, routes: Vec<Routes>) -> String {
    let path = dir.path().join("openapi.yaml");
    let yaml = serde_yaml_ng::to_string(&approved_of(routes)).expect("yaml");
    std::fs::write(&path, yaml).expect("write");
    path.to_string_lossy().replace('\\', "/")
}

#[test]
fn test_binary_logic_prints_the_description() {
    let (code, out, err) = run_with(&[], vec![demo_routes()]);
    assert_eq!((code, err.as_str()), (0, ""));
    assert!(out.contains("/api/v1/demo"), "{out}");
}

#[test]
fn test_check_ends_with_0_when_the_file_is_up_to_date() {
    let dir = TempDir::new().expect("dir");
    let file = write_approved(&dir, vec![demo_routes()]);
    let (code, out, err) = run_with(&["check", &file], vec![demo_routes()]);
    assert_eq!((code, err.as_str()), (0, ""));
    assert_eq!(out, "api: ok\n");
}

#[test]
fn test_check_ends_with_1_and_names_path_and_field_ac3() {
    let dir = TempDir::new().expect("dir");
    let file = write_approved(&dir, vec![demo_routes()]);
    let (code, out, err) = run_with(&["check", &file], vec![more_routes()]);
    assert_eq!((code, out.as_str()), (1, ""));
    assert!(err.contains("GET /api/v1/demo"), "{err}");
    assert!(err.contains("extra"), "{err}");
}

#[test]
fn test_check_ends_with_1_when_the_file_cannot_be_read_or_parsed() {
    let dir = TempDir::new().expect("dir");
    let missing = format!(
        "{}/none.yaml",
        dir.path().to_string_lossy().replace('\\', "/")
    );
    let (code, _, err) = run_with(&["check", &missing], vec![]);
    assert_eq!(code, 1);
    assert!(
        err.contains("cannot read") && err.contains("none.yaml"),
        "{err}"
    );
    let broken = dir.path().join("broken.yaml");
    std::fs::write(&broken, "a: [").expect("write");
    let (code, _, err) = run_with(&["check", &broken.to_string_lossy()], vec![]);
    assert_eq!(code, 1);
    assert!(err.contains("cannot parse"), "{err}");
}

#[test]
fn test_unknown_arguments_print_the_usage_and_end_with_2() {
    for args in [&["check"][..], &["other"], &["check", "a", "b"]] {
        let (code, out, err) = run_with(args, vec![]);
        assert_eq!((code, out.as_str()), (2, ""));
        assert!(err.starts_with("usage: openapi"), "{err}");
    }
}

#[test]
fn test_the_real_binary_checks_the_committed_file() {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../api/openapi.yaml");
    let ok = std::process::Command::new(env!("CARGO_BIN_EXE_openapi"))
        .args(["check", root])
        .output()
        .expect("run");
    assert!(
        ok.status.success(),
        "{}",
        String::from_utf8_lossy(&ok.stderr)
    );
    let printed = std::process::Command::new(env!("CARGO_BIN_EXE_openapi"))
        .output()
        .expect("run");
    assert!(printed.status.success());
    assert!(String::from_utf8_lossy(&printed.stdout).contains("xDownloader"));
}
