//! Insight routes mounted on the real engine and download state-change logs.
use serde_json::{Value, json};

use crate::rig::{Ending, Engine, Plan, Script};

const LINK: &str = "fake://host/a.bin";

fn codes(body: &Value) -> Vec<&str> {
    body["items"]
        .as_array()
        .expect("items array")
        .iter()
        .map(|item| item["code"].as_str().expect("entry code"))
        .collect()
}

// AC1
#[tokio::test]
async fn completed_download_records_added_started_and_completed_ac1() {
    let script = Script::new(Plan::file(1000));
    let engine = Engine::start(&script).await;
    let id = engine.add(LINK).await;
    engine.until(&id, "completed").await;

    let (status, log) = engine
        .call("GET", &format!("/downloads/{id}/log"), None)
        .await;
    assert_eq!(status, 200, "{log}");
    assert_eq!(log["next"], Value::Null);
    assert_eq!(codes(&log), ["added", "started", "completed"]);
    for item in log["items"].as_array().unwrap() {
        assert_eq!(item["count"], 1);
        assert!(item["at"].as_str().is_some_and(|at| at.ends_with('Z')));
    }
    engine.end().await;
}

// AC1
#[tokio::test]
async fn paused_and_resumed_download_records_state_changes_ac1() {
    let script = Script::new(Plan::file(1000));
    script.change(|plan| plan.after = Some((300, Ending::Hang)));
    let (engine, id) = Engine::paused_at(&script, 300).await;

    let (status, paused) = engine
        .call("GET", &format!("/downloads/{id}/log"), None)
        .await;
    assert_eq!(status, 200, "{paused}");
    assert_eq!(codes(&paused), ["added", "started", "paused"]);

    script.change(|plan| plan.after = None);
    assert_eq!(engine.wish(&id, "running").await.0, 200);
    engine.until(&id, "completed").await;

    let (status, done) = engine
        .call("GET", &format!("/downloads/{id}/log"), None)
        .await;
    assert_eq!(status, 200, "{done}");
    assert_eq!(
        codes(&done),
        ["added", "started", "paused", "started", "completed"]
    );
    engine.end().await;
}

// AC1 and AC2
#[tokio::test]
async fn failed_download_records_failure_and_report_includes_it_ac1_ac2() {
    let script = Script::new(Plan::file(1000));
    script.change(|plan| plan.after = Some((200, Ending::Cut)));
    let engine = Engine::start(&script).await;
    let id = engine.add(LINK).await;
    engine.until(&id, "failed").await;

    let (status, log) = engine
        .call("GET", &format!("/downloads/{id}/log"), None)
        .await;
    assert_eq!(status, 200, "{log}");
    assert_eq!(
        codes(&log),
        ["added", "started", "source.interrupted", "failed"]
    );

    let (status, report) = engine
        .call("POST", "/error-reports", Some(&json!({"hours": 1})))
        .await;
    assert_eq!(status, 201, "{report}");
    let text = report["text"].as_str().expect("report text");
    assert!(text.contains("source.interrupted"), "{text}");
    assert!(!text.contains("a.bin"), "{text}");
    engine.end().await;
}

// AC2
#[tokio::test]
async fn report_and_gain_routes_answer_as_openapi_says_ac2() {
    let script = Script::new(Plan::file(1000));
    let engine = Engine::start(&script).await;
    let id = engine.add(LINK).await;
    engine.until(&id, "completed").await;

    let (status, report) = engine
        .call("POST", "/error-reports", Some(&json!({"hours": 1})))
        .await;
    assert_eq!(status, 201, "{report}");
    let text = report["text"].as_str().expect("report text");
    let expected_head = format!(
        "engine {}\nweb unknown\nsystem {}\narch {}\nmodule fake {}\n",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        env!("CARGO_PKG_VERSION"),
    );
    assert!(text.starts_with(&expected_head), "{text}");

    let (bad_status, bad) = engine
        .call("POST", "/error-reports", Some(&json!({"hours": 0})))
        .await;
    assert_eq!(bad_status, 422, "{bad}");
    assert_eq!(bad["code"], "report.hours");

    let (gain_status, gain) = engine
        .call("GET", &format!("/downloads/{id}/gain"), None)
        .await;
    assert_eq!(gain_status, 404, "{gain}");
    assert_eq!(gain["code"], "gain.one_lane");

    let (missing_gain_status, missing_gain) =
        engine.call("GET", "/downloads/dl_missing/gain", None).await;
    assert_eq!(missing_gain_status, 404, "{missing_gain}");
    assert_eq!(missing_gain["code"], "download.missing");

    let (missing_log_status, missing_log) =
        engine.call("GET", "/downloads/dl_missing/log", None).await;
    assert_eq!(missing_log_status, 404, "{missing_log}");
    assert_eq!(missing_log["code"], "download.missing");

    engine.end().await;
}
