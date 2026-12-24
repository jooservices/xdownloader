//! ZIP: unpacked in the program.
use crate::common::*;
use serde_json::json;
use std::fs;

#[tokio::test]
async fn an_entry_outside_the_folder_is_refused_and_the_rest_is_unpacked_ac1() {
    let rig = Rig::new();
    let archive = rig.write(
        "box/a.zip",
        &zip_bytes(&[("../../evil.txt", b"bad"), ("good.txt", b"good")], None),
    );

    let files = rig.run(&rig.step(), &[archive], json!({})).await.unwrap();

    assert_eq!(files, vec![rig.path("box/a/good.txt")]);
    assert_eq!(fs::read(rig.path("box/a/good.txt")).unwrap(), b"good");
    assert!(!rig.path("evil.txt").exists());
    assert!(!rig.path("box/evil.txt").exists());
    assert!(!rig.path("box/a/evil.txt").exists());
    assert!(!rig.dir.path().parent().unwrap().join("evil.txt").exists());
    let logged = rig.journal.entries("extract.outside");
    assert_eq!(logged.len(), 1);
    assert_eq!(logged[0].values["entry"], "../../evil.txt");
    assert_eq!(rig.journal.all()[0].0, DOWNLOAD);
}

#[tokio::test]
async fn folders_and_files_are_unpacked_with_their_content() {
    let rig = Rig::new();
    let data = noise(5000);
    let archive = rig.write(
        "a.zip",
        &zip_bytes(
            &[("docs/", b""), ("docs/one.bin", &data), ("two.txt", b"two")],
            None,
        ),
    );

    let files = rig.run(&rig.step(), &[archive], json!({})).await.unwrap();

    assert_eq!(
        files,
        vec![rig.path("a/docs/one.bin"), rig.path("a/two.txt")]
    );
    assert_eq!(sha256(&files[0]), sha256_of(&data));
    assert!(rig.path("a/docs").is_dir());
}

#[tokio::test]
async fn a_link_in_an_archive_is_not_created() {
    use zip::write::SimpleFileOptions;
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    writer
        .add_symlink("link", "/etc", SimpleFileOptions::default())
        .unwrap();
    let rig = Rig::new();
    let archive = rig.write("a.zip", &writer.finish().unwrap().into_inner());

    let files = rig.run(&rig.step(), &[archive], json!({})).await.unwrap();

    assert!(files.is_empty());
    assert_eq!(tree(&rig.path("a")), Vec::<String>::new());
}

#[tokio::test]
async fn an_encrypted_zip_opens_with_a_saved_password() {
    let mut rig = Rig::new();
    rig.vault = Vault::new(&[("zip/one", "wrong"), ("zip/two", "secret")]);
    let archive = rig.write("a.zip", &zip_bytes(&[("x.txt", b"hidden")], Some("secret")));
    let options = json!({ "passwords": ["zip/one", "zip/two"] });

    let files = rig.run(&rig.step(), &[archive], options).await.unwrap();

    assert_eq!(fs::read(&files[0]).unwrap(), b"hidden");
}

#[tokio::test]
async fn the_saved_passwords_are_asked_only_when_the_archive_needs_one() {
    let rig = Rig::new();
    let archive = rig.write("a.zip", &zip_bytes(&[("x.txt", b"open")], None));

    rig.run(&rig.step(), &[archive], json!({ "passwords": ["zip/one"] }))
        .await
        .unwrap();

    assert!(rig.vault.opened.lock().unwrap().is_empty());
}

#[tokio::test]
async fn no_password_that_fits_is_extract_password_and_nothing_is_left() {
    let mut rig = Rig::new();
    rig.vault = Vault::new(&[("zip/one", "wrong")]);
    let archive = rig.write(
        "a.zip",
        &zip_bytes(
            &[("x.txt", b"hidden"), ("y.txt", b"hidden")],
            Some("secret"),
        ),
    );

    for options in [json!({ "passwords": ["zip/one", "zip/gone"] }), json!({})] {
        let error = rig
            .run(&rig.step(), std::slice::from_ref(&archive), options)
            .await
            .unwrap_err();
        assert_eq!(failure(&error), ("extract.password", false));
    }
    assert_eq!(tree(&rig.path("")), vec!["a.zip"]);
}

#[tokio::test]
async fn a_file_that_is_no_zip_is_damaged() {
    let rig = Rig::new();
    let archive = rig.write("a.zip", b"this is not a zip file at all");

    let error = rig
        .run(&rig.step(), &[archive], json!({}))
        .await
        .unwrap_err();

    assert_eq!(failure(&error), ("extract.damaged", false));
}

#[tokio::test]
async fn data_that_is_changed_is_damaged_and_the_files_before_it_are_removed() {
    let rig = Rig::new();
    let (one, two) = (noise(4000), noise(40_000));
    let mut bytes = zip_bytes(&[("one.bin", &one), ("two.bin", &two)], None);
    let middle = bytes.len() / 2 + 3000;
    bytes[middle] ^= 0xff;
    let archive = rig.write("a.zip", &bytes);

    let error = rig
        .run(&rig.step(), &[archive], json!({}))
        .await
        .unwrap_err();

    assert_eq!(failure(&error), ("extract.damaged", false));
    assert_eq!(tree(&rig.path("")), vec!["a.zip"]);
}

#[tokio::test]
async fn a_name_that_cannot_be_trusted_is_cleaned_in_the_log() {
    let rig = Rig::new();
    let long = format!("../{}", "x".repeat(300));
    let archive = rig.write(
        "a.zip",
        &zip_bytes(&[("..\\a\nb", b"1"), (long.as_str(), b"2")], None),
    );

    rig.run(&rig.step(), &[archive], json!({})).await.unwrap();

    let logged = rig.journal.entries("extract.outside");
    assert_eq!(logged[0].values["entry"], "..\\a?b");
    assert_eq!(logged[1].values["entry"].chars().count(), 200);
}

#[tokio::test]
async fn a_file_where_a_folder_has_to_be_is_a_disk_failure() {
    let rig = Rig::new();
    let archive = rig.write("a.zip", &zip_bytes(&[("x", b"1"), ("x/y", b"2")], None));

    let error = rig
        .run(&rig.step(), &[archive], json!({}))
        .await
        .unwrap_err();

    assert_eq!(failure(&error), ("disk.failed", false));
    assert_eq!(tree(&rig.path("")), vec!["a.zip"]);
}

#[tokio::test]
async fn an_entry_with_a_broken_header_is_damaged() {
    let rig = Rig::new();
    let mut bytes = zip_bytes(&[("x", b"1")], None);
    bytes[0] ^= 0xff;
    let archive = rig.write("a.zip", &bytes);

    let error = rig
        .run(&rig.step(), &[archive], json!({}))
        .await
        .unwrap_err();

    assert_eq!(failure(&error), ("extract.damaged", false));
}
