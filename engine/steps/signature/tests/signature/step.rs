//! The step with fake settings, keys and sink: only a temporary folder is touched.

use crate::support::{BODY, Keys, minisign_pair, pgp_pair, put, rig};

fn changed() -> Vec<u8> {
    let mut data = BODY.to_vec();
    data[0] ^= 1;
    data
}

#[tokio::test]
async fn the_step_has_its_stable_id_and_an_empty_schema() {
    use xd_core::step::Step;
    let rig = rig(true, Keys::default());
    assert_eq!(rig.step.id(), "signature");
    assert_eq!(rig.step.options_schema(), "{}");
}

#[tokio::test]
async fn switched_off_or_without_a_signature_nothing_happens() {
    let dir = tempfile::tempdir().unwrap();
    let file = put(dir.path(), "a.bin", BODY);
    put(dir.path(), "a.bin.minisig", b"junk");
    let off = rig(false, Keys::default());
    assert_eq!(off.run(vec![file.clone()]).await.unwrap(), vec![file]);
    assert!(off.sink.lines().is_empty());
    let plain = put(dir.path(), "b.bin", BODY);
    let on = rig(true, Keys::default());
    assert_eq!(on.run(vec![plain.clone()]).await.unwrap(), vec![plain]);
    assert_eq!(
        on.run(vec![]).await.unwrap(),
        Vec::<std::path::PathBuf>::new()
    );
    assert!(on.sink.lines().is_empty());
}

#[tokio::test]
async fn a_valid_minisign_signature_is_recorded_as_matched() {
    let dir = tempfile::tempdir().unwrap();
    let file = put(dir.path(), "a.bin", BODY);
    let pair = minisign_pair();
    put(dir.path(), "a.bin.minisig", pair.sign(BODY).as_bytes());
    let rig = rig(
        true,
        Keys {
            minisign: vec![pair.key],
            openpgp: vec![],
        },
    );
    assert_eq!(rig.run(vec![file.clone()]).await.unwrap(), vec![file]);
    assert_eq!(rig.sink.lines(), ["record dl_01 matched"]);
}

#[tokio::test]
async fn a_changed_file_fails_with_the_key_and_the_row_says_mismatched() {
    let dir = tempfile::tempdir().unwrap();
    let file = put(dir.path(), "a.bin", &changed());
    let pair = minisign_pair();
    put(dir.path(), "a.bin.minisig", pair.sign(BODY).as_bytes());
    let rig = rig(
        true,
        Keys {
            minisign: vec![pair.key],
            openpgp: vec![],
        },
    );
    let error = rig.run(vec![file]).await.unwrap_err();
    assert_eq!(error.failure.code, "signature.invalid");
    assert_eq!(error.failure.values["key"], pair.id);
    assert!(!error.retryable);
    assert_eq!(rig.sink.lines(), ["record dl_01 mismatched"]);
}

#[tokio::test]
async fn gpg_signatures_are_found_as_asc_or_sig() {
    let dir = tempfile::tempdir().unwrap();
    let pair = pgp_pair();
    let first = put(dir.path(), "a.bin", BODY);
    put(dir.path(), "a.bin.asc", &pair.sign(BODY));
    let second = put(dir.path(), "b.bin", BODY);
    put(dir.path(), "b.bin.sig", &pair.sign_binary(BODY));
    let rig = rig(
        true,
        Keys {
            minisign: vec![],
            openpgp: vec![pair.public],
        },
    );
    rig.run(vec![first]).await.unwrap();
    rig.run(vec![second]).await.unwrap();
    assert_eq!(
        rig.sink.lines(),
        ["record dl_01 matched", "record dl_01 matched"]
    );
}

#[tokio::test]
async fn minisign_is_looked_for_before_gpg() {
    let dir = tempfile::tempdir().unwrap();
    let file = put(dir.path(), "a.bin", BODY);
    let pair = minisign_pair();
    put(dir.path(), "a.bin.minisig", pair.sign(BODY).as_bytes());
    put(dir.path(), "a.bin.asc", b"junk");
    let rig = rig(
        true,
        Keys {
            minisign: vec![pair.key],
            openpgp: vec![],
        },
    );
    rig.run(vec![file]).await.unwrap();
    assert_eq!(rig.sink.lines(), ["record dl_01 matched"]);
}

#[tokio::test]
async fn an_unknown_key_is_said_so_and_never_valid() {
    let dir = tempfile::tempdir().unwrap();
    let file = put(dir.path(), "a.bin", BODY);
    put(
        dir.path(),
        "a.bin.minisig",
        minisign_pair().sign(BODY).as_bytes(),
    );
    let rig = rig(true, Keys::default());
    assert_eq!(rig.run(vec![file.clone()]).await.unwrap(), vec![file]);
    assert_eq!(
        rig.sink.lines(),
        [
            "record dl_01 unknown_key",
            "log dl_01 signature.unknown_key"
        ]
    );
}

#[tokio::test]
async fn a_signature_that_cannot_be_read_fails_and_is_logged() {
    let dir = tempfile::tempdir().unwrap();
    let file = put(dir.path(), "a.bin", BODY);
    put(dir.path(), "a.bin.minisig", b"junk");
    let rig = rig(true, Keys::default());
    let error = rig.run(vec![file]).await.unwrap_err();
    assert_eq!(error.failure.code, "signature.unreadable");
    assert!(!error.retryable);
    assert_eq!(rig.sink.lines(), ["log dl_01 signature.unreadable"]);
}

#[tokio::test]
async fn the_worst_result_of_all_files_counts() {
    let dir = tempfile::tempdir().unwrap();
    let (known, stranger) = (minisign_pair(), minisign_pair());
    let good = put(dir.path(), "good.bin", BODY);
    put(dir.path(), "good.bin.minisig", known.sign(BODY).as_bytes());
    let other = put(dir.path(), "other.bin", BODY);
    put(
        dir.path(),
        "other.bin.minisig",
        stranger.sign(BODY).as_bytes(),
    );
    let bad = put(dir.path(), "bad.bin", &changed());
    put(dir.path(), "bad.bin.minisig", known.sign(BODY).as_bytes());
    let plain = put(dir.path(), "plain.bin", BODY);
    let keys = || Keys {
        minisign: vec![known.key.clone()],
        openpgp: vec![],
    };

    let rig_a = rig(true, keys());
    rig_a
        .run(vec![good.clone(), plain.clone(), good.clone()])
        .await
        .unwrap();
    assert_eq!(rig_a.sink.lines(), ["record dl_01 matched"]);

    let rig_b = rig(true, keys());
    rig_b
        .run(vec![good.clone(), other.clone(), good.clone()])
        .await
        .unwrap();
    assert_eq!(rig_b.sink.lines()[0], "record dl_01 unknown_key");

    let rig_c = rig(true, keys());
    rig_c
        .run(vec![other.clone(), good.clone(), bad])
        .await
        .unwrap_err();
    assert_eq!(rig_c.sink.lines(), ["record dl_01 mismatched"]);
}
