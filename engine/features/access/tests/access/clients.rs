//! The keys of programs and devices: made once, shown once, used as a Bearer, noted at most once
//! a minute, and taken away at any time with their open event streams.

use axum::http::{HeaderValue, Method, StatusCode};
use futures_util::FutureExt;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::common::{App, HOST, ORIGIN, Reply, app};

const PASSWORD: &str = "a long enough password";
const CLIENTS: &str = "/api/v1/clients";

async fn admin_cookie(app: &App) -> String {
    app.user("root", "root", PASSWORD, "admin").await;
    app.sign_in("root", PASSWORD).await.cookie()
}

async fn make(app: &App, cookie: &str, body: Value) -> Reply {
    app.change(Method::POST, CLIENTS, cookie, Some(&body)).await
}

fn description(role: &str) -> Value {
    json!({ "name": "my cli", "kind": "cli", "role": role })
}

/// The key of a new client with this role.
async fn key_of(app: &App, role: &str) -> (String, String) {
    if app.sessions().await == 0 {
        admin_cookie(app).await;
    }
    let cookie = app.sign_in("root", PASSWORD).await.cookie();
    let reply = make(app, &cookie, description(role)).await;
    assert_eq!(reply.status, StatusCode::CREATED, "{:?}", reply.body);
    let key = reply.body["key"].as_str().unwrap().to_string();
    (
        reply.body["client"]["id"].as_str().unwrap().to_string(),
        key,
    )
}

async fn last_use(app: &App, id: &str) -> Value {
    let cookie = app.sign_in("root", PASSWORD).await.cookie();
    let list = app.read_path("/api/v1/clients", &cookie).await;
    list.body
        .as_array()
        .unwrap()
        .iter()
        .find(|client| client["id"] == id)
        .unwrap()["last_used_at"]
        .clone()
}

#[tokio::test]
async fn a_new_key_is_shown_once_and_only_its_hash_is_kept() {
    let app = app().await;
    let cookie = admin_cookie(&app).await;
    let reply = make(&app, &cookie, description("member")).await;
    assert_eq!(reply.status, StatusCode::CREATED);
    let key = reply.body["key"].as_str().unwrap();
    assert!(key.starts_with("xdl_") && key.len() == 47, "{key}");
    let client = &reply.body["client"];
    assert!(client["id"].as_str().unwrap().starts_with("cl_"));
    assert_eq!(client["name"], "my cli");
    assert_eq!(client["kind"], "cli");
    assert_eq!(client["role"], "member");
    assert_eq!(client["scope"], "all");
    assert_eq!(client["created_at"], "2023-11-14T22:13:20Z");
    assert_eq!(client["last_used_at"], Value::Null);
    let stored: Vec<u8> = app
        .pool
        .read(|db| Ok(db.query_row("SELECT hash FROM access_client", [], |r| r.get(0))?))
        .await
        .unwrap();
    assert_eq!(stored.len(), 32);
    assert_ne!(stored, key.as_bytes());
    let list = app.read_path("/api/v1/clients", &cookie).await;
    assert_eq!(list.body.as_array().unwrap().len(), 1);
    assert!(!list.body.to_string().contains(key));
    assert!(list.body[0].get("key").is_none());
}

#[tokio::test]
async fn a_new_key_works_and_its_last_use_is_now() {
    let app = app().await;
    let (id, key) = key_of(&app, "member").await;
    assert_eq!(last_use(&app, &id).await, Value::Null);
    app.later(5);
    let reply = app
        .with_key(Method::GET, "/api/v1/downloads", &key, None)
        .await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(last_use(&app, &id).await, "2023-11-14T22:13:25Z");
}

#[tokio::test]
async fn the_last_use_is_written_at_most_once_a_minute() {
    let app = app().await;
    let (id, key) = key_of(&app, "viewer").await;
    let get = || app.with_key(Method::GET, "/api/v1/downloads", &key, None);
    get().await;
    app.later(59);
    get().await;
    assert_eq!(last_use(&app, &id).await, "2023-11-14T22:13:20Z");
    app.later(1);
    get().await;
    assert_eq!(last_use(&app, &id).await, "2023-11-14T22:14:20Z");
}

#[tokio::test]
async fn a_change_with_a_key_needs_no_origin_and_the_role_of_the_key_counts() {
    let app = app().await;
    let (_, admin) = key_of(&app, "admin").await;
    let made = app
        .with_key(Method::POST, CLIENTS, &admin, Some(&description("viewer")))
        .await;
    assert_eq!(made.status, StatusCode::CREATED);
    let viewer = made.body["key"].as_str().unwrap();
    let denied = app.with_key(Method::GET, CLIENTS, viewer, None).await;
    assert_eq!(
        (denied.status, denied.code()),
        (StatusCode::FORBIDDEN, "access.denied")
    );
}

#[tokio::test]
async fn only_an_admin_handles_keys() {
    let app = app().await;
    let (id, _) = key_of(&app, "member").await;
    app.user("u1", "ann", PASSWORD, "member").await;
    let cookie = app.sign_in("ann", PASSWORD).await.cookie();
    let body = description("viewer");
    for reply in [
        app.read_path("/api/v1/clients", &cookie).await,
        make(&app, &cookie, body).await,
        app.change(Method::DELETE, &format!("{CLIENTS}/{id}"), &cookie, None)
            .await,
    ] {
        assert_eq!(
            (reply.status, reply.code()),
            (StatusCode::FORBIDDEN, "access.denied")
        );
    }
}

#[tokio::test]
async fn a_client_that_is_not_well_described_is_refused() {
    let app = app().await;
    let cookie = admin_cookie(&app).await;
    let long = "x".repeat(129);
    let bodies = [
        json!({ "name": "  ", "kind": "cli", "role": "member" }),
        json!({ "name": long, "kind": "cli", "role": "member" }),
        json!({ "name": "a", "kind": "toaster", "role": "member" }),
        json!({ "name": "a", "kind": "cli", "role": "boss" }),
        json!({ "name": "a", "kind": "cli", "role": "member", "scope": "some" }),
        json!({ "name": "a", "kind": "cli" }),
        json!({ "name": "a", "kind": "cli", "role": "member", "more": 1 }),
    ];
    for body in bodies {
        let reply = make(&app, &cookie, body.clone()).await;
        assert_eq!(
            (reply.status, reply.code()),
            (StatusCode::UNPROCESSABLE_ENTITY, "configuration.invalid"),
            "{body}"
        );
    }
    let list = app.read_path("/api/v1/clients", &cookie).await;
    assert!(list.body.as_array().unwrap().is_empty());
}

#[tokio::test]
async fn a_scope_and_every_kind_are_kept() {
    let app = app().await;
    let cookie = admin_cookie(&app).await;
    for kind in ["extension", "cli", "app", "mcp"] {
        let body = json!({ "name": kind, "kind": kind, "role": "viewer", "scope": "read_only" });
        let reply = make(&app, &cookie, body).await;
        assert_eq!(reply.body["client"]["kind"], kind);
        assert_eq!(reply.body["client"]["scope"], "read_only");
    }
    let list = app.read_path("/api/v1/clients", &cookie).await;
    assert_eq!(list.body.as_array().unwrap().len(), 4);
}

#[tokio::test]
async fn a_deleted_key_is_refused_with_401() {
    let app = app().await;
    let (id, key) = key_of(&app, "member").await;
    let cookie = app.sign_in("root", PASSWORD).await.cookie();
    let gone = app
        .change(Method::DELETE, &format!("{CLIENTS}/{id}"), &cookie, None)
        .await;
    assert_eq!(gone.status, StatusCode::NO_CONTENT);
    let reply = app
        .with_key(Method::GET, "/api/v1/downloads", &key, None)
        .await;
    assert_eq!(
        (reply.status, reply.code()),
        (StatusCode::UNAUTHORIZED, "access.no_key")
    );
    let again = app
        .change(Method::DELETE, &format!("{CLIENTS}/{id}"), &cookie, None)
        .await;
    assert_eq!(
        (again.status, again.code()),
        (StatusCode::NOT_FOUND, "client.missing")
    );
}

fn bearer(key: &str) -> String {
    format!("Bearer {key}")
}

async fn stream(app: &App, key: &str) -> axum::body::Body {
    let bearer = bearer(key);
    let answer = app
        .open(
            "/api/v1/events",
            &[("host", HOST), ("authorization", &bearer)],
        )
        .await;
    assert_eq!(answer.status(), StatusCode::OK);
    answer.into_body()
}

#[tokio::test]
async fn a_deleted_key_ends_its_open_stream_and_the_next_call_gets_401() {
    let app = app().await;
    let (id, key) = key_of(&app, "viewer").await;
    let (other_id, other) = key_of(&app, "viewer").await;
    let mut body = stream(&app, &key).await;
    let mut kept = stream(&app, &other).await;
    assert!(body.frame().now_or_never().is_none());
    let cookie = app.sign_in("root", PASSWORD).await.cookie();
    let done = app
        .change(Method::DELETE, &format!("{CLIENTS}/{id}"), &cookie, None)
        .await;
    assert_eq!(done.status, StatusCode::NO_CONTENT);
    assert!(
        body.frame().await.is_none(),
        "the stream of the key must end"
    );
    assert!(kept.frame().now_or_never().is_none());
    let reply = app
        .with_key(Method::GET, "/api/v1/downloads", &key, None)
        .await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    let other_reply = app
        .with_key(Method::GET, "/api/v1/downloads", &other, None)
        .await;
    assert_eq!(other_reply.status, StatusCode::OK);
    let gone = app
        .change(
            Method::DELETE,
            &format!("{CLIENTS}/{other_id}"),
            &cookie,
            None,
        )
        .await;
    assert_eq!(gone.status, StatusCode::NO_CONTENT);
    assert!(
        kept.frame().await.is_none(),
        "the second stream must end too"
    );
}

#[tokio::test]
async fn a_stream_that_missed_deletions_ends_too() {
    let app = app().await;
    let (_, key) = key_of(&app, "viewer").await;
    let mut body = stream(&app, &key).await;
    let cookie = app.sign_in("root", PASSWORD).await.cookie();
    for _ in 0..70 {
        let made = make(&app, &cookie, description("viewer")).await;
        let id = made.body["client"]["id"].as_str().unwrap().to_string();
        let path = format!("{CLIENTS}/{id}");
        app.change(Method::DELETE, &path, &cookie, None).await;
    }
    assert!(body.frame().await.is_none());
    let reply = app
        .with_key(Method::GET, "/api/v1/downloads", &key, None)
        .await;
    assert_eq!(reply.status, StatusCode::OK);
}

#[tokio::test]
async fn what_is_not_a_key_of_a_client_is_refused() {
    let app = app().await;
    let (_, key) = key_of(&app, "member").await;
    let made_up = format!("xdl_{}", "a".repeat(43));
    let basic = ("authorization", "Basic abc");
    let cases = [
        vec![("host", HOST), basic],
        vec![("host", HOST), ("authorization", "Bearer")],
        vec![("host", HOST), ("authorization", "Bearer xdl_short")],
    ];
    for headers in cases {
        let reply = app
            .call(Method::GET, "/api/v1/downloads", &headers, None)
            .await;
        assert_eq!(
            (reply.status, reply.code()),
            (StatusCode::UNAUTHORIZED, "access.no_key"),
            "{headers:?}"
        );
    }
    let request = axum::http::Request::builder()
        .uri("/api/v1/downloads")
        .header("host", HOST)
        .header(
            "authorization",
            HeaderValue::from_bytes(b"Bearer \xe9").unwrap(),
        )
        .body(axum::body::Body::empty())
        .unwrap();
    let odd = app.router.clone().oneshot(request).await.unwrap();
    assert_eq!(odd.status(), StatusCode::UNAUTHORIZED);
    let reply = app
        .with_key(Method::GET, "/api/v1/downloads", &made_up, None)
        .await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    let spaced = format!("Bearer  {key} ");
    let headers = [("host", HOST), ("authorization", spaced.as_str())];
    let reply = app
        .call(Method::GET, "/api/v1/downloads", &headers, None)
        .await;
    assert_eq!(reply.status, StatusCode::OK);
}

#[tokio::test]
async fn a_key_has_no_session_to_end_or_a_password_to_change() {
    let app = app().await;
    let (_, key) = key_of(&app, "admin").await;
    let sign_out = app
        .with_key(Method::DELETE, "/api/v1/sessions/current", &key, None)
        .await;
    let body = json!({ "old": "a", "new": "b" });
    let password = app
        .with_key(Method::PUT, "/api/v1/me/password", &key, Some(&body))
        .await;
    for reply in [sign_out, password] {
        assert_eq!(
            (reply.status, reply.code()),
            (StatusCode::FORBIDDEN, "access.denied")
        );
    }
}

#[tokio::test]
async fn a_cookie_change_still_needs_its_origin_when_keys_exist() {
    let app = app().await;
    let cookie = admin_cookie(&app).await;
    let headers = [("host", HOST), ("cookie", cookie.as_str())];
    let reply = app
        .call(
            Method::POST,
            CLIENTS,
            &headers,
            Some(&description("viewer")),
        )
        .await;
    assert_eq!(
        (reply.status, reply.code()),
        (StatusCode::FORBIDDEN, "access.origin")
    );
    assert_eq!(ORIGIN, "http://xd.test");
}

#[tokio::test]
async fn a_store_that_fails_is_an_error_of_the_store_also_for_a_key() {
    let app = app().await;
    let (_, key) = key_of(&app, "member").await;
    app.pool
        .write(|tx| {
            tx.execute("DROP TABLE access_client", [])?;
            Ok(())
        })
        .await
        .unwrap();
    let reply = app
        .with_key(Method::GET, "/api/v1/downloads", &key, None)
        .await;
    assert_eq!(
        (reply.status, reply.code()),
        (StatusCode::INTERNAL_SERVER_ERROR, "store.failed")
    );
}

async fn key_with(app: &App, scope: &str) -> String {
    if app.sessions().await == 0 {
        admin_cookie(app).await;
    }
    let cookie = app.sign_in("root", PASSWORD).await.cookie();
    let body = json!({ "name": "k", "kind": "app", "role": "admin", "scope": scope });
    let reply = make(app, &cookie, body).await;
    reply.body["key"].as_str().unwrap().to_string()
}

async fn status(app: &App, method: Method, path: &str, key: &str) -> (StatusCode, String) {
    let reply = app.with_key(method, path, key, None).await;
    let code = reply.body["code"].as_str().unwrap_or_default().to_string();
    (reply.status, code)
}

const OK: (StatusCode, &str) = (StatusCode::OK, "");
const REFUSED: (StatusCode, &str) = (StatusCode::FORBIDDEN, "access.denied");

#[tokio::test]
async fn a_read_only_key_reads_and_nothing_else() {
    let app = app().await;
    let key = key_with(&app, "read_only").await;
    let get = status(&app, Method::GET, "/api/v1/downloads", &key).await;
    assert_eq!((get.0, get.1.as_str()), OK);
    for (method, path) in [
        (Method::POST, "/api/v1/downloads"),
        (Method::POST, "/api/v1/probes"),
        (Method::POST, "/api/v1/clients"),
        (Method::DELETE, "/api/v1/downloads/dl_1"),
    ] {
        let reply = status(&app, method, path, &key).await;
        assert_eq!((reply.0, reply.1.as_str()), REFUSED, "{path}");
    }
}

#[tokio::test]
async fn an_add_only_key_reads_and_adds_and_nothing_else() {
    let app = app().await;
    let key = key_with(&app, "add_only").await;
    let get = status(&app, Method::GET, "/api/v1/downloads", &key).await;
    assert_eq!((get.0, get.1.as_str()), OK);
    let added = status(&app, Method::POST, "/api/v1/downloads", &key).await;
    assert_eq!(added.0, StatusCode::CREATED);
    for (method, path) in [
        (Method::POST, "/api/v1/clients"),
        (Method::PUT, "/api/v1/downloads"),
        (Method::DELETE, "/api/v1/downloads/dl_1"),
        (Method::POST, "/api/v1/downloads/dl_1/moves"),
    ] {
        let reply = status(&app, method, path, &key).await;
        assert_eq!((reply.0, reply.1.as_str()), REFUSED, "{path}");
    }
}

#[tokio::test]
async fn a_key_with_all_does_what_its_role_allows() {
    let app = app().await;
    let key = key_with(&app, "all").await;
    let added = status(&app, Method::POST, "/api/v1/downloads", &key).await;
    assert_eq!(added.0, StatusCode::CREATED);
    let list = status(&app, Method::GET, CLIENTS, &key).await;
    assert_eq!(list.0, StatusCode::OK);
}

#[tokio::test]
async fn what_a_key_does_belongs_to_the_user_who_made_it() {
    let app = app().await;
    let (id, key) = key_of(&app, "member").await;
    let reply = app
        .with_key(Method::GET, "/api/v1/whoami", &key, None)
        .await;
    assert_eq!(reply.body["user"], "root");
    assert_eq!(reply.body["via"], "Cli");
    assert_eq!(reply.body["key"], id);
    let cookie = app.sign_in("root", PASSWORD).await.cookie();
    let own = app.read_path("/api/v1/whoami", &cookie).await;
    assert_eq!(own.body["key"], Value::Null);
}

#[tokio::test]
async fn a_key_made_with_a_key_belongs_to_the_same_user() {
    let app = app().await;
    let (_, admin) = key_of(&app, "admin").await;
    let made = app
        .with_key(Method::POST, CLIENTS, &admin, Some(&description("viewer")))
        .await;
    let child = made.body["key"].as_str().unwrap();
    let reply = app
        .with_key(Method::GET, "/api/v1/whoami", child, None)
        .await;
    assert_eq!(reply.body["user"], "root");
}
