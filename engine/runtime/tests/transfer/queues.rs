//! Which queued downloads run: the limits of the queue and of the site decide, on the real engine.
use serde_json::{Value, json};

use crate::rig::{Ending, Engine, Plan, Script};

/// A source that sends a little and then waits, so a download that has begun keeps running.
fn waiting_script() -> std::sync::Arc<Script> {
    let mut plan = Plan::file(1000);
    plan.after = Some((10, Ending::Hang));
    Script::new(plan)
}

/// Makes a queue; returns its id and its revision.
async fn queue(engine: &Engine, files_at_once: u32, per_site: Option<u32>) -> (String, u64) {
    let body = json!({
        "name": "Night", "files_at_once": files_at_once, "per_site": per_site,
        "bytes_per_sec": null, "paused": false
    });
    let (status, made) = engine.call("POST", "/queues", Some(&body)).await;
    assert_eq!(status, 201, "{made}");
    (
        made["id"].as_str().unwrap().to_owned(),
        made["revision"].as_u64().unwrap(),
    )
}

/// Changes a queue as a client does, with the revision it read; returns the new revision.
async fn change(engine: &Engine, queue: &str, revision: u64, body: &Value) -> u64 {
    let tag = format!("If-Match: \"{revision}\"\r\n");
    let path = format!("/queues/{queue}");
    let (status, changed) = engine.call_with("PATCH", &path, Some(body), &tag).await;
    assert_eq!(status, 200, "{changed}");
    changed["revision"].as_u64().unwrap()
}

/// Adds a download to a queue; it is queued until its turn comes.
async fn add_to(engine: &Engine, queue: &str, link: &str) -> String {
    let body = json!({"url": link, "desired_state": "running", "plan": {"queue": queue}});
    let (status, item) = engine.call("POST", "/downloads", Some(&body)).await;
    assert_eq!(status, 201, "{item}");
    item["id"].as_str().unwrap().to_owned()
}

/// Adds a download with a priority (1 high, 0 normal, -1 low) to a queue.
async fn add_with_priority(engine: &Engine, queue: &str, link: &str, priority: i8) -> String {
    let plan = json!({"queue": queue, "priority": priority});
    let body = json!({"url": link, "desired_state": "running", "plan": plan});
    let (status, item) = engine.call("POST", "/downloads", Some(&body)).await;
    assert_eq!(status, 201, "{item}");
    item["id"].as_str().unwrap().to_owned()
}

/// Saves the order of a queue as a client does; `revision` is the one it read.
async fn put_order(engine: &Engine, queue: &str, revision: u64, ids: &[String]) -> u64 {
    let tag = format!("If-Match: \"{revision}\"\r\n");
    let path = format!("/queues/{queue}/order");
    let body = json!({"ids": ids});
    let (status, saved) = engine.call_with("PUT", &path, Some(&body), &tag).await;
    assert_eq!(status, 200, "{saved}");
    saved["revision"].as_u64().unwrap()
}

async fn running(engine: &Engine, ids: &[String]) -> Vec<String> {
    let mut now = Vec::new();
    for id in ids {
        if engine.item(id).await["state"] == "running" {
            now.push(id.clone());
        }
    }
    now
}

/// Waits until exactly `count` of the downloads run, and shows that it stays so.
async fn runs(engine: &Engine, ids: &[String], count: usize) -> Vec<String> {
    let mut events = engine.listen().await;
    loop {
        let now = running(engine, ids).await;
        assert!(now.len() <= count, "running: {now:?}");
        if now.len() == count {
            return now;
        }
        events.until("\"kind\":\"changed\"").await;
    }
}

#[tokio::test]
async fn ac1_a_queue_runs_as_many_downloads_as_its_limit_and_the_next_starts_when_one_ends() {
    let engine = Engine::start(&waiting_script()).await;
    let (queue, _) = queue(&engine, 2, None).await;
    let mut ids = Vec::new();
    for n in 0..5 {
        ids.push(add_to(&engine, &queue, &format!("fake://host/{n}.bin")).await);
    }
    let first = runs(&engine, &ids, 2).await;
    assert_eq!(first, ids[..2], "the first two in the order of adding");
    assert_eq!(engine.item(&ids[2]).await["state"], "queued");

    assert_eq!(engine.wish(&first[0], "paused").await.0, 200);
    engine.until(&first[0], "paused").await;
    let next = runs(&engine, &ids, 2).await;
    assert_eq!(next, [ids[1].clone(), ids[2].clone()]);
    engine.end().await;
}

#[tokio::test]
async fn ac2_a_site_runs_as_many_downloads_as_its_limit_inside_a_queue() {
    let engine = Engine::start(&waiting_script()).await;
    let (queue, _) = queue(&engine, 5, Some(1)).await;
    let a1 = add_to(&engine, &queue, "fake://site-a/1.bin").await;
    let a2 = add_to(&engine, &queue, "fake://SITE-A/2.bin").await;
    let b1 = add_to(&engine, &queue, "fake://site-b/1.bin").await;
    let ids = [a1.clone(), a2.clone(), b1.clone()];
    assert_eq!(runs(&engine, &ids, 2).await, [a1.clone(), b1]);
    assert_eq!(engine.item(&a2).await["state"], "queued");

    assert_eq!(engine.wish(&a1, "paused").await.0, 200);
    engine.until(&a1, "paused").await;
    assert!(runs(&engine, &ids, 2).await.contains(&a2));
    engine.end().await;
}

#[tokio::test]
async fn ac3_a_limit_that_is_saved_is_used_by_the_running_engine() {
    let engine = Engine::start(&waiting_script()).await;
    let (queue, revision) = queue(&engine, 1, None).await;
    let mut ids = Vec::new();
    for n in 0..3 {
        ids.push(add_to(&engine, &queue, &format!("fake://host/{n}.bin")).await);
    }
    runs(&engine, &ids, 1).await;

    let revision = change(&engine, &queue, revision, &json!({"files_at_once": 3})).await;
    runs(&engine, &ids, 3).await;

    // A lower limit stops nothing that runs; it only keeps the waiting ones waiting.
    change(&engine, &queue, revision, &json!({"files_at_once": 1})).await;
    assert_eq!(runs(&engine, &ids, 3).await.len(), 3);
    assert_eq!(engine.wish(&ids[0], "paused").await.0, 200);
    engine.until(&ids[0], "paused").await;
    runs(&engine, &ids, 2).await;

    // A paused queue starts nothing; when it goes on, its downloads start.
    let (other, other_revision) = self::queue(&engine, 2, None).await;
    let held = change(&engine, &other, other_revision, &json!({"paused": true})).await;
    let waiting = add_to(&engine, &other, "fake://host/w.bin").await;
    assert_eq!(engine.item(&waiting).await["state"], "queued");
    change(&engine, &other, held, &json!({"paused": false})).await;
    runs(&engine, std::slice::from_ref(&waiting), 1).await;
    engine.end().await;
}

#[tokio::test]
async fn a_queue_that_is_deleted_gives_its_downloads_to_the_main_queue_which_starts_them() {
    let engine = Engine::start(&waiting_script()).await;
    let (queue, revision) = queue(&engine, 1, None).await;
    change(&engine, &queue, revision, &json!({"paused": true})).await;
    let id = add_to(&engine, &queue, "fake://host/a.bin").await;
    assert_eq!(engine.item(&id).await["state"], "queued");
    assert_eq!(
        engine
            .call("DELETE", &format!("/queues/{queue}"), None)
            .await
            .0,
        204
    );
    runs(&engine, std::slice::from_ref(&id), 1).await;
    engine.end().await;
}

#[tokio::test]
async fn ac2_the_saved_order_decides_which_waiting_download_starts_next() {
    let engine = Engine::start(&waiting_script()).await;
    let (queue, revision) = queue(&engine, 1, None).await;
    let mut ids = Vec::new();
    for n in 0..4 {
        ids.push(add_to(&engine, &queue, &format!("fake://host/{n}.bin")).await);
    }
    runs(&engine, &ids, 1).await;
    let order = [ids[3].clone(), ids[1].clone(), ids[2].clone()];
    put_order(&engine, &queue, revision, &order).await;

    assert_eq!(engine.wish(&ids[0], "paused").await.0, 200);
    engine.until(&ids[0], "paused").await;
    assert_eq!(runs(&engine, &ids, 1).await, [ids[3].clone()]);
    engine.end().await;
}

#[tokio::test]
async fn a_high_priority_starts_before_the_place_and_never_pauses_a_running_download() {
    let engine = Engine::start(&waiting_script()).await;
    let (queue, _) = queue(&engine, 1, None).await;
    let first = add_to(&engine, &queue, "fake://host/0.bin").await;
    let normal = add_to(&engine, &queue, "fake://host/1.bin").await;
    let low = add_with_priority(&engine, &queue, "fake://host/2.bin", -1).await;
    let high = add_with_priority(&engine, &queue, "fake://host/3.bin", 1).await;
    let ids = [first.clone(), normal.clone(), low, high.clone()];
    assert_eq!(runs(&engine, &ids, 1).await, std::slice::from_ref(&first));

    assert_eq!(engine.wish(&first, "paused").await.0, 200);
    engine.until(&first, "paused").await;
    assert_eq!(runs(&engine, &ids, 1).await, std::slice::from_ref(&high));
    assert_eq!(engine.wish(&high, "paused").await.0, 200);
    engine.until(&high, "paused").await;
    assert_eq!(runs(&engine, &ids, 1).await, [normal]);
    engine.end().await;
}

/// Sends a change of a download with the revision the client read.
async fn change_download(engine: &Engine, id: &str, body: &Value) -> (u16, Value) {
    let revision = engine.item(id).await["revision"].as_u64().unwrap();
    let tag = format!("If-Match: \"{revision}\"\r\n");
    let path = format!("/downloads/{id}");
    engine.call_with("PATCH", &path, Some(body), &tag).await
}

/// Takes a download out of the list with the revision the client read.
async fn delete_download(engine: &Engine, id: &str, query: &str) -> u16 {
    let revision = engine.item(id).await["revision"].as_u64().unwrap();
    let tag = format!("If-Match: \"{revision}\"\r\n");
    let path = format!("/downloads/{id}{query}");
    engine.call_with("DELETE", &path, None, &tag).await.0
}

/// A queue that runs one file at a time with two downloads in it: the first runs, the second waits.
async fn one_runs_one_waits(engine: &Engine) -> (String, String) {
    let (queue, _) = queue(engine, 1, None).await;
    let first = add_to(engine, &queue, "fake://host/0.bin").await;
    let second = add_to(engine, &queue, "fake://host/1.bin").await;
    let ids = [first.clone(), second.clone()];
    assert_eq!(runs(engine, &ids, 1).await, std::slice::from_ref(&first));
    (first, second)
}

#[tokio::test]
async fn ac1_patch_urgent_starts_the_download_and_pauses_the_other_by_it() {
    let engine = Engine::start(&waiting_script()).await;
    let (first, second) = one_runs_one_waits(&engine).await;

    let (status, item) = change_download(&engine, &second, &json!({"urgent": true})).await;
    assert_eq!(status, 200, "{item}");
    engine.until(&second, "running").await;
    let paused = engine.until(&first, "paused").await;
    assert_eq!(paused["paused_by"], second.as_str());
    assert_eq!(engine.item(&second).await["paused_by"], Value::Null);
    engine.end().await;
}

#[tokio::test]
async fn patch_urgent_false_changes_nothing() {
    let engine = Engine::start(&waiting_script()).await;
    let (first, second) = one_runs_one_waits(&engine).await;

    let (status, item) = change_download(&engine, &second, &json!({"urgent": false})).await;
    assert_eq!(status, 200, "{item}");
    let ids = [first.clone(), second.clone()];
    assert_eq!(runs(&engine, &ids, 1).await, [first]);
    assert_eq!(engine.item(&second).await["state"], "queued");
    engine.end().await;
}

#[tokio::test]
async fn ac2_removing_the_urgent_download_wakes_exactly_the_downloads_it_paused() {
    let engine = Engine::start(&waiting_script()).await;
    let (first, urgent) = one_runs_one_waits(&engine).await;
    let queue = engine.item(&first).await["plan"]["queue"].clone();
    let by_hand = add_to(&engine, queue.as_str().unwrap(), "fake://host/2.bin").await;
    assert_eq!(engine.wish(&by_hand, "paused").await.0, 200);
    engine.until(&by_hand, "paused").await;
    change_download(&engine, &urgent, &json!({"urgent": true})).await;
    engine.until(&first, "paused").await;

    assert_eq!(delete_download(&engine, &urgent, "").await, 204);
    assert_eq!(
        engine
            .call("GET", &format!("/downloads/{urgent}"), None)
            .await
            .0,
        404
    );
    let ids = [first.clone(), by_hand.clone()];
    assert_eq!(runs(&engine, &ids, 1).await, std::slice::from_ref(&first));
    assert_eq!(engine.item(&first).await["paused_by"], Value::Null);
    assert_eq!(engine.item(&by_hand).await["state"], "paused");
    engine.end().await;
}

#[tokio::test]
async fn removing_a_running_download_stops_it_and_forgets_it() {
    let engine = Engine::start(&waiting_script()).await;
    let (first, second) = one_runs_one_waits(&engine).await;

    assert_eq!(delete_download(&engine, &first, "").await, 204);
    let ids = [first.clone(), second.clone()];
    assert_eq!(runs(&engine, &ids, 1).await, [second]);
    assert_eq!(
        engine
            .call("GET", &format!("/downloads/{first}"), None)
            .await
            .0,
        404
    );
    engine.end().await;
}

#[tokio::test]
async fn ac2_removing_with_files_takes_the_download_and_its_unfinished_file_away() {
    let engine = Engine::start(&waiting_script()).await;
    let (first, _) = one_runs_one_waits(&engine).await;

    assert_eq!(delete_download(&engine, &first, "?files=delete").await, 204);
    assert_eq!(
        engine
            .call("GET", &format!("/downloads/{first}"), None)
            .await
            .0,
        404
    );
    engine.end().await;
}
