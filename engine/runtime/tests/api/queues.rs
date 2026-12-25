//! The queues and the waiting order of their downloads.
use axum::http::Method;
use serde_json::{Value, json};
use xd_core::control::{Event, Query, Sort, SortBy, State};
use xd_store_kit::stored_events;
use xd_test_kit::DownloadStore;

use crate::common::{Answer, Rig, rig};

const QUEUES: &str = "/api/v1/queues";

fn input() -> Value {
    json!({ "name": "Night", "files_at_once": 2, "per_site": null, "bytes_per_sec": 500, "paused": false })
}

async fn made(rig: &Rig) -> Value {
    let answer = rig.post(QUEUES, &input()).await;
    assert_eq!(answer.status, 201, "{}", answer.body);
    answer.body
}

async fn put_order(rig: &Rig, queue: &str, tag: &str, ids: &[String]) -> Answer {
    let uri = format!("{QUEUES}/{queue}/order");
    let body = json!({ "ids": ids });
    rig.send(Method::PUT, &uri, &[("if-match", tag)], &body)
        .await
}

async fn patched(rig: &Rig, queue: &str, tag: Option<&str>, body: &Value) -> Answer {
    let uri = format!("{QUEUES}/{queue}");
    match tag {
        Some(tag) => {
            rig.send(Method::PATCH, &uri, &[("if-match", tag)], body)
                .await
        }
        None => rig.send(Method::PATCH, &uri, &[], body).await,
    }
}

/// Stores three queued downloads of the queue (`None` is the main one) and returns their ids.
async fn stored(rig: &Rig, queue: Option<&str>) -> Vec<String> {
    let mut ids = Vec::new();
    for name in ["/a.bin", "/b.bin", "/c.bin"] {
        let id = rig.fake.seed(name, 1);
        let mut snapshot = rig.fake.snapshot(&id);
        snapshot.plan.queue = queue.map(str::to_owned);
        rig.store.save(&snapshot, None, None).await.expect("save");
        ids.push(id);
    }
    ids
}

async fn waiting(rig: &Rig, queue: &str) -> Vec<String> {
    let query = Query {
        queue: Some(queue.to_owned()),
        states: vec![State::Queued],
        sort: Sort {
            by: SortBy::Place,
            down: false,
        },
        ..Query::default()
    };
    let page = rig.store.list(&query).await.expect("list");
    page.items.into_iter().map(|item| item.id).collect()
}

#[tokio::test]
async fn the_main_queue_exists_from_the_start() {
    let rig = rig().await;
    let answer = rig.get(QUEUES).await;
    assert_eq!(answer.status, 200);
    assert_eq!(
        answer.body,
        json!([{ "id": "main", "name": "Main", "files_at_once": 3, "per_site": null,
            "bytes_per_sec": null, "paused": false, "waiting": 0, "revision": 1 }])
    );
}

#[tokio::test]
async fn a_queue_is_made_listed_and_counts_what_waits() {
    let rig = rig().await;
    let queue = made(&rig).await;
    let id = queue["id"].as_str().unwrap().to_owned();
    assert!(id.starts_with("q_") && id.len() == 28, "{id}");
    assert_eq!(queue["revision"], 1);
    assert_eq!(queue["waiting"], 0);
    stored(&rig, Some(&id)).await;
    let all = rig.get(QUEUES).await.body;
    assert_eq!(all[0]["id"], "main");
    assert_eq!(all[1]["id"], id);
    assert_eq!(all[1]["waiting"], 3);
    assert_eq!(all[0]["waiting"], 0);
}

#[tokio::test]
async fn a_new_queue_answers_with_its_revision_as_etag() {
    let rig = rig().await;
    let answer = rig.post(QUEUES, &input()).await;
    assert_eq!(answer.header("etag"), "\"1\"");
}

#[tokio::test]
async fn a_queue_with_an_unusable_field_is_refused_with_the_name_of_the_field() {
    let rig = rig().await;
    let cases = [
        ("name", json!({ "name": "  " })),
        ("files_at_once", json!({ "files_at_once": 0 })),
        ("per_site", json!({ "per_site": 0 })),
        ("bytes_per_sec", json!({ "bytes_per_sec": -5 })),
    ];
    for (field, change) in cases {
        let mut body = input();
        body.as_object_mut()
            .unwrap()
            .extend(change.as_object().unwrap().clone());
        let answer = rig.post(QUEUES, &body).await;
        assert_eq!(answer.problem(422, "queue.invalid")["field"], field);
    }
    let damaged = rig.post(QUEUES, &json!({ "name": "x" })).await;
    assert_eq!(damaged.problem(422, "queue.invalid")["field"], "body");
    assert_eq!(rig.get(QUEUES).await.body.as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn a_change_needs_the_revision_and_sets_the_next_one() {
    let rig = rig().await;
    let id = made(&rig).await["id"].as_str().unwrap().to_owned();
    let body = json!({ "name": "Day", "per_site": 2, "bytes_per_sec": null, "paused": true });
    let answer = patched(&rig, &id, Some("\"1\""), &body).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    assert_eq!(answer.header("etag"), "\"2\"");
    assert_eq!(
        answer.body,
        json!({ "id": id, "name": "Day", "files_at_once": 2, "per_site": 2,
            "bytes_per_sec": null, "paused": true, "waiting": 0, "revision": 2 })
    );
    let old = patched(&rig, &id, Some("\"1\""), &body).await;
    assert_eq!(old.problem(412, "revision.old")["current"], "2");
    let none = patched(&rig, &id, None, &body).await;
    none.problem(428, "revision.missing");
}

#[tokio::test]
async fn a_change_of_a_missing_queue_or_with_a_bad_value_is_refused() {
    let rig = rig().await;
    let id = made(&rig).await["id"].as_str().unwrap().to_owned();
    let gone = patched(&rig, "q_none", Some("\"1\""), &json!({ "paused": true })).await;
    gone.problem(404, "queue.missing");
    let bad = patched(&rig, &id, Some("\"1\""), &json!({ "files_at_once": 0 })).await;
    assert_eq!(bad.problem(422, "queue.invalid")["field"], "files_at_once");
    let unknown = patched(&rig, &id, Some("\"1\""), &json!({ "colour": 1 })).await;
    assert_eq!(unknown.problem(422, "queue.invalid")["field"], "body");
    let same = rig.get(QUEUES).await.body;
    assert_eq!(same[1]["revision"], 1);
}

#[tokio::test]
async fn the_main_queue_cannot_be_deleted() {
    let rig = rig().await;
    let answer = rig.delete(&format!("{QUEUES}/main"), None).await;
    answer.problem(409, "queue.main");
    let gone = rig.delete(&format!("{QUEUES}/q_none"), None).await;
    gone.problem(404, "queue.missing");
}

#[tokio::test]
async fn deleting_a_queue_moves_its_downloads_to_the_main_queue() {
    let rig = rig().await;
    let id = made(&rig).await["id"].as_str().unwrap().to_owned();
    let ids = stored(&rig, Some(&id)).await;
    put_order(&rig, &id, "\"1\"", &ids).await;
    let answer = rig.delete(&format!("{QUEUES}/{id}"), None).await;
    assert_eq!(answer.status, 204);
    let all = rig.get(QUEUES).await.body;
    assert_eq!(all.as_array().unwrap().len(), 1);
    assert_eq!(all[0]["waiting"], 3);
    assert!(waiting(&rig, &id).await.is_empty());
    assert_eq!(waiting(&rig, "main").await.len(), 3);
    let moved = rig.store.one(&ids[0]).await.unwrap().unwrap();
    assert_eq!(moved.plan.queue, None);
}

// AC1
#[tokio::test]
async fn ac1_the_second_of_two_clients_with_an_old_etag_gets_412() {
    let rig = rig().await;
    let id = made(&rig).await["id"].as_str().unwrap().to_owned();
    let ids = stored(&rig, Some(&id)).await;
    let one = patched(&rig, &id, Some("\"1\""), &json!({ "paused": true })).await;
    assert_eq!(one.header("etag"), "\"2\"");
    let first = put_order(&rig, &id, "\"2\"", &ids).await;
    assert_eq!(first.status, 200, "{}", first.body);
    assert_eq!(first.header("etag"), "\"3\"");
    let second = put_order(&rig, &id, "\"2\"", &ids).await;
    assert_eq!(second.problem(412, "revision.old")["current"], "3");
}

// AC2
#[tokio::test]
async fn ac2_the_list_by_place_returns_the_order_that_was_sent() {
    let rig = rig().await;
    let ids = stored(&rig, None).await;
    let (a, b, c) = (ids[0].clone(), ids[1].clone(), ids[2].clone());
    assert_eq!(
        waiting(&rig, "main").await,
        [a.clone(), b.clone(), c.clone()]
    );
    let answer = put_order(&rig, "main", "\"1\"", &[c.clone(), a.clone(), b.clone()]).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    assert_eq!(answer.body["revision"], 2);
    assert_eq!(answer.body["waiting"], 3);
    assert_eq!(
        waiting(&rig, "main").await,
        [c.clone(), a.clone(), b.clone()]
    );
    let part = put_order(&rig, "main", "\"2\"", std::slice::from_ref(&b)).await;
    assert_eq!(part.status, 200);
    assert_eq!(waiting(&rig, "main").await, [b, c, a]);
}

#[tokio::test]
async fn an_order_with_a_stranger_or_a_repeat_or_for_a_missing_queue_is_refused() {
    let rig = rig().await;
    let id = made(&rig).await["id"].as_str().unwrap().to_owned();
    let ids = stored(&rig, None).await;
    let stranger = put_order(&rig, "main", "\"1\"", &["dl_x".to_owned()]).await;
    assert_eq!(stranger.problem(422, "queue.invalid")["field"], "ids");
    let twice = put_order(&rig, "main", "\"1\"", &[ids[0].clone(), ids[0].clone()]).await;
    assert_eq!(twice.problem(422, "queue.invalid")["field"], "ids");
    let other = put_order(&rig, &id, "\"1\"", &ids).await;
    assert_eq!(other.problem(422, "queue.invalid")["field"], "ids");
    let gone = put_order(&rig, "q_none", "\"1\"", &ids).await;
    gone.problem(404, "queue.missing");
    let uri = format!("{QUEUES}/main/order");
    let no_tag = rig
        .send(Method::PUT, &uri, &[], &json!({ "ids": [] }))
        .await;
    no_tag.problem(428, "revision.missing");
    let bad = rig
        .send(
            Method::PUT,
            &uri,
            &[("if-match", "\"1\"")],
            &json!({ "x": 1 }),
        )
        .await;
    assert_eq!(bad.problem(422, "queue.invalid")["field"], "body");
    assert_eq!(rig.get(QUEUES).await.body[0]["revision"], 1);
}

#[tokio::test]
async fn every_change_tells_a_changed_event_and_a_delete_tells_a_removed_one() {
    let rig = rig().await;
    let id = made(&rig).await["id"].as_str().unwrap().to_owned();
    patched(&rig, &id, Some("\"1\""), &json!({ "paused": true })).await;
    put_order(&rig, &id, "\"2\"", &[]).await;
    rig.delete(&format!("{QUEUES}/{id}"), None).await;
    let all = stored_events(&rig.state.pool).await.unwrap();
    let events: Vec<Event> = all.into_iter().map(|stored| stored.event).collect();
    let changed = |revision| Event::Changed {
        id: id.clone(),
        revision,
    };
    assert_eq!(
        events,
        [
            changed(1),
            changed(2),
            changed(3),
            Event::Removed { id: id.clone() }
        ]
    );
}
