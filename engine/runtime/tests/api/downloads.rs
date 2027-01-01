//! Add, read, change, list and remove, and the folders a user may use.
use axum::http::Method;
use serde_json::{Value, json};
use xd_core::control::{Desired, State};
use xd_core::files::Removal;
use xd_runtime::show;
use xd_test_kit::FakeServer;

use crate::common::{Parts, START, headers_of, link, one_new_group, rig, rig_with};

const DOWNLOADS: &str = "/api/v1/downloads";

fn id_of(answer: &crate::common::Answer) -> String {
    answer.body["id"].as_str().expect("an id").to_owned()
}

// AC1
#[tokio::test]
async fn a_posted_link_is_created_with_location_and_etag() {
    let server = FakeServer::start(1).await;
    server.file("/a.bin", 1000);
    let rig = rig().await;
    let body = json!({ "url": format!("{}/a.bin", server.url) });
    let answer = rig
        .send(
            Method::POST,
            DOWNLOADS,
            &[("idempotency-key", "k-1")],
            &body,
        )
        .await;
    assert_eq!(answer.status, 201, "{}", answer.body);
    let id = id_of(&answer);
    assert!(id.starts_with("dl_"));
    assert_eq!(answer.header("location"), format!("/api/v1/downloads/{id}"));
    assert_eq!(answer.header("etag"), "\"1\"");
    assert!(["queued", "running"].contains(&answer.body["state"].as_str().unwrap()));
    assert_eq!(answer.body["revision"], 1);
    assert_eq!(answer.body["url"], body["url"]);
}

#[tokio::test]
async fn the_same_key_adds_one_download() {
    let rig = rig().await;
    let body = json!({ "url": link("/a.bin") });
    let first = rig
        .send(
            Method::POST,
            DOWNLOADS,
            &[("idempotency-key", "same")],
            &body,
        )
        .await;
    let again = rig
        .send(
            Method::POST,
            DOWNLOADS,
            &[("idempotency-key", "same")],
            &body,
        )
        .await;
    assert_eq!((first.status.as_u16(), again.status.as_u16()), (201, 201));
    assert_eq!(first.body["id"], again.body["id"]);
    assert_eq!(again.header("etag"), "\"1\"");
    assert_eq!(again.header("location"), first.header("location"));
    assert_eq!(rig.fake.all.lock().unwrap().len(), 1);
    let other_body = json!({ "url": link("/b.bin") });
    let mismatch = rig
        .send(
            Method::POST,
            DOWNLOADS,
            &[("idempotency-key", "same")],
            &other_body,
        )
        .await;
    mismatch.problem(422, "idempotency.mismatch");
    let other = rig
        .send(
            Method::POST,
            DOWNLOADS,
            &[("idempotency-key", "other")],
            &body,
        )
        .await;
    assert_ne!(other.body["id"], first.body["id"]);
}

#[tokio::test]
async fn without_a_key_every_post_adds() {
    let rig = rig().await;
    let body = json!({ "url": link("/a.bin") });
    let (one, two) = (
        rig.post(DOWNLOADS, &body).await,
        rig.post(DOWNLOADS, &body).await,
    );
    assert_ne!(one.body["id"], two.body["id"]);
    assert_eq!(rig.fake.all.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn everything_a_client_sends_reaches_the_core() {
    let rig = rig().await;
    let body = json!({
        "url": link("/a.bin?token=x"),
        "method": "POST",
        "headers": [{ "name": "Cookie", "value": "a=b" }],
        "body_base64": "aGVsbG8=",
        "page_url": "https://example.com/page",
        "credential": "cred_1",
        "target": { "root": "other", "folder": "films/2026", "name": "x.bin" },
        "desired_state": "paused",
        "plan": { "connections": 4, "bytes_per_sec": 1000, "queue": "q_1", "priority": 1 },
        "extras": { "lane": "direct", "headers": [{ "name": "X-Extra", "value": "1" }],
                    "in_order": true },
        "media": { "height": 720, "codec": null, "audio_only": false, "audio_language": null,
                   "subtitle_language": null, "container": "mp4", "from": null, "to": null,
                   "cover": false, "skip_sponsors": false, "whole_playlist": false },
        "mirrors": ["https://mirror.example.com/a.bin"],
        "group": "grp_1",
        "resolution": "res_1",
        "on_duplicate": "rename"
    });
    let answer = rig.post(DOWNLOADS, &body).await;
    assert_eq!(answer.status, 201, "{}", answer.body);
    let seen = rig.fake.snapshot(&id_of(&answer));
    let request = &seen.request;
    assert_eq!(request.link, link("/a.bin?token=x"));
    assert_eq!(request.method, "POST");
    assert_eq!(request.body.as_deref(), Some(&b"hello"[..]));
    assert_eq!(request.page.as_deref(), Some("https://example.com/page"));
    assert_eq!(request.credential.as_deref(), Some("cred_1"));
    let headers = headers_of(request);
    assert_eq!(
        (headers["Cookie"].as_str(), headers["X-Extra"].as_str()),
        ("a=b", "1")
    );
    assert_eq!(request.options["media"]["height"], 720);
    assert_eq!(
        request.options["downloads"]["mirrors"][0],
        "https://mirror.example.com/a.bin"
    );
    assert_eq!(request.options["downloads"]["resolution"], "res_1");
    assert_eq!(request.options["downloads"]["on_duplicate"], "rename");
    assert_eq!(seen.target.root, "other");
    assert_eq!(seen.target.folder, "films/2026");
    assert_eq!(seen.target.name.as_deref(), Some("x.bin"));
    assert_eq!(seen.desired, Desired::Paused);
    assert_eq!((seen.plan.connections, seen.plan.priority), (Some(4), 1));
    assert_eq!(seen.plan.queue.as_deref(), Some("q_1"));
    assert_eq!(seen.group.as_deref(), Some("grp_1"));
    assert_eq!((seen.owner.as_str(), seen.by.as_str()), ("local", "user"));
    assert_eq!(answer.body["state"], "paused");
    assert_eq!(answer.body["extras"]["lane"], "direct");
    assert_eq!(answer.body["extras"]["in_order"], true);
    assert_eq!(answer.body["extras"]["credential"], "cred_1");
    assert_eq!(
        answer.body["extras"]["headers"],
        json!([{ "name": "X-Extra", "value": "1" }])
    );
    assert!(!answer.body.to_string().contains("a=b"));
}

#[tokio::test]
async fn the_credential_of_the_extras_is_used_when_none_is_on_top() {
    let rig = rig().await;
    let body = json!({ "url": link("/a.bin"), "extras": { "credential": "cred_2" } });
    let answer = rig.post(DOWNLOADS, &body).await;
    assert_eq!(
        rig.fake
            .snapshot(&id_of(&answer))
            .request
            .credential
            .as_deref(),
        Some("cred_2")
    );
}

#[tokio::test]
async fn a_download_shows_the_fields_of_later_modules_empty() {
    let rig = rig().await;
    let id = rig.fake.seed("/a.bin", 3);
    let answer = rig.get(&format!("{DOWNLOADS}/{id}")).await;
    assert_eq!(answer.status, 200);
    assert_eq!(answer.header("etag"), "\"3\"");
    let d = &answer.body;
    assert_eq!(d["id"], id.as_str());
    assert_eq!(
        (d["name"].as_str(), d["site"].as_str()),
        (Some("a.bin"), Some("127.0.0.1:17999"))
    );
    assert_eq!(d["url"], link("/a.bin"));
    assert_eq!(
        d["target"],
        json!({ "root": "", "folder": "", "name": null })
    );
    assert_eq!(
        (d["kind"].as_str(), d["verified"].as_str()),
        (Some("other"), Some("unchecked"))
    );
    assert_eq!(
        (d["state"].as_str(), d["desired_state"].as_str()),
        (Some("queued"), Some("running"))
    );
    assert_eq!(
        (
            d["hold"].clone(),
            d["paused_by"].clone(),
            d["failure"].clone()
        ),
        (Value::Null, Value::Null, Value::Null)
    );
    assert_eq!(
        (d["done"].as_u64(), d["size"].as_u64()),
        (Some(0), Some(1000))
    );
    assert_eq!(
        d["plan"],
        json!({ "connections": null, "bytes_per_sec": null, "queue": null, "priority": 0 })
    );
    assert_eq!(d["extras"]["headers"], json!([]));
    assert_eq!(d["extras"]["proxy"], Value::Null);
    assert_eq!(d["extras"]["when_done"], "nothing");
    assert_eq!(d["extras"]["browser_like"], true);
    assert_eq!(
        (d["tags"].clone(), d["note"].as_str()),
        (json!([]), Some(""))
    );
    assert_eq!(
        (d["page_url"].clone(), d["group"].clone()),
        (Value::Null, Value::Null)
    );
    assert_eq!(
        (d["owner"].as_str(), d["by"].as_str()),
        (Some("local"), Some("user"))
    );
    assert_eq!(d["added_at"], "2023-11-14T22:13:20.000Z");
    assert_eq!(
        (d["finished_at"].clone(), d["revision"].as_u64()),
        (Value::Null, Some(3))
    );
    assert_eq!(
        (
            d["scan"].as_str(),
            d["presence"].as_str(),
            d["resumable"].as_bool()
        ),
        (Some("none"), Some("here"), Some(false))
    );
    assert!(d.get("passage").is_none());
}

#[tokio::test]
async fn a_download_view_never_returns_cookie_header_values() {
    let rig = rig().await;
    let id = rig.fake.seed("/private.bin", 3);
    {
        let mut all = rig.fake.all.lock().unwrap();
        all[0].request.headers = vec![
            ("Cookie".into(), "session-secret".into()),
            ("Authorization".into(), "Bearer token-secret".into()),
            ("User-Agent".into(), "Browser/1".into()),
        ];
    }

    let answer = rig.get(&format!("{DOWNLOADS}/{id}")).await;
    assert_eq!(answer.status.as_u16(), 200);
    assert_eq!(
        answer.body["extras"]["headers"],
        json!([
            { "name": "User-Agent", "value": "Browser/1" }
        ])
    );
    assert!(!answer.body.to_string().contains("session-secret"));
    assert!(!answer.body.to_string().contains("token-secret"));
}

#[tokio::test]
async fn proxy_option_is_wired_between_download_extras_and_request_options() {
    let rig = rig().await;
    let body = json!({
        "url": link("/proxied.bin"),
        "extras": {
            "proxy": {
                "type": "http",
                "host": "proxy.test",
                "port": 8080,
                "bypass": ["localhost"]
            }
        }
    });
    let created = rig.post(DOWNLOADS, &body).await;
    assert_eq!(created.status.as_u16(), 201, "{:?}", created.body);
    let stored = rig.fake.all.lock().unwrap()[0].request.options.clone();
    assert_eq!(stored["proxy"]["type"], "http");
    assert_eq!(stored["proxy"]["host"], "proxy.test");
    assert_eq!(stored["proxy"]["port"], 8080);

    // A captured download stores its proxy in options["proxy"] and exposes it in extras.proxy.
    let id = rig.fake.seed("/cap.bin", 10);
    rig.fake.all.lock().unwrap()[1].request.options.insert(
        "proxy".into(),
        json!({"type": "http", "host": "cap-proxy.test", "port": 3128, "bypass": []}),
    );
    let view = rig.get(&format!("{DOWNLOADS}/{id}")).await;
    assert_eq!(view.status.as_u16(), 200);
    assert_eq!(view.body["extras"]["proxy"]["host"], "cap-proxy.test");
    assert_eq!(view.body["extras"]["proxy"]["port"], 3128);
}

#[tokio::test]
async fn a_failed_and_a_held_download_show_their_codes() {
    let rig = rig().await;
    let id = rig.fake.seed("/a.bin", 1);
    {
        let mut all = rig.fake.all.lock().unwrap();
        all[0].state = State::Held;
        all[0].hold = Some(xd_core::control::Failure::new("vpn.down").with("lane", "x"));
        all[0].paused_by = Some("dl_other".into());
        all[0].failure = Some(xd_core::control::Failure::new("disk.full"));
        all[0].group = Some("grp".into());
        all[0].request.page = Some("https://p.example/".into());
    }
    let d = rig.get(&format!("{DOWNLOADS}/{id}")).await.body;
    assert_eq!(d["state"], "held");
    assert_eq!(
        d["hold"],
        json!({ "code": "vpn.down", "values": { "lane": "x" } })
    );
    assert_eq!(d["failure"], json!({ "code": "disk.full", "values": {} }));
    assert_eq!(
        (d["paused_by"].as_str(), d["group"].as_str()),
        (Some("dl_other"), Some("grp"))
    );
    assert_eq!(d["page_url"], "https://p.example/");
}

// AC3
#[tokio::test]
async fn an_unknown_id_is_a_problem_document_with_status_404() {
    let rig = rig().await;
    let answer = rig.get("/api/v1/downloads/dl_none").await;
    answer.problem(404, "download.missing");
    assert_eq!(answer.body["values"], json!({}));
}

#[tokio::test]
async fn errors_of_the_core_become_problems() {
    let rig = rig().await;
    let denied = rig
        .post(DOWNLOADS, &json!({ "url": link("/denied") }))
        .await;
    assert_eq!(denied.problem(403, "gate.denied")["code"], "quota.exceeded");
    let id = rig.fake.seed("/stuck", 1);
    let answer = rig
        .patch(&id, None, &json!({ "desired_state": "running" }))
        .await;
    answer.problem(409, "download.not_resumable");
    let old = rig
        .patch(&id, Some("\"9\""), &json!({ "desired_state": "running" }))
        .await;
    assert_eq!(old.problem(412, "revision.old")["current"], "1");
}

#[tokio::test]
async fn a_link_that_is_not_a_link_is_refused() {
    let rig = rig().await;
    let bad = [
        json!({ "url": "not a link" }),
        json!({ "url": "/relative/path" }),
        json!({ "url": "http://" }),
        json!({ "url": link("/a"), "method": "GE T" }),
        json!({ "url": link("/a"), "headers": [{ "name": "bad name", "value": "x" }] }),
        json!({ "url": link("/a"), "headers": [{ "name": "X", "value": "a\nb" }] }),
        json!({ "url": link("/a"), "body_base64": "***" }),
        json!({ "url": link("/a"), "unknown": 1 }),
        json!({ "url": link("/a"), "plan": { "priority": 5 } }),
        json!({ "method": "GET" }),
        json!([1]),
    ];
    for body in bad {
        rig.post(DOWNLOADS, &body)
            .await
            .problem(422, "link.invalid");
    }
    let broken = rig
        .call(Method::POST, DOWNLOADS, &[], Some("{".into()))
        .await;
    broken.problem(422, "link.invalid");
    assert!(rig.fake.all.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_folder_outside_the_allowed_ones_is_refused() {
    let rig = rig().await;
    let cases = [
        (
            json!({ "root": "downloads", "folder": "../x", "name": null }),
            "outside",
        ),
        (
            json!({ "root": "downloads", "folder": "/abs", "name": null }),
            "outside",
        ),
        (
            json!({ "root": "downloads", "folder": "a\\b", "name": null }),
            "outside",
        ),
        (
            json!({ "root": "downloads", "folder": "C:/x", "name": null }),
            "outside",
        ),
        (
            json!({ "root": "downloads", "folder": "", "name": "a/b" }),
            "name",
        ),
        (
            json!({ "root": "nowhere", "folder": "", "name": null }),
            "root",
        ),
    ];
    for (target, reason) in cases {
        let body = json!({ "url": link("/a.bin"), "target": target });
        let answer = rig.post(DOWNLOADS, &body).await;
        assert_eq!(
            answer.problem(422, "folder.not_allowed")["reason"],
            reason,
            "{target}"
        );
    }
    let id = rig.fake.seed("/a.bin", 1);
    let target = json!({ "target": { "folder": "../x" } });
    let changed = rig.patch(&id, Some("\"1\""), &target).await;
    changed.problem(422, "folder.not_allowed");
    let good =
        json!({ "url": link("/a.bin"), "target": { "root": "", "folder": "", "name": null } });
    assert_eq!(rig.post(DOWNLOADS, &good).await.status, 201);
}

#[tokio::test]
async fn a_draft_is_used_up_by_the_download() {
    let rig = rig().await;
    let probe = rig
        .post("/api/v1/probes", &json!({ "url": link("/a.bin") }))
        .await;
    let draft = probe.body["draft"].as_str().unwrap().to_owned();
    assert!(rig.app.draft(&draft).is_some());
    let body = json!({ "url": link("/a.bin"), "draft": draft });
    assert_eq!(rig.post(DOWNLOADS, &body).await.status, 201);
    assert!(rig.app.draft(&draft).is_none());
    let unknown = json!({ "url": link("/a.bin"), "draft": "dr_unknown" });
    assert_eq!(rig.post(DOWNLOADS, &unknown).await.status, 201);
}

// AC2
#[tokio::test]
async fn the_second_client_with_an_old_etag_gets_412() {
    let rig = rig().await;
    let id = rig.fake.seed("/a.bin", 3);
    let a = rig
        .patch(&id, Some("\"3\""), &json!({ "plan": { "priority": 1 } }))
        .await;
    assert_eq!(a.status, 200, "{}", a.body);
    assert_eq!(a.header("etag"), "\"4\"");
    assert_eq!(a.body["plan"]["priority"], 1);
    let b = rig
        .patch(&id, Some("\"3\""), &json!({ "plan": { "priority": -1 } }))
        .await;
    assert_eq!(b.problem(412, "revision.old")["current"], "4");
    assert_eq!(rig.fake.snapshot(&id).plan.priority, 1);
}

#[tokio::test]
async fn only_a_quoted_whole_number_is_a_revision() {
    let rig = rig().await;
    let id = rig.fake.seed("/a.bin", 3);
    let change = json!({ "plan": { "priority": 1 } });
    for bad in ["*", "abc", "\"\"", "W/\"3\"", "3"] {
        rig.patch(&id, Some(bad), &change)
            .await
            .problem(428, "revision.missing");
    }
    assert_eq!(rig.fake.snapshot(&id).revision, 3);
    let good = rig.patch(&id, Some("\"3\""), &change).await;
    assert_eq!(good.header("etag"), "\"4\"");
}

#[tokio::test]
async fn a_change_of_more_than_the_wish_needs_a_revision() {
    let rig = rig().await;
    let id = rig.fake.seed("/a.bin", 1);
    let answer = rig
        .patch(&id, None, &json!({ "plan": { "priority": 1 } }))
        .await;
    answer.problem(428, "revision.missing");
    assert_eq!(rig.fake.snapshot(&id).plan.priority, 0);
    for body in [
        json!({ "note": "x" }),
        json!({ "urgent": true }),
        json!({ "tags": [] }),
    ] {
        rig.patch(&id, None, &body)
            .await
            .problem(428, "revision.missing");
    }
    rig.patch("dl_none", None, &json!({ "note": "x" }))
        .await
        .problem(404, "download.missing");
}

#[tokio::test]
async fn the_wish_alone_needs_no_revision_and_a_wrong_one_is_refused() {
    let rig = rig().await;
    let id = rig.fake.seed("/a.bin", 1);
    let paused = rig
        .patch(&id, None, &json!({ "desired_state": "paused" }))
        .await;
    assert_eq!(
        (paused.status.as_u16(), paused.body["state"].as_str()),
        (200, Some("paused"))
    );
    assert_eq!(paused.header("etag"), "\"2\"");
    let same = rig
        .patch(&id, Some("\"2\""), &json!({ "desired_state": "paused" }))
        .await;
    assert_eq!(same.header("etag"), "\"2\"");
    let stale = rig
        .patch(&id, Some("\"1\""), &json!({ "desired_state": "running" }))
        .await;
    stale.problem(412, "revision.old");
    let empty = rig.patch(&id, Some("\"1\""), &json!({})).await;
    empty.problem(412, "revision.old");
    let nothing = rig.patch(&id, Some("\"2\""), &json!({})).await;
    assert_eq!(nothing.status, 200);
}

#[tokio::test]
async fn a_change_and_a_wish_together_are_one_revision_check() {
    let rig = rig().await;
    let id = rig.fake.seed("/a.bin", 5);
    let both = json!({ "desired_state": "paused", "plan": { "connections": 2 } });
    let answer = rig.patch(&id, Some("\"5\""), &both).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    assert_eq!(answer.body["state"], "paused");
    assert_eq!(answer.body["plan"]["connections"], 2);
    assert_eq!(answer.header("etag"), "\"7\"");
    let stale = rig.patch(&id, Some("\"5\""), &both).await;
    stale.problem(412, "revision.old");
}

#[tokio::test]
async fn plan_extras_and_target_are_merged_field_by_field_and_null_means_automatic() {
    let rig = rig().await;
    let id = rig.fake.seed("/a.bin", 1);
    let first = json!({
        "plan": { "connections": 8, "bytes_per_sec": 500, "queue": "q_1", "priority": 1 },
        "target": { "root": "other", "folder": "x", "name": "n.bin" },
        "extras": { "lane": "direct", "in_order": true, "when_done": "quit" }
    });
    assert_eq!(rig.patch(&id, Some("\"1\""), &first).await.status, 200);
    let second = json!({
        "plan": { "connections": null, "priority": 0 },
        "target": { "name": null },
        "extras": { "lane": null }
    });
    let answer = rig.patch(&id, Some("\"2\""), &second).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    let d = &answer.body;
    assert_eq!(
        d["plan"],
        json!({ "connections": null, "bytes_per_sec": 500, "queue": "q_1", "priority": 0 })
    );
    assert_eq!(
        d["target"],
        json!({ "root": "other", "folder": "x", "name": null })
    );
    assert_eq!(
        (d["extras"]["lane"].clone(), d["extras"]["in_order"].clone()),
        (Value::Null, json!(true))
    );
    assert_eq!(d["extras"]["when_done"], "quit");
}

#[tokio::test]
async fn the_link_the_headers_and_the_bundle_can_change() {
    let rig = rig().await;
    let id = rig.fake.seed("/a.bin", 1);
    let change = json!({
        "url": link("/b.bin"),
        "headers": [{ "name": "Cookie", "value": "c=d" }],
        "page_url": "https://page.example/",
        "group": "grp_9",
        "extras": { "credential": "cred_3" }
    });
    let answer = rig.patch(&id, Some("\"1\""), &change).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    let seen = rig.fake.snapshot(&id);
    assert_eq!(seen.request.link, link("/b.bin"));
    assert_eq!(answer.body["page_url"], "https://page.example/");
    assert_eq!(seen.request.credential.as_deref(), Some("cred_3"));
    assert_eq!(headers_of(&seen.request)["Cookie"], "c=d");
    assert_eq!(seen.group.as_deref(), Some("grp_9"));
    let swap = json!({ "extras": { "headers": [{ "name": "X-Y", "value": "z" }] } });
    assert_eq!(rig.patch(&id, Some("\"2\""), &swap).await.status, 200);
    let swapped = headers_of(&rig.fake.snapshot(&id).request);
    assert_eq!((swapped.len(), swapped["X-Y"].as_str()), (1, "z"));
    let out = rig
        .patch(&id, Some("\"3\""), &json!({ "group": null }))
        .await;
    assert_eq!(out.body["group"], Value::Null);
    assert_eq!(rig.fake.snapshot(&id).group, None);
}

#[tokio::test]
async fn tags_and_note_are_kept_by_the_library_and_the_revision_stays() {
    let rig = rig().await;
    let id = rig.fake.seed("/a.bin", 1);
    let answer = rig
        .patch(&id, Some("\"1\""), &json!({ "tags": ["a"], "note": "n" }))
        .await;
    assert_eq!(answer.status, 200);
    assert_eq!(answer.header("etag"), "\"1\"");
    assert_eq!(
        (answer.body["tags"].clone(), answer.body["note"].as_str()),
        (json!(["a"]), Some("n"))
    );
}

#[tokio::test]
async fn urgent_reaches_the_core_and_is_not_kept_as_a_field() {
    let rig = rig().await;
    let id = rig.fake.seed("/a.bin", 1);
    for (urgent, read) in [(true, "\"1\""), (false, "\"2\"")] {
        let answer = rig
            .patch(&id, Some(read), &json!({ "urgent": urgent }))
            .await;
        assert_eq!(answer.status, 200, "{}", answer.body);
    }
    let seen = rig.fake.urgent.lock().unwrap().clone();
    assert_eq!(seen, [(id.clone(), true), (id, false)]);
}

#[tokio::test]
async fn a_damaged_change_is_refused_before_anything_changes() {
    let rig = rig().await;
    let id = rig.fake.seed("/a.bin", 1);
    let bad = [
        json!({ "plan": { "priority": 3 } }),
        json!({ "plan": { "connections": "many" } }),
        json!({ "plan": 5 }),
        json!({ "extras": { "browser_like": null } }),
        json!({ "extras": [] }),
        json!({ "target": { "root": 1 } }),
        json!({ "url": "nope" }),
        json!({ "headers": [{ "name": "a b", "value": "x" }] }),
        json!({ "extras": { "headers": [{ "name": "a b", "value": "x" }] } }),
        json!({ "desired_state": "flying" }),
        json!({ "unknown": true }),
    ];
    for body in bad {
        rig.patch(&id, Some("\"1\""), &body)
            .await
            .problem(422, "link.invalid");
    }
    let broken = rig
        .call(
            Method::PATCH,
            &format!("{DOWNLOADS}/{id}"),
            &[("if-match", "\"1\"")],
            Some("[".into()),
        )
        .await;
    broken.problem(422, "link.invalid");
    assert_eq!(rig.fake.snapshot(&id).revision, 1);
}

#[tokio::test]
async fn removing_keeps_the_file_unless_told_otherwise() {
    let rig = rig().await;
    let one = rig.fake.seed("/a.bin", 2);
    let two = rig.fake.seed("/b.bin", 2);
    let three = rig.fake.seed("/c.bin", 2);
    for (id, query) in [
        (&one, ""),
        (&two, "?files=trash"),
        (&three, "?files=delete"),
    ] {
        let answer = rig
            .delete(&format!("{DOWNLOADS}/{id}{query}"), Some("\"2\""))
            .await;
        assert_eq!(answer.status, 204, "{}", answer.body);
        assert_eq!(answer.body, Value::Null);
    }
    let removed = rig.fake.removed.lock().unwrap().clone();
    assert_eq!(
        removed,
        vec![
            (one, None),
            (two, Some(Removal::Trash)),
            (three, Some(Removal::Delete))
        ]
    );
}

#[tokio::test]
async fn removing_is_refused_for_a_wrong_value_a_missing_revision_or_an_old_one() {
    let rig = rig().await;
    let id = rig.fake.seed("/a.bin", 2);
    let uri = format!("{DOWNLOADS}/{id}");
    rig.delete(&format!("{uri}?files=maybe"), Some("\"2\""))
        .await
        .problem(422, "link.invalid");
    rig.delete(&uri, None)
        .await
        .problem(428, "revision.missing");
    rig.delete(&uri, Some("\"1\""))
        .await
        .problem(412, "revision.old");
    rig.delete("/api/v1/downloads/dl_none", Some("\"1\""))
        .await
        .problem(404, "download.missing");
    assert!(rig.fake.removed.lock().unwrap().is_empty());
}

#[tokio::test]
async fn the_list_understands_search_state_sort_skip_and_limit() {
    let rig = rig().await;
    rig.fake.seed("/a.bin", 1);
    let answer = rig.get("/api/v1/downloads?q=Linux&filter=state:running|failed,state:paused&sort=name&skip=3&limit=7").await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    let query = rig.fake.last_query();
    assert_eq!(query.owner.as_deref(), Some("local"));
    assert_eq!(query.search.as_deref(), Some("Linux"));
    assert_eq!(
        query.states,
        vec![State::Running, State::Failed, State::Paused]
    );
    assert_eq!(
        (query.sort.by, query.sort.down),
        (xd_core::control::SortBy::Name, false)
    );
    assert_eq!((query.skip, query.limit, query.after), (3, 7, None));
}

#[tokio::test]
async fn the_list_has_good_defaults_and_every_sort() {
    let rig = rig().await;
    rig.get(DOWNLOADS).await;
    let query = rig.fake.last_query();
    assert_eq!(
        (query.sort.by, query.sort.down),
        (xd_core::control::SortBy::Added, true)
    );
    assert_eq!(
        (query.limit, query.skip, query.search.clone()),
        (100, 0, None)
    );
    assert!(query.states.is_empty());
    for (text, by, down) in [
        ("-added", xd_core::control::SortBy::Added, true),
        ("added", xd_core::control::SortBy::Added, false),
        ("-size", xd_core::control::SortBy::Size, true),
        ("state", xd_core::control::SortBy::State, false),
    ] {
        rig.get(&format!("{DOWNLOADS}?sort={text}&q=&filter="))
            .await;
        let query = rig.fake.last_query();
        assert_eq!((query.sort.by, query.sort.down), (by, down), "{text}");
        assert_eq!(query.search, None);
    }
}

#[tokio::test]
async fn pages_have_a_cursor_and_a_total() {
    let rig = rig().await;
    for n in 0..5 {
        rig.fake.seed(&format!("/f{n}"), 1);
    }
    let first = rig.get("/api/v1/downloads?limit=2").await;
    assert_eq!(first.body["items"].as_array().unwrap().len(), 2);
    assert_eq!(
        (first.body["next"].as_str(), first.body["total"].as_u64()),
        (Some("2"), Some(5))
    );
    let second = rig.get("/api/v1/downloads?limit=2&cursor=2").await;
    let queries = rig.fake.queries.lock().unwrap().clone();
    assert!(
        queries
            .iter()
            .any(|q| q.after.as_deref() == Some("2") && q.limit == 2)
    );
    assert_eq!(
        (second.body["next"].as_str(), second.body["total"].as_u64()),
        (Some("4"), Some(5))
    );
    let last = rig.get("/api/v1/downloads?limit=2&cursor=4").await;
    assert_eq!(
        (last.body["next"].clone(), last.body["total"].as_u64()),
        (Value::Null, Some(5))
    );
    let jump = rig.get("/api/v1/downloads?limit=10&skip=3").await;
    assert_eq!(
        (
            jump.body["items"].as_array().unwrap().len(),
            jump.body["total"].as_u64()
        ),
        (2, Some(5))
    );
}

#[tokio::test]
async fn the_total_of_a_long_list_counts_every_page() {
    let rig = rig().await;
    for n in 0..1200 {
        rig.fake.seed(&format!("/f{n}"), 1);
    }
    let answer = rig.get("/api/v1/downloads?limit=1").await;
    assert_eq!(answer.body["total"], 1200);
}

#[tokio::test]
async fn filters_without_a_module_and_bad_values_are_refused() {
    let rig = rig().await;
    let cases = [
        ("filter=nonsense", "nonsense", "nonsense"),
        ("filter=state:flying", "state", "state"),
        ("filter=:x", "", ""),
        ("sort=place", "place", "place"),
        ("sort=-colour", "colour", "colour"),
        ("skip=-1", "skip", "skip"),
        ("skip=x", "skip", "skip"),
        ("limit=x", "limit", "limit"),
        ("cursor=3&skip=1", "skip", "skip"),
    ];
    for (query, field, name) in cases {
        let answer = rig.get(&format!("{DOWNLOADS}?{query}")).await;
        let values = answer.problem(422, "filter.invalid");
        assert_eq!(
            (values["field"].as_str(), values["name"].as_str()),
            (Some(field), Some(name)),
            "{query}"
        );
    }
}

#[tokio::test]
async fn known_filters_are_passed_to_the_query() {
    let rig = rig().await;
    let answer = rig
        .get("/api/v1/downloads?filter=site:a.com,state:running,queue:q,group:g,size_from:2,size_to:9,added_within:7d,duplicate:true,missing:true")
        .await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    let query = rig.fake.last_query();
    assert_eq!(query.queue.as_deref(), Some("q"));
    assert_eq!(query.group.as_deref(), Some("g"));
    assert_eq!(query.states, vec![State::Running]);
    assert_eq!(
        query.filter,
        vec![
            ("site".into(), "a.com".into()),
            ("size_from".into(), "2".into()),
            ("size_to".into(), "9".into()),
            ("added_within".into(), "604800".into()),
            ("duplicate".into(), "true".into()),
            ("missing".into(), "true".into()),
        ]
    );
}

// AC2
#[tokio::test]
async fn an_unknown_filter_field_is_refused_by_its_name() {
    let rig = rig().await;
    let answer = rig.get("/api/v1/downloads?filter=colour:red").await;
    let values = answer.problem(422, "filter.invalid");
    assert_eq!(values["field"], "colour");
}

#[tokio::test]
async fn filters_without_backing_data_are_refused_by_name() {
    let rig = rig().await;
    for field in ["tag:x", "kind:video", "meaning:video"] {
        let answer = rig.get(&format!("/api/v1/downloads?filter={field}")).await;
        let values = answer.problem(422, "filter.invalid");
        assert_eq!(values["name"], field.split(':').next().unwrap());
    }
}

// AC1
#[tokio::test]
async fn ac1_search_without_accents_finds_a_vietnamese_download_name() {
    let rig = rig().await;
    let id = rig.fake.seed("/placeholder.mp4", 1);
    rig.fake.all.lock().unwrap()[0].name = "Bài giảng Giải tích 1.mp4".into();
    let answer = rig.get("/api/v1/downloads?q=bai%20giang").await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    assert_eq!(answer.body["items"][0]["id"], id);
}

#[tokio::test]
async fn the_folders_are_the_download_folder_only() {
    let rig = rig().await;
    let answer = rig.get("/api/v1/storage/roots").await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    assert_eq!(
        answer.body,
        json!([{
            "id": "downloads",
            "path": show(&rig.folder),
            "free_bytes": 5000,
            "total_bytes": 5000,
            "writable": true,
            "default": true
        }])
    );
    assert!(!answer.body[0]["path"].as_str().unwrap().contains('\\'));
}

#[tokio::test]
async fn a_folder_the_disk_refuses_is_listed_as_not_writable() {
    let rig = rig_with(Parts {
        broken_disk: true,
        ..Parts::default()
    })
    .await;
    let answer = rig.get("/api/v1/storage/roots").await;
    assert_eq!(answer.body[0]["writable"], false);
    assert_eq!(
        (
            answer.body[0]["free_bytes"].as_u64(),
            answer.body[0]["total_bytes"].as_u64()
        ),
        (Some(0), Some(0))
    );
}

#[tokio::test]
async fn a_time_is_written_in_utc_with_milliseconds() {
    let rig = rig().await;
    let id = rig.fake.seed("/a.bin", 1);
    rig.fake.all.lock().unwrap()[0].added_at = START + 123;
    let answer = rig.get(&format!("{DOWNLOADS}/{id}")).await;
    assert_eq!(answer.body["added_at"], "2023-11-14T22:13:20.123Z");
}

#[tokio::test]
async fn a_core_that_refuses_the_change_or_loses_the_download_is_told_to_the_client() {
    let rig = rig().await;
    let racy = rig.fake.seed("/racy", 1);
    let lost = rig
        .patch(&racy, Some("\"1\""), &json!({ "plan": { "priority": 1 } }))
        .await;
    assert_eq!(lost.problem(412, "revision.old")["current"], "99");
    let vanish = rig.fake.seed("/vanish", 1);
    let gone = rig
        .patch(&vanish, None, &json!({ "desired_state": "paused" }))
        .await;
    gone.problem(404, "download.missing");
}

#[tokio::test]
async fn a_key_does_not_remember_a_download_that_was_refused() {
    let rig = rig().await;
    let body = json!({ "url": link("/denied") });
    for _ in 0..2 {
        let answer = rig
            .send(
                Method::POST,
                DOWNLOADS,
                &[("idempotency-key", "again")],
                &body,
            )
            .await;
        answer.problem(403, "gate.denied");
    }
}

#[tokio::test]
async fn removing_with_a_damaged_revision_is_the_same_as_none() {
    let rig = rig().await;
    let id = rig.fake.seed("/a.bin", 1);
    let answer = rig.delete(&format!("{DOWNLOADS}/{id}"), Some("abc")).await;
    answer.problem(428, "revision.missing");
}

#[tokio::test]
async fn a_new_link_alone_leaves_the_extras_as_they_are() {
    let rig = rig().await;
    let id = rig.fake.seed("/a.bin", 1);
    let answer = rig
        .patch(&id, Some("\"1\""), &json!({ "url": link("/b.bin") }))
        .await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    assert_eq!(answer.body["url"], link("/b.bin"));
    assert_eq!(answer.body["extras"]["browser_like"], true);
}

#[tokio::test]
async fn a_limit_is_kept_between_one_and_five_hundred() {
    let rig = rig().await;
    for (text, kept) in [("0", 1), ("1", 1), ("250", 250), ("501", 500), ("", 100)] {
        rig.get(&format!("{DOWNLOADS}?limit={text}")).await;
        assert_eq!(rig.fake.last_query().limit, kept, "{text}");
    }
}

#[tokio::test]
async fn a_download_that_is_gone_before_the_answer_is_a_404() {
    let rig = rig().await;
    let answer = rig.post(DOWNLOADS, &json!({ "url": link("/ghost") })).await;
    answer.problem(404, "download.missing");
}

#[tokio::test]
async fn a_numbered_pattern_adds_three_downloads_in_one_group() {
    let rig = rig().await;
    let body = json!({"url": link("/file[1-3].zip"), "desired_state": "paused"});
    let answer = rig.post(DOWNLOADS, &body).await;
    assert_eq!(answer.status, 201, "{}", answer.body);
    assert_eq!(answer.body["group"], one_new_group(&rig));
}

#[tokio::test]
async fn a_pasted_line_with_a_space_names_that_line() {
    let rig = rig().await;
    let url = format!("{}\n{} b\n", link("/a"), link("/a"));
    let answer = rig.post(DOWNLOADS, &json!({"url": url})).await;
    let values = answer.problem(422, "batch.line");
    assert_eq!(values["line"], "2");
    assert!(rig.fake.all.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_pattern_past_the_limit_adds_nothing() {
    let rig = rig().await;
    let url = "http://127.0.0.1:17999/f[0-10000].bin";
    let answer = rig.post(DOWNLOADS, &json!({"url": url})).await;
    let values = answer.problem(422, "batch.too_many");
    assert_eq!(values["limit"], "10000");
    assert!(rig.fake.all.lock().unwrap().is_empty());
}

#[tokio::test]
async fn ac1_a_file_that_is_gone_is_shown_as_gone_and_a_new_one_as_here() {
    let rig = rig().await;
    let gone = rig.fake.seed("/gone.bin", 1);
    let here = rig.fake.seed("/here.bin", 1);
    xd_feature_library::prepare(&rig.state.pool).await.unwrap();
    rig.state
        .pool
        .write(|tx| {
            tx.execute(
                "INSERT INTO library_presence(download_id, presence, finished_at) \
                 VALUES ('dl_00000000000000000000000001', 'gone', 1700000000000)",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let one = rig.get(&format!("{DOWNLOADS}/{gone}")).await;
    assert_eq!(one.body["presence"], "gone");
    assert_eq!(one.body["finished_at"], "2023-11-14T22:13:20.000Z");
    let other = rig.get(&format!("{DOWNLOADS}/{here}")).await;
    assert_eq!(other.body["presence"], "here");
    assert_eq!(other.body["finished_at"], Value::Null);
    let page = rig.get(DOWNLOADS).await;
    assert_eq!(page.body["items"][0]["presence"], "gone");
}

#[tokio::test]
async fn curl_field_parses_headers_body_auth_and_output_name_and_hides_secrets() {
    let rig = rig().await;
    let url = link("/export.bin");
    let auth_pair = ["demo", ":", "pass-546"].concat();
    let command = format!(
        "curl '{url}' -u '{auth_pair}' -b 'sid=demo-546' -H 'X-Mode: fast' \
         --data-raw '{{\"k\":1}}' -e 'https://app.example.com/start' -o 'dir/out.bin'"
    );
    let body = json!({
        "curl": command,
        "desired_state": "paused",
        "headers": [{ "name": "X-Extra", "value": "two" }]
    });
    let answer = rig
        .send(
            Method::POST,
            DOWNLOADS,
            &[("idempotency-key", "curl-k1")],
            &body,
        )
        .await;
    assert_eq!(answer.status, 201, "{}", answer.body);
    let id = id_of(&answer);
    let seen = rig.fake.snapshot(&id);
    assert_eq!(seen.request.link, url);
    assert_eq!(seen.request.method, "POST");
    assert_eq!(seen.request.body.as_deref(), Some(&b"{\"k\":1}"[..]));
    assert_eq!(
        seen.request.page.as_deref(),
        Some("https://app.example.com/start")
    );
    assert_eq!(seen.target.name.as_deref(), Some("out.bin"));
    let headers = headers_of(&seen.request);
    assert_eq!(headers["Cookie"], "sid=demo-546");
    assert!(headers["Authorization"].starts_with("Basic "));
    assert_eq!(headers["X-Mode"], "fast");
    assert_eq!(headers["X-Extra"], "two");
    assert!(!answer.body.to_string().contains("demo-546"));
    assert!(!answer.body.to_string().contains(&headers["Authorization"]));

    // Same Idempotency-Key replays without duplicating.
    let replay = rig
        .send(
            Method::POST,
            DOWNLOADS,
            &[("idempotency-key", "curl-k1")],
            &body,
        )
        .await;
    assert_eq!(replay.status, 201);
    assert_eq!(replay.body["id"], answer.body["id"]);
    assert_eq!(rig.fake.all.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn curl_overrides_and_conflicting_url_and_curl_behave_cleanly() {
    let rig = rig().await;
    let url = link("/item.bin");
    // Explicit target.name, page_url, method and body_base64 win over cURL defaults.
    let body = json!({
        "curl": format!("curl '{url}' -e 'https://old.example/' -o 'old.bin' -d 'raw'"),
        "method": "PUT",
        "page_url": "https://new.example/",
        "body_base64": "aGk=",
        "target": { "root": "downloads", "folder": "", "name": "chosen.bin" }
    });
    let answer = rig.post(DOWNLOADS, &body).await;
    assert_eq!(answer.status, 201, "{}", answer.body);
    let seen = rig.fake.snapshot(&id_of(&answer));
    assert_eq!(seen.request.method, "PUT");
    assert_eq!(seen.request.page.as_deref(), Some("https://new.example/"));
    assert_eq!(seen.request.body.as_deref(), Some(&b"hi"[..]));
    assert_eq!(seen.target.name.as_deref(), Some("chosen.bin"));

    // Sending both url and curl, or neither, is refused with 422 link.invalid.
    let both = json!({ "url": url, "curl": format!("curl '{url}'") });
    rig.post(DOWNLOADS, &both)
        .await
        .problem(422, "link.invalid");
    rig.post(DOWNLOADS, &json!({}))
        .await
        .problem(422, "link.invalid");

    // Batch add operation also accepts curl and rejects -k with curl.needs_consent.
    let op_ok = rig
        .post(
            "/api/v1/operations",
            &json!({ "action": "add", "links": [{ "curl": format!("curl '{url}'") }] }),
        )
        .await;
    assert_eq!(op_ok.status, 202, "{}", op_ok.body);
    let op_k = rig
        .post(
            "/api/v1/operations",
            &json!({ "action": "add", "links": [{ "curl": format!("curl -k '{url}'") }] }),
        )
        .await;
    op_k.problem(422, "curl.needs_consent");
    let op_neither = rig
        .post(
            "/api/v1/operations",
            &json!({ "action": "add", "links": [{}] }),
        )
        .await;
    op_neither.problem(422, "operation.invalid");
}

#[tokio::test]
async fn curl_insecure_tls_consent_stored_per_download_and_shown_in_view_ac1() {
    let rig = rig().await;
    let url = "https://self-signed.example.test/archive.bin";
    let curl_k = format!("curl -k '{url}' -H 'Authorization: Bearer tok-551'");

    // Without consent or with false, -k is refused with curl.needs_consent.
    for body in [
        json!({ "curl": curl_k }),
        json!({ "curl": curl_k, "insecure_tls_consent": false }),
    ] {
        rig.post(DOWNLOADS, &body)
            .await
            .problem(422, "curl.needs_consent");
    }

    // With insecure_tls_consent: true, -k is accepted, stored per download and shown in its view.
    let created = rig
        .post(
            DOWNLOADS,
            &json!({ "curl": curl_k, "insecure_tls_consent": true }),
        )
        .await;
    assert_eq!(created.status, 201, "{}", created.body);
    assert_eq!(created.body["insecure_tls_consent"], true);
    assert!(!created.body.to_string().contains("tok-551"));
    let consented_id = id_of(&created);
    let stored = rig.fake.snapshot(&consented_id);
    assert_eq!(
        stored.request.options.get(xd_net_kit::TLS_OPTION),
        Some(&json!({ "insecure": true }))
    );

    let view = rig.get(&format!("{DOWNLOADS}/{consented_id}")).await;
    assert_eq!(view.status, 200);
    assert_eq!(view.body["insecure_tls_consent"], true);

    // Plain URL and non-k cURL never activate insecure TLS, even if insecure_tls_consent is true.
    let plain = rig
        .post(
            DOWNLOADS,
            &json!({ "url": url, "insecure_tls_consent": true }),
        )
        .await;
    assert_eq!(plain.status, 201, "{}", plain.body);
    assert_eq!(plain.body["insecure_tls_consent"], false);
    let plain_id = id_of(&plain);
    assert!(
        !rig.fake
            .snapshot(&plain_id)
            .request
            .options
            .contains_key(xd_net_kit::TLS_OPTION)
    );

    let safe_curl = rig
        .post(
            DOWNLOADS,
            &json!({ "curl": format!("curl '{url}'"), "insecure_tls_consent": true }),
        )
        .await;
    assert_eq!(safe_curl.status, 201, "{}", safe_curl.body);
    assert_eq!(safe_curl.body["insecure_tls_consent"], false);
    let safe_id = id_of(&safe_curl);
    assert!(
        !rig.fake
            .snapshot(&safe_id)
            .request
            .options
            .contains_key(xd_net_kit::TLS_OPTION)
    );

    // GET /downloads shows consent only on the consented download.
    let page = rig.get(DOWNLOADS).await;
    let items = page.body["items"].as_array().unwrap();
    let flag_of = |id: &str| {
        items.iter().find(|item| item["id"] == id).unwrap()["insecure_tls_consent"]
            .as_bool()
            .unwrap()
    };
    assert!(flag_of(&consented_id));
    assert!(!flag_of(&plain_id));
    assert!(!flag_of(&safe_id));

    // Batch add operation also accepts -k only when insecure_tls_consent is true.
    let op_ok = rig
        .post(
            "/api/v1/operations",
            &json!({
                "action": "add",
                "links": [{ "curl": curl_k, "insecure_tls_consent": true }]
            }),
        )
        .await;
    assert_eq!(op_ok.status, 202, "{}", op_ok.body);
    let op_id = op_ok.body["results"][0]["id"].as_str().unwrap();
    assert_eq!(
        rig.fake
            .snapshot(op_id)
            .request
            .options
            .get(xd_net_kit::TLS_OPTION),
        Some(&json!({ "insecure": true }))
    );
}
