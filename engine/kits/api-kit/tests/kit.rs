//! The standard errors, ETag with If-Match, idempotency and paging of the API kit.

use std::collections::BTreeSet;
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::task::{Context, Poll};

use axum::Json;
use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, Request, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use http_body::{Body as HttpBody, Frame};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;
use xd_api_kit::{DEFAULT_LIMIT, IfMatch, MAX_LIMIT, Page, Problem, etag, limit, once, scope};
use xd_core::control::Failure;
use xd_store_kit::{Pool, StoreError};

type Answer = (StatusCode, HeaderMap, Bytes);

async fn send(
    router: &Router,
    method: &str,
    uri: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> Answer {
    let mut request = Request::builder().method(method).uri(uri);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let request = request.body(Body::from(body.to_string())).expect("request");
    let response = router.clone().oneshot(request).await.expect("response");
    let (parts, body) = response.into_parts();
    let bytes = body.collect().await.expect("body").to_bytes();
    (parts.status, parts.headers, bytes)
}

fn json_of(answer: &Answer) -> Value {
    serde_json::from_slice(&answer.2).expect("json")
}

fn header_of<'a>(answer: &'a Answer, name: &str) -> &'a str {
    answer
        .1
        .get(name)
        .unwrap_or_else(|| panic!("header {name}"))
        .to_str()
        .expect("text")
}

// ---------------------------------------------------------------- Problem

fn disk_full() -> Problem {
    Problem::from_failure(
        StatusCode::INSUFFICIENT_STORAGE,
        Failure::new("disk.full").with("missing_bytes", 5),
    )
}

async fn full() -> Problem {
    disk_full()
}

async fn gone() -> Problem {
    Problem::new(StatusCode::NOT_FOUND, "download.missing")
}

fn problem_router() -> Router {
    Router::new()
        .route("/full", get(full))
        .route("/gone", get(gone))
}

#[tokio::test]
async fn test_failure_is_answered_as_problem_json_with_code_and_values_ac3() {
    let answer = send(&problem_router(), "GET", "/full", &[], "").await;
    assert_eq!(answer.0, StatusCode::INSUFFICIENT_STORAGE);
    assert_eq!(
        header_of(&answer, "content-type"),
        "application/problem+json"
    );
    let body = json_of(&answer);
    assert_eq!(body["code"], "disk.full");
    assert_eq!(body["values"]["missing_bytes"], "5");
    assert_eq!(body["status"], 507);
    assert_eq!(body["type"], "about:blank");
}

#[tokio::test]
async fn test_problem_without_values_has_an_empty_object_and_a_request_id() {
    let answer = send(&problem_router(), "GET", "/gone", &[], "").await;
    let body = json_of(&answer);
    assert_eq!(answer.0, StatusCode::NOT_FOUND);
    assert_eq!(body["values"], json!({}));
    assert!(!body["request_id"].as_str().expect("text").is_empty());
    let keys: BTreeSet<&str> = body
        .as_object()
        .expect("object")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        BTreeSet::from(["type", "status", "code", "values", "request_id"])
    );
}

#[tokio::test]
async fn test_every_problem_has_its_own_request_id() {
    let router = problem_router();
    let first = json_of(&send(&router, "GET", "/gone", &[], "").await);
    let second = json_of(&send(&router, "GET", "/gone", &[], "").await);
    assert_ne!(first["request_id"], second["request_id"]);
}

#[test]
fn test_problem_collects_values_one_by_one() {
    let problem = Problem::new(StatusCode::FORBIDDEN, "quota.exceeded")
        .with("limit", 3)
        .with("used", "3");
    assert_eq!(problem.code, "quota.exceeded");
    assert_eq!(problem.status, StatusCode::FORBIDDEN);
    assert_eq!(problem.values.get("limit").map(String::as_str), Some("3"));
    assert_eq!(problem.values.get("used").map(String::as_str), Some("3"));
}

#[test]
fn test_store_errors_become_problems_with_their_code() {
    let all = [
        (
            StoreError::Full,
            StatusCode::INSUFFICIENT_STORAGE,
            "disk.full",
        ),
        (
            StoreError::Busy,
            StatusCode::SERVICE_UNAVAILABLE,
            "store.busy",
        ),
        (
            StoreError::Sql("x".into()),
            StatusCode::INTERNAL_SERVER_ERROR,
            "store.failed",
        ),
        (
            StoreError::Damaged("x".into()),
            StatusCode::INTERNAL_SERVER_ERROR,
            "store.damaged",
        ),
    ];
    for (error, status, code) in all {
        let problem = Problem::from(error);
        assert_eq!((problem.status, problem.code.as_ref()), (status, code));
        assert!(problem.values.is_empty());
    }
}

// ---------------------------------------------------------------- ETag and If-Match

#[derive(Clone)]
struct Thing(Arc<AtomicU64>);

async fn change(
    State(thing): State<Thing>,
    Path(_id): Path<String>,
    if_match: IfMatch,
) -> Response {
    let current = thing.0.load(Ordering::SeqCst);
    if let Err(problem) = if_match.check(current) {
        return problem.into_response();
    }
    let next = thing.0.fetch_add(1, Ordering::SeqCst) + 1;
    (
        [(header::ETAG, etag(next))],
        Json(json!({ "revision": next })),
    )
        .into_response()
}

async fn desired_only(if_match: IfMatch) -> Response {
    match if_match.0 {
        Some(revision) => Json(json!({ "sent": revision })).into_response(),
        None => Json(json!({ "sent": null })).into_response(),
    }
}

fn thing_router(revision: u64) -> (Router, Thing) {
    let thing = Thing(Arc::new(AtomicU64::new(revision)));
    let router = Router::new()
        .route("/things/{id}", patch(change))
        .route("/optional", patch(desired_only))
        .with_state(thing.clone());
    (router, thing)
}

#[tokio::test]
async fn test_old_if_match_answers_412_and_changes_nothing_ac1() {
    let (router, thing) = thing_router(5);
    let answer = send(&router, "PATCH", "/things/a", &[("if-match", "\"4\"")], "").await;
    assert_eq!(answer.0, StatusCode::PRECONDITION_FAILED);
    assert_eq!(
        header_of(&answer, "content-type"),
        "application/problem+json"
    );
    assert_eq!(json_of(&answer)["code"], "revision.old");
    assert_eq!(thing.0.load(Ordering::SeqCst), 5);
}

#[tokio::test]
async fn test_a_newer_if_match_is_old_too() {
    let (router, thing) = thing_router(5);
    let answer = send(&router, "PATCH", "/things/a", &[("if-match", "\"6\"")], "").await;
    assert_eq!(answer.0, StatusCode::PRECONDITION_FAILED);
    assert_eq!(thing.0.load(Ordering::SeqCst), 5);
}

#[tokio::test]
async fn test_current_if_match_changes_the_object_and_gives_the_new_etag() {
    let (router, thing) = thing_router(5);
    let answer = send(&router, "PATCH", "/things/a", &[("if-match", "\"5\"")], "").await;
    assert_eq!(answer.0, StatusCode::OK);
    assert_eq!(header_of(&answer, "etag"), "\"6\"");
    assert_eq!(json_of(&answer)["revision"], 6);
    assert_eq!(thing.0.load(Ordering::SeqCst), 6);
}

#[tokio::test]
async fn test_missing_if_match_answers_428_revision_missing() {
    let (router, thing) = thing_router(5);
    let answer = send(&router, "PATCH", "/things/a", &[], "").await;
    assert_eq!(answer.0, StatusCode::PRECONDITION_REQUIRED);
    assert_eq!(json_of(&answer)["code"], "revision.missing");
    assert_eq!(thing.0.load(Ordering::SeqCst), 5);
}

#[tokio::test]
async fn test_a_value_that_is_not_a_quoted_revision_counts_as_missing() {
    for value in [
        "5",
        "W/\"5\"",
        "\"x\"",
        "\"\"",
        "\"5",
        "*",
        "\"-1\"",
        "\"99999999999999999999999\"",
    ] {
        let (router, _) = thing_router(5);
        let answer = send(&router, "PATCH", "/things/a", &[("if-match", value)], "").await;
        assert_eq!(answer.0, StatusCode::PRECONDITION_REQUIRED, "{value}");
    }
}

#[tokio::test]
async fn test_a_header_that_is_not_text_counts_as_missing() {
    let (router, _) = thing_router(5);
    let request = Request::builder()
        .method("PATCH")
        .uri("/things/a")
        .header(
            "if-match",
            HeaderValue::from_bytes(b"\"\xff\"").expect("value"),
        )
        .body(Body::empty())
        .expect("request");
    let response = router.oneshot(request).await.expect("response");
    assert_eq!(response.status(), StatusCode::PRECONDITION_REQUIRED);
}

#[tokio::test]
async fn test_the_handler_can_read_the_revision_itself() {
    let (router, _) = thing_router(5);
    let sent = send(&router, "PATCH", "/optional", &[("if-match", "\"12\"")], "").await;
    assert_eq!(json_of(&sent)["sent"], 12);
    let none = send(&router, "PATCH", "/optional", &[], "").await;
    assert_eq!(json_of(&none)["sent"], Value::Null);
}

#[test]
fn test_etag_is_the_revision_in_quotes() {
    assert_eq!(etag(12), "\"12\"");
    assert_eq!(etag(0), "\"0\"");
}

#[test]
fn test_required_gives_the_revision_or_428() {
    assert_eq!(IfMatch(Some(3)).required().expect("revision"), 3);
    let problem = IfMatch(None).required().expect_err("missing");
    assert_eq!(problem.status, StatusCode::PRECONDITION_REQUIRED);
    assert_eq!(problem.code, "revision.missing");
}

// ---------------------------------------------------------------- Idempotency

fn hash_of(body: &str) -> [u8; 32] {
    let mut hash = [0_u8; 32];
    for (index, byte) in body.bytes().enumerate() {
        hash[index % 32] = hash[index % 32].wrapping_mul(31).wrapping_add(byte);
    }
    hash
}

#[derive(Clone)]
struct Shop {
    pool: Pool,
    runs: Arc<AtomicUsize>,
}

impl Shop {
    async fn objects(&self) -> i64 {
        self.pool
            .read(|c| Ok(c.query_row("SELECT COUNT(*) FROM demo_object", [], |r| r.get(0))?))
            .await
            .expect("count")
    }

    async fn stored(&self) -> i64 {
        self.pool
            .read(|c| Ok(c.query_row("SELECT COUNT(*) FROM kit_idempotency", [], |r| r.get(0))?))
            .await
            .expect("count")
    }

    async fn sql(&self, text: &'static str) {
        self.pool
            .write(move |tx| Ok(tx.execute_batch(text)?))
            .await
            .expect("sql");
    }
}

async fn create(State(shop): State<Shop>, headers: HeaderMap, body: String) -> Response {
    let key = headers
        .get("idempotency-key")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("none")
        .to_string();
    let user = headers
        .get("x-user")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("u1")
        .to_string();
    let scope = scope(&user, "POST", "/objects");
    once(&shop.pool, &scope, &key, hash_of(&body), async || {
        shop.runs.fetch_add(1, Ordering::SeqCst);
        if body == "refuse" {
            return Problem::new(StatusCode::CONFLICT, "file.exists").into_response();
        }
        let id = shop
            .pool
            .write(|tx| {
                tx.execute("INSERT INTO demo_object DEFAULT VALUES", [])?;
                Ok(tx.last_insert_rowid())
            })
            .await
            .expect("insert");
        (
            StatusCode::CREATED,
            [
                (header::LOCATION, format!("/objects/{id}")),
                (header::ETAG, etag(1)),
            ],
            Json(json!({ "id": id })),
        )
            .into_response()
    })
    .await
}

async fn broken(State(shop): State<Shop>) -> Response {
    once(&shop.pool, "u1\nPOST\n/broken", "k", [0; 32], async || {
        Response::new(Body::new(Unreadable))
    })
    .await
}

struct Unreadable;

impl HttpBody for Unreadable {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, io::Error>>> {
        Poll::Ready(Some(Err(io::Error::other("cut"))))
    }
}

async fn shop() -> (TempDir, Shop, Router) {
    let dir = TempDir::new().expect("dir");
    let pool = xd_store_kit::open(&dir.path().join("xd.db"))
        .await
        .expect("open");
    let shop = Shop {
        pool,
        runs: Arc::new(AtomicUsize::new(0)),
    };
    shop.sql("CREATE TABLE demo_object(id INTEGER PRIMARY KEY)")
        .await;
    let router = Router::new()
        .route("/objects", post(create))
        .route("/broken", post(broken))
        .with_state(shop.clone());
    (dir, shop, router)
}

async fn post_object(router: &Router, key: &str, body: &str) -> Answer {
    send(
        router,
        "POST",
        "/objects",
        &[("idempotency-key", key)],
        body,
    )
    .await
}

#[tokio::test]
async fn test_same_key_and_body_twice_gives_one_object_and_equal_answers_ac2() {
    let (_dir, shop, router) = shop().await;
    let first = post_object(&router, "k1", "{\"a\":1}").await;
    let second = post_object(&router, "k1", "{\"a\":1}").await;
    assert_eq!(first.0, StatusCode::CREATED);
    assert_eq!(second.0, StatusCode::CREATED);
    assert_eq!(first.2, second.2);
    assert_eq!(
        header_of(&first, "location"),
        header_of(&second, "location")
    );
    assert_eq!(header_of(&second, "etag"), "\"1\"");
    assert_eq!(header_of(&second, "content-type"), "application/json");
    assert_eq!(shop.objects().await, 1);
    assert_eq!(shop.runs.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn test_same_key_with_another_body_answers_422_idempotency_mismatch_ac2() {
    let (_dir, shop, router) = shop().await;
    post_object(&router, "k1", "{\"a\":1}").await;
    let other = post_object(&router, "k1", "{\"a\":2}").await;
    assert_eq!(other.0, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        header_of(&other, "content-type"),
        "application/problem+json"
    );
    assert_eq!(json_of(&other)["code"], "idempotency.mismatch");
    assert_eq!(shop.objects().await, 1);
}

#[tokio::test]
async fn test_another_key_makes_another_object() {
    let (_dir, shop, router) = shop().await;
    let first = post_object(&router, "k1", "x").await;
    let second = post_object(&router, "k2", "x").await;
    assert_ne!(first.2, second.2);
    assert_eq!(shop.objects().await, 2);
}

#[tokio::test]
async fn test_a_key_belongs_to_the_user() {
    let (_dir, shop, router) = shop().await;
    let first = send(
        &router,
        "POST",
        "/objects",
        &[("idempotency-key", "k"), ("x-user", "a")],
        "x",
    )
    .await;
    let second = send(
        &router,
        "POST",
        "/objects",
        &[("idempotency-key", "k"), ("x-user", "b")],
        "x",
    )
    .await;
    assert_ne!(first.2, second.2);
    assert_eq!(shop.objects().await, 2);
}

#[tokio::test]
async fn test_a_failure_is_not_kept_so_the_same_key_may_try_again() {
    let (_dir, shop, router) = shop().await;
    let first = post_object(&router, "k1", "refuse").await;
    assert_eq!(first.0, StatusCode::CONFLICT);
    assert_eq!(shop.stored().await, 0);
    let second = post_object(&router, "k1", "refuse").await;
    assert_eq!(second.0, StatusCode::CONFLICT);
    assert_eq!(shop.runs.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn test_two_sends_at_the_same_time_make_one_object() {
    let (_dir, shop, router) = shop().await;
    let (first, second, third) = tokio::join!(
        post_object(&router, "k1", "x"),
        post_object(&router, "k1", "x"),
        post_object(&router, "k1", "x"),
    );
    assert_eq!(first.2, second.2);
    assert_eq!(second.2, third.2);
    assert_eq!(shop.objects().await, 1);
    assert_eq!(shop.runs.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn test_a_key_older_than_24_hours_is_forgotten() {
    let (_dir, shop, router) = shop().await;
    let first = post_object(&router, "k1", "x").await;
    shop.sql("UPDATE kit_idempotency SET at = at - 86401").await;
    let second = post_object(&router, "k1", "x").await;
    assert_ne!(first.2, second.2);
    assert_eq!(shop.objects().await, 2);
    assert_eq!(shop.stored().await, 1);
}

#[tokio::test]
async fn test_a_key_just_under_24_hours_still_answers() {
    let (_dir, shop, router) = shop().await;
    let first = post_object(&router, "k1", "x").await;
    shop.sql("UPDATE kit_idempotency SET at = at - 86000").await;
    let second = post_object(&router, "k1", "x").await;
    assert_eq!(first.2, second.2);
    assert_eq!(shop.objects().await, 1);
}

#[tokio::test]
async fn test_old_keys_of_other_requests_are_removed_too() {
    let (_dir, shop, router) = shop().await;
    post_object(&router, "old", "x").await;
    shop.sql("UPDATE kit_idempotency SET at = at - 90000").await;
    post_object(&router, "new", "y").await;
    assert_eq!(shop.stored().await, 1);
}

#[tokio::test]
async fn test_the_table_has_the_columns_of_the_ticket() {
    let (_dir, shop, router) = shop().await;
    post_object(&router, "k1", "x").await;
    let columns: Vec<String> = shop
        .pool
        .read(|c| {
            let mut statement =
                c.prepare("SELECT name FROM pragma_table_info('kit_idempotency')")?;
            let rows = statement.query_map([], |r| r.get::<_, String>(0))?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
        .await
        .expect("columns");
    assert_eq!(
        columns,
        [
            "scope",
            "key",
            "body_hash",
            "status",
            "headers",
            "body",
            "at"
        ]
    );
}

#[tokio::test]
async fn test_a_kept_answer_that_cannot_be_read_back_is_a_store_failure() {
    let ok = "zeroblob(32), 201, '[]', x''";
    let corrupt = [
        "zeroblob(32), 99999, '[]', x''".to_string(),
        "zeroblob(32), 201, 'not json', x''".to_string(),
        "zeroblob(32), 201, '[[\"bad name\",\"v\"]]', x''".to_string(),
        "zeroblob(32), 201, '[[\"x\",\"a\\nb\"]]', x''".to_string(),
        ok.replacen("zeroblob(32)", "NULL", 1),
        ok.replacen("201", "NULL", 1),
        ok.replacen("'[]'", "NULL", 1),
        ok.replacen("x''", "NULL", 1),
    ];
    for row in corrupt {
        let (_dir, shop, _router) = shop().await;
        shop.sql(
            "CREATE TABLE kit_idempotency(scope TEXT, key TEXT, body_hash BLOB, status INTEGER, \
             headers TEXT, body BLOB, at INTEGER, PRIMARY KEY(scope, key))",
        )
        .await;
        let insert = format!("INSERT INTO kit_idempotency VALUES('s', 'k', {row}, 4000000000)");
        shop.pool
            .write(move |tx| Ok(tx.execute_batch(&insert)?))
            .await
            .expect("insert");
        let response = once(&shop.pool, "s", "k", [0; 32], async || {
            StatusCode::OK.into_response()
        })
        .await;
        assert_eq!(
            response.status(),
            StatusCode::INTERNAL_SERVER_ERROR,
            "{row}"
        );
        let body = response
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes();
        let body: Value = serde_json::from_slice(&body).expect("json");
        assert_eq!(body["code"], "store.failed", "{row}");
    }
}

#[tokio::test]
async fn test_a_table_that_cannot_be_read_stops_the_request_before_it_runs() {
    let (_dir, shop, router) = shop().await;
    shop.sql("CREATE TABLE kit_idempotency(x)").await;
    let answer = post_object(&router, "k1", "x").await;
    assert_eq!(answer.0, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(json_of(&answer)["code"], "store.failed");
    assert_eq!(shop.runs.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn test_old_answers_that_cannot_be_removed_stop_the_request_before_it_runs() {
    let (_dir, shop, router) = shop().await;
    shop.sql(
        "CREATE TABLE kit_idempotency(scope TEXT, key TEXT, body_hash BLOB, status INTEGER, \
         headers TEXT, body BLOB, at INTEGER, PRIMARY KEY(scope, key)); \
         INSERT INTO kit_idempotency VALUES('s', 'old', NULL, 201, '[]', x'', 1); \
         CREATE TRIGGER keep BEFORE DELETE ON kit_idempotency \
         BEGIN SELECT RAISE(ABORT, 'kept'); END",
    )
    .await;
    let answer = post_object(&router, "k1", "x").await;
    assert_eq!(answer.0, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(json_of(&answer)["code"], "store.failed");
    assert_eq!(shop.runs.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn test_a_table_that_cannot_be_written_still_gives_the_real_answer() {
    let (_dir, shop, router) = shop().await;
    shop.sql(
        "CREATE TABLE kit_idempotency(scope TEXT, key TEXT, body_hash BLOB, status INTEGER, \
         headers TEXT, body BLOB, at INTEGER CHECK(at < 0), PRIMARY KEY(scope, key))",
    )
    .await;
    let answer = post_object(&router, "k1", "x").await;
    assert_eq!(answer.0, StatusCode::CREATED);
    assert_eq!(shop.objects().await, 1);
}

#[tokio::test]
async fn test_an_answer_whose_body_breaks_is_a_failure_and_is_not_kept() {
    let (_dir, shop, router) = shop().await;
    let answer = send(&router, "POST", "/broken", &[], "").await;
    assert_eq!(answer.0, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(json_of(&answer)["code"], "internal.failed");
    assert_eq!(shop.stored().await, 0);
}

#[test]
fn test_scope_joins_user_method_and_path() {
    assert_eq!(scope("u1", "POST", "/objects"), "u1\nPOST\n/objects");
    assert_ne!(scope("u1", "POST", "/a"), scope("u1", "PUT", "/a"));
    assert_ne!(scope("u1", "POST", "/a"), scope("u2", "POST", "/a"));
}

// ---------------------------------------------------------------- Page

#[test]
fn test_limit_is_100_by_default_and_at_most_500() {
    assert_eq!(DEFAULT_LIMIT, 100);
    assert_eq!(MAX_LIMIT, 500);
    assert_eq!(limit(None), 100);
    assert_eq!(limit(Some(7)), 7);
    assert_eq!(limit(Some(500)), 500);
    assert_eq!(limit(Some(501)), 500);
    assert_eq!(limit(Some(usize::MAX)), 500);
    assert_eq!(limit(Some(0)), 1);
}

#[test]
fn test_an_extra_row_gives_the_next_cursor() {
    let rows = vec![1, 2, 3];
    let page = Page::from_rows(rows, 2, |n| format!("c{n}"));
    assert_eq!(page.items, [1, 2]);
    assert_eq!(page.next.as_deref(), Some("c2"));
}

#[test]
fn test_the_last_page_has_no_next() {
    let exact = Page::from_rows(vec![1, 2], 2, |n| format!("c{n}"));
    assert_eq!(exact.items, [1, 2]);
    assert_eq!(exact.next, None);
    let empty = Page::from_rows(Vec::<u8>::new(), 2, |n| format!("c{n}"));
    assert!(empty.items.is_empty());
    assert_eq!(empty.next, None);
}

#[test]
fn test_a_page_is_items_and_next() {
    let page = Page {
        items: vec!["a"],
        next: None,
    };
    assert_eq!(
        serde_json::to_value(&page).expect("json"),
        json!({"items": ["a"], "next": null})
    );
    let page = Page {
        items: vec!["a"],
        next: Some("c".into()),
    };
    assert_eq!(
        serde_json::to_value(&page).expect("json"),
        json!({"items": ["a"], "next": "c"})
    );
}

#[test]
fn every_error_of_the_core_is_a_problem_with_its_code_and_values() {
    use xd_core::control::ControlError;
    let cases = [
        (ControlError::NotFound, 404, "download.missing"),
        (ControlError::NotResumable, 409, "download.not_resumable"),
        (ControlError::Conflict { current: 7 }, 412, "revision.old"),
        (
            ControlError::Denied { code: "x.y".into() },
            403,
            "gate.denied",
        ),
    ];
    for (error, status, code) in cases {
        let made = Problem::from(error);
        assert_eq!((made.status.as_u16(), made.code.as_ref()), (status, code));
    }
    assert_eq!(
        Problem::from(ControlError::Conflict { current: 7 }).values["current"],
        "7"
    );
    let denied = Problem::from(ControlError::Denied { code: "x.y".into() });
    assert_eq!(denied.values["code"], "x.y");
    assert!(Problem::from(ControlError::NotFound).values.is_empty());
}
