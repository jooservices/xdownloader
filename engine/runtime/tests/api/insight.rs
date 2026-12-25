//! Mounted insight routes: OpenAPI contract, role checks and store errors.
use std::path::Path;

use axum::http::{Method, StatusCode};
use bytes::Bytes;
use serde_json::{Value, json};
use xd_api_kit::{Actor, Role, Via, assemble, compare, document};
use xd_runtime::http::insight;

use crate::common::{answer, request, rig};

fn approved() -> Value {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../api/openapi.yaml");
    let text = std::fs::read_to_string(file).expect("the approved file");
    serde_yaml_ng::from_str(&text).expect("yaml")
}

#[tokio::test]
async fn mounted_insight_routes_match_openapi_yaml() {
    let rig = rig().await;
    let routes = insight(
        &rig.state.pool,
        rig.fake.clone(),
        vec!["direct".to_owned(), "http".to_owned()],
    )
    .await
    .unwrap();
    let code = serde_json::to_value(document(routes)).unwrap();
    assert_eq!(compare(&code, &approved()), Vec::<String>::new());
    let paths = code["paths"].as_object().unwrap();
    for path in [
        "/api/v1/downloads/{id}/log",
        "/api/v1/downloads/{id}/gain",
        "/api/v1/error-reports",
    ] {
        assert!(paths.contains_key(path), "{path}");
    }
}

#[tokio::test]
async fn roles_and_ownership_are_enforced_on_mounted_insight_routes() {
    let rig = rig().await;
    let id = rig.fake.seed("/a.bin", 1);
    rig.fake.all.lock().unwrap()[0].owner = "alice".to_owned();
    let routes = insight(&rig.state.pool, rig.fake.clone(), vec!["http".to_owned()])
        .await
        .unwrap();
    let (router, _) = assemble(routes, rig.state.clone());

    let call = |method: Method, uri: &str, body: Option<Bytes>, actor: Actor| {
        let mut req = request(method, uri, &[("content-type", "application/json")], body);
        req.extensions_mut().insert(actor);
        answer(&router, req)
    };

    let viewer = Actor {
        user: "alice".to_owned(),
        role: Role::Viewer,
        via: Via::Web,
    };
    let refused = call(
        Method::POST,
        "/api/v1/error-reports",
        Some(Bytes::from(r#"{"hours":1}"#)),
        viewer,
    )
    .await;
    refused.problem(403, "access.denied");

    let member = Actor {
        user: "bob".to_owned(),
        role: Role::Member,
        via: Via::Web,
    };
    let created = call(
        Method::POST,
        "/api/v1/error-reports",
        Some(Bytes::from(r#"{"hours":1}"#)),
        member.clone(),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED);
    assert!(
        created.body["text"]
            .as_str()
            .unwrap()
            .contains("module http ")
    );

    let foreign_gain = call(
        Method::GET,
        &format!("/api/v1/downloads/{id}/gain"),
        None,
        member,
    )
    .await;
    foreign_gain.problem(404, "download.missing");

    let owner = Actor {
        user: "alice".to_owned(),
        role: Role::Member,
        via: Via::Web,
    };
    let own_gain = call(
        Method::GET,
        &format!("/api/v1/downloads/{id}/gain"),
        None,
        owner,
    )
    .await;
    own_gain.problem(404, "gain.one_lane");
}

#[tokio::test]
async fn viewer_gets_own_download_log_and_is_refused_on_error_reports_via_kit_guard() {
    let rig = rig().await;
    let id = rig.fake.seed("/a.bin", 1);
    rig.fake.all.lock().unwrap()[0].owner = "alice".to_owned();
    let routes = insight(&rig.state.pool, rig.fake.clone(), vec!["http".to_owned()])
        .await
        .unwrap();
    xd_insight::store::log::note(&rig.state.pool, &id, "added", &[])
        .await
        .unwrap();
    let (router, _) = assemble(routes, rig.state.clone());

    let viewer = Actor {
        user: "alice".to_owned(),
        role: Role::Viewer,
        via: Via::Web,
    };
    let mut log_req = request(
        Method::GET,
        &format!("/api/v1/downloads/{id}/log"),
        &[],
        None,
    );
    log_req.extensions_mut().insert(viewer.clone());
    let log = answer(&router, log_req).await;
    assert_eq!(log.status, StatusCode::OK, "{}", log.body);
    assert_eq!(log.body["items"][0]["code"], "added");

    let mut report_req = request(
        Method::POST,
        "/api/v1/error-reports",
        &[("content-type", "application/json")],
        Some(Bytes::from(r#"{"hours":1}"#)),
    );
    report_req.extensions_mut().insert(viewer);
    let refused = answer(&router, report_req).await;
    refused.problem(403, "access.denied");
}

#[tokio::test]
async fn mount_returns_store_error_when_insight_schema_is_newer() {
    let dir = tempfile::tempdir().unwrap();
    let pool = xd_store_kit::open(&dir.path().join("xd.db")).await.unwrap();
    xd_store_kit::prepare(&pool).await.unwrap();
    pool.write(|tx| {
        tx.execute(
            "INSERT INTO kit_migration(module, version, applied_at) VALUES ('insight', 99, 1)",
            [],
        )?;
        Ok(())
    })
    .await
    .unwrap();
    let rig = rig().await;
    let error = insight(&pool, rig.fake.clone(), Vec::new())
        .await
        .err()
        .expect("newer schema");
    assert_eq!(error.code(), "store.newer");
    assert_eq!(json!(error.code()), json!("store.newer"));
}
