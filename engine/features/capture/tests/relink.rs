//! A new click on a file whose download failed: which old download gets the new link?
use xd_core::control::{Desired, Failure, Plan, Snapshot, State, Target};
use xd_core::source::Request;
use xd_feature_capture::domain::relink::{Seen, same_download};

const PAGE: &str = "https://example.test/gallery";

fn failed(id: &str, name: &str, size: Option<u64>, page: Option<&str>) -> Snapshot {
    Snapshot {
        id: id.into(),
        name: name.into(),
        target: Target {
            root: String::new(),
            folder: String::new(),
            name: None,
        },
        request: Request {
            page: page.map(String::from),
            ..Request::default()
        },
        desired: Desired::Running,
        state: State::Failed,
        hold: None,
        paused_by: None,
        done: 2_000_000_000,
        size,
        owner: "local".into(),
        by: "extension".into(),
        group: None,
        plan: Plan {
            connections: None,
            bytes_per_sec: None,
            queue: None,
            priority: 0,
        },
        failure: Some(Failure::new("source.link_expired")),
        added_at: 0,
        revision: 1,
    }
}

fn seen(name: &str, size: Option<u64>) -> Seen {
    Seen {
        name: name.into(),
        size,
    }
}

fn ids(list: &[&Snapshot]) -> Vec<String> {
    list.iter().map(|s| s.id.clone()).collect()
}

#[test]
fn ac1_one_failed_download_with_the_same_page_name_and_size_is_found() {
    let list = [failed(
        "dl_1",
        "photos.zip",
        Some(3_000_000_000),
        Some(PAGE),
    )];
    let found = same_download(&seen("photos.zip", Some(3_000_000_000)), PAGE, &list);
    assert_eq!(found.unwrap().map(|s| s.id.as_str()), Some("dl_1"));
}

#[test]
fn ac2_two_failed_downloads_with_the_same_name_make_the_user_choose() {
    let list = [
        failed("dl_1", "photos.zip", Some(5), Some(PAGE)),
        failed("dl_2", "photos.zip", Some(5), Some(PAGE)),
    ];
    let found = same_download(&seen("photos.zip", Some(5)), PAGE, &list);
    assert_eq!(ids(&found.unwrap_err()), ["dl_1", "dl_2"]);
}

#[test]
fn nothing_fits_gives_none() {
    assert!(
        same_download(&seen("a.zip", Some(5)), PAGE, &[])
            .unwrap()
            .is_none()
    );
}

#[test]
fn another_page_name_or_size_does_not_fit() {
    let list = [
        failed("dl_1", "photos.zip", Some(5), Some("https://other.test/")),
        failed("dl_2", "other.zip", Some(5), Some(PAGE)),
        failed("dl_3", "photos.zip", Some(6), Some(PAGE)),
        failed("dl_4", "photos.zip", Some(5), None),
    ];
    assert!(
        same_download(&seen("photos.zip", Some(5)), PAGE, &list)
            .unwrap()
            .is_none()
    );
}

#[test]
fn a_download_that_has_not_failed_does_not_fit() {
    let mut running = failed("dl_1", "photos.zip", Some(5), Some(PAGE));
    running.state = State::Running;
    let list = [running];
    assert!(
        same_download(&seen("photos.zip", Some(5)), PAGE, &list)
            .unwrap()
            .is_none()
    );
}

#[test]
fn an_unknown_size_is_no_proof_of_the_same_file() {
    let list = [failed("dl_1", "photos.zip", None, Some(PAGE))];
    assert!(
        same_download(&seen("photos.zip", None), PAGE, &list)
            .unwrap()
            .is_none()
    );
    let list = [failed("dl_1", "photos.zip", Some(5), Some(PAGE))];
    assert!(
        same_download(&seen("photos.zip", None), PAGE, &list)
            .unwrap()
            .is_none()
    );
}

#[test]
fn only_the_fitting_ones_are_offered() {
    let list = [
        failed("dl_1", "photos.zip", Some(5), Some(PAGE)),
        failed("dl_2", "other.zip", Some(5), Some(PAGE)),
        failed("dl_3", "photos.zip", Some(5), Some(PAGE)),
    ];
    let found = same_download(&seen("photos.zip", Some(5)), PAGE, &list);
    assert_eq!(ids(&found.unwrap_err()), ["dl_1", "dl_3"]);
}
