//! Capture routes mounted on the real engine: valid captures finish and invalid ones return 422.
use serde_json::{Value, json};

use crate::rig::{Engine, Plan, Script, content};

const LINK: &str = "fake://host/a.bin";

fn valid_capture(link: &str) -> Value {
    json!({
        "link": link,
        "method": "GET",
        "page": "https://example.test/page",
        "headers": [],
        "private": false
    })
}

// AC1
#[tokio::test]
async fn valid_capture_is_queued_listed_and_finishes_ac1() {
    let script = Script::new(Plan::file(1000));
    let engine = Engine::start(&script).await;

    let (status, capture) = engine
        .call("POST", "/captures", Some(&valid_capture(LINK)))
        .await;
    assert_eq!(status, 201, "{capture}");
    let capture_id = capture["id"].as_str().expect("capture id");
    assert!(capture_id.starts_with("cap_"), "{capture}");
    let download_id = capture["download_id"].as_str().expect("download id");
    assert!(download_id.starts_with("dl_"), "{capture}");
    assert_eq!(capture["state"], "waiting");

    let (list_status, listed) = engine.call("GET", "/downloads", None).await;
    assert_eq!(list_status, 200, "{listed}");
    assert_eq!(listed["total"], 1, "{listed}");
    assert_eq!(listed["items"][0]["id"], download_id, "{listed}");

    let done = engine.until(download_id, "completed").await;
    assert_eq!(done["done"].as_u64(), Some(1000));
    assert_eq!(engine.saved("a.bin"), content(1000));

    let (read_status, confirmed) = engine
        .call("GET", &format!("/captures/{capture_id}"), None)
        .await;
    assert_eq!(read_status, 200, "{confirmed}");
    assert_eq!(confirmed["state"], "receiving");

    let (drop_status, dropped) = engine
        .call("DELETE", &format!("/captures/{capture_id}"), None)
        .await;
    assert_eq!(drop_status, 409, "{dropped}");
    assert_eq!(dropped["code"], "capture.confirmed");

    let (missing_status, missing) = engine.call("DELETE", "/captures/cap_missing", None).await;
    assert_eq!(missing_status, 404, "{missing}");
    assert_eq!(missing["code"], "capture.missing");

    engine.end().await;
}

// AC2
#[tokio::test]
async fn capture_without_link_answers_link_invalid_ac2() {
    let script = Script::new(Plan::file(1000));
    let engine = Engine::start(&script).await;

    let empty_link = valid_capture("");
    let (status, problem) = engine.call("POST", "/captures", Some(&empty_link)).await;
    assert_eq!(status, 422, "{problem}");
    assert_eq!(problem["code"], "link.invalid");

    let missing_link = json!({
        "method": "GET",
        "page": "https://example.test/page",
        "headers": [],
        "private": false
    });
    let (status, problem) = engine.call("POST", "/captures", Some(&missing_link)).await;
    assert_eq!(status, 422, "{problem}");
    assert_eq!(problem["code"], "link.invalid");

    let (list_status, listed) = engine.call("GET", "/downloads", None).await;
    assert_eq!(list_status, 200, "{listed}");
    assert_eq!(listed["total"], 0, "{listed}");

    engine.end().await;
}
