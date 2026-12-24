//! What every format shares: the options, the folder, the list that goes on, the failures.
use crate::common::*;
use serde_json::json;
use std::fs;
use xd_core::control::SecretError;
use xd_core::step::Step;

#[test]
fn the_step_has_its_id_and_a_schema_of_its_options() {
    let rig = Rig::new();
    let step = rig.step();
    assert_eq!(step.id(), "extract");
    let schema: serde_json::Value = serde_json::from_str(step.options_schema()).unwrap();
    assert_eq!(schema["type"], "object");
    for key in ["to", "passwords", "delete_after"] {
        assert!(schema["properties"][key].is_object(), "{key}");
    }
}

#[tokio::test]
async fn files_that_are_no_archives_go_on_unchanged() {
    let rig = Rig::new();
    let files = vec![
        rig.write("a.txt", b"a"),
        rig.write("b.zipx", b"b"),
        rig.write("c", b"c"),
    ];

    let result = rig.run(&rig.step(), &files, json!({})).await.unwrap();

    assert_eq!(result, files);
}

#[tokio::test]
async fn options_that_do_not_fit_do_not_start_the_step() {
    let rig = Rig::new();
    for options in [
        json!({ "to": 5 }),
        json!({ "unknown": true }),
        json!({ "passwords": "one" }),
    ] {
        let error = rig.run(&rig.step(), &[], options).await.unwrap_err();
        assert_eq!(failure(&error), ("extract.not_started", false));
        assert_eq!(error.failure.values["reason"], "options");
    }
}

#[tokio::test]
async fn the_files_of_an_archive_are_listed_instead_of_it_and_the_archive_stays() {
    let rig = Rig::new();
    let other = rig.write("other.txt", b"o");
    let archive = rig.write("a.zip", &zip_bytes(&[("x.txt", b"x")], None));

    let result = rig
        .run(&rig.step(), &[other.clone(), archive.clone()], json!({}))
        .await
        .unwrap();

    assert_eq!(result, vec![other, rig.path("a/x.txt")]);
    assert!(archive.exists());
}

#[tokio::test]
async fn delete_after_removes_the_archive_and_all_its_parts() {
    let rig = Rig::new();
    let zip = rig.write("a.zip", &zip_bytes(&[("x.txt", b"x")], None));
    let list = vec![
        rig.write("b.part1.rar", b"file y.txt y\n"),
        rig.write("b.part2.rar", b"file z.txt z\n"),
    ];
    let mut all = vec![zip];
    all.extend(list);

    rig.run(&rig.step(), &all, json!({ "delete_after": true }))
        .await
        .unwrap();

    assert_eq!(
        tree(&rig.path("")),
        vec![
            "a",
            "a/x.txt",
            "b",
            "b/y.txt",
            "b/z.txt",
            "xd-fake-unrar.calls"
        ]
    );
}

#[tokio::test]
async fn delete_after_keeps_the_archive_when_it_cannot_be_unpacked() {
    let rig = Rig::new();
    let archive = rig.write("a.zip", b"broken");

    rig.run(
        &rig.step(),
        std::slice::from_ref(&archive),
        json!({ "delete_after": true }),
    )
    .await
    .unwrap_err();

    assert!(archive.exists());
}

#[tokio::test]
async fn a_part_whose_first_part_is_not_in_the_list_stays_a_normal_file() {
    let rig = Rig::new();
    let part = rig.write("a.part2.rar", b"file x.txt x\n");
    let seven = rig.write("b.7z.002", b"x");

    let result = rig
        .run(&rig.step(), &[part.clone(), seven.clone()], json!({}))
        .await
        .unwrap();

    assert_eq!(result, vec![part, seven]);
}

#[tokio::test]
async fn to_is_a_folder_below_the_folder_of_the_archive() {
    let rig = Rig::new();
    let archive = rig.write("box/a.zip", &zip_bytes(&[("x.txt", b"x")], None));

    let result = rig
        .run(&rig.step(), &[archive], json!({ "to": "out/deep" }))
        .await
        .unwrap();

    assert_eq!(result, vec![rig.path("box/out/deep/x.txt")]);
}

#[tokio::test]
async fn a_folder_that_leaves_the_folder_of_the_archive_is_refused() {
    let rig = Rig::new();
    let archive = rig.write("box/a.zip", &zip_bytes(&[("x.txt", b"x")], None));

    for to in ["../out", "/abs", "C:/x"] {
        let error = rig
            .run(
                &rig.step(),
                std::slice::from_ref(&archive),
                json!({ "to": to }),
            )
            .await
            .unwrap_err();
        assert_eq!(failure(&error), ("extract.outside", false));
        assert_eq!(error.failure.values["entry"], to);
    }
    assert_eq!(tree(&rig.path("")), vec!["box", "box/a.zip"]);
}

#[tokio::test]
async fn the_folder_is_named_after_the_archive_without_any_of_its_endings() {
    let rig = Rig::new();
    let one = rig.write("one.tar.zip", &zip_bytes(&[("x", b"1")], None));
    let hidden = rig.write(".zip", &zip_bytes(&[("x", b"2")], None));
    let seven = rig.write("two.7z.001", &sevenz_bytes(&[("x", b"3")], None));
    let rar = rig.write("three.part01.rar", b"file x 4\n");

    let result = rig
        .run(&rig.step(), &[one, hidden, seven, rar], json!({}))
        .await
        .unwrap();

    assert_eq!(
        result,
        vec![
            rig.path("one.tar/x"),
            rig.path("extracted/x"),
            rig.path("two/x"),
            rig.path("three/x"),
        ]
    );
}

#[tokio::test]
async fn a_name_in_capitals_is_an_archive_too() {
    let rig = Rig::new();
    let archive = rig.write("A.ZIP", &zip_bytes(&[("x", b"1")], None));

    let result = rig.run(&rig.step(), &[archive], json!({})).await.unwrap();

    assert_eq!(result, vec![rig.path("A/x")]);
}

#[tokio::test]
async fn a_file_where_the_folder_has_to_be_is_a_disk_failure() {
    let rig = Rig::new();
    let archive = rig.write("a.zip", &zip_bytes(&[("x.txt", b"x")], None));
    rig.write("a", b"in the way");

    let error = rig
        .run(&rig.step(), &[archive], json!({}))
        .await
        .unwrap_err();

    assert_eq!(failure(&error), ("disk.failed", false));
    assert_eq!(fs::read(rig.path("a")).unwrap(), b"in the way");
}

#[tokio::test]
async fn a_file_that_is_already_there_is_not_replaced() {
    let rig = Rig::new();
    let archive = rig.write("a.zip", &zip_bytes(&[("x.txt", b"new")], None));
    rig.write("a/x.txt", b"old");

    let error = rig
        .run(&rig.step(), &[archive], json!({}))
        .await
        .unwrap_err();

    assert_eq!(failure(&error), ("disk.failed", false));
    assert_eq!(fs::read(rig.path("a/x.txt")).unwrap(), b"old");
}

#[tokio::test]
async fn an_archive_that_is_not_there_is_a_disk_failure() {
    let rig = Rig::new();

    let error = rig
        .run(&rig.step(), &[rig.path("gone.zip")], json!({}))
        .await
        .unwrap_err();

    assert_eq!(failure(&error), ("disk.failed", false));
}

#[tokio::test]
async fn the_engine_that_stops_ends_the_step_and_it_may_be_tried_again() {
    let rig = Rig::new();
    let archive = rig.write("a.zip", &zip_bytes(&[("x.txt", b"x")], None));
    rig.quiet.send(true).unwrap();

    let error = rig
        .run(&rig.step(), &[archive], json!({}))
        .await
        .unwrap_err();

    assert_eq!(failure(&error), ("extract.stopped", true));
    assert_eq!(tree(&rig.path("")), vec!["a.zip"]);
}

#[tokio::test]
async fn a_store_of_secrets_that_fails_ends_the_step_with_its_code() {
    let archive_bytes = zip_bytes(&[("x.txt", b"x")], Some("pw"));
    for (error, code, retry) in [
        (SecretError::Locked, "secrets.locked", true),
        (SecretError::Denied, "secrets.denied", false),
    ] {
        let mut rig = Rig::new();
        rig.vault.fails = Some(error);
        let archive = rig.write("a.zip", &archive_bytes);

        let result = rig
            .run(&rig.step(), &[archive], json!({ "passwords": ["zip/one"] }))
            .await
            .unwrap_err();

        assert_eq!(failure(&result), (code, retry));
    }
}

#[tokio::test]
async fn a_reference_that_is_gone_is_left_out() {
    let mut rig = Rig::new();
    rig.vault = Vault::new(&[("zip/two", "pw")]);
    let archive = rig.write("a.zip", &zip_bytes(&[("x.txt", b"x")], Some("pw")));

    let result = rig
        .run(
            &rig.step(),
            &[archive],
            json!({ "passwords": ["zip/gone", "zip/two"] }),
        )
        .await
        .unwrap();

    assert_eq!(result, vec![rig.path("a/x.txt")]);
}

#[tokio::test]
async fn names_that_look_like_parts_but_are_not_stay_normal_files() {
    let rig = Rig::new();
    let names = [
        "a.7z.01",
        "a.7z.",
        "a.7z.99999999999999999999999",
        "a.rxy",
        "a.r1",
        "é.zi",
    ];
    let files: Vec<_> = names.iter().map(|name| rig.write(name, b"x")).collect();
    let mut all = files.clone();
    all.push(std::path::PathBuf::from(".."));

    let result = rig.run(&rig.step(), &all, json!({})).await.unwrap();

    assert_eq!(result, all);
}

#[tokio::test]
async fn a_rar_with_no_number_in_part_or_an_impossible_one_is_a_single_rar() {
    let rig = Rig::new();
    let list = vec![
        rig.write("a.part.rar", b"file x.txt x\n"),
        rig.write("b.part99999999999999999999.rar", b"file y.txt y\n"),
    ];

    let result = rig.run(&rig.step(), &list, json!({})).await.unwrap();

    assert_eq!(
        result,
        vec![
            rig.path("a.part/x.txt"),
            rig.path("b.part99999999999999999999/y.txt")
        ]
    );
}
