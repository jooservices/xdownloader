//! At most 100 times the packed size, 100,000 entries and 50 GB. Cheaper limits for the tests.
use crate::common::*;
use serde_json::json;
use xd_step_extract::Limits;

#[test]
fn the_default_limits_are_the_ones_of_the_ticket() {
    let limits = Limits::default();
    assert_eq!(limits.ratio, 100);
    assert_eq!(limits.entries, 100_000);
    assert_eq!(limits.bytes, 50_000_000_000);
}

#[tokio::test]
async fn data_that_grows_more_than_100_times_is_too_large() {
    let rig = Rig::new();
    let zeros = vec![0_u8; 2_000_000];
    let archive = rig.write("a.zip", &zip_bytes(&[("zeros", &zeros)], None));

    let error = rig
        .run(&rig.step(), &[archive], json!({}))
        .await
        .unwrap_err();

    assert_eq!(failure(&error), ("extract.too_large", false));
    assert_eq!(error.failure.values["limit"], "ratio");
    assert_eq!(tree(&rig.path("")), vec!["a.zip"]);
}

#[tokio::test]
async fn data_that_grows_less_than_100_times_is_unpacked() {
    let rig = Rig::new();
    let text = noise(20_000);
    let archive = rig.write("a.zip", &zip_bytes(&[("text", &text)], None));

    let files = rig.run(&rig.step(), &[archive], json!({})).await.unwrap();

    assert_eq!(fs_len(&files[0]), 20_000);
}

fn fs_len(path: &std::path::Path) -> u64 {
    std::fs::metadata(path).unwrap().len()
}

#[tokio::test]
async fn too_many_entries_are_too_large_in_every_format() {
    let rig = Rig::new();
    let step = rig.step().with_limits(Limits {
        entries: 2,
        ..Limits::default()
    });
    let names = [("a", &b"1"[..]), ("b", b"2"), ("c", b"3")];
    let zip = rig.write("z.zip", &zip_bytes(&names, None));
    let seven = rig.write("s.7z", &sevenz_bytes(&names, None));
    let rar = rig.write("r.rar", b"file a 1\nfile b 2\nfile c 3\n");

    for archive in [zip, seven, rar] {
        let error = rig.run(&step, &[archive], json!({})).await.unwrap_err();
        assert_eq!(failure(&error), ("extract.too_large", false));
        assert_eq!(error.failure.values["limit"], "entries");
    }
    assert_eq!(
        tree(&rig.path("")),
        vec!["r.rar", "s.7z", "xd-fake-unrar.calls", "z.zip"]
    );
}

#[tokio::test]
async fn more_bytes_than_the_limit_are_too_large_in_every_format() {
    let rig = Rig::new();
    let step = rig.step().with_limits(Limits {
        bytes: 1500,
        ..Limits::default()
    });
    let data = noise(1000);
    let two = [("a", &data[..]), ("b", &data[..])];
    let zip = rig.write("z.zip", &zip_bytes(&two, None));
    let seven = rig.write("s.7z", &sevenz_bytes(&two, None));
    let rar = rig.write("r.rar", b"big a 1000\nbig b 1000\n");

    for archive in [zip, seven, rar] {
        let error = rig.run(&step, &[archive], json!({})).await.unwrap_err();
        assert_eq!(failure(&error), ("extract.too_large", false));
        assert_eq!(error.failure.values["limit"], "bytes");
    }
    assert_eq!(
        tree(&rig.path("")),
        vec!["r.rar", "s.7z", "xd-fake-unrar.calls", "z.zip"]
    );
}

#[tokio::test]
async fn a_rar_that_grows_more_than_100_times_is_too_large() {
    let rig = Rig::new();
    let archive = rig.write("a.rar", b"big zeros 100000\n");

    let error = rig
        .run(&rig.step(), &[archive], json!({}))
        .await
        .unwrap_err();

    assert_eq!(error.failure.values["limit"], "ratio");
}
