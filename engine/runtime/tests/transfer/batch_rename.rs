//! A numbered pattern adds one bundle. A bulk rename can be previewed, applied and undone.
use serde_json::{Value, json};

use crate::rig::{Engine, Plan, Script, content};

const LINK: &str = "fake://host/file[1-3].bin";

async fn listed(engine: &Engine) -> Vec<Value> {
    let (status, page) = engine.call("GET", "/downloads", None).await;
    assert_eq!(status, 200, "{page}");
    page["items"].as_array().expect("items").clone()
}

async fn by_name(engine: &Engine) -> Vec<(String, String)> {
    let mut rows: Vec<(String, String)> = listed(engine)
        .await
        .into_iter()
        .map(|row| {
            (
                row["name"].as_str().unwrap().to_owned(),
                row["id"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    rows.sort();
    rows
}

#[tokio::test]
async fn a_numbered_pattern_adds_three_downloads_in_one_group() {
    let script = Script::new(Plan::file(16));
    let engine = Engine::start(&script).await;
    let body = json!({"url": LINK, "desired_state": "paused"});
    let (status, first) = engine.call("POST", "/downloads", Some(&body)).await;
    assert_eq!(status, 201, "{first}");
    let items = listed(&engine).await;
    assert_eq!(items.len(), 3);
    let group = first["group"].as_str().expect("a group");
    assert!(group.starts_with("grp_"));
    assert!(items.iter().all(|row| row["group"] == group));
    let mut names: Vec<_> = items
        .iter()
        .map(|row| row["name"].as_str().unwrap().to_owned())
        .collect();
    names.sort();
    assert_eq!(names, ["file1.bin", "file2.bin", "file3.bin"]);
    let (_, groups) = engine.call("GET", "/groups", None).await;
    let named = groups
        .as_array()
        .unwrap()
        .iter()
        .any(|group| group["id"] == first["group"] && group["name"] == LINK);
    assert!(named, "{groups}");
    engine.end().await;
}

async fn finished() -> Engine {
    let script = Script::new(Plan::file(16));
    let engine = Engine::start(&script).await;
    let body = json!({"url": LINK, "desired_state": "running"});
    let (status, item) = engine.call("POST", "/downloads", Some(&body)).await;
    assert_eq!(status, 201, "{item}");
    for (_, id) in by_name(&engine).await {
        engine.until(&id, "completed").await;
    }
    engine
}

fn ids_of(rows: &[(String, String)]) -> Vec<String> {
    rows.iter().map(|(_, id)| id.clone()).collect()
}

#[tokio::test]
async fn a_dry_run_lists_three_new_names_and_leaves_the_files() {
    let engine = finished().await;
    let rows = by_name(&engine).await;
    let body = json!({
        "action": "rename",
        "pattern": "clip-{n}",
        "dry_run": true,
        "ids": ids_of(&rows),
    });
    let (status, operation) = engine.call("POST", "/operations", Some(&body)).await;
    assert_eq!(status, 202, "{operation}");
    assert!(operation["undo_until"].is_null());
    let plan = operation["plan"].as_array().unwrap();
    assert_eq!(plan.len(), 3);
    assert_eq!(plan[0]["from"], "file1.bin");
    assert_eq!(plan[0]["to"], "clip-1.bin");
    assert_eq!(plan[0]["conflict"], false);
    assert_eq!(plan[2]["to"], "clip-3.bin");
    assert_eq!(engine.saved("file1.bin"), content(16));
    assert!(!engine.folder().join("clip-1.bin").exists());
    engine.end().await;
}

#[tokio::test]
async fn an_apply_renames_the_files_and_undo_restores_them() {
    let engine = finished().await;
    let rows = by_name(&engine).await;
    let body = json!({"action": "rename", "pattern": "clip-{n}", "ids": ids_of(&rows)});
    let (status, operation) = engine.call("POST", "/operations", Some(&body)).await;
    assert_eq!(status, 202, "{operation}");
    assert!(operation["undo_until"].is_string());
    assert_eq!(engine.saved("clip-1.bin"), content(16));
    assert_eq!(engine.saved("clip-3.bin"), content(16));
    assert!(!engine.folder().join("file1.bin").exists());
    let shown = engine.item(&rows[0].1).await;
    assert_eq!(shown["name"], "clip-1.bin");
    let id = operation["id"].as_str().unwrap();
    let (status, back) = engine
        .call(
            "POST",
            &format!("/operations/{id}/reversals"),
            Some(&json!({})),
        )
        .await;
    assert_eq!(status, 202, "{back}");
    assert_eq!(engine.saved("file1.bin"), content(16));
    assert_eq!(engine.saved("file3.bin"), content(16));
    assert!(!engine.folder().join("clip-1.bin").exists());
    assert_eq!(engine.item(&rows[0].1).await["name"], "file1.bin");
    engine.end().await;
}
