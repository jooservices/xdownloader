//! Pause-all, resume-all and stop-queue-after wired into the running engine (XDWL-527).
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::watch;

use crate::rig::{Ending, Engine, Plan, Script};

/// A slow fake source that sends a little and then waits, so downloads stay running until paused.
fn slow_script() -> Arc<Script> {
    let mut plan = Plan::file(1000);
    plan.after = Some((10, Ending::Hang));
    Script::new(plan)
}

/// A fake source that sends a little, waits until `gate` becomes `true`, and then finishes.
fn gated_script() -> (Arc<Script>, watch::Sender<bool>) {
    let (tx, rx) = watch::channel(false);
    let mut plan = Plan::file(1000);
    plan.after = Some((10, Ending::Wait(rx)));
    (Script::new(plan), tx)
}

async fn make_queue(
    engine: &Engine,
    name: &str,
    files_at_once: u32,
    paused: bool,
) -> (String, u64) {
    let body = json!({
        "name": name,
        "files_at_once": files_at_once,
        "per_site": null,
        "bytes_per_sec": null,
        "paused": paused,
    });
    let (status, made) = engine.call("POST", "/queues", Some(&body)).await;
    assert_eq!(status, 201, "{made}");
    (
        made["id"].as_str().unwrap().to_owned(),
        made["revision"].as_u64().unwrap(),
    )
}

async fn queue_row(engine: &Engine, id: &str) -> Value {
    let (status, list) = engine.call("GET", "/queues", None).await;
    assert_eq!(status, 200, "{list}");
    list.as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == id)
        .cloned()
        .expect("queue exists")
}

async fn patch_queue(engine: &Engine, id: &str, body: &Value) -> Value {
    let revision = queue_row(engine, id).await["revision"].as_u64().unwrap();
    let tag = format!("If-Match: \"{revision}\"\r\n");
    let (status, changed) = engine
        .call_with("PATCH", &format!("/queues/{id}"), Some(body), &tag)
        .await;
    assert_eq!(status, 200, "{changed}");
    changed
}

async fn patch_download(engine: &Engine, id: &str, body: &Value) -> (u16, Value) {
    let revision = engine.item(id).await["revision"].as_u64().unwrap();
    let tag = format!("If-Match: \"{revision}\"\r\n");
    engine
        .call_with("PATCH", &format!("/downloads/{id}"), Some(body), &tag)
        .await
}

async fn wait_running(engine: &Engine, ids: &[String]) {
    for id in ids {
        engine.until(id, "running").await;
    }
}

// AC1
#[tokio::test]
async fn pause_all_pauses_three_running_downloads_with_one_result_each_ac1() {
    let engine = Engine::start(&slow_script()).await;
    let ids = vec![
        engine.add("fake://host/one.bin").await,
        engine.add("fake://host/two.bin").await,
        engine.add("fake://host/three.bin").await,
    ];
    wait_running(&engine, &ids).await;

    let body = json!({ "action": "pause", "filter": "" });
    let (status, op) = engine.call("POST", "/operations", Some(&body)).await;
    assert_eq!(status, 202, "{op}");
    assert_eq!(op["state"], "done");
    assert_eq!(op["total"], 3);
    let results = op["results"].as_array().expect("results");
    assert_eq!(results.len(), 3);
    let seen: BTreeSet<String> = results
        .iter()
        .map(|row| {
            assert_eq!(row["ok"], true, "{row}");
            assert!(row["problem"].is_null(), "{row}");
            row["id"].as_str().unwrap().to_owned()
        })
        .collect();
    let expected: BTreeSet<String> = ids.iter().cloned().collect();
    assert_eq!(seen, expected);

    for id in &ids {
        let item = engine.until(id, "paused").await;
        assert_eq!(item["desired_state"], "paused");
    }

    // Resume-all starts all three again.
    let resume = json!({ "action": "resume", "filter": "" });
    let (status, resumed) = engine.call("POST", "/operations", Some(&resume)).await;
    assert_eq!(status, 202, "{resumed}");
    assert_eq!(resumed["total"], 3);
    assert!(
        resumed["results"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["ok"] == true)
    );
    wait_running(&engine, &ids).await;
    engine.end().await;
}

// AC1
#[tokio::test]
async fn resume_all_leaves_urgent_paused_alone_and_pause_all_clears_paused_by_ac1() {
    let engine = Engine::start(&slow_script()).await;
    let (queue, _) = make_queue(&engine, "Urgent", 1, false).await;

    let add_in = |link: &str, desired: &str| {
        json!({
            "url": link,
            "desired_state": desired,
            "plan": { "queue": queue }
        })
    };
    let (_, first_item) = engine
        .call(
            "POST",
            "/downloads",
            Some(&add_in("fake://host/1.bin", "running")),
        )
        .await;
    let first = first_item["id"].as_str().unwrap().to_owned();
    let (_, urgent_item) = engine
        .call(
            "POST",
            "/downloads",
            Some(&add_in("fake://host/2.bin", "running")),
        )
        .await;
    let urgent = urgent_item["id"].as_str().unwrap().to_owned();
    let (_, manual_item) = engine
        .call(
            "POST",
            "/downloads",
            Some(&add_in("fake://host/3.bin", "paused")),
        )
        .await;
    let manual = manual_item["id"].as_str().unwrap().to_owned();

    engine.until(&first, "running").await;
    assert_eq!(engine.item(&urgent).await["state"], "queued");
    assert_eq!(engine.item(&manual).await["state"], "paused");

    let (status, _) = patch_download(&engine, &urgent, &json!({ "urgent": true })).await;
    assert_eq!(status, 200);
    engine.until(&urgent, "running").await;
    let paused = engine.until(&first, "paused").await;
    assert_eq!(paused["paused_by"], urgent.as_str());

    // Resume-all must leave `first` alone because it was paused by `urgent`, while waking `manual`.
    let (status, op) = engine
        .call(
            "POST",
            "/operations",
            Some(&json!({ "action": "resume", "filter": "" })),
        )
        .await;
    assert_eq!(status, 202, "{op}");
    assert_eq!(op["total"], 3);
    assert_eq!(engine.item(&first).await["state"], "paused");
    assert_eq!(engine.item(&first).await["paused_by"], urgent.as_str());
    assert_eq!(
        engine.until(&manual, "queued").await["desired_state"],
        "running"
    );

    // Pause-all pauses everything and clears `paused_by`, making `first` user-paused.
    assert_eq!(engine.wish(&manual, "paused").await.0, 200);
    engine.until(&manual, "paused").await;
    let (status, paused_all) = engine
        .call(
            "POST",
            "/operations",
            Some(&json!({ "action": "pause", "filter": "" })),
        )
        .await;
    assert_eq!(status, 202, "{paused_all}");
    engine.until(&urgent, "paused").await;
    assert_eq!(engine.item(&first).await["paused_by"], Value::Null);
    assert_eq!(engine.item(&manual).await["paused_by"], Value::Null);

    // Removing the urgent download never wakes downloads the user paused.
    let rev = engine.item(&urgent).await["revision"].as_u64().unwrap();
    let tag = format!("If-Match: \"{rev}\"\r\n");
    let (status, _) = engine
        .call_with("DELETE", &format!("/downloads/{urgent}"), None, &tag)
        .await;
    assert_eq!(status, 204);
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(engine.item(&first).await["state"], "paused");
    assert_eq!(engine.item(&manual).await["state"], "paused");
    engine.end().await;
}

// AC2
#[tokio::test]
async fn stop_queue_after_on_running_file_pauses_queue_and_keeps_next_queued_ac2() {
    let (script, release) = gated_script();
    let engine = Engine::start(&script).await;
    let (queue, _) = make_queue(&engine, "Night", 1, false).await;
    let (other, _) = make_queue(&engine, "Other", 1, false).await;

    let add_to = |q: &str, link: &str, desired: &str| {
        json!({
            "url": link,
            "desired_state": desired,
            "plan": { "queue": q },
        })
    };
    let (_, first_item) = engine
        .call(
            "POST",
            "/downloads",
            Some(&add_to(&queue, "fake://host/1.bin", "running")),
        )
        .await;
    let first = first_item["id"].as_str().unwrap().to_owned();
    let (_, second_item) = engine
        .call(
            "POST",
            "/downloads",
            Some(&add_to(&queue, "fake://host/2.bin", "running")),
        )
        .await;
    let second = second_item["id"].as_str().unwrap().to_owned();
    let (_, independent_item) = engine
        .call(
            "POST",
            "/downloads",
            Some(&add_to(&other, "fake://host/3.bin", "paused")),
        )
        .await;
    let independent = independent_item["id"].as_str().unwrap().to_owned();

    engine.until(&first, "running").await;
    assert_eq!(engine.item(&second).await["state"], "queued");

    let (status, marked) = patch_download(
        &engine,
        &first,
        &json!({ "extras": { "stop_queue_after": true } }),
    )
    .await;
    assert_eq!(status, 200, "{marked}");
    assert_eq!(marked["extras"]["stop_queue_after"], true);

    engine.script.change(|plan| plan.after = None);
    release.send_replace(true);
    engine.until(&first, "completed").await;

    let q = queue_row(&engine, &queue).await;
    assert_eq!(q["paused"], true, "{q}");
    assert_eq!(q["waiting"], 1, "{q}");

    tokio::time::sleep(Duration::from_millis(150)).await;
    let waiting = engine.item(&second).await;
    assert_eq!(waiting["state"], "queued", "{waiting}");
    assert_eq!(waiting["done"], 0, "{waiting}");

    // Another unpaused queue is unaffected and runs its own download normally.
    assert_eq!(engine.wish(&independent, "running").await.0, 200);
    engine.until(&independent, "completed").await;
    assert_eq!(engine.item(&second).await["state"], "queued");

    // Resuming the paused queue starts its waiting download.
    let resumed = patch_queue(&engine, &queue, &json!({ "paused": false })).await;
    assert_eq!(resumed["paused"], false);
    engine.until(&second, "completed").await;
    engine.end().await;
}

// AC2
#[tokio::test]
async fn stop_queue_after_on_main_queue_and_clearing_the_mark_ac2() {
    let (script, release) = gated_script();
    let engine = Engine::start(&script).await;

    // Limit main to 1 file at once and pause it while seeding two queued files and one user-paused.
    patch_queue(
        &engine,
        "main",
        &json!({ "files_at_once": 1, "paused": true }),
    )
    .await;
    let (_, first_item) = engine
        .call(
            "POST",
            "/downloads",
            Some(&json!({
                "url": "fake://host/m1.bin",
                "desired_state": "running",
                "extras": { "stop_queue_after": true }
            })),
        )
        .await;
    let first = first_item["id"].as_str().unwrap().to_owned();
    let second = engine.add("fake://host/m2.bin").await;
    let (_, user_paused_item) = engine
        .call(
            "POST",
            "/downloads",
            Some(&json!({
                "url": "fake://host/m3.bin",
                "desired_state": "paused"
            })),
        )
        .await;
    let user_paused = user_paused_item["id"].as_str().unwrap().to_owned();

    patch_queue(&engine, "main", &json!({ "paused": false })).await;
    engine.until(&first, "running").await;
    engine.script.change(|plan| plan.after = None);
    release.send_replace(true);
    engine.until(&first, "completed").await;

    let main_q = queue_row(&engine, "main").await;
    assert_eq!(main_q["paused"], true, "{main_q}");
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(engine.item(&second).await["state"], "queued");
    assert_eq!(engine.item(&user_paused).await["state"], "paused");

    // Mark second then clear it before completion: queue stays unpaused and third runs.
    let (status, marked) = patch_download(
        &engine,
        &second,
        &json!({ "extras": { "stop_queue_after": true } }),
    )
    .await;
    assert_eq!(status, 200, "{marked}");
    let (status, cleared) = patch_download(
        &engine,
        &second,
        &json!({ "extras": { "stop_queue_after": false } }),
    )
    .await;
    assert_eq!(status, 200, "{cleared}");
    assert_eq!(cleared["extras"]["stop_queue_after"], false);

    let third = engine.add("fake://host/m4.bin").await;
    patch_queue(&engine, "main", &json!({ "paused": false })).await;
    engine.until(&second, "completed").await;
    engine.until(&third, "completed").await;
    assert_eq!(queue_row(&engine, "main").await["paused"], false);
    assert_eq!(engine.item(&user_paused).await["state"], "paused");
    engine.end().await;
}
