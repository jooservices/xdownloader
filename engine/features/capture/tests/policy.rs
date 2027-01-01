//! Capture policy (`decide`, `GET`/`PATCH /capture-policy`, `GET`/`POST /captures/missed`)
//! and policy enforcement on `POST /captures`.
mod support;

use std::path::Path;
use std::sync::{
    Arc,
    atomic::{AtomicI64, Ordering},
};

use axum::http::Method;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;
use xd_api_kit::{Role, assemble_guarded, compare, document};
use xd_core::control::Event;
use xd_feature_capture::app::challenge::Never;
use xd_feature_capture::app::policy::MissedStore;
use xd_feature_capture::domain::policy::{
    BypassKey, CaptureRule, Decision, POLICY_CHANGED_EVENT, Policy, Reason, Seen, decide,
};
use xd_feature_capture::http::{captures, policy as http_policy};

fn parse_bool(raw: &str) -> bool {
    match raw {
        "true" => true,
        "false" => false,
        other => panic!("unexpected bool in policy.csv: {other}"),
    }
}

fn parse_list(raw: &str) -> Vec<String> {
    if raw.is_empty() {
        return Vec::new();
    }
    raw.split(';').map(str::to_owned).collect()
}

fn parse_rules(raw: &str) -> Vec<CaptureRule> {
    if raw.is_empty() {
        return Vec::new();
    }
    raw.split(';')
        .map(|entry| {
            let parts: Vec<&str> = entry.split('=').collect();
            assert_eq!(parts.len(), 4, "bad site_rule: {entry}");
            CaptureRule {
                site: parts[0].to_owned(),
                types: if parts[1].is_empty() {
                    Vec::new()
                } else {
                    parts[1].split('+').map(str::to_owned).collect()
                },
                min_bytes: parts[2].parse().expect("min_bytes"),
                take_inline: parse_bool(parts[3]),
            }
        })
        .collect()
}

fn parse_expected(raw: &str) -> Decision {
    if raw == "take" {
        return Decision::Take;
    }
    let reason = Reason::of(raw).unwrap_or_else(|| panic!("unknown reason in policy.csv: {raw}"));
    Decision::Leave { reason }
}

#[test]
fn shared_policy_table_cases_match_decide() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/policy.csv");
    let content = std::fs::read_to_string(path).expect("policy.csv");
    let mut count = 0usize;
    for line in content.lines().skip(1) {
        if line.trim().is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split(',').collect();
        assert_eq!(cols.len(), 19, "bad row: {line}");
        let policy = Policy {
            enabled: parse_bool(cols[1]),
            types: parse_list(cols[2]),
            min_bytes: cols[3].parse().expect("min_bytes"),
            skip_sites: parse_list(cols[4]),
            hidden_button_sites: Vec::new(),
            bypass_key: BypassKey::Alt,
            private_windows: parse_bool(cols[5]),
            take_inline: parse_bool(cols[6]),
            clipboard: false,
            update_rules: true,
            site_rules: parse_rules(cols[7]),
        };
        let seen = Seen {
            link: cols[8].to_owned(),
            site: cols[9].to_owned(),
            name: cols[10].to_owned(),
            content_type: (!cols[11].is_empty()).then(|| cols[11].to_owned()),
            size: (!cols[12].is_empty()).then(|| cols[12].parse().expect("size")),
            method: cols[13].to_owned(),
            private: parse_bool(cols[14]),
            key_held: parse_bool(cols[15]),
            inline: parse_bool(cols[16]),
            once: parse_bool(cols[17]),
        };
        let expected = parse_expected(cols[18]);
        assert_eq!(decide(&policy, &seen), expected, "case {}", cols[0]);
        count += 1;
    }
    assert!(
        count >= 40,
        "expected at least 40 shared cases, got {count}"
    );
}

#[test]
fn default_policy_matches_v50_start_values() {
    let expected = Policy {
        enabled: true,
        types: [
            "zip", "rar", "7z", "exe", "msi", "iso", "mp4", "mkv", "mp3", "pdf",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect(),
        min_bytes: 512_000,
        skip_sites: Vec::new(),
        hidden_button_sites: Vec::new(),
        bypass_key: BypassKey::Alt,
        private_windows: false,
        take_inline: true,
        clipboard: false,
        update_rules: true,
        site_rules: Vec::new(),
    };
    assert_eq!(Policy::default(), expected);
}

struct Rig {
    world: support::World,
    clock_ms: Arc<AtomicI64>,
    missed: Arc<MissedStore>,
}

impl Rig {
    async fn new(now_ms: i64) -> Self {
        Self {
            world: support::world().await,
            clock_ms: Arc::new(AtomicI64::new(now_ms)),
            missed: Arc::new(MissedStore::new()),
        }
    }

    async fn send(
        &self,
        method: Method,
        uri: &str,
        headers: &[(&str, &str)],
        body: Option<&Value>,
    ) -> (u16, Option<String>, Value) {
        let clock_ref = Arc::clone(&self.clock_ms);
        let clock: captures::Clock = Arc::new(move || clock_ref.load(Ordering::SeqCst));
        let (router, _) = assemble_guarded(
            vec![
                captures::routes_full(
                    Arc::clone(&clock),
                    Arc::new(Never),
                    Arc::clone(&self.missed),
                ),
                http_policy::routes_with(clock, Arc::clone(&self.missed)),
            ],
            self.world.api.clone(),
        );
        let mut req = axum::http::Request::builder()
            .method(method)
            .uri(format!("/api/v1{uri}"));
        for &(k, v) in headers {
            req = req.header(k, v);
        }
        let payload = body.map(Value::to_string).unwrap_or_default();
        let resp = router
            .oneshot(req.body(axum::body::Body::from(payload)).unwrap())
            .await
            .unwrap();
        let status = resp.status().as_u16();
        let etag = resp
            .headers()
            .get("etag")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let json = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        (status, etag, json)
    }
}

#[tokio::test]
async fn policy_change_broadcasts_and_rejects_two_mb_file_as_small_ac1() {
    let rig = Rig::new(1_767_225_600_000).await;
    let mut rx = rig.world.api.events.0.subscribe();

    let (status, etag, current) = rig.send(Method::GET, "/capture-policy", &[], None).await;
    assert_eq!(status, 200);
    assert_eq!(etag.as_deref(), Some("\"1\""));
    assert_eq!(current["min_bytes"], 512_000);
    assert_eq!(current["revision"], 1);

    let (status, etag, updated) = rig
        .send(
            Method::PATCH,
            "/capture-policy",
            &[("if-match", "\"1\"")],
            Some(&json!({ "min_bytes": 5_000_000 })),
        )
        .await;
    assert_eq!(status, 200, "{updated}");
    assert_eq!(etag.as_deref(), Some("\"2\""));
    assert_eq!(updated["min_bytes"], 5_000_000);
    assert_eq!(updated["revision"], 2);

    let event = rx.try_recv().expect("policy changed event");
    match event {
        Event::Module {
            name,
            version,
            subject,
            data,
        } => {
            assert_eq!(name, POLICY_CHANGED_EVENT);
            assert_eq!(version, 1);
            assert_eq!(subject, "capture_policy");
            assert_eq!(data["min_bytes"], 5_000_000);
            assert_eq!(data["revision"], 2);
        }
        other => panic!("expected module event, got {other:?}"),
    }

    let mut two_mb = support::input("https://files.test/two.zip");
    two_mb["size"] = json!(2_000_000);
    let (status, _, refused) = rig
        .send(Method::POST, "/captures", &[], Some(&two_mb))
        .await;
    assert_eq!(status, 403, "{refused}");
    assert_eq!(refused["code"], "capture.refused");
    assert_eq!(refused["values"]["reason"], "small");
    assert_eq!(rig.world.fake.count(), 0);

    let (status, _, missed) = rig.send(Method::GET, "/captures/missed", &[], None).await;
    assert_eq!(status, 200);
    let list = missed.as_array().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["reason"], "small");
    assert_eq!(list[0]["link"], "https://files.test/two.zip");
    assert_eq!(list[0]["site"], "files.test");
}

#[tokio::test]
async fn stored_policy_persists_skip_site_and_force_overrides_ac2() {
    let rig = Rig::new(1_767_225_600_000).await;
    let (status, _, updated) = rig
        .send(
            Method::PATCH,
            "/capture-policy",
            &[("if-match", "\"1\"")],
            Some(&json!({ "skip_sites": ["bank.vn"] })),
        )
        .await;
    assert_eq!(status, 200, "{updated}");

    let bank = support::input("https://bank.vn/statement.zip");
    let (status, _, refused) = rig.send(Method::POST, "/captures", &[], Some(&bank)).await;
    assert_eq!(status, 403, "{refused}");
    assert_eq!(refused["values"]["reason"], "site");

    let mut forced = bank.clone();
    forced["force"] = json!(true);
    let (status, _, taken) = rig
        .send(Method::POST, "/captures", &[], Some(&forced))
        .await;
    assert_eq!(status, 201, "{taken}");
    assert_eq!(rig.world.fake.count(), 1);
}

#[tokio::test]
async fn patch_enforces_if_match_and_validates_fields() {
    let rig = Rig::new(1_767_225_600_000).await;
    let (status, _, missing) = rig
        .send(Method::PATCH, "/capture-policy", &[], Some(&json!({})))
        .await;
    assert_eq!(status, 428, "{missing}");
    assert_eq!(missing["code"], "revision.missing");

    let (status, _, stale) = rig
        .send(
            Method::PATCH,
            "/capture-policy",
            &[("if-match", "\"99\"")],
            Some(&json!({ "enabled": false })),
        )
        .await;
    assert_eq!(status, 412, "{stale}");
    assert_eq!(stale["code"], "revision.old");

    for (payload, field) in [
        (json!({ "min_bytes": -1 }), "min_bytes"),
        (json!({ "bypass_key": "meta" }), "bypass_key"),
        (json!({ "types": ["zip", "  "] }), "types"),
        (json!({ "skip_sites": [""] }), "skip_sites"),
        (
            json!({ "hidden_button_sites": ["bad host"] }),
            "hidden_button_sites",
        ),
        (
            json!({ "site_rules": [{ "site": "", "types": ["zip"], "min_bytes": 0, "take_inline": true }] }),
            "site_rules",
        ),
        (
            json!({ "site_rules": [{ "site": "a.test", "types": [""], "min_bytes": 0, "take_inline": true }] }),
            "site_rules",
        ),
        (json!({ "unknown": true }), "unknown"),
        (json!("not-an-object"), "body"),
    ] {
        let (status, _, problem) = rig
            .send(
                Method::PATCH,
                "/capture-policy",
                &[("if-match", "\"1\"")],
                Some(&payload),
            )
            .await;
        assert_eq!(status, 422, "{field}: {problem}");
        assert_eq!(problem["code"], "setting.invalid");
        assert_eq!(problem["values"]["field"], field);
    }
}

#[tokio::test]
async fn missed_keeps_last_100_newest_first_and_filters_by_minutes() {
    let base = 1_767_225_600_000_i64;
    let rig = Rig::new(base).await;

    for i in 0..105_i64 {
        let at_ms = base - (104 - i) * 1_000;
        let at = jiff::Timestamp::from_millisecond(at_ms)
            .unwrap()
            .to_string();
        let (status, _, body) = rig
            .send(
                Method::POST,
                "/captures/missed",
                &[],
                Some(&json!({
                    "at": at,
                    "link": format!("https://files.test/f{i}.zip"),
                    "page": "https://files.test/p",
                    "name": format!("f{i}.zip"),
                    "site": "files.test",
                    "reason": "small"
                })),
            )
            .await;
        assert_eq!(status, 204, "{body}");
    }

    let (status, _, list) = rig.send(Method::GET, "/captures/missed", &[], None).await;
    assert_eq!(status, 200);
    let rows = list.as_array().unwrap();
    assert_eq!(rows.len(), 100);
    assert_eq!(rows[0]["name"], "f104.zip");
    assert_eq!(rows[99]["name"], "f5.zip");

    // Advance clock by 20 minutes and record one fresh miss.
    let later = base + 20 * 60_000;
    rig.clock_ms.store(later, Ordering::SeqCst);
    let fresh_at = jiff::Timestamp::from_millisecond(later)
        .unwrap()
        .to_string();
    let (status, _, _) = rig
        .send(
            Method::POST,
            "/captures/missed",
            &[],
            Some(&json!({
                "at": fresh_at,
                "link": "https://bank.vn/doc.pdf",
                "page": "https://bank.vn",
                "name": "doc.pdf",
                "site": "bank.vn",
                "reason": "site"
            })),
        )
        .await;
    assert_eq!(status, 204);

    let (status, _, recent) = rig
        .send(Method::GET, "/captures/missed?minutes=10", &[], None)
        .await;
    assert_eq!(status, 200);
    let recent_rows = recent.as_array().unwrap();
    assert_eq!(recent_rows.len(), 1);
    assert_eq!(recent_rows[0]["reason"], "site");

    let (status, _, wide) = rig
        .send(Method::GET, "/captures/missed?minutes=30", &[], None)
        .await;
    assert_eq!(status, 200);
    assert_eq!(wide.as_array().unwrap().len(), 100);

    let (status, _, zero) = rig
        .send(Method::GET, "/captures/missed?minutes=0", &[], None)
        .await;
    assert_eq!(status, 200);
    assert!(zero.as_array().unwrap().is_empty());

    let (status, _, bad_miss) = rig
        .send(
            Method::POST,
            "/captures/missed",
            &[],
            Some(&json!({ "not": "a miss" })),
        )
        .await;
    assert_eq!(status, 422);
    assert_eq!(bad_miss["code"], "setting.invalid");

    // Unparseable timestamp falls back to engine clock without failing.
    let (status, _, _) = rig
        .send(
            Method::POST,
            "/captures/missed",
            &[],
            Some(&json!({
                "at": "not-a-timestamp",
                "link": "https://files.test/x.zip",
                "page": "",
                "name": "x.zip",
                "site": "files.test",
                "reason": "cookie"
            })),
        )
        .await;
    assert_eq!(status, 204);
}

#[tokio::test]
async fn patch_updates_every_policy_field_and_handles_store_errors() {
    let rig = Rig::new(1_767_225_600_000).await;
    let payload = json!({
        "enabled": false,
        "types": ["pdf", "flac", "m4a", "ogg", "wav", "aac", "opus", "webm", "mov", "avi", "rar", "7z", "iso", "exe", "msi", "mkv"],
        "min_bytes": 1024,
        "skip_sites": ["bank.vn"],
        "hidden_button_sites": ["video.test"],
        "bypass_key": "ctrl",
        "private_windows": true,
        "take_inline": false,
        "clipboard": true,
        "update_rules": false,
        "site_rules": [{
            "site": "media.test",
            "types": ["audio", "video"],
            "min_bytes": 0,
            "take_inline": true
        }],
        "revision": 1
    });
    let (status, etag, updated) = rig
        .send(
            Method::PATCH,
            "/capture-policy",
            &[("if-match", "\"1\"")],
            Some(&payload),
        )
        .await;
    assert_eq!(status, 200, "{updated}");
    assert_eq!(etag.as_deref(), Some("\"2\""));
    assert_eq!(updated["bypass_key"], "ctrl");
    assert_eq!(updated["clipboard"], true);
    assert_eq!(updated["update_rules"], false);
    assert_eq!(updated["hidden_button_sites"], json!(["video.test"]));

    // Invalid JSON body on PATCH.
    let clock: captures::Clock = Arc::new(|| 0);
    let missed = Arc::new(MissedStore::new());
    let (router, _) = assemble_guarded(
        vec![http_policy::routes_with(clock, missed)],
        rig.world.api.clone(),
    );
    let req = axum::http::Request::builder()
        .method(Method::PATCH)
        .uri("/api/v1/capture-policy")
        .header("if-match", "\"2\"")
        .body(axum::body::Body::from("{not json"))
        .unwrap();
    let resp = router.oneshot(req).await.unwrap();
    assert_eq!(resp.status().as_u16(), 422);

    // Damaged policy row and dropped table surface as 500 store errors.
    rig.world
        .pool
        .write(|tx| {
            tx.execute(
                "UPDATE capture_policy SET policy_json = 'broken' WHERE id = 1",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let (status, _, _) = rig.send(Method::GET, "/capture-policy", &[], None).await;
    assert_eq!(status, 500);

    rig.world
        .pool
        .write(|tx| {
            tx.execute(
                "UPDATE capture_policy SET policy_json = '{}', revision = 0 WHERE id = 1",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let (status, _, _) = rig.send(Method::GET, "/capture-policy", &[], None).await;
    assert_eq!(status, 500);

    rig.world
        .pool
        .write(|tx| {
            tx.execute_batch("DROP TABLE capture_policy")?;
            Ok(())
        })
        .await
        .unwrap();
    let (status, _, _) = rig
        .send(
            Method::PATCH,
            "/capture-policy",
            &[("if-match", "\"2\"")],
            Some(&json!({ "enabled": true })),
        )
        .await;
    assert_eq!(status, 500);
}

#[tokio::test]
async fn reason_mime_site_and_default_routes_cover_edge_cases() {
    use xd_feature_capture::domain::policy::{
        format_timestamp, name_from_link, on_site, parse_timestamp, site_of, valid_site, valid_type,
    };

    for reason in [
        Reason::Off,
        Reason::Type,
        Reason::Small,
        Reason::Site,
        Reason::Key,
        Reason::Private,
        Reason::Inline,
        Reason::Once,
        Reason::HumanCheck,
        Reason::EngineOff,
        Reason::Cookie,
    ] {
        assert_eq!(Reason::of(reason.name()), Some(reason));
    }
    assert_eq!(Reason::of("nope"), None);

    assert_eq!(site_of(""), "");
    assert_eq!(site_of("http://:bad"), "");
    assert!(!on_site("", "bank.vn"));
    assert!(!on_site("bank.vn", ""));
    assert!(!valid_site("   "));
    assert!(!valid_site("bad host"));
    assert!(!valid_site("http://:bad"));
    assert!(!valid_type("  "));
    assert!(!valid_type("a b"));
    assert_eq!(name_from_link("not a url/file.zip?q=1#h"), "file.zip");
    assert_eq!(parse_timestamp("invalid"), None);
    assert_eq!(format_timestamp(0), "1970-01-01T00:00:00Z");

    // Exercise MIME extension table and trailing/leading dot edge cases.
    let policy = Policy {
        types: vec![
            "audio/*".to_owned(),
            "video/*".to_owned(),
            "application/vnd.rar".to_owned(),
            "application/x-7z-compressed".to_owned(),
            "application/x-iso9660-image".to_owned(),
            "application/x-msdownload".to_owned(),
            "application/x-msi".to_owned(),
            "application/zip".to_owned(),
        ],
        ..Policy::default()
    };
    for name in [
        "a.flac", "a.m4a", "a.ogg", "a.wav", "a.aac", "a.opus", "a.webm", "a.mov", "a.avi",
        "a.mkv", "a.rar", "a.7z", "a.iso", "a.exe", "a.msi", "a.zip",
    ] {
        let seen = Seen {
            link: format!("https://files.test/{name}"),
            site: "files.test".to_owned(),
            name: name.to_owned(),
            content_type: None,
            size: None,
            method: "GET".to_owned(),
            private: false,
            key_held: false,
            inline: false,
            once: false,
        };
        assert_eq!(decide(&policy, &seen), Decision::Take, "{name}");
    }
    let dot_only = Seen {
        link: "https://files.test/.hidden".to_owned(),
        site: "files.test".to_owned(),
        name: ".hidden".to_owned(),
        content_type: Some("text/plain".to_owned()),
        size: None,
        method: "GET".to_owned(),
        private: false,
        key_held: false,
        inline: false,
        once: false,
    };
    assert_eq!(
        decide(&policy, &dot_only),
        Decision::Leave {
            reason: Reason::Type
        }
    );

    // Exercise default routes() clock + support helpers cleanly.
    let world = support::world().await;
    world
        .fake
        .set("dl_1", xd_core::control::State::Running, 0, None);
    let (status, _) = support::call(&world, Method::GET, "/captures/cap_none", None, None).await;
    assert_eq!(status, 404);
    let (status, _) = support::call_api(
        &world.api,
        http_policy::routes(),
        Method::GET,
        "/captures/missed",
        None,
        None,
    )
    .await;
    assert_eq!(status, 200);
}

#[test]
fn policy_routes_match_openapi_and_roles() {
    let guarded = http_policy::routes();
    assert_eq!(guarded.routes.module, "capture");
    assert_eq!(guarded.needs.len(), 4);
    assert_eq!(
        guarded.needs[&(Method::GET, "/capture-policy")],
        Role::Viewer
    );
    assert_eq!(
        guarded.needs[&(Method::PATCH, "/capture-policy")],
        Role::Admin
    );
    assert_eq!(
        guarded.needs[&(Method::GET, "/captures/missed")],
        Role::Viewer
    );
    assert_eq!(
        guarded.needs[&(Method::POST, "/captures/missed")],
        Role::Member
    );

    let code =
        serde_json::to_value(document(vec![captures::routes().routes, guarded.routes])).unwrap();
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../api/openapi.yaml");
    let approved: Value = serde_yaml_ng::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
    assert_eq!(compare(&code, &approved), Vec::<String>::new());
}
