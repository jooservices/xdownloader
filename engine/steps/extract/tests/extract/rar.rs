//! RAR: unrar of the user, started directly, only after the user has agreed to it.
use crate::common::*;
use serde_json::json;
use std::path::PathBuf;
use std::time::Duration;

fn three_parts(rig: &Rig) -> Vec<PathBuf> {
    vec![
        rig.write(
            "a.part1.rar",
            b"file one.txt first\nfile sub/two.txt second\n",
        ),
        rig.write("a.part2.rar", b"file three.txt third\n"),
        rig.write("a.part3.rar", b"file four.txt fourth\n"),
    ]
}

#[tokio::test]
async fn an_archive_in_three_parts_gives_all_files_when_unrar_is_accepted_ac2() {
    let rig = Rig::new();
    let list = three_parts(&rig);

    let files = rig.run(&rig.step(), &list, json!({})).await.unwrap();

    assert_eq!(
        files,
        vec![
            rig.path("a/four.txt"),
            rig.path("a/one.txt"),
            rig.path("a/sub/two.txt"),
            rig.path("a/three.txt"),
        ]
    );
    assert_eq!(sha256(&files[0]), sha256_of(b"fourth"));
    assert_eq!(sha256(&files[3]), sha256_of(b"third"));
    assert_eq!(rig.calls().len(), 1);
}

#[tokio::test]
async fn without_the_agreement_of_the_user_it_is_tool_off_ac2() {
    let mut rig = Rig::new();
    rig.agreed = false;
    let list = three_parts(&rig);

    let error = rig.run(&rig.step(), &list, json!({})).await.unwrap_err();

    assert_eq!(failure(&error), ("tool.off", false));
    assert_eq!(error.failure.values["name"], "unrar");
    assert_eq!(tree(&rig.path("")).len(), 3);
}

#[tokio::test]
async fn a_program_that_cannot_be_loaded_ends_the_step_with_its_error() {
    let rig = Rig::new();
    let list = three_parts(&rig);
    let step = xd_step_extract::Extract::new(std::sync::Arc::new(Unloadable), rig.journal.clone());

    let error = rig.run(&step, &list, json!({})).await.unwrap_err();

    assert_eq!(failure(&error), ("tool.checksum", false));
}

#[tokio::test]
async fn the_program_is_started_with_a_list_of_arguments_and_the_password_is_not_in_it() {
    let mut rig = Rig::new();
    rig.vault = Vault::new(&[("rar/one", "s3cret")]);
    let archive = rig.write("a.rar", b"needs s3cret\nfile x.txt x\n");

    let files = rig
        .run(
            &rig.step(),
            std::slice::from_ref(&archive),
            json!({ "passwords": ["rar/one"] }),
        )
        .await
        .unwrap();

    assert_eq!(files, vec![rig.path("a/x.txt")]);
    let calls = rig.calls();
    assert_eq!(calls.len(), 2, "the first try is without a password");
    let first: Vec<&str> = calls[0]
        .split('|')
        .next()
        .unwrap()
        .split('\u{1f}')
        .collect();
    assert_eq!(&first[..5], ["x", "-y", "-o-", "-idq", "-p-"]);
    assert_eq!(first[5], archive.to_string_lossy());
    assert!(first[6].ends_with('/'), "{}", first[6]);
    assert!(!first[6].contains('\\'));
    let second = &calls[1];
    assert!(second.ends_with("|stdin=s3cret"));
    assert!(!second.split('|').next().unwrap().contains("s3cret"));
    assert!(!second.split('|').next().unwrap().contains("-p"));
}

#[tokio::test]
async fn a_wrong_password_is_extract_password_and_nothing_is_left() {
    let mut rig = Rig::new();
    rig.vault = Vault::new(&[("rar/one", "wrong")]);
    let archive = rig.write("a.rar", b"file early.txt 1\nneeds s3cret\nfile x.txt x\n");

    let error = rig
        .run(&rig.step(), &[archive], json!({ "passwords": ["rar/one"] }))
        .await
        .unwrap_err();

    assert_eq!(failure(&error), ("extract.password", false));
    assert_eq!(tree(&rig.path("")), vec!["a.rar", "xd-fake-unrar.calls"]);
}

#[tokio::test]
async fn exit_code_3_is_damaged_when_no_password_was_tried() {
    let rig = Rig::new();
    let archive = rig.write("a.rar", b"file x.txt x\ndamaged\n");

    let error = rig
        .run(&rig.step(), &[archive], json!({}))
        .await
        .unwrap_err();

    assert_eq!(failure(&error), ("extract.damaged", false));
    assert_eq!(tree(&rig.path("")), vec!["a.rar", "xd-fake-unrar.calls"]);
}

#[tokio::test]
async fn exit_code_3_with_a_password_is_taken_as_a_wrong_password() {
    let mut rig = Rig::new();
    rig.vault = Vault::new(&[("rar/one", "p")]);
    let archive = rig.write("a.rar", b"needs p\ndamaged\n");

    let error = rig
        .run(&rig.step(), &[archive], json!({ "passwords": ["rar/one"] }))
        .await
        .unwrap_err();

    assert_eq!(failure(&error), ("extract.password", false));
}

#[tokio::test]
async fn another_exit_code_is_extract_failed_with_the_code() {
    let rig = Rig::new();
    let archive = rig.write("a.rar", b"exit 7\n");

    let error = rig
        .run(&rig.step(), &[archive], json!({}))
        .await
        .unwrap_err();

    assert_eq!(failure(&error), ("extract.failed", false));
    assert_eq!(error.failure.values["exit"], "7");
}

#[tokio::test]
async fn a_program_that_does_not_start_is_extract_failed() {
    let rig = Rig::new();
    let archive = rig.write("a.rar", b"file x.txt x\n");
    let step = xd_step_extract::Extract::new(
        Programs::new(true, rig.path("no-such-program")),
        rig.journal.clone(),
    );

    let error = rig.run(&step, &[archive], json!({})).await.unwrap_err();

    assert_eq!(failure(&error), ("extract.failed", false));
    assert_eq!(error.failure.values["exit"], "-1");
}

#[tokio::test]
async fn a_program_that_takes_too_long_is_ended() {
    let rig = Rig::new();
    let archive = rig.write("a.rar", b"sleep\n");
    let step = rig.step().with_timeout(Duration::from_millis(200));

    let error = rig.run(&step, &[archive], json!({})).await.unwrap_err();

    assert_eq!(failure(&error), ("extract.timeout", false));
    assert_eq!(error.failure.values["seconds"], "0");
}

#[tokio::test]
async fn the_engine_that_stops_ends_the_program_and_the_step_may_be_tried_again() {
    let rig = Rig::new();
    let archive = rig.write("a.rar", b"sleep\n");
    let quiet = rig.quiet.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        quiet.send(true).unwrap();
    });

    let error = rig
        .run(&rig.step(), &[archive], json!({}))
        .await
        .unwrap_err();

    assert_eq!(failure(&error), ("extract.stopped", true));
}

#[cfg(unix)]
#[tokio::test]
async fn a_link_that_the_program_made_is_removed() {
    let rig = Rig::new();
    let archive = rig.write("a.rar", b"file x.txt x\nlink up\n");

    let files = rig.run(&rig.step(), &[archive], json!({})).await.unwrap();

    assert_eq!(files, vec![rig.path("a/x.txt")]);
    assert_eq!(tree(&rig.path("a")), vec!["x.txt"]);
}

#[tokio::test]
async fn old_numbered_parts_belong_to_the_rar_before_them() {
    let rig = Rig::new();
    let list = vec![
        rig.write("a.rar", b"file x.txt x\n"),
        rig.write("a.r00", b""),
        rig.write("a.r01", b""),
    ];

    let files = rig.run(&rig.step(), &list, json!({})).await.unwrap();

    assert_eq!(files, vec![rig.path("a/x.txt")]);
}

#[tokio::test]
async fn a_file_where_the_folder_has_to_be_is_a_disk_failure() {
    let rig = Rig::new();
    let archive = rig.write("a.rar", b"file x.txt x\n");
    rig.write("a", b"in the way");

    let error = rig
        .run(&rig.step(), &[archive], json!({}))
        .await
        .unwrap_err();

    assert_eq!(failure(&error), ("disk.failed", false));
    assert!(rig.calls().is_empty());
}
