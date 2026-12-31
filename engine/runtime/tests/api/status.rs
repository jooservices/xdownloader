//! `GET /health` and `GET /capabilities`, called as a client calls them.
use std::sync::Arc;

use async_trait::async_trait;
use axum::Router;
use axum::http::Method;
use serde_json::{Value, json};
use xd_api_kit::{assemble, compare, document};
use xd_core::module::{Context, Contributions, Manifest, Module, ModuleError};
use xd_runtime::http::{Status, status_routes};

use crate::common::{Answer, Rig, answer, request, rig};

struct Torrent;

#[async_trait]
impl Module for Torrent {
    fn manifest(&self) -> Manifest {
        Manifest {
            id: "torrent",
            requires: &[],
            capabilities: &["torrent.create", "torrent"],
            settings_schema: "{}",
        }
    }

    async fn start(&self, _cx: Context) -> Result<Contributions, ModuleError> {
        Ok(Contributions::default())
    }
}

struct Broken;

#[async_trait]
impl Module for Broken {
    fn manifest(&self) -> Manifest {
        Manifest {
            id: "broken",
            requires: &[],
            capabilities: &["broken.thing"],
            settings_schema: "{}",
        }
    }

    async fn start(&self, _cx: Context) -> Result<Contributions, ModuleError> {
        Err(ModuleError("no".into()))
    }
}

fn router(rig: &Rig, home: &std::path::Path) -> Router {
    let status = Arc::new(Status::new(rig.registry.clone(), home));
    assemble(vec![status_routes(status)], rig.state.clone()).0
}

async fn get(router: &Router, uri: &str) -> Answer {
    answer(router, request(Method::GET, uri, &[], None)).await
}

fn names(value: &Value) -> Vec<&str> {
    value
        .as_array()
        .expect("a list")
        .iter()
        .map(|item| item.as_str().expect("a text"))
        .collect()
}

#[tokio::test]
async fn a_module_that_runs_adds_its_capabilities() {
    let rig = rig().await;
    let cx = rig.cx.clone();
    rig.registry.write().await.add(Arc::new(Torrent), cx).await;
    let api = router(&rig, &rig.home);
    let found = get(&api, "/api/v1/capabilities").await;
    assert_eq!(found.status, 200);
    assert_eq!(names(&found.body["modules"]), ["fake", "torrent"]);
    assert_eq!(
        names(&found.body["capabilities"]),
        ["torrent", "torrent.create"]
    );
    assert_eq!(found.body["api"], "v1");
    assert_eq!(found.body["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(found.body["conflicts"], json!([]));
    assert_eq!(found.body["local"], true);
    assert_eq!(
        found.body["user"],
        json!({ "name": "local", "role": "admin" })
    );
}

#[tokio::test]
async fn ac1_a_module_that_is_off_has_no_capabilities() {
    let rig = rig().await;
    let cx = rig.cx.clone();
    rig.registry
        .write()
        .await
        .add(Arc::new(Torrent), cx.clone())
        .await;
    rig.registry.write().await.add(Arc::new(Broken), cx).await;
    rig.registry.write().await.stop("torrent").await;
    let api = router(&rig, &rig.home);
    let found = get(&api, "/api/v1/capabilities").await;
    assert_eq!(names(&found.body["modules"]), ["fake"]);
    assert_eq!(names(&found.body["capabilities"]), Vec::<&str>::new());
}

#[tokio::test]
async fn health_is_ready_when_the_store_and_the_disk_work() {
    let rig = rig().await;
    let api = router(&rig, &rig.home);
    let found = get(&api, "/api/v1/health").await;
    assert_eq!(found.status, 200);
    assert_eq!(
        found.body,
        json!({ "status": "ready", "version": env!("CARGO_PKG_VERSION") })
    );
    let left: Vec<_> = std::fs::read_dir(&rig.home)
        .unwrap()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|name| name.ends_with(".probe"))
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

/// A home folder whose database is no database.
fn damaged_home() -> tempfile::TempDir {
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join("engine.db"), vec![b'x'; 4096]).unwrap();
    home
}

#[tokio::test]
async fn ac2_a_database_that_cannot_be_opened_is_not_ready() {
    let rig = rig().await;
    let home = damaged_home();
    let api = router(&rig, home.path());
    let found = get(&api, "/api/v1/health").await;
    let values = found.problem(503, "engine.not_ready");
    assert_eq!(values["part"], "store");
    assert!(values.get("backup_at").is_none());
}

#[tokio::test]
async fn a_damaged_store_names_the_time_of_the_newest_backup() {
    let rig = rig().await;
    let home = damaged_home();
    let backups = home.path().join("backups");
    std::fs::create_dir_all(&backups).unwrap();
    std::fs::write(backups.join("engine-1.db"), b"old").unwrap();
    let api = router(&rig, home.path());
    let found = get(&api, "/api/v1/health").await;
    let values = found.problem(503, "engine.not_ready");
    let at = values["backup_at"].as_str().expect("a time");
    assert!(
        at.len() == 24 && at.ends_with('Z') && at.contains('T'),
        "{at}"
    );
}

#[tokio::test]
async fn a_disk_that_takes_no_file_is_not_ready() {
    let rig = rig().await;
    let api = router(&rig, &rig.home.join("missing"));
    let found = get(&api, "/api/v1/health").await;
    assert_eq!(found.problem(503, "engine.not_ready")["part"], "disk");
}

#[tokio::test]
async fn the_routes_say_what_the_approved_file_says() {
    let rig = rig().await;
    let status = Arc::new(Status::new(rig.registry.clone(), &rig.home));
    let code = serde_json::to_value(document(vec![status_routes(status)])).unwrap();
    let report = compare(&code, &approved());
    assert!(report.is_empty(), "{}", report.join("\n"));
    let mut paths: Vec<_> = code["paths"].as_object().unwrap().keys().collect();
    paths.sort();
    assert_eq!(paths, ["/api/v1/capabilities", "/api/v1/health"]);
}

#[tokio::test]
async fn setup_needed_is_reported_until_the_first_user_exists() {
    struct NoCodes;
    impl xd_feature_access::StartCodes for NoCodes {
        fn redeem(&self, _: &str) -> bool {
            false
        }
    }

    let rig = rig().await;
    xd_feature_access::prepare(&rig.state.pool).await.unwrap();
    let accounts = Arc::new(xd_feature_access::Accounts::new(
        rig.state.pool.clone(),
        Arc::new(NoCodes),
    ));
    assert!(accounts.needs_setup().await.unwrap());
    let status = Arc::new(
        Status::new(rig.registry.clone(), &rig.home).with_accounts(Some(accounts.clone())),
    );
    let api = assemble(vec![status_routes(status)], rig.state.clone()).0;
    let before = get(&api, "/api/v1/capabilities").await;
    assert_eq!(names(&before.body["capabilities"]), ["setup.needed"]);

    xd_feature_access::setup(&rig.state.pool, "an", None, true, None)
        .await
        .unwrap();
    assert!(!accounts.needs_setup().await.unwrap());
    let after = get(&api, "/api/v1/capabilities").await;
    assert_eq!(names(&after.body["capabilities"]), Vec::<&str>::new());
}

fn approved() -> Value {
    let root = env!("CARGO_MANIFEST_DIR");
    let text = std::fs::read_to_string(format!("{root}/../../api/openapi.yaml")).unwrap();
    serde_yaml_ng::from_str(&text).unwrap()
}
