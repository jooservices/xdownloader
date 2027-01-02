//! Site rules that are updated on their own and signed (XDWL-281). Keys are made while the tests run.
#[path = "lane/mod.rs"]
mod lane;
#[path = "support/signed.rs"]
mod signed;
mod support;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use axum::http::Method;
use lane::TcpLane;
use serde_json::json;
use signed::*;
use tokio::sync::{broadcast, watch};
use xd_core::control::{Events, State, Stop};
use xd_feature_capture::app::clipboard::{offer_with, watch_with};
use xd_feature_capture::app::policy::{PolicyPatch, update as update_policy};
use xd_feature_capture::app::rules::{EVERY, Fetch, NetFetch, Outcome, RETRY, RULES_URL, RuleBook};
use xd_feature_capture::domain::policy::{
    Decision, Policy, Reason, decide, decide_with, seen_from_capture,
};
use xd_feature_capture::domain::rules::{
    BUILT_IN_KEY, MAX_BYTES, comment_sequence, key_id, signature_key_id, trusted,
};
use xd_net_kit::Client;
use xd_platform_os::fake::FakeClipboard;

fn refused(code: &str) -> Outcome {
    Outcome::Refused { code: code.into() }
}

fn loaded(sequence: u64) -> Outcome {
    Outcome::Loaded { sequence }
}

struct Rig {
    world: support::World,
    book: Arc<RuleBook>,
    fetch: Arc<Mem>,
}

impl Rig {
    async fn new() -> Self {
        Self {
            world: support::world().await,
            book: Arc::new(RuleBook::empty()),
            fetch: Arc::new(Mem::default()),
        }
    }

    fn updater(&self, keys: &[&Pair]) -> xd_feature_capture::app::rules::Updater {
        updater(&self.world.pool, &self.book, self.fetch.clone(), keys)
    }

    /// Publishes `body` signed by `by` with the right comment and runs one round.
    async fn round(&self, by: &Pair, keys: &[&Pair], sequence: u64, body: &[u8]) -> Outcome {
        self.fetch.publish(body, &by.sign(body, sequence));
        self.updater(keys).once().await
    }
}

fn link(url: &str) -> xd_feature_capture::domain::policy::Seen {
    seen_from_capture(url, "GET", None, Some(10), false)
}

// ---- AC1: a refused file never changes the rules that work ----

#[tokio::test]
async fn ac1_a_file_changed_after_signing_is_refused() {
    let rig = Rig::new().await;
    let a = pair();
    assert_eq!(rig.round(&a, &[&a], 5, &plain(5)).await, loaded(5));
    let mut body = plain(6);
    let signature = a.sign(&body, 6);
    let last = body.len() - 3;
    body[last] ^= 1;
    rig.fetch.publish(&body, &signature);
    assert_eq!(rig.updater(&[&a]).once().await, refused("rules.signature"));
    assert_eq!(sites(&rig.book), ["s5.test"]);
    assert_eq!(stored_sequence(&rig.world.pool).await, Some(5));
}

#[tokio::test]
async fn ac1_a_key_that_is_not_trusted_and_a_bad_signature_text_are_refused() {
    let rig = Rig::new().await;
    let (a, c) = (pair(), pair());
    assert_eq!(rig.round(&a, &[&a], 5, &plain(5)).await, loaded(5));
    let body = plain(6);
    for signature in [
        c.sign(&body, 6),
        String::new(),
        "not a minisign signature".into(),
    ] {
        rig.fetch.publish(&body, &signature);
        assert_eq!(rig.updater(&[&a]).once().await, refused("rules.signature"));
        assert_eq!(sites(&rig.book), ["s5.test"]);
    }
    let body = plain(6);
    rig.fetch
        .publish(&body, &String::from_utf8_lossy(&[0xff, 0xfe]));
    assert_eq!(rig.updater(&[&a]).once().await, refused("rules.signature"));
    assert_eq!(stored_sequence(&rig.world.pool).await, Some(5));
}

#[tokio::test]
async fn ac1_a_signature_of_the_right_key_id_but_cut_short_is_refused() {
    let rig = Rig::new().await;
    let a = pair();
    let body = plain(5);
    let text = a.sign(&body, 5);
    let cut: String = text.lines().take(3).collect::<Vec<_>>().join("\n");
    rig.fetch.publish(&body, &cut);
    assert_eq!(rig.updater(&[&a]).once().await, refused("rules.signature"));
    assert!(rig.book.rules().is_empty());
}

#[tokio::test]
async fn ac1_a_file_that_is_not_well_made_is_invalid_and_was_not_parsed_before_the_signature() {
    let rig = Rig::new().await;
    let (a, c) = (pair(), pair());
    assert_eq!(rig.round(&a, &[&a], 5, &plain(5)).await, loaded(5));
    let too_many: Vec<_> = (0..1001).map(|n| rule(&format!("m{n}.test"))).collect();
    let cases: Vec<(Vec<u8>, u64)> = vec![
        (plain(6), 7),
        (b"not json".to_vec(), 6),
        (
            json!({"sequence": 6, "expires": LATER, "revoked_keys": [], "rules": [], "more": 1})
                .to_string()
                .into_bytes(),
            6,
        ),
        (file(6, LATER, &[], &[rule("")]), 6),
        (
            file(
                6,
                LATER,
                &[],
                &[json!({"site": "a.test", "types": [""], "min_bytes": 0, "take_inline": true})],
            ),
            6,
        ),
        (file(6, LATER, &[], &too_many), 6),
        (file(0, LATER, &[], &[]), 0),
        (file(6, "tomorrow", &[], &[]), 6),
        (file(6, "2027-06-01T00:00:00+02:00", &[], &[]), 6),
        (file(6, LATER, &["zz"], &[]), 6),
        (file(6, LATER, &["0123456789ABCDEF0"], &[]), 6),
        (vec![b' '; MAX_BYTES + 1], 6),
    ];
    for (body, number) in cases {
        rig.fetch.publish(
            &body,
            &a.sign_with(&body, &format!("rules sequence {number}")),
        );
        assert_eq!(
            rig.updater(&[&a]).once().await,
            refused("rules.invalid"),
            "{}",
            String::from_utf8_lossy(&body[..body.len().min(60)])
        );
        assert_eq!(sites(&rig.book), ["s5.test"]);
    }
    let body = b"not json".to_vec();
    rig.fetch.publish(&body, &c.sign(&body, 6));
    assert_eq!(rig.updater(&[&a]).once().await, refused("rules.signature"));
    assert_eq!(stored_sequence(&rig.world.pool).await, Some(5));
}

#[tokio::test]
async fn ac1_a_file_of_1000_rules_and_a_key_id_in_any_case_are_good() {
    let rig = Rig::new().await;
    let (a, b) = (pair(), pair());
    let rules: Vec<_> = (0..1000).map(|n| rule(&format!("m{n}.test"))).collect();
    let body = file(5, LATER, &[&b.id.to_lowercase()], &rules);
    assert_eq!(rig.round(&a, &[&a, &b], 5, &body).await, loaded(5));
    assert_eq!(rig.book.rules().len(), 1000);
    assert_eq!(
        rig.round(&b, &[&a, &b], 6, &plain(6)).await,
        refused("rules.revoked")
    );
}

#[tokio::test]
async fn ac1_an_older_file_and_another_file_of_the_same_number_are_old_and_the_same_bytes_are_current()
 {
    let rig = Rig::new().await;
    let a = pair();
    assert_eq!(rig.round(&a, &[&a], 5, &plain(5)).await, loaded(5));
    let before = stored_body(&rig.world.pool).await;
    assert_eq!(
        rig.round(&a, &[&a], 4, &plain(4)).await,
        refused("rules.old")
    );
    let other = file(5, LATER, &[], &[rule("other.test")]);
    assert_eq!(rig.round(&a, &[&a], 5, &other).await, refused("rules.old"));
    assert_eq!(rig.round(&a, &[&a], 5, &plain(5)).await, Outcome::Current);
    assert_eq!(stored_body(&rig.world.pool).await, before);
    assert_eq!(sites(&rig.book), ["s5.test"]);
}

#[tokio::test]
async fn ac1_a_file_that_ends_at_the_clock_has_run_out() {
    let rig = Rig::new().await;
    let a = pair();
    for (sequence, expires) in [(1, "2027-01-01T00:00:00Z"), (2, NOW)] {
        let body = file(sequence, expires, &[], &[rule("x.test")]);
        assert_eq!(
            rig.round(&a, &[&a], sequence, &body).await,
            refused("rules.expired")
        );
        assert!(rig.book.rules().is_empty());
    }
    let body = file(3, "2027-01-02T00:00:01Z", &[], &[rule("x.test")]);
    assert_eq!(rig.round(&a, &[&a], 3, &body).await, loaded(3));
}

#[tokio::test]
async fn ac1_the_revoking_file_of_the_other_key_is_taken_though_its_number_is_lower() {
    let rig = Rig::new().await;
    let (a, b) = (pair(), pair());
    let keys = [&a, &b];
    assert_eq!(
        rig.round(&a, &keys, 999_999_999, &plain(999_999_999)).await,
        loaded(999_999_999)
    );
    let revoking = file(7, LATER, &[&a.id], &[rule("s7.test")]);
    assert_eq!(rig.round(&b, &keys, 7, &revoking).await, loaded(7));
    assert_eq!(stored_sequence(&rig.world.pool).await, Some(7));
    assert_eq!(rig.round(&b, &keys, 8, &plain(8)).await, loaded(8));
    assert_eq!(
        rig.round(&a, &keys, 1_000_000_000, &plain(1_000_000_000))
            .await,
        refused("rules.revoked")
    );
    assert_eq!(sites(&rig.book), ["s8.test"]);
}

#[tokio::test]
async fn ac1_a_revoked_key_is_refused_for_ever_also_after_a_restart() {
    let rig = Rig::new().await;
    let (a, b) = (pair(), pair());
    let keys = [&a, &b];
    assert_eq!(rig.round(&a, &keys, 5, &plain(5)).await, loaded(5));
    let itself = file(6, LATER, &[&a.id], &[rule("x.test")]);
    assert_eq!(
        rig.round(&a, &keys, 6, &itself).await,
        refused("rules.revoked")
    );
    let revoking = file(6, LATER, &[&a.id], &[rule("s6.test")]);
    assert_eq!(rig.round(&b, &keys, 6, &revoking).await, loaded(6));
    assert_eq!(
        rig.round(&a, &keys, 9, &plain(9)).await,
        refused("rules.revoked")
    );
    let restarted = Arc::new(
        RuleBook::load(&rig.world.pool, &[a.key.clone(), b.key.clone()])
            .await
            .unwrap(),
    );
    assert_eq!(sites(&restarted), ["s6.test"]);
    let fresh = updater(&rig.world.pool, &restarted, rig.fetch.clone(), &keys);
    rig.fetch.publish(&plain(10), &a.sign(&plain(10), 10));
    assert_eq!(fresh.once().await, refused("rules.revoked"));
}

#[tokio::test]
async fn ac1_a_revoking_file_is_taken_once_and_one_that_revokes_nothing_new_is_old() {
    let rig = Rig::new().await;
    let (a, b) = (pair(), pair());
    let keys = [&a, &b];
    assert_eq!(rig.round(&a, &keys, 5, &plain(5)).await, loaded(5));
    let revoking = file(4, LATER, &[&a.id], &[rule("s4.test")]);
    assert_eq!(rig.round(&b, &keys, 4, &revoking).await, loaded(4));
    assert_eq!(rig.round(&b, &keys, 4, &revoking).await, Outcome::Current);
    let again = file(3, LATER, &[&a.id.to_lowercase()], &[rule("s3.test")]);
    assert_eq!(rig.round(&b, &keys, 3, &again).await, refused("rules.old"));
    assert_eq!(sites(&rig.book), ["s4.test"]);
}

#[tokio::test]
async fn ac1_a_key_that_cannot_be_read_is_skipped() {
    let rig = Rig::new().await;
    let a = pair();
    let keys = vec!["not a key".to_owned(), String::new(), a.key.clone()];
    let updater = xd_feature_capture::app::rules::Updater::new(
        rig.world.pool.clone(),
        rig.book.clone(),
        rig.fetch.clone(),
        keys,
        URL.into(),
        Arc::new(now_ms),
    );
    rig.fetch.publish(&plain(5), &a.sign(&plain(5), 5));
    assert_eq!(updater.once().await, loaded(5));
}

#[tokio::test]
async fn ac1_a_key_of_the_post_quantum_kind_verifies_with_the_same_call() {
    let rig = Rig::new().await;
    let s = slh_pair();
    assert_eq!(rig.round(&s, &[&s], 5, &plain(5)).await, loaded(5));
}

#[test]
fn ac1_the_number_of_the_trusted_comment_and_the_id_of_a_key() {
    assert_eq!(comment_sequence("rules sequence 42"), Some(42));
    let a = pair();
    let body = plain(5);
    let id = key_id(&a.key).unwrap();
    assert_eq!(id.len(), 16);
    assert_eq!(id, a.id);
    assert_eq!(
        key_id(a.key.lines().nth(1).unwrap()).as_deref(),
        Some(id.as_str())
    );
    assert_eq!(
        signature_key_id(&a.sign(&body, 5)).as_deref(),
        Some(id.as_str())
    );
    assert_eq!(key_id("nope"), None);
    assert_eq!(signature_key_id("one line"), None);
    assert_eq!(
        trusted(&["nope".into(), a.key.clone()]),
        vec![a.key.clone()]
    );
    assert_eq!(BUILT_IN_KEY, None);
}

#[test]
fn ac1_a_comment_that_is_not_plain_gives_no_number() {
    for bad in [
        "rules sequence 042",
        "rules sequence 4x",
        "rules sequence 0",
        "rules sequence ",
        "rules sequence -4",
        "rules sequence 4 ",
        "xdl rules sequence 4",
        "rules sequence 99999999999999999999999",
    ] {
        assert_eq!(comment_sequence(bad), None, "{bad}");
    }
}

// ---- AC1: the download ----

fn net(server: &Server, lane: Arc<TcpLane>) -> Arc<NetFetch> {
    let _ = server;
    Arc::new(NetFetch::new(Client::system(), lane))
}

async fn serve_file(server: &Server, body: &[u8], signature: &str) {
    server.on("/rules.json", Reply::Body(body.to_vec()));
    server.on(
        "/rules.json.minisig",
        Reply::Body(signature.as_bytes().to_vec()),
    );
}

#[tokio::test]
async fn ac1_a_download_that_goes_wrong_is_unavailable_and_a_redirect_is_followed() {
    let rig = Rig::new().await;
    let a = pair();
    let good = plain(5);
    let signature = a.sign(&good, 5);
    let server = Server::start().await;
    let lane = Arc::new(TcpLane::default());
    let url = format!("{}/rules.json", server.url);
    let make = || {
        updater_at(
            &rig.world.pool,
            &rig.book,
            net(&server, lane.clone()),
            &[&a],
            &url,
            now_ms(),
        )
    };
    server.on(
        "/rules.json.minisig",
        Reply::Body(signature.clone().into_bytes()),
    );
    let cases = [
        ("404", Reply::Status(404)),
        ("500", Reply::Status(500)),
        ("big", Reply::Body(vec![b'x'; MAX_BYTES + 1])),
        ("cut", Reply::Cut),
    ];
    for (name, reply) in cases {
        server.on("/rules.json", reply);
        assert_eq!(make().once().await, refused("rules.unavailable"), "{name}");
    }
    for n in 0..6 {
        server.on(&format!("/r{n}"), Reply::Redirect(format!("/r{}", n + 1)));
    }
    server.on("/r6", Reply::Body(good.clone()));
    server.on("/rules.json", Reply::Redirect("/r0".into()));
    assert_eq!(make().once().await, refused("rules.unavailable"));
    // The signature is served but not the file.
    let alone = Server::start().await;
    alone.on(
        "/rules.json.minisig",
        Reply::Body(signature.clone().into_bytes()),
    );
    let url = format!("{}/rules.json", alone.url);
    let one = updater_at(
        &rig.world.pool,
        &rig.book,
        net(&alone, lane.clone()),
        &[&a],
        &url,
        now_ms(),
    );
    assert_eq!(one.once().await, refused("rules.unavailable"));
    assert!(rig.book.rules().is_empty());
    assert_eq!(stored_sequence(&rig.world.pool).await, None);
    // One redirect with 302.
    server.on("/rules.json", Reply::Redirect("/moved".into()));
    server.on("/moved", Reply::Body(good));
    assert_eq!(make().once().await, loaded(5));
    assert_eq!(sites(&rig.book), ["s5.test"]);
}

#[tokio::test]
async fn ac1_five_redirects_are_followed_and_a_missing_location_is_unavailable() {
    let rig = Rig::new().await;
    let a = pair();
    let good = plain(5);
    let server = Server::start().await;
    let lane = Arc::new(TcpLane::default());
    serve_file(&server, &good, &a.sign(&good, 5)).await;
    for n in 0..3 {
        server.on(&format!("/r{n}"), Reply::Redirect(format!("/r{}", n + 1)));
    }
    server.on("/r3", Reply::Redirect("/final".into()));
    server.on("/final", Reply::Body(good.clone()));
    server.on("/rules.json", Reply::Redirect("/r0".into()));
    let url = format!("{}/rules.json", server.url);
    let run = updater_at(
        &rig.world.pool,
        &rig.book,
        net(&server, lane.clone()),
        &[&a],
        &url,
        now_ms(),
    );
    assert_eq!(run.once().await, loaded(5));
    let nowhere = NetFetch::new(Client::system(), lane.clone());
    server.on("/bad", Reply::Status(302));
    assert!(nowhere.get(&format!("{}/bad", server.url)).await.is_err());
    assert!(nowhere.get("not an address").await.is_err());
    assert!(nowhere.get("ftp://127.0.0.1/x").await.is_err());
    assert_eq!(
        nowhere
            .get(&format!("{}/final", server.url))
            .await
            .unwrap()
            .len(),
        good.len()
    );
    assert_eq!(
        RULES_URL,
        "https://github.com/jooservices/xdownloader/releases/latest/download/rules.json"
    );
}

// ---- AC2: used at once, without a restart ----

#[tokio::test]
async fn ac2_a_loaded_file_is_used_by_the_next_decision_in_the_same_book() {
    let rig = Rig::new().await;
    let a = pair();
    let policy = Policy::default();
    let seen = link("https://a.test/f.xyz");
    assert_eq!(
        decide_with(&policy, &rig.book.rules(), &seen),
        Decision::Leave {
            reason: Reason::Type
        }
    );
    let book = Arc::as_ptr(&rig.book);
    let body = file(5, LATER, &[], &[rule("a.test")]);
    assert_eq!(rig.round(&a, &[&a], 5, &body).await, loaded(5));
    assert_eq!(Arc::as_ptr(&rig.book), book);
    assert_eq!(
        decide_with(&policy, &rig.book.rules(), &seen),
        Decision::Take
    );
}

#[tokio::test]
async fn ac2_the_route_reads_the_book_at_every_decision() {
    let rig = Rig::new().await;
    let a = pair();
    let world = &rig.world;
    let ask = || async {
        let routes = xd_feature_capture::http::captures::routes_ruled(
            Arc::new(|| 0),
            Arc::new(xd_feature_capture::app::challenge::Never),
            Arc::new(xd_feature_capture::app::policy::MissedStore::new()),
            rig.book.clone(),
        );
        let mut input = support::input("https://a.test/f.xyz");
        input["size"] = json!(10);
        support::call_api(
            &world.api,
            routes,
            Method::POST,
            "/captures",
            None,
            Some(&input),
        )
        .await
    };
    let (status, body) = ask().await;
    assert_eq!(
        (
            status,
            body["code"].as_str(),
            body["values"]["reason"].as_str()
        ),
        (403, Some("capture.refused"), Some("type"))
    );
    let body = file(5, LATER, &[], &[rule("a.test")]);
    assert_eq!(rig.round(&a, &[&a], 5, &body).await, loaded(5));
    let (status, made) = ask().await;
    assert_eq!(status, 201);
    assert_eq!(world.fake.count(), 1);
    let id = made["id"].as_str().unwrap().to_owned();
    world.fake.set(&id, State::Running, 0, None);
    let (status, _) =
        support::call(world, Method::GET, &format!("/captures/{id}"), None, None).await;
    assert_eq!(status, 200);
    let bad = file(6, LATER, &[], &[rule("other.test")]);
    rig.fetch.publish(&bad, &pair().sign(&bad, 6));
    assert_eq!(rig.updater(&[&a]).once().await, refused("rules.signature"));
    assert_eq!(ask().await.0, 201);
}

async fn enable_clipboard(rig: &Rig) {
    let patch = PolicyPatch {
        clipboard: Some(true),
        ..PolicyPatch::default()
    };
    let (tx, _) = broadcast::channel(4);
    update_policy(&rig.world.pool, &Events(tx), 1, patch)
        .await
        .unwrap();
}

async fn offered(rig: &Rig) -> usize {
    let clip = Arc::new(FakeClipboard::with_text("https://a.test/f.xyz"));
    let events = Events(broadcast::channel(16).0);
    let mut rx = events.0.subscribe();
    let (end, stop) = watch::channel(false);
    let task = tokio::spawn(watch_with(
        rig.world.pool.clone(),
        clip,
        events.clone(),
        Stop(stop),
        rig.book.clone(),
    ));
    tokio::time::sleep(Duration::from_millis(1500)).await;
    end.send(true).unwrap();
    task.await.unwrap();
    let mut count = 0;
    while rx.try_recv().is_ok() {
        count += 1;
    }
    count
}

#[tokio::test]
async fn ac2_the_clipboard_offers_a_link_that_a_signed_rule_allows() {
    let rig = Rig::new().await;
    let a = pair();
    enable_clipboard(&rig).await;
    let policy = Policy {
        clipboard: true,
        ..Policy::default()
    };
    assert_eq!(
        offer_with("https://a.test/f.xyz", "", &policy, &rig.book.rules()),
        None
    );
    assert_eq!(offered(&rig).await, 0);
    let body = file(5, LATER, &[], &[rule("a.test")]);
    assert_eq!(rig.round(&a, &[&a], 5, &body).await, loaded(5));
    assert_eq!(
        offer_with("https://a.test/f.xyz", "", &policy, &rig.book.rules()).as_deref(),
        Some("https://a.test/f.xyz")
    );
    assert_eq!(offered(&rig).await, 1);
}

#[tokio::test]
async fn ac2_after_a_restart_the_same_rules_are_in_use_and_a_bad_store_gives_none() {
    let rig = Rig::new().await;
    let (a, b) = (pair(), pair());
    let pool = &rig.world.pool;
    let old = updater_at(
        pool,
        &rig.book,
        rig.fetch.clone(),
        &[&a],
        URL,
        parse(" 2026-01-01T00:00:00Z"),
    );
    let body = file(5, "2026-06-01T00:00:00Z", &[], &[rule("a.test")]);
    rig.fetch.publish(&body, &a.sign(&body, 5));
    assert_eq!(old.once().await, loaded(5));
    let keys = [a.key.clone()];
    assert_eq!(
        sites(&RuleBook::load(pool, &keys).await.unwrap()),
        ["a.test"],
        "run out by the clock, still in use"
    );
    assert!(
        RuleBook::load(pool, std::slice::from_ref(&b.key))
            .await
            .unwrap()
            .rules()
            .is_empty()
    );
    assert!(RuleBook::load(pool, &[]).await.unwrap().rules().is_empty());
    run_sql(
        pool,
        "INSERT INTO capture_rules_revoked(key_id) VALUES (?1)",
        a.id.clone(),
    )
    .await;
    assert!(
        RuleBook::load(pool, &keys)
            .await
            .unwrap()
            .rules()
            .is_empty()
    );
    run_sql(
        pool,
        "DELETE FROM capture_rules_revoked WHERE key_id = ?1",
        a.id.clone(),
    )
    .await;
    assert_eq!(
        sites(&RuleBook::load(pool, &keys).await.unwrap()),
        ["a.test"]
    );
    run_sql(
        pool,
        "UPDATE capture_rules SET body = CAST(?1 AS BLOB)",
        "{}".into(),
    )
    .await;
    assert!(
        RuleBook::load(pool, &keys)
            .await
            .unwrap()
            .rules()
            .is_empty()
    );
}

fn parse(text: &str) -> i64 {
    xd_feature_capture::domain::policy::parse_timestamp(text.trim()).unwrap()
}

// ---- AC3: the order of the rules ----

#[test]
fn ac3_the_rules_of_the_user_come_first_then_the_signed_rules_then_the_global_values() {
    let mut policy = Policy::default();
    policy.site_rules = vec![xd_feature_capture::domain::policy::CaptureRule {
        site: "a.test".into(),
        types: vec!["zip".into()],
        min_bytes: 0,
        take_inline: true,
    }];
    let signed: Vec<_> = ["a.test", "b.test"]
        .iter()
        .map(|site| serde_json::from_value(rule(site)).unwrap())
        .collect();
    let leave = Decision::Leave {
        reason: Reason::Type,
    };
    let of = |url: &str| decide_with(&policy, &signed, &link(url));
    assert_eq!(of("https://a.test/f.xyz"), leave);
    assert_eq!(of("https://a.test/f.zip"), Decision::Take);
    assert_eq!(of("https://b.test/f.xyz"), Decision::Take);
    assert_eq!(of("https://c.test/f.xyz"), leave);
    assert_eq!(decide(&policy, &link("https://a.test/f.xyz")), leave);
    assert_eq!(decide(&policy, &link("https://b.test/f.xyz")), leave);
}

#[test]
fn ac3_the_switch_update_rules_does_not_stop_the_use_of_signed_rules() {
    let policy = Policy {
        update_rules: false,
        ..Policy::default()
    };
    let signed = vec![serde_json::from_value(rule("a.test")).unwrap()];
    assert_eq!(
        decide_with(&policy, &signed, &link("https://a.test/f.xyz")),
        Decision::Take
    );
}

// ---- AC4: once a day ----

#[tokio::test]
async fn ac4_no_request_without_a_trusted_key_or_with_update_rules_off() {
    let rig = Rig::new().await;
    let a = pair();
    rig.fetch.publish(&plain(5), &a.sign(&plain(5), 5));
    assert_eq!(rig.updater(&[]).once().await, Outcome::Idle);
    let junk = xd_feature_capture::app::rules::Updater::new(
        rig.world.pool.clone(),
        rig.book.clone(),
        rig.fetch.clone(),
        vec!["junk".into()],
        URL.into(),
        Arc::new(now_ms),
    );
    assert_eq!(junk.once().await, Outcome::Idle);
    let off = PolicyPatch {
        update_rules: Some(false),
        ..PolicyPatch::default()
    };
    let (tx, _) = broadcast::channel(4);
    let events = Events(tx);
    update_policy(&rig.world.pool, &events, 1, off)
        .await
        .unwrap();
    assert_eq!(rig.updater(&[&a]).once().await, Outcome::Idle);
    assert_eq!(rig.fetch.requests(), 0);
    let on = PolicyPatch {
        update_rules: Some(true),
        ..PolicyPatch::default()
    };
    update_policy(&rig.world.pool, &events, 2, on)
        .await
        .unwrap();
    assert_eq!(rig.updater(&[&a]).once().await, loaded(5));
    assert_eq!(rig.fetch.requests(), 2);
}

async fn until(seen: &Arc<std::sync::Mutex<Vec<Outcome>>>, count: usize) {
    let start = std::time::Instant::now();
    while seen.lock().unwrap().len() < count {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "no round {count}"
        );
        tokio::task::yield_now().await;
    }
}

async fn settle() {
    for _ in 0..200 {
        tokio::task::yield_now().await;
    }
}

#[tokio::test(start_paused = true)]
async fn ac4_the_updater_checks_at_start_every_day_and_every_hour_after_a_refusal() {
    let rig = Rig::new().await;
    let a = pair();
    rig.fetch.publish(&plain(5), &a.sign(&plain(5), 5));
    let seen: Arc<std::sync::Mutex<Vec<Outcome>>> = Arc::default();
    let report = seen.clone();
    let (end, stop) = watch::channel(false);
    let task = tokio::spawn(rig.updater(&[&a]).run(Stop(stop), move |outcome| {
        report.lock().unwrap().push(outcome.clone());
    }));
    until(&seen, 1).await;
    settle().await;
    tokio::time::advance(EVERY - Duration::from_secs(1)).await;
    settle().await;
    assert_eq!(seen.lock().unwrap().len(), 1);
    tokio::time::advance(Duration::from_secs(1)).await;
    until(&seen, 2).await;
    settle().await;
    let other = pair();
    rig.fetch.publish(&plain(6), &other.sign(&plain(6), 6));
    tokio::time::advance(EVERY).await;
    until(&seen, 3).await;
    settle().await;
    tokio::time::advance(RETRY - Duration::from_secs(1)).await;
    settle().await;
    assert_eq!(seen.lock().unwrap().len(), 3);
    rig.fetch.break_down();
    tokio::time::advance(Duration::from_secs(1)).await;
    until(&seen, 4).await;
    settle().await;
    tokio::time::advance(RETRY).await;
    until(&seen, 5).await;
    end.send(true).unwrap();
    task.await.unwrap();
    assert_eq!(
        *seen.lock().unwrap(),
        vec![
            loaded(5),
            Outcome::Current,
            refused("rules.signature"),
            refused("rules.unavailable"),
            refused("rules.unavailable")
        ]
    );
}

#[tokio::test]
async fn ac4_a_stop_in_the_middle_of_a_download_ends_the_run_and_saves_nothing() {
    let rig = Rig::new().await;
    let a = pair();
    rig.fetch.publish(&plain(5), &a.sign(&plain(5), 5));
    rig.fetch.hold();
    let (end, stop) = watch::channel(false);
    let task = tokio::spawn(rig.updater(&[&a]).run(Stop(stop), |_| {}));
    rig.fetch.entered.notified().await;
    end.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(10), task)
        .await
        .unwrap()
        .unwrap();
    assert!(rig.book.rules().is_empty());
    assert_eq!(stored_sequence(&rig.world.pool).await, None);
    assert!(rig.fetch.count.load(Ordering::SeqCst) >= 1);
}

#[tokio::test]
async fn ac4_the_release_replaced_between_the_two_downloads_fails_and_is_tried_again() {
    let rig = Rig::new().await;
    let a = pair();
    let (first, second) = (plain(5), plain(6));
    rig.fetch.publish(&first, &a.sign(&second, 6));
    assert_eq!(rig.updater(&[&a]).once().await, refused("rules.signature"));
    rig.fetch.publish(&second, &a.sign(&second, 6));
    assert_eq!(rig.updater(&[&a]).once().await, loaded(6));
}

#[tokio::test]
async fn ac4_a_failing_store_is_reported_and_changes_nothing() {
    let rig = Rig::new().await;
    let a = pair();
    drop_revoked(&rig.world.pool).await;
    rig.fetch.publish(&plain(5), &a.sign(&plain(5), 5));
    assert_eq!(rig.updater(&[&a]).once().await, refused("store.failed"));
    assert!(rig.book.rules().is_empty());
}
