//! `POST /downloads/{id}/openings`: open a finished file, or its folder, on the computer of the engine.
use std::net::SocketAddr;
use std::sync::atomic::Ordering;

use axum::body::Bytes;
use axum::extract::ConnectInfo;
use axum::http::Method;
use serde_json::{Value, json};
use xd_core::control::{Snapshot, State};
use xd_platform_os::Call;

use crate::common::{Answer, Rig, answer, request, rig, snapshot};

async fn finished(rig: &Rig) -> Snapshot {
    let mut download = snapshot(1, State::Completed);
    download.name = "a.pdf".into();
    std::fs::write(rig.folder.join("a.pdf"), b"%PDF").expect("a file");
    rig.store.put(&download, None, None).await.expect("saved");
    download
}

/// The request as the server makes it: with the address of the other side.
async fn open(
    rig: &Rig,
    id: &str,
    from: Option<&str>,
    headers: &[(&str, &str)],
    body: &Value,
) -> Answer {
    let uri = format!("/api/v1/downloads/{id}/openings");
    let mut all = vec![("content-type", "application/json")];
    all.extend_from_slice(headers);
    let mut asked = request(
        Method::POST,
        &uri,
        &all,
        Some(Bytes::from(body.to_string())),
    );
    if let Some(address) = from {
        let peer: SocketAddr = address.parse().expect("an address");
        asked.extensions_mut().insert(ConnectInfo(peer));
    }
    answer(&rig.router, asked).await
}

fn calls(rig: &Rig) -> Vec<Call> {
    rig.os.calls.lock().expect("calls").clone()
}

#[tokio::test]
async fn ac6_the_folder_is_shown_for_a_request_from_this_computer() {
    let rig = rig().await;
    let download = finished(&rig).await;
    let done = open(
        &rig,
        &download.id,
        Some("127.0.0.1:5000"),
        &[],
        &json!({"what": "folder"}),
    )
    .await;
    assert_eq!(done.status, 204);
    assert_eq!(calls(&rig), [Call::ShowInFolder(rig.folder.join("a.pdf"))]);
}

#[tokio::test]
async fn the_file_is_opened_also_from_the_ipv6_address_of_this_computer() {
    let rig = rig().await;
    let download = finished(&rig).await;
    let body = json!({"what": "file", "accept_risk": true});
    let done = open(&rig, &download.id, Some("[::1]:5000"), &[], &body).await;
    assert_eq!(done.status, 204);
    assert_eq!(calls(&rig), [Call::Open(rig.folder.join("a.pdf"))]);
}

#[tokio::test]
async fn ac6_another_device_is_refused_and_nothing_is_opened() {
    let rig = rig().await;
    let download = finished(&rig).await;
    let body = json!({"what": "folder"});
    let other = open(&rig, &download.id, Some("192.168.1.5:5000"), &[], &body).await;
    other.problem(403, "access.not_local");
    let unknown = open(&rig, &download.id, None, &[], &body).await;
    unknown.problem(403, "access.not_local");
    let proxied = [("x-forwarded-for", "192.168.1.5")];
    let behind = open(&rig, &download.id, Some("127.0.0.1:5000"), &proxied, &body).await;
    behind.problem(403, "access.not_local");
    assert!(calls(&rig).is_empty());
}

#[tokio::test]
async fn a_file_that_is_not_finished_or_not_there_is_404() {
    let rig = rig().await;
    let mut running = snapshot(2, State::Running);
    running.name = "r.bin".into();
    std::fs::write(rig.folder.join("r.bin"), b"x").expect("a file");
    rig.store.put(&running, None, None).await.expect("saved");
    let mut gone = snapshot(3, State::Completed);
    gone.name = "gone.bin".into();
    rig.store.put(&gone, None, None).await.expect("saved");
    let body = json!({"what": "file"});
    for id in [&running.id, &gone.id] {
        let answer = open(&rig, id, Some("127.0.0.1:1"), &[], &body).await;
        answer.problem(404, "file.missing");
    }
    let ghost = snapshot(4, State::Completed).id;
    open(&rig, &ghost, Some("127.0.0.1:1"), &[], &body)
        .await
        .problem(404, "download.missing");
    assert!(calls(&rig).is_empty());
}

#[tokio::test]
async fn a_damaged_body_is_refused_and_a_refusing_computer_is_reported() {
    let rig = rig().await;
    let download = finished(&rig).await;
    let here = Some("127.0.0.1:1");
    for body in [
        json!({"what": "both"}),
        json!({}),
        json!({"what": "file", "more": 1}),
    ] {
        open(&rig, &download.id, here, &[], &body)
            .await
            .problem(422, "link.invalid");
    }
    rig.os.refuse.store(true, Ordering::SeqCst);
    let refused = open(&rig, &download.id, here, &[], &json!({"what": "file"})).await;
    refused.problem(500, "os.refused");
}

#[tokio::test]
async fn test_opening_risk_refuses_mismatched_and_infected_unless_accepted() {
    let rig = rig().await;
    let here = Some("127.0.0.1:5000");

    let mismatched = finished(&rig).await;
    let mismatch = xd_core::control::Failure::new("checksum.mismatch")
        .with("expected", "aaaa")
        .with("actual", "bbbb");
    xd_feature_library::save_result(
        &rig.state.pool,
        &mismatched.id,
        mismatched.revision,
        &xd_feature_library::StepResult {
            verified: "mismatched".into(),
            scan: "unchecked".into(),
            failure: Some(mismatch),
        },
    )
    .await
    .unwrap();

    let blocked = open(&rig, &mismatched.id, here, &[], &json!({"what": "file"})).await;
    let values = blocked.problem(409, "checksum.mismatch");
    assert_eq!(values["expected"], "aaaa");
    assert_eq!(values["actual"], "bbbb");
    assert!(calls(&rig).is_empty());

    let accepted = open(
        &rig,
        &mismatched.id,
        here,
        &[],
        &json!({"what": "file", "accept_risk": true}),
    )
    .await;
    assert_eq!(accepted.status, 204);
    assert_eq!(calls(&rig), [Call::Open(rig.folder.join("a.pdf"))]);

    let infected = finished(&rig).await;
    xd_feature_library::save_result(
        &rig.state.pool,
        &infected.id,
        infected.revision,
        &xd_feature_library::StepResult {
            verified: "matched".into(),
            scan: "infected".into(),
            failure: Some(xd_core::control::Failure::new("scan.infected").with("name", "Eicar")),
        },
    )
    .await
    .unwrap();
    let virus = open(&rig, &infected.id, here, &[], &json!({"what": "file"})).await;
    assert_eq!(virus.problem(409, "scan.infected")["name"], "Eicar");
}
