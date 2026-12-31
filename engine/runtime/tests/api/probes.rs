//! Asking about a link before it is added.
use serde_json::{Value, json};

use crate::common::{Parts, link, rig, rig_with};

const PROBES: &str = "/api/v1/probes";

#[tokio::test]
async fn a_probe_gives_name_size_and_resume_and_keeps_a_draft() {
    let rig = rig().await;
    let answer = rig.post(PROBES, &json!({ "url": link("/a.bin") })).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    let d = &answer.body;
    let draft = d["draft"].as_str().unwrap();
    assert!(draft.starts_with("dr_") && draft.len() == 29, "{draft}");
    assert_eq!(
        (d["kind"].as_str(), d["name"].as_str(), d["size"].as_u64()),
        (Some("file"), Some("a.bin"), Some(1000))
    );
    assert_eq!(
        (d["resumable"].clone(), d["content_type"].as_str()),
        (json!(true), Some("application/octet-stream"))
    );
    assert_eq!(
        (
            d["duplicate_of"].clone(),
            d["exists"].clone(),
            d["free_bytes"].as_u64()
        ),
        (Value::Null, json!(false), Some(5000))
    );
    assert_eq!(rig.lanes.lock().unwrap().as_slice(), ["direct"]);
    let kept = rig.app.draft(draft).expect("the draft is kept");
    assert_eq!(kept.request.link, link("/a.bin"));
    assert_eq!(kept.answer.name, "a.bin");
}

#[tokio::test]
async fn everything_the_client_sends_is_part_of_the_request() {
    let rig = rig().await;
    let body = json!({
        "url": link("/a.bin"), "method": "HEAD",
        "headers": [{ "name": "Authorization", "value": "Bearer t" }],
        "body_base64": "eA==", "page_url": "https://p.example/", "credential": "cred_1"
    });
    let answer = rig.post(PROBES, &body).await;
    let kept = rig
        .app
        .draft(answer.body["draft"].as_str().unwrap())
        .unwrap()
        .request;
    assert_eq!(kept.method, "HEAD");
    assert_eq!(
        kept.headers,
        vec![("Authorization".to_owned(), "Bearer t".to_owned())]
    );
    assert_eq!(kept.body.as_deref(), Some(&b"x"[..]));
    assert_eq!(
        (kept.page.as_deref(), kept.credential.as_deref()),
        (Some("https://p.example/"), Some("cred_1"))
    );
}

#[tokio::test]
async fn a_page_and_an_unknown_size_are_told_as_they_are() {
    let rig = rig().await;
    let page = rig.post(PROBES, &json!({ "url": link("/page") })).await;
    assert_eq!(
        (page.body["kind"].as_str(), page.body["resumable"].clone()),
        (Some("page"), json!(false))
    );
    let unknown = rig
        .post(PROBES, &json!({ "url": link("/unknown-size") }))
        .await;
    assert_eq!(
        (
            unknown.body["size"].clone(),
            unknown.body["content_type"].clone(),
            unknown.body["kind"].as_str()
        ),
        (Value::Null, Value::Null, Some("file"))
    );
}

#[tokio::test]
async fn a_draft_is_forgotten_after_ten_minutes() {
    let rig = rig().await;
    tokio::time::pause();
    let first = rig.post(PROBES, &json!({ "url": link("/a.bin") })).await;
    let first = first.body["draft"].as_str().unwrap().to_owned();
    tokio::time::advance(std::time::Duration::from_secs(9 * 60)).await;
    assert!(rig.app.draft(&first).is_some());
    tokio::time::advance(std::time::Duration::from_secs(61)).await;
    assert!(rig.app.draft(&first).is_none());
    let second = rig.post(PROBES, &json!({ "url": link("/a.bin") })).await;
    assert!(
        rig.app
            .draft(second.body["draft"].as_str().unwrap())
            .is_some()
    );
}

#[tokio::test]
async fn a_link_that_cannot_be_used_is_a_422() {
    let rig = rig().await;
    let bad = [
        json!({ "url": "not a link" }),
        json!({ "url": "ftp://example.com/x" }),
        json!({ "url": link("/a"), "method": "G T" }),
        json!({ "url": link("/a"), "headers": [{ "name": "a b", "value": "x" }] }),
        json!({ "url": link("/a"), "body_base64": "%%" }),
        json!({ "nothing": 1 }),
    ];
    for body in bad {
        rig.post(PROBES, &body).await.problem(422, "link.invalid");
    }
    assert!(rig.lanes.lock().unwrap().is_empty());
}

#[tokio::test]
async fn what_the_source_says_becomes_the_right_problem() {
    let rig = rig().await;
    rig.post(PROBES, &json!({ "url": link("/auth") }))
        .await
        .problem(401, "source.sign_in");
    rig.post(PROBES, &json!({ "url": link("/slow") }))
        .await
        .problem(502, "source.unreachable");
    rig.post(PROBES, &json!({ "url": link("/changed") }))
        .await
        .problem(502, "source.unreachable");
    rig.post(PROBES, &json!({ "url": link("/empty") }))
        .await
        .problem(502, "source.unreachable");
    let missing = rig.post(PROBES, &json!({ "url": link("/missing") })).await;
    assert_eq!(missing.problem(502, "source.missing")["status"], "404");
}

#[tokio::test]
async fn two_sources_that_fit_equally_are_a_fault_of_the_modules() {
    let rig = rig_with(Parts {
        twin: true,
        ..Parts::default()
    })
    .await;
    let answer = rig.post(PROBES, &json!({ "url": link("/a.bin") })).await;
    assert_eq!(
        answer.problem(500, "source.ambiguous")["sources"],
        "fake.one,fake.two"
    );
}

#[tokio::test]
async fn without_a_lane_nothing_is_asked() {
    for parts in [
        Parts {
            no_lane: true,
            ..Parts::default()
        },
        Parts {
            closed: true,
            ..Parts::default()
        },
    ] {
        let rig = rig_with(parts).await;
        rig.post(PROBES, &json!({ "url": link("/a.bin") }))
            .await
            .problem(502, "source.unreachable");
        assert!(rig.lanes.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn a_disk_that_refuses_gives_no_free_space() {
    let rig = rig_with(Parts {
        broken_disk: true,
        ..Parts::default()
    })
    .await;
    let answer = rig.post(PROBES, &json!({ "url": link("/a.bin") })).await;
    assert_eq!(answer.body["free_bytes"], 0);
}

#[tokio::test]
async fn a_probe_reports_duplicate_of_for_a_normalised_match_ac3() {
    let rig = rig().await;
    let id = rig.fake.seed("/a.bin", 1);
    rig.fake.all.lock().unwrap()[0].request.link = "http://A.example:80/a.bin".into();
    let answer = rig
        .post(PROBES, &json!({ "url": "http://a.example/a.bin" }))
        .await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    assert_eq!(answer.body["duplicate_of"], id);
}
