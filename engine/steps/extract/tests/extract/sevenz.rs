//! 7z: unpacked in the program; the parts of `.7z.001` are read as one stream.
use crate::common::*;
use serde_json::json;
use std::fs;

fn parts(rig: &Rig, base: &str, bytes: &[u8], count: usize) -> Vec<std::path::PathBuf> {
    split(bytes, count)
        .iter()
        .enumerate()
        .map(|(n, part)| rig.write(&format!("{base}.{:03}", n + 1), part))
        .collect()
}

#[tokio::test]
async fn a_7z_is_unpacked_with_folders() {
    let rig = Rig::new();
    let data = noise(20_000);
    let archive = rig.write(
        "a.7z",
        &sevenz_bytes(&[("d/", b""), ("d/x.bin", &data), ("y.txt", b"y")], None),
    );

    let files = rig.run(&rig.step(), &[archive], json!({})).await.unwrap();

    assert_eq!(files, vec![rig.path("a/d/x.bin"), rig.path("a/y.txt")]);
    assert_eq!(sha256(&files[0]), sha256_of(&data));
}

#[tokio::test]
async fn an_archive_in_several_parts_gives_all_files_ac2() {
    let rig = Rig::new();
    let (one, two) = (noise(30_000), noise(30_000));
    let bytes = sevenz_bytes(&[("one.bin", &one), ("two.bin", &two)], None);
    let list = parts(&rig, "a.7z", &bytes, 3);

    let files = rig.run(&rig.step(), &list, json!({})).await.unwrap();

    assert_eq!(files, vec![rig.path("a/one.bin"), rig.path("a/two.bin")]);
    assert_eq!(sha256(&files[0]), sha256_of(&one));
    assert_eq!(sha256(&files[1]), sha256_of(&two));
}

#[tokio::test]
async fn three_parts_with_a_saved_password_give_all_files_ac3() {
    let mut rig = Rig::new();
    rig.vault = Vault::new(&[("site/old", "old"), ("site/new", "p4ss")]);
    let (one, two) = (noise(30_000), noise(30_000));
    let bytes = sevenz_bytes(&[("one.bin", &one), ("two.bin", &two)], Some("p4ss"));
    let list = parts(&rig, "a.7z", &bytes, 3);
    let options = json!({ "passwords": ["site/old", "site/new"] });

    let files = rig.run(&rig.step(), &list, options).await.unwrap();

    assert_eq!(files.len(), 2);
    assert_eq!(sha256(&files[0]), sha256_of(&one));
    assert_eq!(sha256(&files[1]), sha256_of(&two));
}

#[tokio::test]
async fn only_the_first_part_in_the_list_still_finds_the_others() {
    let rig = Rig::new();
    let data = noise(30_000);
    let bytes = sevenz_bytes(&[("one.bin", &data)], None);
    let list = parts(&rig, "a.7z", &bytes, 3);

    let files = rig.run(&rig.step(), &list[..1], json!({})).await.unwrap();

    assert_eq!(sha256(&files[0]), sha256_of(&data));
}

#[tokio::test]
async fn a_missing_part_is_damaged() {
    let rig = Rig::new();
    let bytes = sevenz_bytes(&[("one.bin", &noise(30_000))], None);
    let list = parts(&rig, "a.7z", &bytes, 3);
    fs::remove_file(&list[1]).unwrap();

    let error = rig
        .run(&rig.step(), &list[..1], json!({}))
        .await
        .unwrap_err();

    assert_eq!(failure(&error), ("extract.damaged", false));
}

#[tokio::test]
async fn a_wrong_or_missing_password_is_extract_password() {
    let mut rig = Rig::new();
    rig.vault = Vault::new(&[("site/old", "old")]);
    let bytes = sevenz_bytes(&[("one.txt", b"hidden")], Some("p4ss"));
    let archive = rig.write("a.7z", &bytes);

    for options in [json!({ "passwords": ["site/old"] }), json!({})] {
        let error = rig
            .run(&rig.step(), std::slice::from_ref(&archive), options)
            .await
            .unwrap_err();
        assert_eq!(failure(&error), ("extract.password", false));
    }
    assert_eq!(tree(&rig.path("")), vec!["a.7z"]);
}

#[tokio::test]
async fn an_entry_outside_the_folder_is_refused_in_a_7z_too() {
    let rig = Rig::new();
    let archive = rig.write(
        "a.7z",
        &sevenz_bytes(&[("../evil.txt", b"bad"), ("good.txt", b"good")], None),
    );

    let files = rig.run(&rig.step(), &[archive], json!({})).await.unwrap();

    assert_eq!(files, vec![rig.path("a/good.txt")]);
    assert!(!rig.path("evil.txt").exists());
    let logged = rig.journal.entries("extract.outside");
    assert_eq!(logged[0].values["entry"], "../evil.txt");
}

#[tokio::test]
async fn a_file_that_is_no_7z_is_damaged() {
    let rig = Rig::new();
    let archive = rig.write("a.7z", b"this is not a 7z file at all, not even close");

    let error = rig
        .run(&rig.step(), &[archive], json!({}))
        .await
        .unwrap_err();

    assert_eq!(failure(&error), ("extract.damaged", false));
}

#[tokio::test]
async fn data_that_is_changed_is_damaged_and_nothing_is_left() {
    let rig = Rig::new();
    let mut bytes = sevenz_bytes(&[("one.bin", &noise(40_000))], None);
    bytes[2000] ^= 0xff;
    let archive = rig.write("a.7z", &bytes);

    let error = rig
        .run(&rig.step(), &[archive], json!({}))
        .await
        .unwrap_err();

    assert_eq!(failure(&error), ("extract.damaged", false));
    assert_eq!(tree(&rig.path("")), vec!["a.7z"]);
}

#[tokio::test]
async fn a_changed_byte_in_unpacked_data_is_found_by_the_checksum() {
    let rig = Rig::new();
    let mut bytes = sevenz_stored(&[("one.txt", &[b'x'; 500])]);
    bytes[100] ^= 0xff;
    let archive = rig.write("a.7z", &bytes);

    let error = rig
        .run(&rig.step(), &[archive], json!({}))
        .await
        .unwrap_err();

    assert_eq!(failure(&error), ("extract.damaged", false));
    assert_eq!(tree(&rig.path("")), vec!["a.7z"]);
}

#[tokio::test]
async fn a_link_in_a_7z_is_not_created() {
    let rig = Rig::new();
    for (name, attributes) in [("unix", (0o120_777 << 16) | 0x8000), ("reparse", 0x400)] {
        let archive = rig.write(
            &format!("{name}.7z"),
            &sevenz_with_attributes("link", attributes),
        );

        let files = rig.run(&rig.step(), &[archive], json!({})).await.unwrap();

        assert_eq!(files, vec![rig.path(&format!("{name}/plain.txt"))]);
    }
}

#[tokio::test]
async fn a_7z_that_is_not_there_is_a_disk_failure() {
    let rig = Rig::new();

    let error = rig
        .run(&rig.step(), &[rig.path("gone.7z")], json!({}))
        .await
        .unwrap_err();

    assert_eq!(failure(&error), ("disk.failed", false));
}
