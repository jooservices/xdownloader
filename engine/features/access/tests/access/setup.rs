//! The first user, once: at this computer, or from another device with the code of the log.

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Method, Request, StatusCode};
use http_body_util::BodyExt;
use rusqlite::OptionalExtension;
use serde_json::{Value, json};
use tokio::task::JoinSet;
use tower::ServiceExt;
use xd_api_kit::{compare, document};
use xd_feature_access::{Accounts, StartCodes, note_remote, prepare, routes};

use crate::common::{HOST, ORIGIN, Reply, app};

const PASSWORD: &str = "mot hai ba bon";
const FAR: i64 = 9_000_000_000;

fn local() -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], 9))
}

fn other() -> SocketAddr {
    SocketAddr::from(([192, 168, 1, 5], 9))
}

fn home() -> SocketAddr {
    SocketAddr::from(([0, 0, 0, 0, 0, 0, 0, 1], 9))
}

fn body(name: &str, password: &str, code: Option<&str>) -> Value {
    match code {
        Some(code) => json!({ "name": name, "password": password, "code": code }),
        None => json!({ "name": name, "password": password }),
    }
}

async fn ask(app: &crate::common::App, sent: &Value, from: Option<SocketAddr>) -> Reply {
    app.call_from(
        Method::POST,
        "/api/v1/setup",
        &[("host", HOST)],
        Some(sent),
        from,
    )
    .await
}

async fn ask_with(
    app: &crate::common::App,
    sent: &Value,
    from: Option<SocketAddr>,
    headers: &[(&str, &str)],
) -> Reply {
    let mut all = vec![("host", HOST)];
    all.extend_from_slice(headers);
    app.call_from(Method::POST, "/api/v1/setup", &all, Some(sent), from)
        .await
}

async fn raw(app: &crate::common::App, text: &str, from: Option<SocketAddr>) -> Reply {
    let mut request = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/setup")
        .header("host", HOST)
        .body(Body::from(text.to_string()))
        .unwrap();
    if let Some(address) = from {
        request.extensions_mut().insert(ConnectInfo(address));
    }
    let answer = app.router.clone().oneshot(request).await.unwrap();
    let (parts, body) = answer.into_parts();
    let bytes = body.collect().await.unwrap().to_bytes();
    Reply {
        status: parts.status,
        headers: parts.headers,
        body: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    }
}

fn refused(reply: &Reply, status: StatusCode, code: &str) {
    assert_eq!(
        (reply.status, reply.code()),
        (status, code),
        "{:?}",
        reply.body
    );
}

async fn users(app: &crate::common::App) -> i64 {
    app.pool
        .read(|db| Ok(db.query_row("SELECT COUNT(*) FROM access_user", [], |row| row.get(0))?))
        .await
        .unwrap()
}

async fn code_row(app: &crate::common::App) -> Option<(String, i64, i64)> {
    app.pool
        .read(|db| {
            Ok(db
                .query_row(
                    "SELECT code, expires_at, tries_left FROM access_setup_code",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?)
        })
        .await
        .unwrap()
}

async fn plant(app: &crate::common::App, code: &str, expires_at: i64, tries: i64) {
    let code = code.to_string();
    app.pool
        .write(move |tx| {
            tx.execute("DELETE FROM access_setup_code", [])?;
            tx.execute(
                "INSERT INTO access_setup_code(code, expires_at, tries_left) VALUES (?1, ?2, ?3)",
                rusqlite::params![code, expires_at, tries],
            )?;
            Ok(())
        })
        .await
        .unwrap();
}

async fn sign_from(
    app: &crate::common::App,
    user: &str,
    password: &str,
    from: Option<SocketAddr>,
) -> Reply {
    let sent = json!({ "user": user, "password": password });
    app.call_from(
        Method::POST,
        "/api/v1/sessions",
        &[("host", HOST)],
        Some(&sent),
        from,
    )
    .await
}

#[tokio::test]
async fn the_first_user_at_the_computer_is_the_administrator() {
    let app = app().await;
    let reply = ask(&app, &body("an", PASSWORD, None), Some(local())).await;
    assert_eq!(reply.status, StatusCode::CREATED);
    assert_eq!(reply.body["name"], "an");
    assert_eq!(reply.body["role"], "admin");
    assert_eq!(reply.body["roots"], json!([]));
    assert!(reply.body["quota_bytes"].is_null());
    assert!(reply.body["bytes_per_sec"].is_null());
    assert_eq!(reply.body["may_delete_files"], true);
    assert_eq!(reply.body["disabled"], false);
    assert!(reply.body["last_seen_at"].is_null());
    let id = reply.body["id"].as_str().unwrap();
    assert!(id.starts_with("us_"), "{id}");
    assert_eq!(id.len(), 29);
    let hash: String = app
        .pool
        .read(|db| {
            Ok(
                db.query_row("SELECT password_hash FROM access_user", [], |row| {
                    row.get(0)
                })?,
            )
        })
        .await
        .unwrap();
    assert!(
        hash.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"),
        "{hash}"
    );
    assert_eq!(users(&app).await, 1);
    assert_eq!(
        app.sign_in("an", PASSWORD).await.status,
        StatusCode::CREATED
    );
    let again = ask(&app, &body("be", "short", None), Some(local())).await;
    refused(&again, StatusCode::CONFLICT, "setup.done");
    assert_eq!(users(&app).await, 1);
}

#[tokio::test]
async fn ten_calls_at_once_create_one_user() {
    let app = Arc::new(app().await);
    let mut tasks = JoinSet::new();
    for index in 0..10 {
        let app = app.clone();
        tasks.spawn(async move {
            let name = format!("an{index}");
            ask(&app, &body(&name, PASSWORD, None), Some(local())).await
        });
    }
    let mut created = 0;
    let mut done = 0;
    while let Some(joined) = tasks.join_next().await {
        let reply = joined.unwrap();
        if reply.status == StatusCode::CREATED {
            created += 1;
        } else {
            refused(&reply, StatusCode::CONFLICT, "setup.done");
            done += 1;
        }
    }
    assert_eq!((created, done), (1, 9));
    assert_eq!(users(&app).await, 1);
}

#[tokio::test]
async fn a_call_from_another_device_without_the_code_is_refused() {
    let app = app().await;
    let none = ask(&app, &body("an", PASSWORD, None), Some(other())).await;
    refused(&none, StatusCode::FORBIDDEN, "setup.local_only");
    let wrong = ask(&app, &body("an", PASSWORD, Some("000000")), Some(other())).await;
    refused(&wrong, StatusCode::FORBIDDEN, "setup.local_only");
    assert_eq!(users(&app).await, 0);
    assert!(code_row(&app).await.is_none());
}

#[tokio::test]
async fn the_code_of_the_log_creates_the_administrator_from_another_device() {
    let app = app().await;
    plant(&app, "482917", FAR, 5).await;
    let sent = body("an", PASSWORD, Some("482917"));
    let reply = ask(&app, &sent, Some(other())).await;
    assert_eq!(reply.status, StatusCode::CREATED);
    assert_eq!(reply.body["role"], "admin");
    let again = ask(&app, &sent, Some(other())).await;
    refused(&again, StatusCode::CONFLICT, "setup.done");
    assert_eq!(users(&app).await, 1);
}

#[tokio::test]
async fn a_short_password_is_refused_and_an_empty_one_stays_on_this_computer() {
    let app = app().await;
    let short = ask(&app, &body("an", "123456789", None), Some(local())).await;
    refused(&short, StatusCode::UNPROCESSABLE_ENTITY, "password.weak");
    assert_eq!(users(&app).await, 0);
    let reply = ask(&app, &body("an", "", None), Some(local())).await;
    assert_eq!(reply.status, StatusCode::CREATED);
    let remote: i64 = app
        .pool
        .read(|db| Ok(db.query_row("SELECT remote FROM access_user", [], |row| row.get(0))?))
        .await
        .unwrap();
    assert_eq!(remote, 0);
    assert_eq!(app.sign_in("an", "").await.status, StatusCode::CREATED);
    assert_eq!(
        sign_from(&app, "an", "", Some(local())).await.status,
        StatusCode::CREATED
    );
    for _ in 0..6 {
        let refused_remote = sign_from(&app, "an", "", Some(other())).await;
        refused(&refused_remote, StatusCode::UNAUTHORIZED, "session.refused");
    }
    assert_eq!(
        sign_from(&app, "an", "", Some(home())).await.status,
        StatusCode::CREATED
    );
}

#[tokio::test]
async fn a_user_with_a_password_can_sign_in_from_another_device() {
    let app = app().await;
    app.user("u1", "an", PASSWORD, "member").await;
    assert_eq!(
        sign_from(&app, "an", PASSWORD, Some(other())).await.status,
        StatusCode::CREATED
    );
}

#[tokio::test]
async fn the_code_needs_a_long_password_and_a_short_one_does_not_spend_it() {
    let app = app().await;
    plant(&app, "482917", FAR, 5).await;
    let short = ask(
        &app,
        &body("an", "123456789", Some("482917")),
        Some(other()),
    )
    .await;
    refused(&short, StatusCode::UNPROCESSABLE_ENTITY, "password.weak");
    let empty = ask(&app, &body("an", "", Some("482917")), Some(other())).await;
    refused(&empty, StatusCode::UNPROCESSABLE_ENTITY, "password.weak");
    assert_eq!(code_row(&app).await, Some(("482917".to_string(), FAR, 5)));
    assert_eq!(users(&app).await, 0);
    let exact = ask(
        &app,
        &body("an", "1234567890", Some("482917")),
        Some(other()),
    )
    .await;
    assert_eq!(exact.status, StatusCode::CREATED);
}

#[tokio::test]
async fn only_this_computer_counts_as_local() {
    let app = app().await;
    let short = body("an", "short", None);
    refused(
        &ask(&app, &short, Some(home())).await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "password.weak",
    );
    refused(
        &ask(&app, &short, None).await,
        StatusCode::FORBIDDEN,
        "setup.local_only",
    );
    for header in ["forwarded", "x-forwarded-for", "x-real-ip"] {
        let reply = ask_with(&app, &short, Some(local()), &[(header, "203.0.113.5")]).await;
        refused(&reply, StatusCode::FORBIDDEN, "setup.local_only");
    }
    plant(&app, "482917", FAR, 5).await;
    let forwarded = body("an", "short", Some("482917"));
    refused(
        &ask_with(
            &app,
            &forwarded,
            Some(local()),
            &[("x-forwarded-for", "203.0.113.5")],
        )
        .await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "password.weak",
    );
    assert_eq!(code_row(&app).await, Some(("482917".to_string(), FAR, 5)));
    refused(
        &ask(&app, &body("an", "short", Some("482917")), None).await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "password.weak",
    );
}

#[tokio::test]
async fn a_body_that_is_not_the_object_is_invalid_and_the_origin_must_match() {
    let app = app().await;
    for text in ["{", "null", "[]", ""] {
        refused(
            &raw(&app, text, Some(local())).await,
            StatusCode::UNPROCESSABLE_ENTITY,
            "configuration.invalid",
        );
    }
    let extra = json!({ "name": "an", "password": PASSWORD, "extra": 1 });
    refused(
        &ask(&app, &extra, Some(local())).await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "configuration.invalid",
    );
    let missing = json!({ "password": PASSWORD });
    refused(
        &ask(&app, &missing, Some(local())).await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "configuration.invalid",
    );
    let null_password = json!({ "name": "an", "password": null });
    refused(
        &ask(&app, &null_password, Some(local())).await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "configuration.invalid",
    );
    let evil = ask_with(
        &app,
        &body("an", "short", None),
        Some(local()),
        &[("origin", "http://evil.test")],
    )
    .await;
    refused(&evil, StatusCode::FORBIDDEN, "access.origin");
    let same = ask_with(
        &app,
        &body("an", "short", None),
        Some(local()),
        &[("origin", ORIGIN)],
    )
    .await;
    refused(&same, StatusCode::UNPROCESSABLE_ENTITY, "password.weak");
    assert_eq!(users(&app).await, 0);
}

#[tokio::test]
async fn five_wrong_codes_write_a_new_one_and_the_old_one_stops() {
    let app = app().await;
    plant(&app, "482917", FAR, 5).await;
    for left in [4, 3, 2, 1] {
        let reply = ask(&app, &body("an", PASSWORD, Some("000000")), Some(other())).await;
        refused(&reply, StatusCode::FORBIDDEN, "setup.local_only");
        assert_eq!(
            code_row(&app).await,
            Some(("482917".to_string(), FAR, left))
        );
    }
    let spent = ask(&app, &body("an", PASSWORD, None), Some(other())).await;
    refused(&spent, StatusCode::FORBIDDEN, "setup.local_only");
    let (fresh, expires, tries) = code_row(&app).await.unwrap();
    assert_ne!(fresh, "482917");
    assert_eq!(fresh.len(), 6);
    assert!(expires > 1_700_000_000, "{expires}");
    assert_eq!(tries, 5);
    let old = ask(&app, &body("an", PASSWORD, Some("482917")), Some(other())).await;
    refused(&old, StatusCode::FORBIDDEN, "setup.local_only");
    let reply = ask(&app, &body("an", PASSWORD, Some(&fresh)), Some(other())).await;
    assert_eq!(reply.status, StatusCode::CREATED);
}

#[tokio::test]
async fn an_old_code_is_replaced_even_when_it_is_the_right_one() {
    let app = app().await;
    plant(&app, "482917", 0, 5).await;
    let reply = ask(&app, &body("an", PASSWORD, Some("482917")), Some(other())).await;
    refused(&reply, StatusCode::FORBIDDEN, "setup.local_only");
    let (fresh, _, tries) = code_row(&app).await.unwrap();
    assert_ne!(fresh, "482917");
    assert_eq!(tries, 5);
    assert_eq!(users(&app).await, 0);
}

#[tokio::test]
async fn the_last_try_of_the_right_code_still_works() {
    let app = app().await;
    plant(&app, "482917", FAR, 1).await;
    let reply = ask(&app, &body("an", PASSWORD, Some("482917")), Some(other())).await;
    assert_eq!(reply.status, StatusCode::CREATED);
}

#[tokio::test]
async fn remote_on_writes_one_code_and_that_code_works() {
    let app = app().await;
    note_remote(&app.pool, None).await.unwrap();
    note_remote(&app.pool, Some("0".to_string())).await.unwrap();
    note_remote(&app.pool, Some("11".to_string()))
        .await
        .unwrap();
    assert!(code_row(&app).await.is_none());
    note_remote(&app.pool, Some("1".to_string())).await.unwrap();
    let (code, _, tries) = code_row(&app).await.unwrap();
    assert_eq!(code.len(), 6);
    assert_eq!(tries, 5);
    note_remote(&app.pool, Some("1".to_string())).await.unwrap();
    assert_eq!(code_row(&app).await.unwrap().0, code);
    let reply = ask(&app, &body("an", PASSWORD, Some(&code)), Some(other())).await;
    assert_eq!(reply.status, StatusCode::CREATED);
    let app = crate::common::app().await;
    app.pool
        .write(|tx| {
            tx.execute(
                "INSERT INTO access_user(id, name, password_hash, role) VALUES ('us_x', 'an', 'h', 'admin')",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    note_remote(&app.pool, Some("1".to_string())).await.unwrap();
    assert!(code_row(&app).await.is_none());
    let again = ask(&app, &body("be", "short", Some("482917")), Some(local())).await;
    refused(&again, StatusCode::CONFLICT, "setup.done");
}

#[tokio::test]
async fn allowed_folders_are_returned_and_downloads_of_local_move() {
    let app = app().await;
    app.pool
        .write(|tx| {
            tx.execute_batch(
                "CREATE TABLE library_root(id TEXT, path TEXT); \
                 INSERT INTO library_root(id, path) VALUES ('root_b', '/b'), ('root_a', '/a'); \
                 CREATE TABLE core_download(id TEXT, owner TEXT); \
                 INSERT INTO core_download(id, owner) VALUES ('dl_a', 'local'), ('dl_b', 'other')",
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let reply = ask(&app, &body("an", "1234567890", None), Some(local())).await;
    assert_eq!(reply.status, StatusCode::CREATED);
    assert_eq!(reply.body["roots"], json!(["root_a", "root_b"]));
    let id = reply.body["id"].as_str().unwrap().to_string();
    let owners: Vec<(String, String)> = app
        .pool
        .read(|db| {
            let mut statement = db.prepare("SELECT id, owner FROM core_download ORDER BY id")?;
            statement
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                .and_then(Iterator::collect)
                .map_err(xd_store_kit::StoreError::from)
        })
        .await
        .unwrap();
    assert_eq!(
        owners,
        [
            ("dl_a".to_string(), id),
            ("dl_b".to_string(), "other".to_string())
        ]
    );
}

#[tokio::test]
async fn a_missing_table_is_a_server_error() {
    let app = app().await;
    app.pool
        .write(|tx| {
            tx.execute("DROP TABLE access_user", [])?;
            Ok(())
        })
        .await
        .unwrap();
    let reply = ask(&app, &body("an", PASSWORD, None), Some(local())).await;
    refused(&reply, StatusCode::INTERNAL_SERVER_ERROR, "store.failed");
    let app = crate::common::app().await;
    app.pool
        .write(|tx| {
            tx.execute("DROP TABLE access_setup_code", [])?;
            Ok(())
        })
        .await
        .unwrap();
    let reply = ask(&app, &body("an", PASSWORD, None), Some(other())).await;
    refused(&reply, StatusCode::INTERNAL_SERVER_ERROR, "store.failed");
    app.pool
        .write(|tx| {
            tx.execute("DROP TABLE access_user", [])?;
            Ok(())
        })
        .await
        .unwrap();
    assert!(note_remote(&app.pool, Some("1".to_string())).await.is_err());
}

struct Unused;

impl StartCodes for Unused {
    fn redeem(&self, _: &str) -> bool {
        false
    }
}

#[tokio::test]
async fn the_setup_route_matches_the_approved_file() {
    let dir = tempfile::TempDir::new().unwrap();
    let pool = xd_store_kit::open(&dir.path().join("xd.db")).await.unwrap();
    prepare(&pool).await.unwrap();
    let accounts = Arc::new(Accounts::new(pool, Arc::new(Unused)));
    let code = serde_json::to_value(document(vec![routes(accounts)])).unwrap();
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../api/openapi.yaml");
    let approved: Value = serde_yaml_ng::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
    let drift: Vec<_> = compare(&code, &approved)
        .into_iter()
        .filter(|line| line.contains("/setup"))
        .collect();
    assert_eq!(drift, Vec::<String>::new(), "{code}");
}
