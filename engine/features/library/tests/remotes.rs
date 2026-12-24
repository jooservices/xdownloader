//! The routes of `/remotes` through the real router, with a database in a temporary folder and a
//! listing that stands in for a server.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;
use xd_api_kit::{ApiState, assemble};
use xd_core::control::{
    ControlError, Desired, Downloads, Events, Failure, New, Page, Patch, Query, Snapshot,
};
use xd_core::files::Removal;
use xd_core::lane::{Endpoint, Lane, LaneError, Lanes, Stream};
use xd_core::source::{Request as Link, SourceError};
use xd_feature_library::{Remotes, prepare, routes};
use xd_net_kit::{ListedEntry, Listing, page};

/// A core without downloads.
struct Empty;

#[async_trait]
impl Downloads for Empty {
    async fn add(&self, _what: New) -> Result<String, ControlError> {
        Err(ControlError::NotFound)
    }
    async fn set(&self, _a: &str, _b: Desired, _c: Option<u64>) -> Result<(), ControlError> {
        Err(ControlError::NotFound)
    }
    async fn hold(&self, _a: &str, _b: Failure) -> Result<(), ControlError> {
        Err(ControlError::NotFound)
    }
    async fn clear(&self, _a: &str, _b: &str) -> Result<(), ControlError> {
        Err(ControlError::NotFound)
    }
    async fn patch(&self, _a: &str, _b: Patch, _c: Option<u64>) -> Result<(), ControlError> {
        Err(ControlError::NotFound)
    }
    async fn remove(
        &self,
        _a: &str,
        _b: Option<Removal>,
        _c: Option<u64>,
    ) -> Result<(), ControlError> {
        Err(ControlError::NotFound)
    }
    async fn get(&self, _a: &str) -> Option<Snapshot> {
        None
    }
    async fn list(&self, _a: Query) -> Page {
        Page::default()
    }
}

struct Way;

#[async_trait]
impl Lane for Way {
    fn id(&self) -> &str {
        "direct"
    }
    async fn lookup(&self, _host: &str) -> Result<Option<Vec<std::net::IpAddr>>, LaneError> {
        Ok(None)
    }
    async fn connect(&self, _to: &Endpoint) -> Result<Box<dyn Stream>, LaneError> {
        Err(LaneError::Unreachable)
    }
}

/// The lanes that are allowed now.
struct Allowed(Vec<Arc<dyn Lane>>);

#[async_trait]
impl Lanes for Allowed {
    fn allowed(&self) -> Vec<Arc<dyn Lane>> {
        self.0.clone()
    }
    async fn changed(&self) {
        std::future::pending::<()>().await;
    }
}

/// Folder, cursor, credential and lane id of one question.
type Asked = (String, Option<String>, Option<String>, String);

type Answer = Box<dyn Fn() -> Result<Vec<ListedEntry>, SourceError> + Send + Sync>;

/// A server: gives what `answer` says and writes down what it was asked.
struct Server {
    answer: Answer,
    asked: Mutex<Vec<Asked>>,
    seen: Mutex<Vec<Link>>,
}

#[async_trait]
impl Listing for Server {
    async fn list(
        &self,
        at: &Link,
        path: &str,
        after: Option<&str>,
        lane: &dyn Lane,
    ) -> Result<(Vec<ListedEntry>, Option<String>), SourceError> {
        self.asked.lock().unwrap().push((
            path.to_owned(),
            after.map(str::to_owned),
            at.credential.clone(),
            lane.id().to_owned(),
        ));
        self.seen.lock().unwrap().push(at.clone());
        (self.answer)().map(|entries| page(entries, after))
    }
}

fn server(answer: Answer) -> Arc<Server> {
    Arc::new(Server {
        answer,
        asked: Mutex::default(),
        seen: Mutex::default(),
    })
}

fn files(count: usize) -> Vec<ListedEntry> {
    (0..count)
        .map(|n| ListedEntry {
            name: format!("f{n:05}"),
            path: format!("/pub/f{n:05}"),
            folder: n == 0,
            size: Some(n as u64),
            modified: Some(1_704_164_645_000),
        })
        .collect()
}

struct Setup {
    _dir: TempDir,
    api: ApiState,
    router: Router,
}

async fn setup(servers: Vec<(&str, Arc<Server>)>, lanes: Vec<Arc<dyn Lane>>) -> Setup {
    let dir = TempDir::new().expect("temp dir");
    let pool = xd_store_kit::open(&dir.path().join("xd.db")).await.unwrap();
    prepare(&pool).await.unwrap();
    let (sender, _) = tokio::sync::broadcast::channel(4);
    let api = ApiState {
        downloads: Arc::new(Empty),
        pool,
        events: Events(sender),
    };
    let listings: BTreeMap<String, Arc<dyn Listing>> = servers
        .into_iter()
        .map(|(name, s)| (name.to_owned(), s as Arc<dyn Listing>))
        .collect();
    let remotes = Arc::new(Remotes::new(listings, Arc::new(Allowed(lanes))));
    let (router, _) = assemble(vec![routes(remotes)], api.clone());
    Setup {
        _dir: dir,
        api,
        router,
    }
}

async fn plain(listing: Arc<Server>) -> Setup {
    setup(vec![("ftp", listing)], vec![Arc::new(Way)]).await
}

async fn call(app: &Setup, method: Method, uri: &str, body: Option<&str>) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(method)
        .uri(format!("/api/v1{uri}"))
        .body(Body::from(body.unwrap_or_default().to_owned()))
        .unwrap();
    let answer = app.router.clone().oneshot(request).await.unwrap();
    let status = answer.status();
    let bytes = answer.into_body().collect().await.unwrap().to_bytes();
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, value)
}

fn body() -> Value {
    json!({
        "name": "Mirror", "protocol": "ftp", "host": "ftp.example.org", "port": 21,
        "user": "anna", "path": "/pub", "credential": "site/ftp.example.org",
        "bucket": null, "region": null
    })
}

async fn saved(app: &Setup) -> String {
    let (status, remote) = call(app, Method::POST, "/remotes", Some(&body().to_string())).await;
    assert_eq!(status, StatusCode::CREATED);
    remote["id"].as_str().unwrap().to_owned()
}

fn nothing() -> Arc<Server> {
    server(Box::new(|| Ok(Vec::new())))
}

fn code(answer: &(StatusCode, Value)) -> (u16, &str) {
    (answer.0.as_u16(), answer.1["code"].as_str().unwrap_or(""))
}

#[tokio::test]
async fn a_connection_is_saved_listed_changed_and_removed() {
    let app = plain(nothing()).await;
    assert_eq!(call(&app, Method::GET, "/remotes", None).await.1, json!([]));

    let id = saved(&app).await;
    assert!(id.starts_with("rm_") && id.len() == 35);
    let (_, all) = call(&app, Method::GET, "/remotes", None).await;
    assert_eq!(all[0]["id"], id.as_str());
    assert_eq!(all[0]["credential"], "site/ftp.example.org");
    assert_eq!(all[0]["port"], 21);

    let change = json!({"name": "Other", "port": 2121, "credential": null, "region": "eu"});
    let (status, changed) = call(
        &app,
        Method::PATCH,
        &format!("/remotes/{id}"),
        Some(&change.to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(changed["name"], "Other");
    assert_eq!(changed["port"], 2121);
    assert_eq!(changed["credential"], Value::Null);
    assert_eq!(changed["region"], "eu");
    assert_eq!(changed["host"], "ftp.example.org");
    let (_, all) = call(&app, Method::GET, "/remotes", None).await;
    assert_eq!(all[0], changed);

    let gone = call(&app, Method::DELETE, &format!("/remotes/{id}"), None).await;
    assert_eq!(gone.0, StatusCode::NO_CONTENT);
    assert_eq!(call(&app, Method::GET, "/remotes", None).await.1, json!([]));
}

#[tokio::test]
async fn every_field_can_be_changed_and_an_empty_change_keeps_all() {
    let app = plain(nothing()).await;
    let id = saved(&app).await;
    let uri = format!("/remotes/{id}");
    let (_, same) = call(&app, Method::PATCH, &uri, Some("{}")).await;
    assert_eq!(same["name"], "Mirror");
    let all = json!({
        "name": "N", "protocol": "ftps", "host": "h.example", "port": 990, "user": "u",
        "path": "/x", "credential": "c", "bucket": "b", "region": "r"
    });
    let (status, changed) = call(&app, Method::PATCH, &uri, Some(&all.to_string())).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(changed, {
        let mut want = all.clone();
        want["id"] = id.as_str().into();
        want
    });
}

#[tokio::test]
async fn a_missing_connection_cannot_be_changed_or_removed() {
    let app = plain(nothing()).await;
    let patch = call(&app, Method::PATCH, "/remotes/rm_x", Some("{}")).await;
    assert_eq!(code(&patch), (404, "remote.missing"));
    let delete = call(&app, Method::DELETE, "/remotes/rm_x", None).await;
    assert_eq!(code(&delete), (404, "remote.missing"));
}

#[tokio::test]
async fn an_invalid_connection_is_refused_with_its_field() {
    let app = plain(nothing()).await;
    let cases = [
        ("name", json!({"name": "  "})),
        ("protocol", json!({"protocol": "gopher"})),
        ("host", json!({"host": ""})),
        ("host", json!({"host": "a b"})),
        ("host", json!({"host": "a/b"})),
        ("port", json!({"port": 0})),
        ("port", json!({"port": 70_000})),
        ("port", json!({"port": -1})),
        ("bucket", json!({"protocol": "s3"})),
        ("bucket", json!({"protocol": "s3", "bucket": ""})),
    ];
    for (field, change) in cases {
        let mut sent = body();
        sent.as_object_mut()
            .unwrap()
            .extend(change.as_object().unwrap().clone());
        let answer = call(&app, Method::POST, "/remotes", Some(&sent.to_string())).await;
        assert_eq!(code(&answer), (422, "remote.invalid"), "{sent}");
        assert_eq!(answer.1["values"]["field"], field, "{sent}");
    }
    let broken = ["{", "[]", r#"{"name":"x"}"#, r#"{"extra":1}"#];
    for text in broken {
        let answer = call(&app, Method::POST, "/remotes", Some(text)).await;
        assert_eq!(answer.1["values"]["field"], "body", "{text}");
    }
    assert_eq!(call(&app, Method::GET, "/remotes", None).await.1, json!([]));
}

#[tokio::test]
async fn a_change_that_makes_the_connection_invalid_is_refused_and_not_kept() {
    let app = plain(nothing()).await;
    let id = saved(&app).await;
    let uri = format!("/remotes/{id}");
    for (field, change) in [
        ("port", json!({"port": 0})),
        ("bucket", json!({"protocol": "s3"})),
    ] {
        let answer = call(&app, Method::PATCH, &uri, Some(&change.to_string())).await;
        assert_eq!(code(&answer), (422, "remote.invalid"));
        assert_eq!(answer.1["values"]["field"], field);
    }
    let broken = call(&app, Method::PATCH, &uri, Some(r#"{"name": 5}"#)).await;
    assert_eq!(broken.1["values"]["field"], "body");
    let (_, all) = call(&app, Method::GET, "/remotes", None).await;
    assert_eq!(all[0]["protocol"], "ftp");
}

#[tokio::test]
async fn the_first_page_of_a_folder_with_ten_thousand_entries_comes_within_a_second() {
    let listing = server(Box::new(|| Ok(files(10_000))));
    let app = plain(listing.clone()).await;
    let id = saved(&app).await;
    let started = Instant::now();
    let (status, first) = call(&app, Method::GET, &format!("/remotes/{id}/entries"), None).await;
    assert!(started.elapsed() < Duration::from_secs(1));
    assert_eq!(status, StatusCode::OK);
    assert_eq!(first["items"].as_array().unwrap().len(), 200);
    assert_eq!(first["next"], "/pub/f00199");
    assert_eq!(first["items"][0]["folder"], true);
    assert_eq!(first["items"][1]["size"], 1);
    assert_eq!(first["items"][1]["modified_at"], "2024-01-02T03:04:05Z");

    let uri = format!("/remotes/{id}/entries?path=/pub&cursor=/pub/f00199");
    let (_, second) = call(&app, Method::GET, &uri, None).await;
    assert_eq!(second["items"][0]["name"], "f00200");

    let uri = format!("/remotes/{id}/entries?cursor=/pub/f09900");
    let (_, last) = call(&app, Method::GET, &uri, None).await;
    assert_eq!(last["items"].as_array().unwrap().len(), 99);
    assert_eq!(last["next"], Value::Null);
}

#[tokio::test]
async fn the_listing_gets_the_connection_the_folder_and_the_lane() {
    let listing = server(Box::new(|| Ok(files(1))));
    let app = plain(listing.clone()).await;
    let id = saved(&app).await;
    call(&app, Method::GET, &format!("/remotes/{id}/entries"), None).await;
    call(
        &app,
        Method::GET,
        &format!("/remotes/{id}/entries?path=/other&cursor=a"),
        None,
    )
    .await;
    let asked = listing.asked.lock().unwrap().clone();
    let first = (
        "/pub".to_owned(),
        None,
        Some("site/ftp.example.org".to_owned()),
        "direct".to_owned(),
    );
    let second = (
        "/other".to_owned(),
        Some("a".to_owned()),
        Some("site/ftp.example.org".to_owned()),
        "direct".to_owned(),
    );
    assert_eq!(asked, [first, second]);
    let seen = listing.seen.lock().unwrap();
    assert_eq!(seen[0].link, "ftp://ftp.example.org:21");
    assert_eq!(seen[0].options["library"]["user"], "anna");
    assert!(!format!("{:?}", seen[0]).contains("anna"));
}

#[tokio::test]
async fn a_date_that_cannot_be_shown_is_left_out() {
    let late = ListedEntry {
        modified: Some(i64::MAX),
        ..files(1).remove(0)
    };
    let app = plain(server(Box::new(move || Ok(vec![late.clone()])))).await;
    let id = saved(&app).await;
    let (_, shown) = call(&app, Method::GET, &format!("/remotes/{id}/entries"), None).await;
    assert_eq!(shown["items"][0]["modified_at"], Value::Null);
}

fn failing(make: fn() -> SourceError) -> Arc<Server> {
    server(Box::new(move || Err(make())))
}

#[tokio::test]
async fn a_folder_without_the_right_to_read_is_403_with_its_path() {
    let listing = failing(|| SourceError::Permanent(Failure::new("remote.denied")));
    let app = plain(listing).await;
    let id = saved(&app).await;
    let answer = call(
        &app,
        Method::GET,
        &format!("/remotes/{id}/entries?path=/secret"),
        None,
    )
    .await;
    assert_eq!(code(&answer), (403, "remote.denied"));
    assert_eq!(answer.1["values"]["path"], "/secret");
}

#[tokio::test]
async fn the_other_failures_of_a_listing_have_their_codes() {
    type Make = fn() -> SourceError;
    let cases: [(Make, u16, &str); 6] = [
        (|| SourceError::AuthRequired, 401, "source.sign_in"),
        (
            || SourceError::Transient {
                retry_after_secs: None,
            },
            502,
            "source.unreachable",
        ),
        (|| SourceError::Changed, 502, "source.unreachable"),
        (
            || SourceError::Permanent(Failure::new("network.refused")),
            502,
            "source.unreachable",
        ),
        (
            || {
                SourceError::Permanent(
                    Failure::new("sftp.host_key")
                        .with("fingerprint", "ab")
                        .with("kind", "new"),
                )
            },
            409,
            "sftp.host_key",
        ),
        (
            || SourceError::Permanent(Failure::new("remote.denied")),
            403,
            "remote.denied",
        ),
    ];
    for (make, status, want) in cases {
        let app = plain(failing(make)).await;
        let id = saved(&app).await;
        let answer = call(&app, Method::GET, &format!("/remotes/{id}/entries"), None).await;
        assert_eq!(code(&answer), (status, want));
        if status == 409 {
            assert_eq!(answer.1["values"]["fingerprint"], "ab");
        }
    }
}

#[tokio::test]
async fn a_kind_without_listing_or_without_lane_is_unreachable() {
    let app = setup(vec![], vec![Arc::new(Way)]).await;
    let id = saved(&app).await;
    let answer = call(&app, Method::GET, &format!("/remotes/{id}/entries"), None).await;
    assert_eq!(code(&answer), (502, "source.unreachable"));

    let app = setup(vec![("ftp", nothing())], vec![]).await;
    let id = saved(&app).await;
    let answer = call(&app, Method::GET, &format!("/remotes/{id}/entries"), None).await;
    assert_eq!(code(&answer), (502, "source.unreachable"));

    let answer = call(&app, Method::GET, "/remotes/rm_x/entries", None).await;
    assert_eq!(code(&answer), (404, "remote.missing"));
}

#[tokio::test]
async fn a_damaged_row_or_table_is_a_store_error() {
    let app = plain(nothing()).await;
    let id = saved(&app).await;
    app.api
        .pool
        .write(|tx| {
            tx.execute(
                "INSERT INTO library_remote VALUES ('rm_bad', 'local', '{')",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    for (method, uri) in [
        (Method::GET, "/remotes".to_owned()),
        (Method::GET, "/remotes/rm_bad/entries".to_owned()),
        (Method::PATCH, "/remotes/rm_bad".to_owned()),
    ] {
        let answer = call(&app, method, &uri, Some("{}")).await;
        assert_eq!(code(&answer), (500, "store.damaged"), "{uri}");
    }
    // Another user's row is not seen.
    app.api
        .pool
        .write(|tx| {
            tx.execute(
                "INSERT INTO library_remote VALUES ('rm_other', 'someone', '{')",
                [],
            )?;
            tx.execute("DELETE FROM library_remote WHERE id = 'rm_bad'", [])?;
            Ok(())
        })
        .await
        .unwrap();
    let delete = call(&app, Method::DELETE, "/remotes/rm_other", None).await;
    assert_eq!(delete.0, StatusCode::NOT_FOUND);
    let (_, all) = call(&app, Method::GET, "/remotes", None).await;
    assert_eq!(all[0]["id"], id.as_str());
}

#[tokio::test]
async fn a_failing_database_is_an_error_of_every_route() {
    let app = plain(nothing()).await;
    let id = saved(&app).await;
    app.api
        .pool
        .write(|tx| {
            tx.execute_batch(
                "CREATE TRIGGER no_change BEFORE UPDATE ON library_remote BEGIN SELECT RAISE(ABORT, 'no'); END;
                 CREATE TRIGGER no_insert BEFORE INSERT ON library_remote BEGIN SELECT RAISE(ABORT, 'no'); END;
                 CREATE TRIGGER no_delete BEFORE DELETE ON library_remote BEGIN SELECT RAISE(ABORT, 'no'); END;",
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let patch = call(&app, Method::PATCH, &format!("/remotes/{id}"), Some("{}")).await;
    assert_eq!(code(&patch), (500, "store.failed"));
    let add = call(&app, Method::POST, "/remotes", Some(&body().to_string())).await;
    assert_eq!(code(&add), (500, "store.failed"));
    let delete = call(&app, Method::DELETE, &format!("/remotes/{id}"), None).await;
    assert_eq!(code(&delete), (500, "store.failed"));

    app.api
        .pool
        .write(|tx| {
            tx.execute_batch("DROP TABLE library_remote")?;
            Ok(())
        })
        .await
        .unwrap();
    for (method, uri) in [
        (Method::GET, "/remotes".to_owned()),
        (Method::GET, format!("/remotes/{id}/entries")),
        (Method::PATCH, format!("/remotes/{id}")),
    ] {
        let answer = call(&app, method, &uri, Some("{}")).await;
        assert_eq!(code(&answer), (500, "store.failed"), "{uri}");
    }
}

#[tokio::test]
async fn the_table_is_made_once_and_the_module_is_named_library() {
    let app = plain(nothing()).await;
    prepare(&app.api.pool).await.unwrap();
    assert_eq!(xd_feature_library::MODULE, "library");
    let tables = app
        .api
        .pool
        .read(|db| {
            Ok(db.query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE name = 'library_remote'",
                [],
                |row| row.get::<_, i64>(0),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(tables, 1);
}
