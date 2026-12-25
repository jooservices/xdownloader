//! The error report: what it holds and what never gets in.
#[path = "common/known.rs"]
mod known;

use std::path::Path;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;
use xd_api_kit::{ApiState, assemble_guarded, compare, document};
use xd_core::control::Events;
use xd_insight::app::report::{Build, HiddenEvent, allowed, build};
use xd_insight::http::report::routes;
use xd_insight::store::log::note_at;
use xd_store_kit::Pool;

const NOW: i64 = 100 * 3_600_000;
const HOUR: i64 = 3_600_000;

struct Machine(&'static str, &'static str);

impl Build for Machine {
    fn engine(&self) -> String {
        self.0.to_string()
    }
    fn web(&self) -> String {
        "0.2.0".to_string()
    }
    fn system(&self) -> String {
        self.1.to_string()
    }
    fn arch(&self) -> String {
        "x86_64".to_string()
    }
    fn modules(&self) -> Vec<(String, String)> {
        vec![
            ("library".to_string(), "0.1.0".to_string()),
            ("Secret Plugin".to_string(), "https://HOST/x".to_string()),
        ]
    }
    fn now(&self) -> i64 {
        NOW
    }
}

fn machine() -> Machine {
    Machine("1.4.2", "linux")
}

async fn pool() -> (TempDir, Pool) {
    let dir = TempDir::new().expect("temp dir");
    let pool = xd_store_kit::open(&dir.path().join("xd.db"))
        .await
        .expect("open");
    xd_insight::prepare(&pool).await.expect("prepare");
    (dir, pool)
}

fn text(value: &str) -> [(&'static str, String); 1] {
    [("detail", value.to_string())]
}

#[tokio::test]
async fn no_marker_of_private_data_is_in_the_report() {
    let (_dir, pool) = pool().await;
    let markers = [
        "https://LINK/path?x=1",
        "HOST.example.com",
        "Cookie: COOKIE=1",
        "FILE.mkv",
        "USER",
        "/home/USER/FOLDER",
    ];
    for marker in markers {
        let values = [
            ("detail", marker.to_string()),
            (marker, "7".to_string()),
            ("count", "3".to_string()),
        ];
        note_at(&pool, "mine", "tls.invalid", &values, NOW - 1_000)
            .await
            .expect("note");
        note_at(&pool, "mine", marker, &[], NOW - 500)
            .await
            .expect("note");
    }
    let report = build(&pool, &machine(), 1).await.expect("report");
    let all = format!("{report:?}\n{}", report.text());
    for word in [
        "LINK", "HOST", "COOKIE", "FILE", "USER", "FOLDER", "Secret", "http",
    ] {
        assert!(!all.contains(word), "{word} in {all}");
    }
    assert_eq!(report.events.len(), 6);
    assert_eq!(report.events[0].values["count"], "3");
    assert!(report.events[0].values.len() == 1);
}

#[tokio::test]
async fn a_failed_download_shows_its_code_time_versions_and_system() {
    let (_dir, pool) = pool().await;
    let values = [
        ("status", "526".to_string()),
        ("reason", "tls.invalid".to_string()),
    ];
    note_at(&pool, "mine", "tls.invalid", &values, NOW - 2 * HOUR)
        .await
        .expect("note");
    let report = build(&pool, &machine(), 3).await.expect("report");
    assert_eq!(
        (report.engine.as_str(), report.web.as_str()),
        ("1.4.2", "0.2.0")
    );
    assert_eq!(
        (report.system.as_str(), report.arch.as_str()),
        ("linux", "x86_64")
    );
    assert_eq!(
        report.modules,
        [
            ("library".to_string(), "0.1.0".to_string()),
            ("unknown".to_string(), "unknown".to_string())
        ]
    );
    let event = HiddenEvent {
        at: NOW - 2 * HOUR,
        code: "tls.invalid".to_string(),
        values: values
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect(),
    };
    assert_eq!(report.events, [event]);
    assert_eq!(
        report.text(),
        "engine 1.4.2\nweb 0.2.0\nsystem linux\narch x86_64\nmodule library 0.1.0\n\
         module unknown unknown\n1970-01-05T02:00:00Z tls.invalid reason=tls.invalid status=526\n"
    );
}

#[tokio::test]
async fn only_the_hours_asked_for_are_reported() {
    let (_dir, pool) = pool().await;
    note_at(&pool, "a", "disk.full", &[], NOW - 2 * HOUR)
        .await
        .expect("note");
    note_at(&pool, "b", "disk.full", &[], NOW - 30 * 60_000)
        .await
        .expect("note");
    assert_eq!(
        build(&pool, &machine(), 1).await.expect("one").events.len(),
        1
    );
    assert_eq!(
        build(&pool, &machine(), 6).await.expect("six").events.len(),
        2
    );
    assert_eq!(
        build(&pool, &machine(), 99)
            .await
            .expect("most")
            .events
            .len(),
        2
    );
    assert_eq!(
        build(&pool, &machine(), 0)
            .await
            .expect("least")
            .events
            .len(),
        1
    );
}

#[tokio::test]
async fn a_report_holds_the_newest_events_oldest_first() {
    let (_dir, pool) = pool().await;
    for n in 0..205 {
        note_at(
            &pool,
            "a",
            "disk.full",
            &[("n", n.to_string())],
            NOW - 1_000 + n,
        )
        .await
        .expect("note");
    }
    let report = build(&pool, &machine(), 1).await.expect("report");
    assert_eq!(report.events.len(), 200);
    assert_eq!(report.events[0].values["n"], "5");
    assert_eq!(report.events[199].values["n"], "204");
}

fn pass(name: &str, value: &str) -> Option<String> {
    allowed("tls.invalid", name, value)
}

#[test]
fn only_numbers_codes_versions_and_times_pass() {
    let kinds = [
        "0",
        "-12",
        "526",
        "1.2",
        "1.2.3",
        "1.2.3.4",
        "2026-01-02T03:04:05Z",
        "2026-01-02T03:04:05.5Z",
        "disk.full",
    ];
    for value in kinds {
        assert_eq!(pass("v", value).as_deref(), Some(value), "{value}");
    }
}

#[test]
fn everything_else_is_refused() {
    let long_number = "9".repeat(23);
    let others = [
        "",
        "-",
        "abc",
        "1.",
        ".1",
        "1.2.3.4.5",
        "1.a",
        &long_number,
        "http://a.test",
        "movie.mkv",
        "example.com",
        "2026-13-02T03:04:05Z",
        "2026-01-02T03:04:05+01:00",
        "2026-01-02 03:04:05Z",
        "2026-01-02T03:04:05ZZZZZZZZZZZZZZZZZZZZZZZZZZZZZ",
        "Disk.full",
        "c:\\x",
    ];
    for value in others {
        assert_eq!(pass("v", value), None, "{value}");
    }
}

#[test]
fn names_and_codes_of_events_must_be_known_and_plain() {
    let long_name = "a".repeat(33);
    for name in ["", "Name", "1a", "a-b", &long_name] {
        assert_eq!(pass(name, "1"), None, "{name}");
    }
    assert_eq!(allowed("not.a_code", "v", "1"), None);
    assert_eq!(allowed("TLS.invalid", "v", "1"), None);
}

async fn router() -> (TempDir, Router, Pool) {
    let (dir, pool) = pool().await;
    let (sender, _) = tokio::sync::broadcast::channel(4);
    let state = ApiState {
        downloads: Arc::new(known::Known),
        pool: pool.clone(),
        events: Events(sender),
    };
    let facts = Arc::new(machine());
    let (router, _) = assemble_guarded(vec![routes(facts)], state);
    (dir, router, pool)
}

async fn post(router: &Router, body: &str) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/error-reports")
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .expect("request");
    let response = router.clone().oneshot(request).await.expect("response");
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn the_route_answers_with_the_text() {
    let (_dir, router, pool) = router().await;
    note_at(
        &pool,
        "mine",
        "tls.invalid",
        &text("https://LINK/x"),
        NOW - 1_000,
    )
    .await
    .expect("note");
    let (status, json) = post(&router, r#"{"hours": 24}"#).await;
    assert_eq!(status, StatusCode::CREATED);
    let report = json["text"].as_str().expect("text");
    assert!(report.starts_with("engine 1.4.2\nweb 0.2.0\n"), "{report}");
    assert!(!report.contains("LINK"));
}

#[tokio::test]
async fn hours_outside_one_to_twenty_four_are_refused() {
    let (_dir, router, _pool) = router().await;
    for body in [
        r#"{"hours": 0}"#,
        r#"{"hours": 25}"#,
        r#"{"hours": -1}"#,
        r#"{"hours": "6"}"#,
        r#"{}"#,
        r#"{"hours": 1, "more": 1}"#,
        "{",
    ] {
        let (status, json) = post(&router, body).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert_eq!(json["code"], "report.hours");
        assert_eq!(json["values"], json!({"least": "1", "most": "24"}));
    }
    for body in [r#"{"hours": 1}"#, r#"{"hours": 6}"#, r#"{"hours": 24}"#] {
        assert_eq!(post(&router, body).await.0, StatusCode::CREATED, "{body}");
    }
}

#[tokio::test]
async fn a_store_that_fails_answers_with_its_code() {
    let (_dir, router, pool) = router().await;
    pool.write(|tx| {
        tx.execute("DROP TABLE insight_log", [])?;
        Ok(())
    })
    .await
    .expect("drop");
    let (status, json) = post(&router, r#"{"hours": 1}"#).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(json["code"], "store.failed");
}

#[test]
fn a_member_needs_the_role_and_the_code_matches_the_api_file() {
    let guarded = routes(Arc::new(machine()));
    let needs: Vec<_> = guarded.needs.iter().collect();
    assert_eq!(
        needs,
        [(&(Method::POST, "/error-reports"), &xd_api_kit::Role::Member)]
    );
    let code = serde_json::to_value(document(vec![guarded.routes])).expect("document");
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../api/openapi.yaml");
    let approved: Value =
        serde_yaml_ng::from_str(&std::fs::read_to_string(file).expect("file")).expect("yaml");
    assert_eq!(compare(&code, &approved), Vec::<String>::new());
}
