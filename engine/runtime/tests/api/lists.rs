//! `/exports` and `/imports`: the download list written to a file and read again.
//!
//! AC1: a list that is written and read on another computer has the same links, folders, names
//! and plans. AC2: a file of a newer version is refused with `import.newer` before anything is
//! added.
use std::time::Duration;

use axum::http::Method;
use bytes::Bytes;
use serde_json::{Value, json};
use xd_core::control::{Desired, Plan, State};
use xd_core::source::Request;

use crate::common::{Answer, Parts, Rig, link, rig, rig_with};

const EXPORTS: &str = "/api/v1/exports";
const IMPORTS: &str = "/api/v1/imports";

async fn on_disk() -> Rig {
    rig_with(Parts {
        real_disk: true,
        ..Parts::default()
    })
    .await
}

/// A text as the body of a request: the client says nothing about its type.
async fn send_text(rig: &Rig, uri: &str, text: impl Into<Bytes>) -> Answer {
    rig.call(Method::POST, uri, &[], Some(text.into())).await
}

const BOUNDARY: &str = "xdl-boundary-554";

/// A multipart body with one part for each `(field, file name, content)`.
fn multipart(parts: &[(&str, Option<&str>, &str)]) -> Bytes {
    let mut body = String::new();
    for (field, file, content) in parts {
        body.push_str(&format!("--{BOUNDARY}\r\n"));
        let file = file.map_or_else(String::new, |name| format!("; filename=\"{name}\""));
        body.push_str(&format!(
            "Content-Disposition: form-data; name=\"{field}\"{file}\r\n\r\n{content}\r\n"
        ));
    }
    body.push_str(&format!("--{BOUNDARY}--\r\n"));
    Bytes::from(body)
}

async fn send_multipart(rig: &Rig, body: Bytes) -> Answer {
    let kind = format!("multipart/form-data; boundary={BOUNDARY}");
    let headers = [("content-type", kind.as_str())];
    rig.call(Method::POST, IMPORTS, &headers, Some(body)).await
}

/// The preview without its id, which differs for every call.
fn without_id(mut answer: Answer) -> Value {
    assert_eq!(answer.status, 201, "{}", answer.body);
    answer.body.as_object_mut().expect("a preview").remove("id");
    answer.body
}

async fn add_with(rig: &Rig, path: &str, folder: &str, name: Option<&str>, plan: &Value) {
    let body = json!({
        "url": link(path),
        "target": { "folder": folder, "name": name },
        "plan": plan,
    });
    let answer = rig.post("/api/v1/downloads", &body).await;
    assert_eq!(answer.status, 201, "{}", answer.body);
}

/// Three downloads in two folders with limits.
async fn three(rig: &Rig) {
    let fast = json!({"connections": 8, "bytes_per_sec": 500_000, "queue": null, "priority": 1});
    let slow = json!({"connections": null, "bytes_per_sec": 64_000, "queue": null, "priority": -1});
    add_with(
        rig,
        "/one.zip",
        "Work/Tools",
        Some("first, the \"one\".zip"),
        &fast,
    )
    .await;
    add_with(rig, "/two.iso", "Work/Tools", None, &slow).await;
    add_with(rig, "/three.bin", "Films", None, &json!({})).await;
}

async fn export(rig: &Rig, format: &str) -> String {
    let answer = rig
        .post(EXPORTS, &json!({"kind": "downloads", "format": format}))
        .await;
    assert_eq!(answer.status, 201, "{}", answer.body);
    let file = answer.body["file"].as_str().expect("a file").to_owned();
    assert!(file.starts_with("xdownloader-list-"), "{file}");
    assert!(!file.contains('\\') && !file.starts_with('/'), "{file}");
    std::fs::read_to_string(rig.folder.join(&file)).expect("the file is in the download folder")
}

/// What a download has that the file keeps.
fn kept(rig: &Rig) -> Vec<(String, String, Option<String>, Plan)> {
    let all = rig.fake.all.lock().expect("the downloads");
    all.iter()
        .map(|item| {
            let (target, plan) = (item.target.clone(), item.plan.clone());
            (item.request.link.clone(), target.folder, target.name, plan)
        })
        .collect()
}

async fn applied(rig: &Rig, text: &str, duplicates: &str) -> Answer {
    let shown = send_text(rig, IMPORTS, text.to_owned()).await;
    assert_eq!(shown.status, 201, "{}", shown.body);
    let id = shown.body["id"].as_str().expect("an id").to_owned();
    let uri = format!("{IMPORTS}/{id}/applications");
    rig.post(&uri, &json!({ "duplicates": duplicates })).await
}

// AC1
#[tokio::test]
async fn ac1_three_downloads_two_folders_and_limits_are_equal_on_an_empty_engine() {
    let first = on_disk().await;
    three(&first).await;
    let text = export(&first, "json").await;

    let second = rig().await;
    let shown = send_text(&second, IMPORTS, text.clone()).await;
    assert_eq!(shown.status, 201, "{}", shown.body);
    assert_eq!(shown.body["total"], 3);
    assert_eq!(shown.body["duplicates"], 0);
    assert_eq!(shown.body["invalid"], json!([]));
    assert_eq!(shown.body["not_supported"], json!([]));
    assert!(
        second.fake.all.lock().unwrap().is_empty(),
        "a preview adds nothing"
    );

    let answer = applied(&second, &text, "skip").await;
    assert_eq!(answer.status, 202, "{}", answer.body);
    assert_eq!(answer.body["state"], "done");
    assert_eq!(answer.body["total"], 3);
    let results = answer.body["results"].as_array().expect("results");
    assert!(results.iter().all(|item| item["ok"] == true), "{results:?}");
    assert_eq!(kept(&second), kept(&first));
    let all = second.fake.all.lock().unwrap();
    assert!(all.iter().all(|item| item.state == State::Queued));
    let group = all[0].group.clone().expect("three links share a bundle");
    assert!(all.iter().all(|item| item.group.as_ref() == Some(&group)));
}

// AC1
#[tokio::test]
async fn ac1_the_csv_file_brings_links_folders_and_names_back() {
    let first = on_disk().await;
    three(&first).await;
    let text = export(&first, "csv").await;
    assert!(
        text.starts_with("url,folder,name,size,state,added_at\n"),
        "{text}"
    );
    assert!(text.contains("Work/Tools"), "{text}");

    let second = rig().await;
    let answer = applied(&second, &text, "skip").await;
    assert_eq!(answer.status, 202, "{}", answer.body);
    let plain = |all: Vec<(String, String, Option<String>, Plan)>| -> Vec<_> {
        all.into_iter().map(|(a, b, c, _)| (a, b, c)).collect()
    };
    assert_eq!(plain(kept(&second)), plain(kept(&first)));
}

// AC1
#[tokio::test]
async fn ac1_a_list_of_links_is_imported_one_per_line() {
    let rig = rig().await;
    let text = format!("# list\n{}\n{}\n", link("/a.bin"), link("/b[1-2].bin"));
    let answer = applied(&rig, &text, "add").await;
    assert_eq!(answer.status, 202, "{}", answer.body);
    assert_eq!(answer.body["total"], 3);
    assert_eq!(kept(&rig).len(), 3);
}

// AC2
#[tokio::test]
async fn ac2_a_file_of_version_2_is_422_import_newer_and_nothing_was_added() {
    let rig = rig().await;
    let text = json!({"version": 2, "items": [{"url": link("/x.bin"), "anything": 1}]});
    let answer = send_text(&rig, IMPORTS, text.to_string()).await;
    let values = answer.problem(422, "import.newer");
    assert_eq!(values["version"], "2");
    assert!(rig.fake.all.lock().unwrap().is_empty());
    let uri = format!("{IMPORTS}/imp_none/applications");
    let again = rig.post(&uri, &json!({"duplicates": "add"})).await;
    again.problem(404, "import.missing");
    assert!(rig.fake.all.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_body_that_is_not_a_list_is_import_invalid() {
    let rig = rig().await;
    for text in ["{\"version\": 1}", "{", "   ", "# nothing\n"] {
        let answer = send_text(&rig, IMPORTS, text).await;
        answer.problem(422, "import.invalid");
    }
    let bytes: &'static [u8] = &[0xff, 0xfe, 0x00];
    let answer = send_text(&rig, IMPORTS, bytes).await;
    answer.problem(422, "import.invalid");
}

#[tokio::test]
async fn too_many_links_are_refused() {
    let rig = rig().await;
    let text = format!("{}[0-10000]\n", link("/f"));
    let answer = send_text(&rig, IMPORTS, text).await;
    let values = answer.problem(422, "batch.too_many");
    assert_eq!(values["limit"], "10000");
}

#[tokio::test]
async fn the_preview_counts_duplicates_names_bad_lines_and_foreign_fields() {
    let rig = rig().await;
    rig.fake.seed("/have.bin", 1);
    let text = json!({
        "version": 1,
        "extra": true,
        "items": [
            {"url": link("/have.bin"), "folder": "", "name": null, "plan": null, "cookies": "SID=1"},
            {"url": link("/new.bin"), "folder": "", "name": null, "plan": null},
            {"url": link("/new.bin"), "folder": "", "name": null, "plan": null},
            {"url": link("/up.bin"), "folder": "../up", "name": null, "plan": null},
            {"url": "not a link", "folder": "", "name": null, "plan": null},
            {"url": "ftp//missing-scheme", "folder": "", "name": null, "plan": null},
        ]
    });
    let answer = send_text(&rig, IMPORTS, text.to_string()).await;
    assert_eq!(answer.status, 201, "{}", answer.body);
    assert_eq!(answer.body["total"], 3);
    assert_eq!(answer.body["duplicates"], 2);
    assert_eq!(
        answer.body["invalid"],
        json!([
            "item 5: not a link",
            "item 4: folder.not_allowed",
            "item 6: link.invalid",
        ])
    );
    assert_eq!(answer.body["not_supported"], json!(["cookies", "extra"]));
    assert!(!answer.body.to_string().contains("SID=1"));
}

#[tokio::test]
async fn skip_leaves_out_the_links_that_the_list_has_and_add_keeps_them() {
    let rig = rig().await;
    rig.fake.seed("/have.bin", 1);
    let text = format!(
        "{}\n{}\n{}\n",
        link("/have.bin"),
        link("/new.bin"),
        link("/new.bin")
    );

    let skipped = applied(&rig, &text, "skip").await;
    assert_eq!(skipped.status, 202, "{}", skipped.body);
    assert_eq!(skipped.body["total"], 1);
    assert_eq!(rig.fake.all.lock().unwrap().len(), 2);

    let all = applied(&rig, &text, "add").await;
    assert_eq!(all.body["total"], 3);
    assert_eq!(rig.fake.all.lock().unwrap().len(), 5);
}

#[tokio::test]
async fn a_single_link_makes_no_bundle_and_a_used_preview_is_gone() {
    let rig = rig().await;
    let shown = send_text(&rig, IMPORTS, link("/only.bin")).await;
    let id = shown.body["id"].as_str().expect("an id").to_owned();
    let uri = format!("{IMPORTS}/{id}/applications");
    let done = rig.post(&uri, &json!({"duplicates": "skip"})).await;
    assert_eq!(done.status, 202, "{}", done.body);
    assert_eq!(
        done.header("location"),
        format!("/api/v1/operations/{}", done.body["id"].as_str().unwrap())
    );
    assert!(rig.fake.all.lock().unwrap()[0].group.is_none());
    let again = rig.post(&uri, &json!({"duplicates": "skip"})).await;
    again.problem(404, "import.missing");
    let read = rig
        .get(&format!(
            "/api/v1/operations/{}",
            done.body["id"].as_str().unwrap()
        ))
        .await;
    assert_eq!(read.status, 200);
}

#[tokio::test]
async fn a_preview_is_kept_for_one_hour() {
    let rig = rig().await;
    let shown = send_text(&rig, IMPORTS, link("/late.bin")).await;
    let id = shown.body["id"].as_str().expect("an id").to_owned();
    let uri = format!("{IMPORTS}/{id}/applications");
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(60 * 60 - 1)).await;
    let body = json!({"duplicates": "add"});
    let early = rig.post(&uri, &body).await;
    assert_eq!(early.status, 202, "{}", early.body);
    let second = send_text(&rig, IMPORTS, link("/late.bin")).await;
    let uri = format!(
        "{IMPORTS}/{}/applications",
        second.body["id"].as_str().unwrap()
    );
    tokio::time::advance(Duration::from_secs(60 * 60 + 1)).await;
    rig.post(&uri, &body).await.problem(404, "import.missing");
}

#[tokio::test]
async fn a_bad_apply_body_is_refused_and_keeps_the_preview() {
    let rig = rig().await;
    let shown = send_text(&rig, IMPORTS, link("/keep.bin")).await;
    let uri = format!(
        "{IMPORTS}/{}/applications",
        shown.body["id"].as_str().unwrap()
    );
    rig.post(&uri, &json!({"duplicates": "maybe"}))
        .await
        .problem(422, "link.invalid");
    rig.post(&uri, &json!({}))
        .await
        .problem(422, "link.invalid");
    assert_eq!(
        rig.post(&uri, &json!({"duplicates": "add"})).await.status,
        202
    );
}

/// A download whose request holds what must never leave the engine.
fn with_secrets(rig: &Rig) {
    let id = rig.fake.seed("/secret.bin", 1);
    let mut all = rig.fake.all.lock().unwrap();
    let item = all.iter_mut().find(|item| item.id == id).expect("seeded");
    item.request = Request {
        link: "https://user:hunter2@host.example/secret.bin?x=1".into(),
        headers: vec![
            ("Cookie".into(), "session=cookie-value".into()),
            ("Authorization".into(), "Bearer bearer-value".into()),
            ("Proxy-Authorization".into(), "Basic proxy-value".into()),
        ],
        credential: Some("cred-reference".into()),
        ..Request::default()
    };
}

#[tokio::test]
async fn an_export_holds_no_header_no_credential_and_no_login() {
    let rig = on_disk().await;
    with_secrets(&rig);
    for format in ["json", "csv"] {
        let text = export(&rig, format).await;
        assert!(text.contains("host.example/secret.bin?x=1"), "{text}");
        for secret in [
            "hunter2",
            "user:",
            "cookie-value",
            "bearer-value",
            "proxy-value",
            "cred-reference",
            "Cookie",
            "Authorization",
        ] {
            assert!(!text.contains(secret), "{secret} in {text}");
        }
    }
}

#[tokio::test]
async fn an_import_never_takes_a_header_from_the_file() {
    let rig = rig().await;
    let text = json!({"version": 1, "items": [{
        "url": link("/h.bin"), "folder": "", "name": null, "plan": null,
        "headers": [{"name": "Cookie", "value": "stolen=1"}], "credential": "ref",
    }]});
    let answer = applied(&rig, &text.to_string(), "add").await;
    assert_eq!(answer.status, 202, "{}", answer.body);
    let all = rig.fake.all.lock().unwrap();
    assert!(all[0].request.headers.is_empty());
    assert!(all[0].request.credential.is_none());
}

#[tokio::test]
async fn two_exports_in_one_second_keep_both_files() {
    let rig = on_disk().await;
    rig.fake.seed("/a.bin", 1);
    let first = rig
        .post(EXPORTS, &json!({"kind": "downloads", "format": "json"}))
        .await;
    let second = rig
        .post(EXPORTS, &json!({"kind": "downloads", "format": "json"}))
        .await;
    let (a, b) = (
        first.body["file"].as_str().unwrap(),
        second.body["file"].as_str().unwrap(),
    );
    assert_ne!(a, b);
    assert!(rig.folder.join(a).exists() && rig.folder.join(b).exists());
    let left: Vec<_> = std::fs::read_dir(&rig.folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".dang-tai"))
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

#[tokio::test]
async fn an_export_lists_the_oldest_download_first_and_can_be_narrowed() {
    let rig = on_disk().await;
    rig.fake.seed("/old.bin", 1);
    rig.fake.seed("/new.bin", 1);
    {
        let mut all = rig.fake.all.lock().unwrap();
        all[0].added_at = 1_000;
        all[0].by = "extension".into();
        all[1].added_at = 5_000_000_000_000;
        all[1].desired = Desired::Paused;
    }
    let both = export(&rig, "json").await;
    let old = both.find("old.bin").expect("old");
    assert!(old < both.find("new.bin").expect("new"), "{both}");
    let body = json!({"kind": "downloads", "format": "csv", "actor": "extension"});
    let narrow = rig.post(EXPORTS, &body).await;
    let text =
        std::fs::read_to_string(rig.folder.join(narrow.body["file"].as_str().unwrap())).unwrap();
    assert!(
        text.contains("old.bin") && !text.contains("new.bin"),
        "{text}"
    );
    assert!(text.contains("1970-01-01T00:00:01.000Z"), "{text}");
    let body = json!({"kind": "downloads", "format": "csv", "from": "2000-01-01T00:00:00Z"});
    let later = rig.post(EXPORTS, &body).await;
    let text =
        std::fs::read_to_string(rig.folder.join(later.body["file"].as_str().unwrap())).unwrap();
    assert!(
        !text.contains("old.bin") && text.contains("new.bin"),
        "{text}"
    );
}

#[tokio::test]
async fn an_export_that_cannot_be_asked_for_or_written_says_why() {
    let rig = rig().await;
    let activity = json!({"kind": "activity", "format": "json"});
    let values = rig
        .post(EXPORTS, &activity)
        .await
        .problem(422, "operation.invalid")
        .clone();
    assert_eq!(values["field"], "kind");
    rig.post(EXPORTS, &json!({"kind": "downloads"}))
        .await
        .problem(422, "link.invalid");
    let time = json!({"kind": "downloads", "format": "json", "from": "yesterday"});
    rig.post(EXPORTS, &time).await.problem(422, "link.invalid");
    let broken = json!({"kind": "downloads", "format": "json"});
    let answer = rig.post(EXPORTS, &broken).await;
    answer.problem(500, "disk.outside");
}

// XDWL-554 AC1
#[tokio::test]
async fn ac1_a_csv_sent_as_a_multipart_file_has_the_same_preview_as_the_raw_csv() {
    let rig = rig().await;
    rig.fake.seed("/have.bin", 1);
    let csv = format!(
        "url,folder,name\n{},,\n{},Films,a.bin\n{},,\nnot a link,,\n",
        link("/have.bin"),
        link("/new.bin"),
        link("/new.bin"),
    );
    let raw = without_id(send_text(&rig, IMPORTS, csv.clone()).await);
    let sent = send_multipart(&rig, multipart(&[("file", Some("list.csv"), &csv)])).await;
    let uploaded = without_id(sent);
    assert_eq!(raw, uploaded);
    assert_eq!(uploaded["total"], 3);
    assert_eq!(uploaded["duplicates"], 2);
}

#[tokio::test]
async fn a_multipart_preview_can_be_applied_like_a_raw_one() {
    let rig = rig().await;
    let text = link("/up.bin");
    let shown = send_multipart(&rig, multipart(&[("list", Some("l.txt"), &text)])).await;
    assert_eq!(shown.status, 201, "{}", shown.body);
    let uri = format!(
        "{IMPORTS}/{}/applications",
        shown.body["id"].as_str().unwrap()
    );
    let done = rig.post(&uri, &json!({"duplicates": "add"})).await;
    assert_eq!(done.status, 202, "{}", done.body);
}

// XDWL-554 AC2
#[tokio::test]
async fn ac2_a_multipart_body_with_no_file_part_or_two_is_422_import_invalid() {
    let rig = rig().await;
    let text = link("/x.bin");
    let bodies = [
        multipart(&[]),
        multipart(&[("note", None, &text)]),
        multipart(&[("a", Some("a.txt"), &text), ("b", Some("b.txt"), &text)]),
    ];
    for body in bodies {
        send_multipart(&rig, body)
            .await
            .problem(422, "import.invalid");
    }
    assert!(rig.fake.all.lock().unwrap().is_empty());
}

/// A plain field of a form next to the one file is not a second file.
#[tokio::test]
async fn a_multipart_body_with_one_file_and_a_plain_field_is_read_from_the_file() {
    let rig = rig().await;
    let text = link("/x.bin");
    let body = multipart(&[("note", None, "not a link"), ("a", Some("a.txt"), &text)]);
    let shown = without_id(send_multipart(&rig, body).await);
    assert_eq!(shown["total"], 1);
    assert_eq!(shown["invalid"], json!([]));
}

#[tokio::test]
async fn a_multipart_body_that_is_broken_or_not_text_is_import_invalid() {
    let rig = rig().await;
    let broken = Bytes::from_static(b"--xdl-boundary-554\r\nContent-Disposition: form-data; na");
    send_multipart(&rig, broken)
        .await
        .problem(422, "import.invalid");
    let headers = [("content-type", "multipart/form-data")];
    let no_boundary = rig
        .call(
            Method::POST,
            IMPORTS,
            &headers,
            Some(Bytes::from_static(b"x")),
        )
        .await;
    no_boundary.problem(422, "import.invalid");
    let mut bytes = Vec::from(format!(
        "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"f\"; filename=\"f\"\r\n\r\n"
    ));
    bytes.extend([0xff, 0xfe]);
    bytes.extend(format!("\r\n--{BOUNDARY}--\r\n").into_bytes());
    send_multipart(&rig, Bytes::from(bytes))
        .await
        .problem(422, "import.invalid");
}

#[tokio::test]
async fn a_multipart_file_is_held_to_the_same_size_limit_as_a_raw_body() {
    let rig = rig().await;
    let big = "a".repeat(3 * 1024 * 1024);
    let raw = send_text(&rig, IMPORTS, big.clone()).await;
    let sent = send_multipart(&rig, multipart(&[("file", Some("big.txt"), &big)])).await;
    assert_eq!(raw.status, sent.status, "{} {}", raw.body, sent.body);
    assert!(sent.status.is_client_error(), "{}", sent.body);
}
