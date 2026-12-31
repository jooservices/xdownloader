//! Categories in the running engine: the routes answer and a finished file lands in its folder.
use serde_json::json;

use crate::rig::{Engine, Plan, Script, content};

#[tokio::test]
async fn categories_are_listed_by_the_running_engine_ac1() {
    let engine = Engine::sorting(&Script::new(Plan::file(10))).await;
    let (status, body) = engine.call("GET", "/categories", None).await;
    assert_eq!(status, 200, "{body}");
    let text = body.to_string();
    for name in ["Video", "Nhạc", "Tài liệu", "Phần mềm", "File nén", "Khác"] {
        assert!(text.contains(name), "{name} missing in {text}");
    }
    engine.end().await;
}

#[tokio::test]
async fn a_finished_mp4_is_in_the_folder_of_its_category_ac2() {
    let script = Script::new(Plan::file(1000));
    let engine = Engine::sorting(&script).await;
    let id = engine.add("fake://host/a.mp4").await;
    let item = engine.until(&id, "completed").await;
    assert_eq!(item["target"]["folder"], "Video", "{item}");
    assert_eq!(
        std::fs::read(engine.folder().join("Video").join("a.mp4")).unwrap(),
        content(1000)
    );
    assert!(!engine.folder().join("a.mp4").exists());
    engine.end().await;
}

#[tokio::test]
async fn a_folder_chosen_by_the_user_is_kept_ac2() {
    let engine = Engine::sorting(&Script::new(Plan::file(100))).await;
    std::fs::create_dir_all(engine.folder().join("mine")).unwrap();
    let body = json!({"url": "fake://host/a.mp4", "target": {"folder": "mine"}});
    let (status, item) = engine.call("POST", "/downloads", Some(&body)).await;
    assert_eq!(status, 201, "{item}");
    let id = item["id"].as_str().unwrap();
    engine.until(id, "completed").await;
    assert_eq!(engine.saved("mine/a.mp4"), content(100));
    engine.end().await;
}

#[tokio::test]
async fn a_file_of_no_known_type_goes_to_the_last_category_ac2() {
    let engine = Engine::sorting(&Script::new(Plan::file(100))).await;
    let id = engine.add("fake://host/a.unknownx").await;
    engine.until(&id, "completed").await;
    assert_eq!(engine.saved("Khác/a.unknownx"), content(100));
    engine.end().await;
}
