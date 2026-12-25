//! Categories: which one fits, where the file goes, and the routes that change them.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::sync::{Arc, Mutex, OnceLock};

use async_trait::async_trait;
use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use http_body_util::BodyExt;
use jiff::tz::TimeZone;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;
use tracing_subscriber::fmt::MakeWriter;
use xd_api_kit::{Actor, ApiState, Role, Via, assemble};
use xd_core::control::{Event, Events, New, Target};
use xd_core::module::Placer;
use xd_core::source::{Item, Request as Link};
use xd_feature_library::domain::category::{ending, host_of};
use xd_feature_library::{Categories, CategoryRow, Clock, categories_routes, choose, prepare};
use xd_platform_files::DiskFiles;
use xd_store_kit::Pool;

mod common;
use common::Fake;

fn row(id: &str, name: &str, ext: &[&str], sites: &[&str], position: u32) -> CategoryRow {
    CategoryRow {
        id: id.to_owned(),
        name: name.to_owned(),
        extensions: ext.iter().map(|t| (*t).to_owned()).collect(),
        sites: sites.iter().map(|t| (*t).to_owned()).collect(),
        root: "downloads".to_owned(),
        pattern: name.to_owned(),
        position,
    }
}

fn id_of(found: Option<&CategoryRow>) -> Option<&str> {
    found.map(|r| r.id.as_str())
}

#[test]
fn the_more_specific_category_is_chosen_ac1() {
    let all = [
        row("video", "Video", &["mp4"], &[], 0),
        row("lms", "Bài giảng", &[], &["lms.hust.edu.vn"], 1),
    ];
    assert_eq!(
        id_of(choose("tuan1.mp4", "lms.hust.edu.vn", &all)),
        Some("lms")
    );
    assert_eq!(
        id_of(choose("tuan1.mp4", "example.org", &all)),
        Some("video")
    );
}

#[test]
fn site_and_ending_beat_site_and_site_beats_ending_ac1() {
    let all = [
        row("ending", "E", &["mp4"], &[], 0),
        row("site", "S", &[], &["a.org"], 1),
        row("both", "B", &["mp4"], &["a.org"], 2),
    ];
    assert_eq!(id_of(choose("x.mp4", "a.org", &all)), Some("both"));
    assert_eq!(id_of(choose("x.zip", "a.org", &all)), Some("site"));
    assert_eq!(id_of(choose("x.MP4", "b.org", &all)), Some("ending"));
    assert_eq!(id_of(choose("x.zip", "b.org", &all)), None);
}

#[test]
fn equal_matches_take_the_smaller_position_ac1() {
    let all = [
        row("b", "B", &["mp4"], &[], 5),
        row("a", "A", &["mp4"], &[], 2),
    ];
    assert_eq!(id_of(choose("x.mp4", "", &all)), Some("a"));
}

#[test]
fn a_category_without_rules_fits_last_ac1() {
    let all = [
        row("other", "Other", &[], &[], 0),
        row("video", "Video", &["mp4"], &[], 1),
    ];
    assert_eq!(id_of(choose("x.mp4", "a.org", &all)), Some("video"));
    assert_eq!(id_of(choose("x.bin", "a.org", &all)), Some("other"));
    assert_eq!(id_of(choose("x.bin", "a.org", &[])), None);
}

#[test]
fn a_site_rule_fits_the_hosts_below_it_only_ac1() {
    let all = [row("s", "S", &[], &["hust.edu.vn"], 0)];
    assert_eq!(id_of(choose("x", "LMS.hust.edu.vn", &all)), Some("s"));
    assert_eq!(id_of(choose("x", "nothust.edu.vn", &all)), None);
}

#[test]
fn endings_and_hosts_are_read_from_names_and_links_ac1() {
    assert_eq!(ending("A.Tar.GZ"), "gz");
    assert_eq!(ending("README"), "");
    assert_eq!(ending(".bashrc"), "");
    assert_eq!(
        host_of("https://User:pw@LMS.hust.edu.vn:8443/a/b?x=1#y"),
        "lms.hust.edu.vn"
    );
    assert_eq!(host_of("example.org/a"), "example.org");
    assert_eq!(host_of("ftp://example.org?x"), "example.org");
    assert_eq!(host_of(""), "");
}

struct Fixed;

#[async_trait]
impl Clock for Fixed {
    async fn zone(&self) -> TimeZone {
        TimeZone::get("Asia/Ho_Chi_Minh").expect("zone")
    }
    /// 2027-01-01 00:30 in Vietnam, still 2026-12-31 in UTC.
    fn now(&self) -> i64 {
        1_798_738_200_000
    }
}

/// What the log lines wrote, in one shared buffer.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

struct Sink(Log);

impl<'a> MakeWriter<'a> for Log {
    type Writer = Sink;
    fn make_writer(&'a self) -> Sink {
        Sink(self.clone())
    }
}

impl Write for Sink {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        (self.0).0.lock().unwrap().write(bytes)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Log {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

/// One subscriber for the whole test binary, installed before any test can log: the interest of a
/// call site is cached for the process, so a subscriber of one thread would miss lines.
fn log() -> &'static Log {
    static LOG: OnceLock<Log> = OnceLock::new();
    LOG.get_or_init(|| {
        let log = Log::default();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(log.clone())
            .with_ansi(false)
            .finish();
        tracing::subscriber::set_global_default(subscriber).expect("the only subscriber");
        log
    })
}

struct Setup {
    dir: TempDir,
    pool: Pool,
    files: Arc<DiskFiles>,
    events: tokio::sync::broadcast::Receiver<Event>,
    categories: Categories,
}

async fn setup() -> Setup {
    log();
    let dir = TempDir::new().unwrap();
    let pool = xd_store_kit::open(&dir.path().join("xd.db")).await.unwrap();
    prepare(&pool).await.unwrap();
    let files = Arc::new(DiskFiles::new(BTreeMap::new()));
    let home = dir.path().join("downloads");
    fs::create_dir_all(&home).unwrap();
    files.add_root("downloads", home);
    files.add_root("other", dir.path().join("other"));
    let (sender, events) = tokio::sync::broadcast::channel(8);
    let categories = Categories::new(pool.clone(), files.clone(), Events(sender), Arc::new(Fixed));
    Setup {
        dir,
        pool,
        files,
        events,
        categories,
    }
}

fn new(link: &str, folder: &str) -> New {
    New {
        request: Link {
            link: link.to_owned(),
            ..Link::default()
        },
        target: Target {
            folder: folder.to_owned(),
            ..Target::default()
        },
        ..New::default()
    }
}

fn item(name: &str) -> Item {
    Item {
        name: name.to_owned(),
        size: None,
        validator: None,
        modified: None,
        content_type: None,
        digests: vec![],
        mirrors: vec![],
    }
}

async fn put(pool: &Pool, category: &CategoryRow, extensions: &str) {
    let sites = json!(category.sites).to_string();
    let (id, name, root, pattern, position) = (
        category.id.clone(),
        category.name.clone(),
        category.root.clone(),
        category.pattern.clone(),
        category.position,
    );
    let extensions = extensions.to_owned();
    pool.write(move |tx| {
        tx.execute(
            "INSERT OR REPLACE INTO library_category VALUES (?1, ?2, ?3, ?7, ?4, ?5, ?6)",
            rusqlite::params![id, name, extensions, root, pattern, position, sites],
        )?;
        Ok(())
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn the_folder_of_the_more_specific_category_is_the_target_ac1() {
    let app = setup().await;
    let mut lms = row("c_lms", "Bài giảng", &[], &["lms.hust.edu.vn"], 0);
    lms.pattern = "Bài giảng/{year}-{month}".to_owned();
    put(&app.pool, &lms, "[]").await;
    let there = app
        .categories
        .place(&new("https://lms.hust.edu.vn/a", ""), &item("tuan1.mp4"))
        .await;
    let target = there.expect("a target");
    assert_eq!(
        (target.root.as_str(), target.folder.as_str()),
        ("downloads", "Bài giảng/2027-01")
    );
    assert_eq!(target.name, None);
    let video = app
        .categories
        .place(&new("https://example.org/a", ""), &item("tuan1.mp4"))
        .await;
    assert_eq!(video.expect("a target").folder, "Video");
}

#[tokio::test]
async fn nothing_fits_when_the_table_has_no_match_ac1() {
    let app = setup().await;
    app.pool
        .write(|tx| {
            tx.execute("DELETE FROM library_category WHERE name = 'Khác'", [])?;
            Ok(())
        })
        .await
        .unwrap();
    let there = app
        .categories
        .place(&new("https://a.org/", ""), &item("x.unknown"))
        .await;
    assert_eq!(there, None);
}

#[tokio::test]
async fn a_folder_the_user_chose_is_not_changed_ac2() {
    let app = setup().await;
    let there = app
        .categories
        .place(&new("https://a.org/", "Hoc/tuan1"), &item("tuan1.mp4"))
        .await;
    assert_eq!(there, None);
}

#[tokio::test]
async fn a_missing_folder_gives_the_default_and_tells_the_user_ac3() {
    let mut app = setup().await;
    let mut gone = row("c_ac3", "Gone", &["ac3x"], &[], 0);
    gone.root = "other".to_owned();
    put(&app.pool, &gone, "[\"ac3x\"]").await;
    let there = app
        .categories
        .place(&new("https://a.org/", ""), &item("a.ac3x"))
        .await;
    assert_eq!(there, None);
    let text = log().text();
    assert!(
        text.lines()
            .any(|line| line.contains("category.folder_missing") && line.contains("c_ac3")),
        "{text}"
    );
    match app.events.try_recv().expect("an event") {
        Event::Module { name, subject, .. } => {
            assert_eq!(
                (name.as_str(), subject.as_str()),
                ("category.folder_missing", "c_ac3")
            );
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_root_that_is_no_longer_allowed_is_missing_too_ac3() {
    let app = setup().await;
    assert!(app.files.remove_root("downloads"));
    let there = app
        .categories
        .place(&new("https://a.org/", ""), &item("a.mp4"))
        .await;
    assert_eq!(there, None);
}

#[tokio::test]
async fn a_broken_pattern_or_table_gives_no_opinion_ac3() {
    let app = setup().await;
    let mut bad = row("c_bad", "Bad", &["mp4"], &[], 0);
    bad.pattern = "{nothing}".to_owned();
    put(&app.pool, &bad, "[\"mp4\"]").await;
    assert_eq!(
        app.categories
            .place(&new("https://a.org/", ""), &item("a.mp4"))
            .await,
        None
    );
    put(&app.pool, &bad, "not json").await;
    assert_eq!(
        app.categories
            .place(&new("https://a.org/", ""), &item("a.mp4"))
            .await,
        None
    );
}

struct Api {
    app: Setup,
    router: Router,
}

async fn api() -> Api {
    let app = setup().await;
    let state = ApiState {
        downloads: Arc::new(Fake::default()),
        pool: app.pool.clone(),
        events: Events(tokio::sync::broadcast::channel(4).0),
    };
    let (router, _) = assemble(vec![categories_routes(app.files.clone())], state);
    Api { app, router }
}

async fn call(
    api: &Api,
    role: Role,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let text = body.map(|b| b.to_string()).unwrap_or_default();
    let mut request = Request::builder()
        .method(method)
        .uri(format!("/api/v1{uri}"))
        .body(Body::from(text))
        .unwrap();
    request.extensions_mut().insert(Actor {
        user: "u".to_owned(),
        role,
        via: Via::Web,
    });
    let answer = api.router.clone().oneshot(request).await.unwrap();
    let status = answer.status();
    let bytes = answer.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn good() -> Value {
    json!({"name": "Bài giảng", "extensions": [".MP4"], "sites": ["LMS.hust.edu.vn"],
        "root": "downloads", "pattern": "Hoc/{year}", "position": 9})
}

#[tokio::test]
async fn the_start_categories_are_listed() {
    let api = api().await;
    let (status, list) = call(&api, Role::Viewer, Method::GET, "/categories", None).await;
    assert_eq!(status, StatusCode::OK);
    let names: Vec<&str> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        ["Video", "Nhạc", "Tài liệu", "Phần mềm", "File nén", "Khác"]
    );
    assert_eq!(list[0]["root"], "downloads");
    assert_eq!(list[0]["extensions"][0], "mp4");
}

#[tokio::test]
async fn a_category_is_added_and_cleaned() {
    let api = api().await;
    let (status, made) = call(&api, Role::Admin, Method::POST, "/categories", Some(good())).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(
        (made["extensions"].clone(), made["sites"].clone()),
        (json!(["mp4"]), json!(["lms.hust.edu.vn"]))
    );
    assert!(made["id"].as_str().unwrap().starts_with("c_"));
    let (_, list) = call(&api, Role::Member, Method::GET, "/categories", None).await;
    assert_eq!(list.as_array().unwrap().len(), 7);
    assert!(api.app.dir.path().join("downloads").is_dir());
}

#[tokio::test]
async fn a_wrong_field_is_named() {
    let api = api().await;
    let cases = [
        ("name", json!({"name": " "})),
        ("extensions", json!({"extensions": ["a/b"]})),
        ("extensions", json!({"extensions": [""]})),
        ("sites", json!({"sites": ["https://a.org/x"]})),
        ("sites", json!({"sites": [" "]})),
        ("root", json!({"root": "elsewhere"})),
        ("pattern", json!({"pattern": "{nothing}"})),
        ("body", json!({"position": -1})),
        ("body", json!({"colour": "red"})),
    ];
    for (field, change) in cases {
        let mut body = good();
        body.as_object_mut()
            .unwrap()
            .extend(change.as_object().unwrap().clone());
        let (status, problem) =
            call(&api, Role::Admin, Method::POST, "/categories", Some(body)).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{field}");
        assert_eq!(problem["code"], "category.invalid");
        assert_eq!(problem["values"]["field"], field);
    }
    let (status, problem) = call(&api, Role::Admin, Method::POST, "/categories", None).await;
    assert_eq!(
        (status, problem["values"]["field"].clone()),
        (StatusCode::UNPROCESSABLE_ENTITY, json!("body"))
    );
}

#[tokio::test]
async fn a_category_is_changed_or_missing() {
    let api = api().await;
    let (status, changed) = call(&api, Role::Admin, Method::PATCH, "/categories/c_video", Some(json!({"name": "Phim", "position": 7, "extensions": ["mp4"], "sites": [], "root": "downloads", "pattern": "Phim"}))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        (changed["name"].clone(), changed["position"].clone()),
        (json!("Phim"), json!(7))
    );
    let (_, again) = call(
        &api,
        Role::Admin,
        Method::PATCH,
        "/categories/c_video",
        Some(json!({})),
    )
    .await;
    assert_eq!(again["name"], "Phim");
    let (status, problem) = call(
        &api,
        Role::Admin,
        Method::PATCH,
        "/categories/c_none",
        Some(json!({})),
    )
    .await;
    assert_eq!(
        (status, problem["code"].clone()),
        (StatusCode::NOT_FOUND, json!("category.missing"))
    );
    let (status, problem) = call(
        &api,
        Role::Admin,
        Method::PATCH,
        "/categories/c_video",
        Some(json!({"pattern": "/abs"})),
    )
    .await;
    assert_eq!(
        (status, problem["values"]["field"].clone()),
        (StatusCode::UNPROCESSABLE_ENTITY, json!("pattern"))
    );
}

#[tokio::test]
async fn only_an_admin_changes_categories() {
    let api = api().await;
    for (method, uri, body) in [
        (Method::POST, "/categories", Some(good())),
        (Method::PATCH, "/categories/c_video", Some(json!({}))),
        (Method::DELETE, "/categories/c_video", None),
    ] {
        let (status, problem) = call(&api, Role::Member, method, uri, body).await;
        assert_eq!(
            (status, problem["code"].clone()),
            (StatusCode::FORBIDDEN, json!("access.denied")),
            "{uri}"
        );
    }
}

#[tokio::test]
async fn the_last_category_stays() {
    let api = api().await;
    for id in ["c_video", "c_music", "c_docs", "c_software", "c_archive"] {
        let (status, _) = call(
            &api,
            Role::Admin,
            Method::DELETE,
            &format!("/categories/{id}"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{id}");
    }
    let (status, problem) = call(
        &api,
        Role::Admin,
        Method::DELETE,
        "/categories/c_other",
        None,
    )
    .await;
    assert_eq!(
        (status, problem["code"].clone()),
        (StatusCode::CONFLICT, json!("category.last"))
    );
    let (status, _) = call(
        &api,
        Role::Admin,
        Method::DELETE,
        "/categories/c_none",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, list) = call(&api, Role::Admin, Method::GET, "/categories", None).await;
    assert_eq!(list.as_array().unwrap().len(), 1);
}

async fn break_table(api: &Api, sql: &'static str) {
    api.app
        .pool
        .write(move |tx| {
            tx.execute_batch(sql)?;
            Ok(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn a_failing_database_is_an_error_of_every_route() {
    let api = api().await;
    break_table(
        &api,
        "CREATE TRIGGER no_insert BEFORE INSERT ON library_category BEGIN SELECT RAISE(ABORT, 'no'); END;
         CREATE TRIGGER no_delete BEFORE DELETE ON library_category BEGIN SELECT RAISE(ABORT, 'no'); END;",
    )
    .await;
    let calls = [
        (Method::POST, "/categories", Some(good())),
        (Method::PATCH, "/categories/c_video", Some(json!({}))),
        (Method::DELETE, "/categories/c_video", None),
    ];
    for (method, uri, body) in calls {
        let (status, problem) = call(&api, Role::Admin, method, uri, body).await;
        assert_eq!(
            (status, problem["code"].clone()),
            (StatusCode::INTERNAL_SERVER_ERROR, json!("store.failed")),
            "{uri}"
        );
    }
    break_table(&api, "DROP TABLE library_category").await;
    for (method, uri) in [
        (Method::GET, "/categories"),
        (Method::DELETE, "/categories/c_video"),
        (Method::PATCH, "/categories/c_video"),
    ] {
        let (status, _) = call(&api, Role::Admin, method, uri, Some(json!({}))).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{uri}");
    }
}
