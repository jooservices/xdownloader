//! `/storage/roots` through the real router: the folders that may be added and taken away.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;
use xd_api_kit::{Actor, ApiState, Role, Via, assemble};
use xd_core::control::{Desired, Events, Plan, Snapshot, State, Target};
use xd_core::source::Request as Link;
use xd_feature_library::{Local, Storage, prepare, storage_routes};
use xd_platform_files::DiskFiles;

mod common;
use common::Fake;

/// A download in `state` that goes to the folder `root`.
pub fn download(root: &str, state: State) -> Snapshot {
    Snapshot {
        id: format!("dl_{root}_{state:?}"),
        name: "a.bin".to_owned(),
        target: Target {
            root: root.to_owned(),
            ..Target::default()
        },
        request: Link::default(),
        desired: Desired::Running,
        state,
        hold: None,
        paused_by: None,
        done: 0,
        size: None,
        owner: "local".to_owned(),
        by: "user".to_owned(),
        group: None,
        plan: Plan::default(),
        failure: None,
        added_at: 0,
        revision: 1,
    }
}

struct Setup {
    dir: TempDir,
    storage: Arc<Storage>,
    files: Arc<DiskFiles>,
    api: ApiState,
    router: Router,
}

async fn setup(items: Vec<Snapshot>) -> Setup {
    let dir = TempDir::new().expect("temp dir");
    let pool = xd_store_kit::open(&dir.path().join("xd.db")).await.unwrap();
    prepare(&pool).await.unwrap();
    let home = dir.path().join("downloads");
    fs::create_dir(&home).unwrap();
    let files = Arc::new(DiskFiles::new(BTreeMap::from([(
        "downloads".to_owned(),
        home,
    )])));
    let storage = Arc::new(Storage::new(files.clone()));
    let (sender, _) = tokio::sync::broadcast::channel(4);
    let api = ApiState {
        downloads: Arc::new(Fake { items }),
        pool,
        events: Events(sender),
    };
    let (router, _) = assemble(vec![storage_routes(storage.clone())], api.clone());
    Setup {
        dir,
        storage,
        files,
        api,
        router,
    }
}

enum Who {
    Local,
    Remote,
    Viewer,
}

async fn call(
    app: &Setup,
    who: Who,
    method: Method,
    uri: &str,
    body: Option<&str>,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(format!("/api/v1{uri}"))
        .body(Body::from(body.unwrap_or_default().to_owned()))
        .unwrap();
    if !matches!(who, Who::Remote) {
        request.extensions_mut().insert(Local);
    }
    if matches!(who, Who::Viewer) {
        request.extensions_mut().insert(Actor {
            user: "v".to_owned(),
            role: Role::Viewer,
            via: Via::Web,
        });
    }
    let answer = app.router.clone().oneshot(request).await.unwrap();
    let status = answer.status();
    let bytes = answer.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn shown(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

async fn add(app: &Setup, path: &str) -> (StatusCode, Value) {
    call(
        app,
        Who::Local,
        Method::POST,
        "/storage/roots",
        Some(&json!({"path": path}).to_string()),
    )
    .await
}

fn folder(app: &Setup, name: &str) -> std::path::PathBuf {
    let path = app.dir.path().join(name);
    fs::create_dir_all(&path).unwrap();
    path
}

#[tokio::test]
async fn a_folder_is_added_and_listed_with_its_space() {
    let app = setup(vec![]).await;
    let extra = folder(&app, "more");
    let (status, root) = add(&app, extra.to_str().unwrap()).await;
    assert_eq!(status, StatusCode::CREATED, "{root}");
    let id = root["id"].as_str().unwrap();
    assert!(id.starts_with("r_") && id.len() == 10, "{id}");
    assert_eq!(root["path"], shown(&extra).as_str());
    assert_eq!(
        (root["writable"].clone(), root["default"].clone()),
        (json!(true), json!(false))
    );
    assert!(root["total_bytes"].as_u64().unwrap() >= root["free_bytes"].as_u64().unwrap());

    let all = app.storage.roots();
    assert_eq!(all.len(), 2);
    assert!(all.iter().all(|r| r.writable && r.total_bytes > 0));
    assert_eq!(all.iter().filter(|r| r.default).count(), 1);
}

#[tokio::test]
async fn the_folders_come_back_after_a_restart() {
    let app = setup(vec![]).await;
    let (_, root) = add(&app, folder(&app, "more").to_str().unwrap()).await;
    let again = Storage::new(Arc::new(DiskFiles::new(BTreeMap::new())));
    again.load(&app.api.pool).await.unwrap();
    let ids: Vec<String> = again.roots().into_iter().map(|r| r.id).collect();
    assert_eq!(ids, [root["id"].as_str().unwrap()]);
}

#[tokio::test]
async fn a_folder_that_cannot_be_used_is_refused_with_its_reason() {
    let app = setup(vec![]).await;
    let file = app.dir.path().join("a-file");
    fs::write(&file, b"x").unwrap();
    let known = folder(&app, "downloads");
    let mut cases = vec![
        ("relative/folder".to_owned(), "relative"),
        (shown(&app.dir.path().join("none")), "missing"),
        (shown(&file), "not_a_folder"),
        (shown(&known), "known"),
    ];
    let locked = folder(&app, "locked");
    let original = fs::metadata(&locked).unwrap().permissions();
    let mut rights = original.clone();
    rights.set_readonly(true);
    fs::set_permissions(&locked, rights).unwrap();
    cases.push((shown(&locked), "read_only"));
    for (path, reason) in cases {
        let (status, body) = add(&app, &path).await;
        assert_eq!(
            (status.as_u16(), body["code"].as_str()),
            (422, Some("folder.not_allowed")),
            "{path}"
        );
        assert_eq!(body["values"]["reason"], reason, "{path}");
    }
    fs::set_permissions(&locked, original).unwrap();
    assert_eq!(app.storage.roots().len(), 1);
}

#[tokio::test]
async fn only_an_admin_at_the_computer_may_change_the_folders() {
    let app = setup(vec![]).await;
    let body = json!({"path": shown(&folder(&app, "more"))}).to_string();
    let post = |who| call(&app, who, Method::POST, "/storage/roots", Some(&body));
    let remote = post(Who::Remote).await;
    assert_eq!(
        (remote.0.as_u16(), remote.1["code"].as_str()),
        (403, Some("access.not_local"))
    );
    let viewer = post(Who::Viewer).await;
    assert_eq!(
        (viewer.0.as_u16(), viewer.1["code"].as_str()),
        (403, Some("access.denied"))
    );
    let delete = |who| call(&app, who, Method::DELETE, "/storage/roots/r_1", None);
    assert_eq!(delete(Who::Remote).await.1["code"], "access.not_local");
    assert_eq!(delete(Who::Viewer).await.1["code"], "access.denied");
    assert_eq!(app.storage.roots().len(), 1);
}

#[tokio::test]
async fn a_body_without_a_path_is_refused() {
    let app = setup(vec![]).await;
    for body in ["", "{}", r#"{"path": 1}"#, r#"{"path": "/a", "more": 1}"#] {
        let (status, answer) =
            call(&app, Who::Local, Method::POST, "/storage/roots", Some(body)).await;
        assert_eq!(status.as_u16(), 422, "{body}");
        assert_eq!(answer["values"]["reason"], "body");
    }
}

#[tokio::test]
async fn a_folder_is_taken_away_and_its_files_stay() {
    let app = setup(vec![]).await;
    let extra = folder(&app, "more");
    fs::write(extra.join("kept.bin"), b"x").unwrap();
    let (_, root) = add(&app, extra.to_str().unwrap()).await;
    let uri = format!("/storage/roots/{}", root["id"].as_str().unwrap());
    let gone = call(&app, Who::Local, Method::DELETE, &uri, None).await;
    assert_eq!(gone.0, StatusCode::NO_CONTENT);
    assert_eq!(app.storage.roots().len(), 1);
    assert!(extra.join("kept.bin").exists());
    let again = call(&app, Who::Local, Method::DELETE, &uri, None).await;
    assert_eq!(again.0, StatusCode::NO_CONTENT);
    let fresh = Storage::new(Arc::new(DiskFiles::new(BTreeMap::new())));
    fresh.load(&app.api.pool).await.unwrap();
    assert!(fresh.roots().is_empty());
}

#[tokio::test]
async fn a_folder_with_a_download_on_its_way_stays() {
    let app = setup(vec![
        download("other", State::Running),
        download("r_done", State::Completed),
        download("r_busy", State::Queued),
    ])
    .await;
    for id in ["r_busy", "r_done", "downloads"] {
        app.files.add_root(id, folder(&app, id));
    }
    let delete = |id: &'static str| {
        let uri = format!("/storage/roots/{id}");
        let app = &app;
        async move { call(app, Who::Local, Method::DELETE, &uri, None).await }
    };
    for id in ["r_busy", "downloads"] {
        let answer = delete(id).await;
        assert_eq!(
            (answer.0.as_u16(), answer.1["code"].as_str()),
            (409, Some("folder.in_use")),
            "{id}"
        );
    }
    assert_eq!(delete("r_done").await.0, StatusCode::NO_CONTENT);
    assert_eq!(app.storage.roots().len(), 2);
}

#[tokio::test]
async fn a_failing_database_is_an_error_and_changes_nothing() {
    let app = setup(vec![]).await;
    let (_, root) = add(&app, folder(&app, "more").to_str().unwrap()).await;
    app.api
        .pool
        .write(|tx| {
            tx.execute_batch(
                "CREATE TRIGGER no_insert BEFORE INSERT ON library_root BEGIN SELECT RAISE(ABORT, 'no'); END;
                 CREATE TRIGGER no_delete BEFORE DELETE ON library_root BEGIN SELECT RAISE(ABORT, 'no'); END;",
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let (status, body) = add(&app, folder(&app, "third").to_str().unwrap()).await;
    assert_eq!(
        (status.as_u16(), body["code"].as_str()),
        (500, Some("store.failed"))
    );
    let uri = format!("/storage/roots/{}", root["id"].as_str().unwrap());
    let (status, body) = call(&app, Who::Local, Method::DELETE, &uri, None).await;
    assert_eq!(
        (status.as_u16(), body["code"].as_str()),
        (500, Some("store.failed"))
    );
    assert_eq!(app.storage.roots().len(), 2);

    app.api
        .pool
        .write(|tx| {
            tx.execute_batch("DROP TABLE library_root")?;
            Ok(())
        })
        .await
        .unwrap();
    assert!(app.storage.load(&app.api.pool).await.is_err());
}
