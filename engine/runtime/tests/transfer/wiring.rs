//! Wiring of add-paused, download-again (`on_duplicate: replace`), `publish_with` rules, and
//! normalised duplicate detection in `POST /probes` into the running engine (XDWL-516).
use std::sync::atomic::Ordering;
use std::time::Duration;

use serde_json::{Value, json};
use xd_test_kit::{Act, FakeServer};

use crate::rig::{Ending, Engine, Plan, Script, Setup, content, content_with};

const LINK: &str = "fake://host/a.bin";

#[tokio::test]
async fn ac2_ignore_range_uses_one_transfer_request_disables_resume_and_logs_no_ranges() {
    const SIZE: u64 = 1_000_000;
    let server = FakeServer::start(1).await;
    server.file("/a.bin", SIZE);
    server.script("/a.bin", vec![Act::IgnoreRange]);
    let url = format!("{}/a.bin", server.url);
    let script = Script::new(Plan::file(SIZE));
    let engine = Engine::with(&script, Setup::RealHttp).await;

    let id = engine.add(&url).await;
    let done = engine.until(&id, "completed").await;

    assert_eq!(done["resumable"], false);
    {
        let requests = server.requests.lock().unwrap();
        assert_eq!(
            requests.len(),
            2,
            "one probe plus exactly one transfer request"
        );
        assert_eq!(requests[0].range, Some(0..1));
        assert_eq!(requests[1].range, Some(0..SIZE));
    }
    let log = std::fs::read_to_string(engine.dir.path().join("home/logs/engine.log")).unwrap();
    assert!(log.contains("source.no_ranges"), "{log}");
    engine.end().await;
}

#[tokio::test]
async fn paused_download_stays_paused_and_sends_no_request_ac1() {
    let server = FakeServer::start(1).await;
    server.file("/a.bin", 1000);
    let url = format!("{}/a.bin", server.url);
    let script = Script::new(Plan::file(1000));
    let engine = Engine::with(&script, Setup::RealHttp).await;

    let body = json!({ "url": url, "desired_state": "paused" });
    let (status, created) = engine.call("POST", "/downloads", Some(&body)).await;
    assert_eq!(status, 201, "{created}");
    let id = created["id"].as_str().unwrap().to_owned();
    assert_eq!(created["state"], "paused");
    assert_eq!(created["desired_state"], "paused");
    assert_eq!(created["done"], 0);

    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(
        server.requests.lock().unwrap().is_empty(),
        "server must receive no request for a paused download"
    );

    let (list_status, listed) = engine.call("GET", "/downloads", None).await;
    assert_eq!(list_status, 200, "{listed}");
    assert_eq!(listed["total"], 1);
    assert_eq!(listed["items"][0]["id"], id);
    assert_eq!(listed["items"][0]["state"], "paused");
    assert_eq!(listed["items"][0]["done"], 0);

    assert_eq!(engine.wish(&id, "running").await.0, 200);
    let done = engine.until(&id, "completed").await;
    assert_eq!(done["done"], 1000);
    assert!(!server.requests.lock().unwrap().is_empty());
    engine.end().await;
}

#[tokio::test]
async fn redownload_keeps_old_file_when_server_fails_ac2() {
    let script = Script::new(Plan::file(1000));
    let engine = Engine::start(&script).await;
    let first = engine.add(LINK).await;
    engine.until(&first, "completed").await;
    assert_eq!(engine.saved("a.bin"), content(1000));

    script.change(|plan| {
        plan.salt = 1;
        plan.after = Some((200, Ending::Cut));
    });
    let again_body = json!({ "url": LINK, "on_duplicate": "replace" });
    let (status, second) = engine.call("POST", "/downloads", Some(&again_body)).await;
    assert_eq!(status, 201, "{second}");
    let second_id = second["id"].as_str().unwrap().to_owned();
    assert_ne!(second_id, first);

    let failed = engine.until(&second_id, "failed").await;
    assert_eq!(failed["failure"]["code"], "source.interrupted");
    assert_eq!(engine.saved("a.bin"), content(1000));

    script.change(|plan| plan.after = None);
    assert_eq!(engine.wish(&second_id, "running").await.0, 200);
    engine.until(&second_id, "completed").await;
    assert_eq!(engine.saved("a.bin"), content_with(1000, 1));
    assert!(!engine.folder().join("a.bin.dang-tai").exists());
    engine.end().await;
}

#[tokio::test]
async fn redownload_replaces_old_file_only_after_completion_ac2() {
    let script = Script::new(Plan::file(1000));
    let engine = Engine::start(&script).await;
    let first = engine.add(LINK).await;
    engine.until(&first, "completed").await;
    assert_eq!(engine.saved("a.bin"), content(1000));

    script.change(|plan| {
        plan.salt = 2;
        plan.after = Some((300, Ending::Hang));
    });
    let again_body = json!({ "url": "FAKE://HOST/a.bin#v2", "on_duplicate": "replace" });
    let (status, second) = engine.call("POST", "/downloads", Some(&again_body)).await;
    assert_eq!(status, 201, "{second}");
    let second_id = second["id"].as_str().unwrap().to_owned();
    engine.sent(1300).await;
    assert_eq!(engine.saved("a.bin"), content(1000));

    assert_eq!(engine.wish(&second_id, "paused").await.0, 200);
    engine.until(&second_id, "paused").await;
    assert_eq!(engine.saved("a.bin"), content(1000));

    script.change(|plan| plan.after = None);
    assert_eq!(engine.wish(&second_id, "running").await.0, 200);
    engine.until(&second_id, "completed").await;
    assert_eq!(engine.saved("a.bin"), content_with(1000, 2));
    engine.end().await;
}

#[tokio::test]
async fn redownload_refuses_source_that_is_not_completed_ac2() {
    let script = Script::new(Plan::file(1000));
    let engine = Engine::start(&script).await;
    let body = json!({ "url": LINK, "desired_state": "paused" });
    let (status, created) = engine.call("POST", "/downloads", Some(&body)).await;
    assert_eq!(status, 201, "{created}");
    assert_eq!(script.probes.load(Ordering::SeqCst), 0);

    let replace = json!({ "url": LINK, "on_duplicate": "replace" });
    let (status, problem) = engine.call("POST", "/downloads", Some(&replace)).await;
    assert_eq!(status, 403, "{problem}");
    assert_eq!(problem["code"], "gate.denied");
    assert_eq!(problem["values"]["code"], "file.exists");

    let (_, listed) = engine.call("GET", "/downloads", None).await;
    assert_eq!(listed["total"], 1);
    engine.end().await;
}

#[tokio::test]
async fn publish_with_applies_rename_and_skip_on_existing_files_ac2() {
    let script = Script::new(Plan::file(100));
    let engine = Engine::start(&script).await;
    let first = engine.add(LINK).await;
    engine.until(&first, "completed").await;
    assert_eq!(engine.saved("a.bin"), content(100));

    script.change(|plan| plan.salt = 3);
    let rename = json!({
        "url": "fake://host/second.bin",
        "target": { "name": "a.bin" },
        "on_duplicate": "rename"
    });
    let (status, renamed) = engine.call("POST", "/downloads", Some(&rename)).await;
    assert_eq!(status, 201, "{renamed}");
    engine
        .until(renamed["id"].as_str().unwrap(), "completed")
        .await;
    assert_eq!(engine.saved("a.bin"), content(100));
    assert_eq!(engine.saved("a (2).bin"), content_with(100, 3));

    script.change(|plan| plan.salt = 4);
    let skip = json!({
        "url": "fake://host/third.bin",
        "target": { "name": "a.bin" },
        "on_duplicate": "skip"
    });
    let (status, skipped) = engine.call("POST", "/downloads", Some(&skip)).await;
    assert_eq!(status, 201, "{skipped}");
    engine
        .until(skipped["id"].as_str().unwrap(), "completed")
        .await;
    assert_eq!(engine.saved("a.bin"), content(100));

    std::fs::write(engine.folder().join("external.bin"), b"from outside").unwrap();
    script.change(|plan| plan.salt = 5);
    let replace_external = json!({
        "url": "fake://host/fourth.bin",
        "target": { "name": "external.bin" },
        "on_duplicate": "replace"
    });
    let (status, replaced) = engine
        .call("POST", "/downloads", Some(&replace_external))
        .await;
    assert_eq!(status, 201, "{replaced}");
    engine
        .until(replaced["id"].as_str().unwrap(), "completed")
        .await;
    assert_eq!(engine.saved("external.bin"), content_with(100, 5));
    engine.end().await;
}

#[tokio::test]
async fn probe_fills_duplicate_of_for_normalised_link_ac3() {
    let script = Script::new(Plan::file(1000));
    let engine = Engine::with(&script, Setup::FakeHttp).await;

    let body = json!({ "url": "http://A.example:80/x", "desired_state": "paused" });
    let (status, created) = engine.call("POST", "/downloads", Some(&body)).await;
    assert_eq!(status, 201, "{created}");
    let id = created["id"].as_str().unwrap().to_owned();

    let (status, probed) = engine
        .call(
            "POST",
            "/probes",
            Some(&json!({ "url": "http://a.example/x" })),
        )
        .await;
    assert_eq!(status, 200, "{probed}");
    assert_eq!(probed["duplicate_of"], id);

    let (status, with_fragment) = engine
        .call(
            "POST",
            "/probes",
            Some(&json!({ "url": "HTTP://a.example:80/x#part" })),
        )
        .await;
    assert_eq!(status, 200, "{with_fragment}");
    assert_eq!(with_fragment["duplicate_of"], id);

    let (status, other) = engine
        .call(
            "POST",
            "/probes",
            Some(&json!({ "url": "http://a.example/other" })),
        )
        .await;
    assert_eq!(status, 200, "{other}");
    assert_eq!(other["duplicate_of"], Value::Null);

    let dir = engine.end().await;
    let restarted = Engine::start_in(dir, &script, Setup::FakeHttp).await;
    let (status, after_restart) = restarted
        .call(
            "POST",
            "/probes",
            Some(&json!({ "url": "http://a.example/x" })),
        )
        .await;
    assert_eq!(status, 200, "{after_restart}");
    assert_eq!(after_restart["duplicate_of"], id);
    restarted.end().await;
}
