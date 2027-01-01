//! The files inside a ZIP that is still loading: `GET` and `PATCH /downloads/{id}/files`
//! (XDWL-544). The server serves a virtual ZIP, so a file of 3 GB needs no memory.
use std::sync::atomic::Ordering;

use serde_json::{Value, json};

use crate::rig::{Body, Ending, Engine, Plan, Script, byte};

const LINK: &str = "fake://host/a.bin";
const NAMES: [&str; 3] = ["big/one.bin", "big/two.bin", "readme.txt"];
/// What a listing may cost on the wire, apart from the download itself.
const EXTRA: u64 = 1_000_000;

/// The byte at a position of a ZIP of `total` bytes with these stored files: the packed data is
/// the fake file, the central directory and the end record are at the end.
fn zip(names: &[&str], total: u64, damaged: bool) -> Body {
    let names: Vec<String> = names.iter().map(|name| (*name).to_owned()).collect();
    let length = |name: &String| 46 + name.len() as u64;
    let dir_len: u64 = names.iter().map(length).sum();
    let dir_at = total - dir_len - 22;
    let step = dir_at / names.len() as u64;
    let mut tail = Vec::new();
    for (n, name) in names.iter().enumerate() {
        let size = u32::try_from(step - 30 - name.len() as u64).unwrap();
        let mut record = vec![0_u8; 46];
        let signature: &[u8] = if damaged && n == 0 {
            b"PK\x01\x03"
        } else {
            b"PK\x01\x02"
        };
        record[..4].copy_from_slice(signature);
        record[20..24].copy_from_slice(&size.to_le_bytes());
        record[24..28].copy_from_slice(&size.to_le_bytes());
        record[28..30].copy_from_slice(&u16::try_from(name.len()).unwrap().to_le_bytes());
        record[42..46].copy_from_slice(&u32::try_from(n as u64 * step).unwrap().to_le_bytes());
        tail.extend(record);
        tail.extend(name.as_bytes());
    }
    let mut end = vec![0_u8; 22];
    end[..4].copy_from_slice(b"PK\x05\x06");
    end[8..10].copy_from_slice(&u16::try_from(names.len()).unwrap().to_le_bytes());
    end[10..12].copy_from_slice(&u16::try_from(names.len()).unwrap().to_le_bytes());
    end[12..16].copy_from_slice(&u32::try_from(dir_len).unwrap().to_le_bytes());
    end[16..20].copy_from_slice(&u32::try_from(dir_at).unwrap().to_le_bytes());
    tail.extend(end);
    std::sync::Arc::new(move |position| {
        if position >= dir_at {
            tail[usize::try_from(position - dir_at).unwrap()]
        } else {
            byte(position)
        }
    })
}

fn script(total: u64, body: Option<Body>, after: Option<(u64, Ending)>) -> std::sync::Arc<Script> {
    let mut plan = Plan::file(total);
    plan.body = body;
    plan.after = after;
    Script::new(plan)
}

async fn files(engine: &Engine, id: &str) -> (u16, Value) {
    engine
        .call("GET", &format!("/downloads/{id}/files"), None)
        .await
}

async fn choose(engine: &Engine, id: &str, paths: &[&str], selected: bool) -> (u16, Value) {
    let body = json!({"paths": paths, "selected": selected});
    engine
        .call("PATCH", &format!("/downloads/{id}/files"), Some(&body))
        .await
}

fn names(list: &Value) -> Vec<&str> {
    list.as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["path"].as_str().unwrap())
        .collect()
}

/// A small ZIP whose download is paused with most of it on the disk.
async fn paused_zip(damaged: bool) -> (Engine, String) {
    let body = zip(&NAMES, 100_000, damaged);
    let script = script(100_000, Some(body), Some((70_000, Ending::Hang)));
    Engine::paused_at(&script, 70_000).await
}

#[tokio::test]
async fn a_zip_at_one_percent_lists_its_files_and_costs_under_a_megabyte_ac1() {
    let total = 3_000_000_000;
    let script = script(
        total,
        Some(zip(&NAMES, total, false)),
        Some((30_000_000, Ending::Hang)),
    );
    let (engine, id) = Engine::paused_at(&script, 30_000_000).await;
    let before = script.sent.load(Ordering::SeqCst);

    let (status, list) = files(&engine, &id).await;

    assert_eq!(status, 200, "{list}");
    assert_eq!(names(&list), NAMES);
    let first = &list[0];
    let (size, done) = (
        first["size"].as_u64().unwrap(),
        first["done"].as_u64().unwrap(),
    );
    assert!(size > 900_000_000, "{first}");
    assert!(done > 0 && done < size / 10, "{first}");
    assert_eq!(first["selected"], true);
    assert_eq!(first["encrypted"], false);
    assert_eq!(list[2]["done"], 0);
    let extra = script.sent.load(Ordering::SeqCst) - before;
    assert!(extra > 0 && extra < EXTRA, "{extra} bytes");
    let asked = script.ranges();
    assert!(asked.iter().any(|range| range.end == total), "{asked:?}");

    let (again, _) = files(&engine, &id).await;
    assert_eq!(again, 200);
    assert_eq!(script.sent.load(Ordering::SeqCst) - before, extra);
    engine.end().await;
}

#[tokio::test]
async fn a_broken_central_directory_is_zip_damaged_ac2() {
    let (engine, id) = paused_zip(true).await;

    let (status, problem) = files(&engine, &id).await;

    assert_eq!(status, 422, "{problem}");
    assert_eq!(problem["code"], "zip.damaged");
    engine.end().await;
}

#[tokio::test]
async fn a_zip_that_is_still_running_is_listed() {
    let body = zip(&NAMES, 100_000, false);
    let script = script(100_000, Some(body), Some((70_000, Ending::Hang)));
    let engine = Engine::start(&script).await;
    let id = engine.add(LINK).await;
    engine.sent(70_000).await;

    let (status, list) = files(&engine, &id).await;

    assert_eq!(status, 200, "{list}");
    assert_eq!(names(&list), NAMES);
    engine.end().await;
}

#[tokio::test]
async fn a_finished_zip_is_listed_from_the_disk_and_a_damaged_one_is_refused() {
    for (damaged, status) in [(false, 200), (true, 422)] {
        let script = script(5_000, Some(zip(&NAMES, 5_000, damaged)), None);
        let engine = Engine::start(&script).await;
        let id = engine.add(LINK).await;
        engine.until(&id, "completed").await;

        let (got, list) = files(&engine, &id).await;

        assert_eq!(got, status, "{list}");
        if damaged {
            assert_eq!(list["code"], "zip.damaged");
        } else {
            assert_eq!(names(&list), NAMES);
            assert!(
                list.as_array()
                    .unwrap()
                    .iter()
                    .all(|e| e["done"] == e["size"])
            );
        }
        assert_eq!(script.ranges().len(), 1, "nothing is asked from the server");
        engine.end().await;
    }
}

#[tokio::test]
async fn a_file_that_is_no_zip_is_zip_not_a_zip() {
    let script = script(1_000, None, None);
    let engine = Engine::start(&script).await;
    let id = engine.add(LINK).await;
    engine.until(&id, "completed").await;

    let (status, problem) = files(&engine, &id).await;

    assert_eq!(status, 422, "{problem}");
    assert_eq!(problem["code"], "zip.not_a_zip");
    engine.end().await;
}

#[tokio::test]
async fn a_download_that_has_not_been_probed_is_zip_not_a_zip_and_an_unknown_one_is_missing() {
    let engine = Engine::start(&script(1_000, None, None)).await;
    let body = json!({"url": LINK, "desired_state": "paused"});
    let (status, item) = engine.call("POST", "/downloads", Some(&body)).await;
    assert_eq!(status, 201, "{item}");
    let id = item["id"].as_str().unwrap();

    let (status, problem) = files(&engine, id).await;
    assert_eq!(
        (status, problem["code"].as_str()),
        (422, Some("zip.not_a_zip"))
    );
    let (status, problem) = files(&engine, "dl_none").await;
    assert_eq!(
        (status, problem["code"].as_str()),
        (404, Some("download.missing"))
    );
    let (status, problem) = choose(&engine, "dl_none", &["a"], true).await;
    assert_eq!(
        (status, problem["code"].as_str()),
        (404, Some("download.missing"))
    );
    engine.end().await;
}

#[tokio::test]
async fn files_are_chosen_and_the_choice_is_kept() {
    let (engine, id) = paused_zip(false).await;

    let (status, list) = choose(&engine, &id, &["big/two.bin", "readme.txt"], false).await;
    assert_eq!(status, 200, "{list}");
    let selected: Vec<_> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["selected"].clone())
        .collect();
    assert_eq!(selected, [json!(true), json!(false), json!(false)]);
    assert_eq!(files(&engine, &id).await.1, list);

    let (status, list) = choose(&engine, &id, &["readme.txt"], true).await;
    assert_eq!(status, 200, "{list}");
    assert_eq!(list[2]["selected"], true);
    assert_eq!(list[1]["selected"], false);
    engine.end().await;
}

#[tokio::test]
async fn a_choice_that_leaves_nothing_or_names_no_file_is_files_none() {
    let (engine, id) = paused_zip(false).await;
    let cases: [(&[&str], bool); 3] = [(&NAMES, false), (&["missing.txt"], true), (&[], true)];
    for (paths, selected) in cases {
        let (status, problem) = choose(&engine, &id, paths, selected).await;
        assert_eq!(
            (status, problem["code"].as_str()),
            (422, Some("files.none")),
            "{paths:?}"
        );
    }
    let (_, list) = files(&engine, &id).await;
    assert!(
        list.as_array()
            .unwrap()
            .iter()
            .all(|e| e["selected"] == true)
    );
    engine.end().await;
}

#[tokio::test]
async fn the_choice_of_a_finished_download_is_files_fixed() {
    let script = script(5_000, Some(zip(&NAMES, 5_000, false)), None);
    let engine = Engine::start(&script).await;
    let id = engine.add(LINK).await;
    engine.until(&id, "completed").await;

    let (status, problem) = choose(&engine, &id, &["readme.txt"], false).await;

    assert_eq!(
        (status, problem["code"].as_str()),
        (409, Some("files.fixed"))
    );
    engine.end().await;
}

#[tokio::test]
async fn a_body_that_is_not_a_choice_is_refused() {
    let (engine, id) = paused_zip(false).await;

    let body = json!({"paths": "readme.txt", "selected": true});
    let (status, problem) = engine
        .call("PATCH", &format!("/downloads/{id}/files"), Some(&body))
        .await;

    assert_eq!(
        (status, problem["code"].as_str()),
        (422, Some("link.invalid"))
    );
    engine.end().await;
}
