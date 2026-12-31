//! Tags, note and source page in the running engine: PATCH stores them, GET shows them, removing
//! the download takes them away.
use serde_json::{Value, json};

use crate::rig::{Engine, Plan, Script};

/// Sends a change of a download with the revision the client read.
async fn change(engine: &Engine, id: &str, body: &Value) -> (u16, Value) {
    let revision = engine.item(id).await["revision"].as_u64().unwrap();
    let tag = format!("If-Match: \"{revision}\"\r\n");
    let path = format!("/downloads/{id}");
    engine.call_with("PATCH", &path, Some(body), &tag).await
}

/// Takes a download out of the list with the revision the client read.
async fn delete(engine: &Engine, id: &str) -> u16 {
    let revision = engine.item(id).await["revision"].as_u64().unwrap();
    let tag = format!("If-Match: \"{revision}\"\r\n");
    let path = format!("/downloads/{id}");
    engine.call_with("DELETE", &path, None, &tag).await.0
}

/// Adds a download that does not start, so its revision stays as it was read.
async fn add(engine: &Engine, link: &str) -> String {
    let body = json!({"url": link, "desired_state": "paused"});
    let (status, item) = engine.call("POST", "/downloads", Some(&body)).await;
    assert_eq!(status, 201, "{item}");
    item["id"].as_str().unwrap().to_owned()
}

async fn engine() -> Engine {
    Engine::start(&Script::new(Plan::file(10))).await
}

#[tokio::test]
async fn patch_sets_tags_and_a_note_and_get_and_tags_show_them_ac1() {
    let engine = engine().await;
    let id = add(&engine, "fake://host/a.bin").await;
    let body = json!({"tags": ["b", "a"], "note": "for later"});
    let (status, patched) = change(&engine, &id, &body).await;
    assert_eq!(status, 200, "{patched}");
    assert_eq!(patched["tags"], json!(["a", "b"]));
    assert_eq!(patched["note"], "for later");
    let item = engine.item(&id).await;
    assert_eq!(item["tags"], json!(["a", "b"]));
    assert_eq!(item["note"], "for later");
    let (status, tags) = engine.call("GET", "/tags", None).await;
    assert_eq!(status, 200, "{tags}");
    assert_eq!(
        tags,
        json!([{"name": "a", "count": 1}, {"name": "b", "count": 1}])
    );
    let (_, page) = engine.call("GET", "/downloads", None).await;
    assert_eq!(page["items"][0]["tags"], json!(["a", "b"]));
    engine.end().await;
}

#[tokio::test]
async fn the_source_page_is_kept_and_an_empty_one_takes_it_away_ac1() {
    let engine = engine().await;
    let id = add(&engine, "fake://host/a.bin").await;
    let page = json!({"page_url": "https://example.com/post"});
    let (status, patched) = change(&engine, &id, &page).await;
    assert_eq!(status, 200, "{patched}");
    assert_eq!(
        engine.item(&id).await["page_url"],
        "https://example.com/post"
    );
    change(&engine, &id, &json!({"page_url": ""})).await;
    assert_eq!(engine.item(&id).await["page_url"], Value::Null);
    engine.end().await;
}

#[tokio::test]
async fn a_bad_tag_is_refused_and_nothing_is_stored_ac1() {
    let engine = engine().await;
    let id = add(&engine, "fake://host/a.bin").await;
    let body = json!({"tags": ["ok", " "], "note": "x"});
    let (status, problem) = change(&engine, &id, &body).await;
    assert_eq!(status, 422, "{problem}");
    assert_eq!(problem["code"], "tag.empty");
    let item = engine.item(&id).await;
    assert_eq!(item["tags"], json!([]));
    assert_eq!(item["note"], "");
    engine.end().await;
}

#[tokio::test]
async fn removing_a_download_takes_its_tags_and_note_away_ac2() {
    let engine = engine().await;
    let id = add(&engine, "fake://host/a.bin").await;
    let other = add(&engine, "fake://host/b.bin").await;
    let both = json!({"tags": ["a", "b"], "note": "n"});
    change(&engine, &id, &both).await;
    change(&engine, &other, &json!({"tags": ["a"]})).await;
    assert_eq!(delete(&engine, &id).await, 204);
    let (_, tags) = engine.call("GET", "/tags", None).await;
    assert_eq!(tags, json!([{"name": "a", "count": 1}]));
    assert_eq!(delete(&engine, &other).await, 204);
    let (status, tags) = engine.call("GET", "/tags", None).await;
    assert_eq!((status, tags), (200, json!([])));
    engine.end().await;
}

#[tokio::test]
async fn a_bulk_removal_takes_the_tags_away_too_ac2() {
    let engine = engine().await;
    let id = add(&engine, "fake://host/a.bin").await;
    change(&engine, &id, &json!({"tags": ["a"]})).await;
    let op = json!({"action": "remove", "ids": [id]});
    let (status, started) = engine.call("POST", "/operations", Some(&op)).await;
    assert_eq!(status, 202, "{started}");
    assert_eq!(started["state"], "done", "{started}");
    let (_, left) = engine.call("GET", "/tags", None).await;
    assert_eq!(left, json!([]));
    engine.end().await;
}
