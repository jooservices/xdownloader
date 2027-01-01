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
        "/api/v1/captures/missed",
        "/api/v1/capture-policy",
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
        Some(capture_payload("https://example.test/a.zip")),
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
        Some(capture_payload("https://example.test/a.zip")),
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

    let read_policy = send_as(
        &router,
        Method::GET,
        "/api/v1/capture-policy",
        None,
        "alice",
        Role::Viewer,
        Via::Web,
    )
    .await;
    assert_eq!(read_policy.status, StatusCode::OK, "{}", read_policy.body);

    let refused_patch = send_as(
        &router,
        Method::PATCH,
        "/api/v1/capture-policy",
        Some(Bytes::from(json!({ "enabled": false }).to_string())),
        "bob",
        Role::Member,
        Via::Web,
    )
    .await;
    refused_patch.problem(403, "access.denied");

    let read_missed = send_as(
        &router,
        Method::GET,
        "/api/v1/captures/missed",
        None,
        "alice",
        Role::Viewer,
        Via::Web,
    )
    .await;
    assert_eq!(read_missed.status, StatusCode::OK, "{}", read_missed.body);

    let miss_body = Bytes::from(
        json!({
            "at": "2026-12-31T00:00:00Z",
            "link": "https://example.test/a.txt",
            "page": "",
            "name": "a.txt",
            "site": "example.test",
            "reason": "type"
        })
        .to_string(),
    );
    let refused_miss = send_as(
        &router,
        Method::POST,
        "/api/v1/captures/missed",
        Some(miss_body.clone()),
        "alice",
        Role::Viewer,
        Via::Web,
    )
    .await;
    refused_miss.problem(403, "access.denied");

    let ok_miss = send_as(
        &router,
        Method::POST,
        "/api/v1/captures/missed",
        Some(miss_body),
        "bob",
        Role::Member,
        Via::Extension,
    )
    .await;
    assert_eq!(ok_miss.status, StatusCode::NO_CONTENT, "{}", ok_miss.body);
}

const HTML_PAGE: &str = "http://127.0.0.1:9/library/page";

async fn post_html(router: &Router, body: Value) -> Answer {
    send_as(
        router,
        Method::POST,
        "/api/v1/resolutions",
        Some(Bytes::from(body.to_string())),
        "bob",
        Role::Member,
        Via::Extension,
    )
    .await
}

async fn read_done(router: &Router, id: &str) -> Value {
    for _ in 0..2_000 {
        let read = send_as(
            router,
            Method::GET,
            &format!("/api/v1/resolutions/{id}"),
            None,
            "bob",
            Role::Viewer,
            Via::Extension,
        )
        .await;
        assert_eq!(read.status, StatusCode::OK, "{}", read.body);
        if read.body["state"] != "running" {
            return read.body;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    panic!("resolution {id} did not finish");
}

#[tokio::test]
async fn posted_html_lists_its_three_files_and_keeps_the_page_link_ac1() {
    let rig = rig().await;
    let (router, _) = assemble(
        capture(&rig.state.pool, &rig.registry).await.unwrap(),
        rig.state.clone(),
    );
    // The page address and the files are on a closed local port: the engine opens no page.
    let html = r#"<html><head><title>Rendered</title></head><body>
        <a href="/files/a.zip">a</a><a href="/files/b.zip">b</a>
        <a href="http://127.0.0.1:9/files/c.zip#top">c</a></body></html>"#;
    let started = post_html(&router, json!({ "links": [HTML_PAGE], "html": html })).await;
    assert_eq!(started.status, StatusCode::ACCEPTED, "{}", started.body);
    assert_eq!(started.body["page_url"], HTML_PAGE);
    let done = read_done(&router, started.body["id"].as_str().unwrap()).await;
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(done["page_url"], HTML_PAGE);
    assert_eq!(done["title"], "Rendered");
    let links: Vec<&str> = done["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["link"].as_str().unwrap())
        .collect();
    assert_eq!(
        links,
        [
            "http://127.0.0.1:9/files/a.zip",
            "http://127.0.0.1:9/files/b.zip",
            "http://127.0.0.1:9/files/c.zip"
        ]
    );
}

#[tokio::test]
async fn html_larger_than_the_page_limit_is_refused_with_html_too_large_ac2() {
    let rig = rig().await;
    let (router, _) = assemble(
        capture(&rig.state.pool, &rig.registry).await.unwrap(),
        rig.state.clone(),
    );
    let limit = xd_feature_capture::app::resolve::MAX_HTML_BYTES;
    let at_limit = "a".repeat(limit);
    let fits = post_html(&router, json!({ "links": [HTML_PAGE], "html": at_limit })).await;
    assert_eq!(fits.status, StatusCode::ACCEPTED, "{}", fits.body);

    let too_big = "a".repeat(limit + 1);
    let refused = post_html(&router, json!({ "links": [HTML_PAGE], "html": too_big })).await;
    refused.problem(413, "html.too_large");

    // A body far beyond the limit, even before it is decoded, gets the same answer.
    let huge = "a".repeat(3 * limit);
    let refused = post_html(&router, json!({ "links": [HTML_PAGE], "html": huge })).await;
    refused.problem(413, "html.too_large");
}

#[tokio::test]
async fn html_needs_exactly_one_page_link() {
    let rig = rig().await;
    let (router, _) = assemble(
        capture(&rig.state.pool, &rig.registry).await.unwrap(),
        rig.state.clone(),
    );
    let two = post_html(
        &router,
        json!({ "links": [HTML_PAGE, "http://127.0.0.1:9/other"], "html": "<a href=\"/a\">a</a>" }),
    )
    .await;
    let values = two.problem(422, "link.invalid");
    assert_eq!(values["field"], "links");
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
