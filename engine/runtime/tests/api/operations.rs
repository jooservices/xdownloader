//! Bulk operations: one answer with a result for each item, and the undo.
use std::time::Duration;

use axum::http::Method;
use serde_json::{Value, json};
use xd_core::control::{Desired, State};
use xd_core::files::Removal;

use xd_core::control::New;
use xd_runtime::http::{Action, Keep, OperationInput, OperationTarget, run};

use crate::common::{Answer, Rig, link, one_new_group, rig};

const OPERATIONS: &str = "/api/v1/operations";

fn ids(rig: &Rig, count: usize) -> Vec<String> {
    (0..count)
        .map(|n| rig.fake.seed(&format!("/f{n}.bin"), 1))
        .collect()
}

async fn start(rig: &Rig, body: &Value) -> Answer {
    rig.post(OPERATIONS, body).await
}

fn results(answer: &Answer) -> &Vec<Value> {
    answer.body["results"].as_array().expect("results")
}

fn reversal(id: &str) -> String {
    format!("{OPERATIONS}/{id}/reversals")
}

// AC1
#[tokio::test]
async fn two_missing_items_carry_their_own_code_and_the_rest_is_done() {
    let rig = rig().await;
    let mut all = ids(&rig, 98);
    all.insert(10, "dl_missing_one".into());
    all.insert(50, "dl_missing_two".into());
    let answer = start(&rig, &json!({ "action": "pause", "ids": all })).await;
    assert_eq!(answer.status, 202, "{}", answer.body);
    let id = answer.body["id"].as_str().unwrap().to_owned();
    assert_eq!(
        answer.header("location"),
        format!("/api/v1/operations/{id}")
    );
    assert_eq!(answer.body["state"], "done");
    assert_eq!(answer.body["total"], 100);
    assert_eq!(results(&answer).len(), 100);
    let failed: Vec<&Value> = results(&answer)
        .iter()
        .filter(|item| item["ok"] == false)
        .collect();
    assert_eq!(failed.len(), 2);
    for item in failed {
        assert_eq!(item["problem"]["code"], "download.missing");
        assert_eq!(item["problem"]["status"], 404);
        assert_eq!(item["problem"]["type"], "about:blank");
        assert!(item["problem"]["request_id"].as_str().is_some());
        assert!(item["id"].as_str().unwrap().starts_with("dl_missing"));
    }
    let done = results(&answer).iter().filter(|i| i["ok"] == true).count();
    assert_eq!(done, 98);
    assert!(
        results(&answer)
            .iter()
            .all(|i| i["ok"] == false || i["problem"].is_null())
    );
    let paused = rig
        .fake
        .all
        .lock()
        .unwrap()
        .iter()
        .filter(|s| s.state == State::Paused)
        .count();
    assert_eq!(paused, 98);
}

// AC2
#[tokio::test]
async fn the_same_key_runs_one_operation() {
    let rig = rig().await;
    let all = ids(&rig, 2);
    let body = json!({ "action": "pause", "ids": all });
    let key = [("idempotency-key", "op-1")];
    let first = rig.send(Method::POST, OPERATIONS, &key, &body).await;
    let again = rig.send(Method::POST, OPERATIONS, &key, &body).await;
    assert_eq!((first.status.as_u16(), again.status.as_u16()), (202, 202));
    assert_eq!(first.body["id"], again.body["id"]);
    assert_eq!(first.header("location"), again.header("location"));
    let other = json!({ "action": "resume", "ids": all });
    rig.send(Method::POST, OPERATIONS, &key, &other)
        .await
        .problem(422, "idempotency.mismatch");
    let plain = start(&rig, &body).await;
    assert_ne!(plain.body["id"], first.body["id"]);
}

// AC3
#[tokio::test]
async fn ten_removed_downloads_come_back_within_eight_seconds_and_not_after_nine() {
    let rig = rig().await;
    let all = ids(&rig, 10);
    rig.fake.all.lock().unwrap()[3].desired = Desired::Paused;
    rig.fake.all.lock().unwrap()[3].plan.priority = 1;
    let before: Vec<_> = rig.fake.all.lock().unwrap().clone();
    tokio::time::pause();
    let removed = start(&rig, &json!({ "action": "remove", "ids": all })).await;
    assert_eq!(removed.status, 202, "{}", removed.body);
    assert!(removed.body["undo_until"].as_str().is_some());
    assert!(rig.fake.all.lock().unwrap().is_empty());
    tokio::time::advance(Duration::from_secs(7)).await;
    let id = removed.body["id"].as_str().unwrap();
    let back = rig.post(&reversal(id), &json!({})).await;
    assert_eq!(back.status, 202, "{}", back.body);
    assert_eq!(back.body["total"], 10);
    assert!(results(&back).iter().all(|i| i["ok"] == true));
    assert!(back.body["undo_until"].is_null());
    let now = rig.fake.all.lock().unwrap().clone();
    assert_eq!(now.len(), 10);
    for (old, new) in before.iter().zip(&now) {
        assert_eq!(old.request.link, new.request.link);
        assert_eq!(old.desired, new.desired);
        assert_eq!(old.plan, new.plan);
        assert_eq!(old.target, new.target);
    }
    let twice = rig.post(&reversal(id), &json!({})).await;
    twice.problem(409, "operation.final");
}

#[tokio::test]
async fn after_nine_seconds_the_undo_is_final() {
    let rig = rig().await;
    let all = ids(&rig, 3);
    tokio::time::pause();
    let removed = start(&rig, &json!({ "action": "remove", "ids": all })).await;
    tokio::time::advance(Duration::from_secs(9)).await;
    let id = removed.body["id"].as_str().unwrap();
    rig.post(&reversal(id), &json!({}))
        .await
        .problem(409, "operation.final");
    assert!(rig.fake.all.lock().unwrap().is_empty());
}

#[tokio::test]
async fn an_unknown_operation_cannot_be_reversed() {
    let rig = rig().await;
    rig.post(&reversal("op_none"), &json!({}))
        .await
        .problem(409, "operation.final");
}

#[tokio::test]
async fn an_operation_is_read_for_an_hour() {
    let rig = rig().await;
    let all = ids(&rig, 2);
    tokio::time::pause();
    let made = start(&rig, &json!({ "action": "pause", "ids": all })).await;
    let uri = format!("{OPERATIONS}/{}", made.body["id"].as_str().unwrap());
    tokio::time::advance(Duration::from_secs(3590)).await;
    let read = rig.get(&uri).await;
    assert_eq!(read.status, 200);
    assert_eq!(read.body, made.body);
    tokio::time::advance(Duration::from_secs(20)).await;
    rig.get(&uri).await.problem(404, "operation.missing");
    rig.get(&format!("{OPERATIONS}/op_none"))
        .await
        .problem(404, "operation.missing");
}

#[tokio::test]
async fn an_old_operation_is_forgotten_when_a_new_one_is_stored() {
    let rig = rig().await;
    let all = ids(&rig, 1);
    tokio::time::pause();
    let old = start(&rig, &json!({ "action": "pause", "ids": all })).await;
    tokio::time::advance(Duration::from_secs(3601)).await;
    start(&rig, &json!({ "action": "resume", "ids": all })).await;
    let uri = format!("{OPERATIONS}/{}", old.body["id"].as_str().unwrap());
    rig.get(&uri).await.problem(404, "operation.missing");
}

#[tokio::test]
async fn pause_and_resume_set_the_old_wish_again() {
    let rig = rig().await;
    let all = ids(&rig, 3);
    rig.fake.all.lock().unwrap()[0].desired = Desired::Paused;
    let paused = start(&rig, &json!({ "action": "pause", "ids": all })).await;
    assert!(
        rig.fake
            .all
            .lock()
            .unwrap()
            .iter()
            .all(|s| s.desired == Desired::Paused)
    );
    let id = paused.body["id"].as_str().unwrap();
    rig.post(&reversal(id), &json!({})).await;
    let wishes: Vec<Desired> = rig
        .fake
        .all
        .lock()
        .unwrap()
        .iter()
        .map(|s| s.desired)
        .collect();
    assert_eq!(
        wishes,
        [Desired::Paused, Desired::Running, Desired::Running]
    );
    let resumed = start(&rig, &json!({ "action": "resume", "ids": all })).await;
    assert!(
        rig.fake
            .all
            .lock()
            .unwrap()
            .iter()
            .all(|s| s.desired == Desired::Running)
    );
    let id = resumed.body["id"].as_str().unwrap();
    let undone = rig.post(&reversal(id), &json!({})).await;
    assert_eq!(undone.status, 202);
    let wishes: Vec<Desired> = rig
        .fake
        .all
        .lock()
        .unwrap()
        .iter()
        .map(|s| s.desired)
        .collect();
    assert_eq!(
        wishes,
        [Desired::Paused, Desired::Running, Desired::Running]
    );
}

#[tokio::test]
async fn a_filter_finds_the_items_and_the_files_go_as_asked() {
    let rig = rig().await;
    ids(&rig, 3);
    rig.fake.all.lock().unwrap()[1].state = State::Failed;
    let trashed = start(
        &rig,
        &json!({ "action": "remove", "filter": "state:failed", "files": "trash" }),
    )
    .await;
    assert_eq!(trashed.body["total"], 1);
    assert!(trashed.body["undo_until"].as_str().is_some());
    assert_eq!(rig.fake.removed.lock().unwrap()[0].1, Some(Removal::Trash));
    let kept = start(&rig, &json!({ "action": "remove", "ids": [rig.fake.all.lock().unwrap()[0].id.clone()], "files": "keep" })).await;
    assert!(kept.body["undo_until"].as_str().is_some());
    assert_eq!(rig.fake.removed.lock().unwrap()[1].1, None);
}

#[tokio::test]
async fn a_filter_reads_every_page_of_the_list() {
    let rig = rig().await;
    ids(&rig, 501);
    let answer = start(
        &rig,
        &json!({ "action": "pause", "filter": "state:queued" }),
    )
    .await;
    assert_eq!(answer.body["total"], 501);
}

#[tokio::test]
async fn removing_with_delete_cannot_be_undone() {
    let rig = rig().await;
    let all = ids(&rig, 2);
    let answer = start(
        &rig,
        &json!({ "action": "remove", "ids": all, "files": "delete" }),
    )
    .await;
    assert_eq!(answer.status, 202);
    assert!(answer.body["undo_until"].is_null());
    assert_eq!(rig.fake.removed.lock().unwrap()[0].1, Some(Removal::Delete));
    let id = answer.body["id"].as_str().unwrap();
    rig.post(&reversal(id), &json!({}))
        .await
        .problem(409, "operation.final");
}

#[tokio::test]
async fn nothing_to_undo_when_every_item_failed() {
    let rig = rig().await;
    let answer = start(&rig, &json!({ "action": "remove", "ids": ["dl_x"] })).await;
    assert!(answer.body["undo_until"].is_null());
    assert_eq!(results(&answer)[0]["problem"]["code"], "download.missing");
}

#[tokio::test]
async fn move_goes_back_to_the_old_queue() {
    let rig = rig().await;
    let all = ids(&rig, 2);
    rig.fake.all.lock().unwrap()[1].plan.queue = Some("q_old".into());
    let moved = start(
        &rig,
        &json!({ "action": "move", "ids": all, "queue": "q_new" }),
    )
    .await;
    assert!(
        rig.fake
            .all
            .lock()
            .unwrap()
            .iter()
            .all(|s| s.plan.queue.as_deref() == Some("q_new"))
    );
    let id = moved.body["id"].as_str().unwrap();
    rig.post(&reversal(id), &json!({})).await;
    let queues: Vec<Option<String>> = rig
        .fake
        .all
        .lock()
        .unwrap()
        .iter()
        .map(|s| s.plan.queue.clone())
        .collect();
    assert_eq!(queues, [None, Some("q_old".into())]);
}

#[tokio::test]
async fn ac3_move_with_a_folder_moves_the_files_and_the_undo_puts_them_back() {
    let rig = rig().await;
    let all = ids(&rig, 2);
    let target = json!({ "root": "", "folder": "films", "name": null });
    let moved = start(
        &rig,
        &json!({ "action": "move", "ids": all, "target": target }),
    )
    .await;
    assert_eq!(moved.status, 202, "{}", moved.body);
    assert_eq!(
        results(&moved).iter().filter(|r| r["ok"] == true).count(),
        2
    );
    let folders = |rig: &Rig| -> Vec<String> {
        let all = rig.fake.all.lock().unwrap();
        all.iter().map(|s| s.target.folder.clone()).collect()
    };
    assert_eq!(folders(&rig), ["films", "films"]);
    let id = moved.body["id"].as_str().unwrap();
    rig.post(&reversal(id), &json!({})).await;
    assert_eq!(folders(&rig), ["", ""]);
}

#[tokio::test]
async fn ac3_move_with_a_folder_outside_the_root_is_refused_before_anything_moves() {
    let rig = rig().await;
    let all = ids(&rig, 1);
    let outside = json!({ "root": "", "folder": "../x", "name": null });
    let answer = start(
        &rig,
        &json!({ "action": "move", "ids": all, "target": outside }),
    )
    .await;
    answer.problem(422, "folder.not_allowed");
    assert_eq!(rig.fake.all.lock().unwrap()[0].target.folder, "");
}

#[tokio::test]
async fn links_are_added_and_the_undo_removes_them_without_files() {
    let rig = rig().await;
    let links = json!([{ "url": link("/one.bin") }, { "url": link("/denied") }, { "url": link("/two.bin") }]);
    let added = start(&rig, &json!({ "action": "add", "links": links })).await;
    assert_eq!(added.status, 202, "{}", added.body);
    assert_eq!(added.body["total"], 3);
    let failed = &results(&added)[1];
    assert_eq!(failed["id"], "#1");
    assert_eq!(failed["problem"]["code"], "gate.denied");
    assert_eq!(failed["problem"]["status"], 403);
    assert_eq!(rig.fake.all.lock().unwrap().len(), 2);
    let id = added.body["id"].as_str().unwrap();
    let undone = rig.post(&reversal(id), &json!({})).await;
    assert_eq!(undone.body["total"], 2);
    assert!(rig.fake.all.lock().unwrap().is_empty());
    assert!(
        rig.fake
            .removed
            .lock()
            .unwrap()
            .iter()
            .all(|(_, files)| files.is_none())
    );
}

#[tokio::test]
async fn an_undo_that_fails_names_the_item() {
    let rig = rig().await;
    let all = ids(&rig, 2);
    let paused = start(&rig, &json!({ "action": "pause", "ids": all })).await;
    rig.fake.all.lock().unwrap().remove(0);
    let id = paused.body["id"].as_str().unwrap();
    let undone = rig.post(&reversal(id), &json!({})).await;
    assert_eq!(undone.status, 202);
    let codes: Vec<&Value> = results(&undone)
        .iter()
        .map(|i| &i["problem"]["code"])
        .collect();
    assert!(codes.contains(&&json!("download.missing")));
    assert_eq!(
        results(&undone).iter().filter(|i| i["ok"] == true).count(),
        1
    );
}

#[tokio::test]
async fn a_request_that_cannot_be_run_is_a_422() {
    let rig = rig().await;
    let one = json!([{ "url": link("/a.bin") }]);
    let bad = [
        json!({ "action": "pause" }),
        json!({ "action": "pause", "ids": ["a"], "filter": "state:queued" }),
        json!({ "action": "pause", "ids": ["a"], "links": one }),
        json!({ "action": "pause", "links": one }),
        json!({ "action": "add", "ids": ["a"] }),
        json!({ "action": "add" }),
        json!({ "action": "move", "ids": ["a"] }),
        json!({ "action": "pause", "filter": "colour:red" }),
        json!({ "action": "rename", "ids": ["a"] }),
        json!({ "action": "rename", "ids": ["a"], "pattern": "  " }),
        json!({ "action": "rename", "ids": ["a"], "pattern": "x", "links": one }),
        json!({ "action": "rename", "ids": ["a"], "pattern": "x", "queue": "q" }),
        json!({ "action": "rename", "pattern": "x", "target": { "root": "downloads", "folder": "", "name": null } }),
        json!({ "action": "rename", "ids": ["a"], "filter": "state:queued", "pattern": "x" }),
        json!({ "action": "pause", "ids": ["a"], "dry_run": true }),
        json!({ "action": "pause", "ids": ["a"], "pattern": "x" }),
        json!({ "action": "move", "ids": ["a"], "queue": "q", "target": { "root": "downloads", "folder": "", "name": null } }),
        json!({ "action": "remove", "ids": ["a"], "files": "burn" }),
        json!({ "action": "fly", "ids": ["a"] }),
        json!({ "action": "add", "links": [{ "url": "not a link" }] }),
        json!({ "action": "add", "links": [{ "url": link("/a"), "target": { "root": "elsewhere", "folder": "", "name": null } }] }),
        json!({ "nothing": 1 }),
    ];
    for body in bad {
        let answer = start(&rig, &body).await;
        answer.problem(422, "operation.invalid");
        assert!(answer.body["values"]["field"].as_str().is_some(), "{body}");
    }
    assert!(rig.fake.all.lock().unwrap().is_empty());
}

#[tokio::test]
async fn run_works_through_the_items_and_refuses_a_wrong_pair() {
    let rig = rig().await;
    let all = ids(&rig, 2);
    let input = |action, target| OperationInput { action, target };
    let done = run(
        input(
            Action::Remove(Keep::Files),
            OperationTarget::Ids(all.clone()),
        ),
        rig.fake.clone(),
    )
    .await;
    assert_eq!((done.total, done.results.len()), (2, 2));
    assert!(done.undo_until.is_some() && done.plan.is_none());
    let wrong = [
        input(Action::Add, OperationTarget::Ids(ids(&rig, 1))),
        input(Action::Pause, OperationTarget::Links(vec![New::default()])),
    ];
    for op in wrong {
        let done = run(op, rig.fake.clone()).await;
        let problem = done.results[0].problem.clone().expect("a problem");
        assert_eq!(problem["code"], "operation.invalid");
        assert_eq!(problem["status"], 422);
    }
    let none = run(
        input(Action::Pause, OperationTarget::Filter("colour:red".into())),
        rig.fake.clone(),
    )
    .await;
    assert_eq!(none.total, 0);
    assert!(none.undo_until.is_none());
}

#[tokio::test]
async fn an_item_that_the_core_refuses_names_the_core_code() {
    let rig = rig().await;
    let stuck = rig.fake.seed("/stuck", 1);
    let racy = rig.fake.seed("/racy", 1);
    rig.fake.all.lock().unwrap()[0].desired = Desired::Paused;
    let resumed = start(&rig, &json!({ "action": "resume", "ids": [stuck] })).await;
    assert_eq!(
        results(&resumed)[0]["problem"]["code"],
        "download.not_resumable"
    );
    let moved = start(
        &rig,
        &json!({ "action": "move", "ids": [racy], "queue": "q" }),
    )
    .await;
    assert_eq!(results(&moved)[0]["problem"]["code"], "revision.old");
    assert_eq!(moved.body["total"], 1);
}

#[tokio::test]
async fn a_download_that_a_gate_refuses_now_is_named_by_its_place_when_restored() {
    let rig = rig().await;
    let denied = rig.fake.seed("/denied", 1);
    let fine = rig.fake.seed("/fine.bin", 1);
    let removed = start(&rig, &json!({ "action": "remove", "ids": [denied, fine] })).await;
    let id = removed.body["id"].as_str().unwrap();
    let back = rig.post(&reversal(id), &json!({})).await;
    assert_eq!(results(&back)[0]["id"], "#0");
    assert_eq!(results(&back)[0]["problem"]["code"], "gate.denied");
    assert_eq!(results(&back)[1]["ok"], true);
}

fn finish(rig: &Rig, id: &str) {
    let mut all = rig.fake.all.lock().unwrap();
    let found = all
        .iter_mut()
        .find(|item| item.id == id)
        .expect("the download");
    found.state = State::Completed;
}

#[tokio::test]
async fn a_dry_run_plans_finished_files_and_names_the_others() {
    let rig = rig().await;
    let done = rig.fake.seed("/file1.bin", 1);
    let busy = rig.fake.seed("/file2.bin", 1);
    finish(&rig, &done);
    let answer = start(
        &rig,
        &json!({
            "action": "rename",
            "pattern": "clip-{n}",
            "dry_run": true,
            "ids": [done, busy, "dl_missing"]
        }),
    )
    .await;
    assert_eq!(answer.status, 202, "{}", answer.body);
    assert!(answer.body["undo_until"].is_null());
    let plan = answer.body["plan"].as_array().unwrap();
    assert_eq!(plan.len(), 1);
    assert_eq!(plan[0]["from"], "file1.bin");
    assert_eq!(plan[0]["to"], "clip-1.bin");
    assert_eq!(plan[0]["conflict"], false);
    let codes: Vec<_> = results(&answer)
        .iter()
        .map(|item| item["problem"]["code"].as_str().unwrap_or("ok"))
        .collect();
    assert_eq!(codes, ["ok", "rename.unfinished", "download.missing"]);
}

#[tokio::test]
async fn an_unfinished_file_refuses_the_whole_rename() {
    let rig = rig().await;
    let id = rig.fake.seed("/a.bin", 1);
    let answer = start(
        &rig,
        &json!({"action": "rename", "pattern": "clip-{n}", "ids": [id]}),
    )
    .await;
    answer.problem(422, "rename.unfinished");
}

#[tokio::test]
async fn a_missing_download_refuses_the_rename() {
    let rig = rig().await;
    let answer = start(
        &rig,
        &json!({"action": "rename", "pattern": "clip-{n}", "ids": ["dl_missing"]}),
    )
    .await;
    answer.problem(404, "download.missing");
}

#[tokio::test]
async fn the_same_new_name_is_a_conflict() {
    let rig = rig().await;
    let first = rig.fake.seed("/a.jpg", 1);
    let second = rig.fake.seed("/b.jpg", 1);
    finish(&rig, &first);
    finish(&rig, &second);
    let answer = start(
        &rig,
        &json!({"action": "rename", "pattern": "anh", "ids": [first.clone(), second]}),
    )
    .await;
    answer.problem(422, "rename.conflict");
    assert_eq!(rig.fake.snapshot(&first).name, "a.jpg");
}

#[tokio::test]
async fn a_rename_without_a_disk_is_not_ready() {
    let rig = rig().await;
    let id = rig.fake.seed("/a.bin", 1);
    finish(&rig, &id);
    let answer = start(
        &rig,
        &json!({"action": "rename", "pattern": "clip-{n}", "ids": [id.clone()]}),
    )
    .await;
    let values = answer.problem(503, "engine.not_ready");
    assert_eq!(values["part"], "files");
    assert_eq!(rig.fake.snapshot(&id).name, "a.bin");
}

#[tokio::test]
async fn a_numbered_link_in_an_operation_adds_one_bundle() {
    let rig = rig().await;
    let answer = start(
        &rig,
        &json!({"action": "add", "links": [{"url": link("/file[1-3].zip")}]}),
    )
    .await;
    assert_eq!(answer.status, 202, "{}", answer.body);
    one_new_group(&rig);
    let all = rig.fake.all.lock().unwrap();
    let mut names: Vec<_> = all.iter().map(|item| item.name.clone()).collect();
    names.sort();
    assert_eq!(names, ["file1.zip", "file2.zip", "file3.zip"]);
}

fn broken(rig: &Rig, sql: &str) {
    let db = rusqlite::Connection::open(rig.home.join("engine.db")).expect("the database");
    db.execute_batch(sql).expect("the damage");
}

#[tokio::test]
async fn resume_all_leaves_urgent_paused_downloads_untouched_ac1() {
    let rig = rig().await;
    let all = ids(&rig, 3);
    {
        let mut items = rig.fake.all.lock().unwrap();
        items[0].desired = Desired::Paused;
        items[0].state = State::Paused;
        items[1].desired = Desired::Paused;
        items[1].state = State::Paused;
        items[1].paused_by = Some(all[2].clone());
    }

    let resumed = start(&rig, &json!({ "action": "resume", "filter": "" })).await;
    assert_eq!(resumed.status, 202, "{}", resumed.body);
    assert_eq!(resumed.body["total"], 3);
    assert!(results(&resumed).iter().all(|row| row["ok"] == true));
    let after: Vec<(Desired, Option<String>)> = rig
        .fake
        .all
        .lock()
        .unwrap()
        .iter()
        .map(|item| (item.desired, item.paused_by.clone()))
        .collect();
    assert_eq!(
        after,
        [
            (Desired::Running, None),
            (Desired::Paused, Some(all[2].clone())),
            (Desired::Running, None),
        ]
    );

    // Undo restores only the downloads `set_all` actually changed, leaving the urgent-paused mark intact.
    let id = resumed.body["id"].as_str().unwrap();
    let undone = rig.post(&reversal(id), &json!({})).await;
    assert_eq!(undone.status, 202, "{}", undone.body);
    assert_eq!(undone.body["total"], 2);
    let restored: Vec<(Desired, Option<String>)> = rig
        .fake
        .all
        .lock()
        .unwrap()
        .iter()
        .map(|item| (item.desired, item.paused_by.clone()))
        .collect();
    assert_eq!(
        restored,
        [
            (Desired::Paused, None),
            (Desired::Paused, Some(all[2].clone())),
            (Desired::Running, None),
        ]
    );
}

#[tokio::test]
async fn a_store_that_cannot_keep_the_operation_is_a_problem() {
    let damage = [
        "DROP TABLE core_operation; CREATE VIEW core_operation AS SELECT 1 AS id",
        "DROP TABLE core_operation; CREATE TABLE core_operation(id TEXT)",
        "DROP TABLE core_operation; CREATE TABLE core_operation(id TEXT, json TEXT)",
    ];
    for sql in damage {
        let rig = rig().await;
        let all = ids(&rig, 1);
        broken(&rig, sql);
        let answer = start(&rig, &json!({ "action": "pause", "ids": all })).await;
        assert_eq!(answer.status, 500, "{sql}: {}", answer.body);
        assert!(rig.fake.all.lock().unwrap()[0].desired == Desired::Paused);
    }
}

#[tokio::test]
async fn a_store_that_cannot_be_read_is_a_problem() {
    for sql in [
        "DROP TABLE core_operation; CREATE VIEW core_operation AS SELECT 1 AS id",
        "DROP TABLE core_operation; CREATE TABLE core_operation(id TEXT)",
    ] {
        let rig = rig().await;
        broken(&rig, sql);
        let answer = rig.get(&format!("{OPERATIONS}/op_x")).await;
        assert_eq!(answer.status, 500, "{sql}: {}", answer.body);
    }
}
