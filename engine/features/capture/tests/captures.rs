//! `/captures`: one click is one download, the states, the refusals and the match with the
//! approved API file.
mod support;

use std::path::Path;

use axum::http::Method;
use serde_json::{Value, json};
use support::{call, input, world};
use xd_api_kit::{Role, compare, document};
use xd_core::control::{ControlError, Failure, State};
use xd_core::files::Removal;
use xd_feature_capture::app::captures::offer;
use xd_feature_capture::domain::input::CaptureInput;
use xd_feature_capture::http::captures::routes;

async fn rows(world: &support::World) -> i64 {
    world
        .pool
        .read(|db| Ok(db.query_row("SELECT count(*) FROM capture_item", [], |r| r.get(0))?))
        .await
        .unwrap()
}

fn code(answer: &(u16, Value)) -> (u16, &str) {
    (answer.0, answer.1["code"].as_str().unwrap_or(""))
}

#[tokio::test]
async fn two_clicks_within_200_ms_are_one_capture_and_one_download() {
    let world = world().await;
    let body = input("https://a.test/f.zip");
    let (first, second) = tokio::join!(
        call(&world, Method::POST, "/captures", Some("k1"), Some(&body)),
        call(&world, Method::POST, "/captures", Some("k1"), Some(&body)),
    );
    assert_eq!((first.0, second.0), (201, 201));
    assert_eq!(first.1["id"], second.1["id"]);
    assert_eq!(rows(&world).await, 1);
    assert_eq!(world.fake.count(), 1);
}

#[tokio::test]
async fn the_answer_names_the_capture_and_the_download() {
    let world = world().await;
    let (status, answer) = call(
        &world,
        Method::POST,
        "/captures",
        Some("k"),
        Some(&input("https://a.test/f.zip")),
    )
    .await;
    assert_eq!(status, 201);
    assert!(answer["id"].as_str().unwrap().starts_with("cap_"));
    assert_eq!(answer["id"].as_str().unwrap().len(), 30);
    assert_eq!(answer["state"], "waiting");
    assert_eq!(answer["download_id"], "dl_1");
    assert_eq!(answer["reason"], Value::Null);
}

#[tokio::test]
async fn what_the_browser_saw_goes_into_the_download() {
    let world = world().await;
    let mut body = input("https://a.test/f.zip");
    body["method"] = json!("POST");
    body["name"] = json!("my.zip");
    body["headers"] = json!([{"name": "Cookie", "value": "a=b"}]);
    body["body_base64"] = json!("aGk=");
    body["private"] = json!(true);
    body["force"] = json!(true);
    body["proxy"] = json!({"type": "socks5", "host": "p.test", "port": 1080, "bypass": []});
    call(&world, Method::POST, "/captures", Some("k"), Some(&body)).await;
    let added = world.fake.added.lock().unwrap();
    let new = &added[0];
    assert_eq!(new.request.link, "https://a.test/f.zip");
    assert_eq!(new.request.method, "POST");
    assert_eq!(new.request.page.as_deref(), Some("https://a.test/page"));
    assert_eq!(
        new.request.headers,
        [("Cookie".to_owned(), "a=b".to_owned())]
    );
    assert_eq!(new.request.body.as_deref(), Some(&b"hi"[..]));
    assert_eq!(new.target.name.as_deref(), Some("my.zip"));
    assert_eq!(
        (new.by.as_str(), new.owner.as_str()),
        ("extension", "local")
    );
    let extra = &new.request.options["capture"];
    assert_eq!(extra["private"], true);
    assert_eq!(extra["proxy"]["type"], "socks5");
    assert_eq!(new.request.options["proxy"]["type"], "socks5");
    assert_eq!(new.request.options["proxy"]["host"], "p.test");
    assert_eq!(new.request.options["proxy"]["port"], 1080);
}

#[tokio::test]
async fn capture_refuses_pac_and_credentialed_proxies_without_adding_a_download() {
    let world = world().await;
    let mut pac = input("https://a.test/pac.zip");
    pac["proxy"] = json!({
        "type": "pac",
        "pac_url": "https://user:secret@proxy.test/rules.pac",
        "bypass": []
    });
    let answer = call(&world, Method::POST, "/captures", Some("k-pac"), Some(&pac)).await;
    assert_eq!(code(&answer), (403, "capture.refused"));
    assert_eq!(answer.1["values"]["reason"], "proxy.refused");
    assert_eq!(world.fake.count(), 0);

    let mut cred = input("https://a.test/cred.zip");
    cred["proxy"] = json!({
        "type": "http",
        "host": "proxy.test",
        "port": 8080,
        "credential": "vault_secret_ref",
        "bypass": []
    });
    let answer = call(
        &world,
        Method::POST,
        "/captures",
        Some("k-cred"),
        Some(&cred),
    )
    .await;
    assert_eq!(code(&answer), (403, "capture.refused"));
    assert_eq!(answer.1["values"]["reason"], "proxy.sign_in");
    assert_eq!(world.fake.count(), 0);

    let mut userinfo = input("https://a.test/ui.zip");
    userinfo["proxy"] = json!({
        "type": "http",
        "host": "alice:topsecret@proxy.test",
        "port": 8080,
        "bypass": []
    });
    let answer = call(
        &world,
        Method::POST,
        "/captures",
        Some("k-ui"),
        Some(&userinfo),
    )
    .await;
    assert_eq!(code(&answer), (403, "capture.refused"));
    assert_eq!(answer.1["values"]["reason"], "proxy.sign_in");
    assert_eq!(world.fake.count(), 0);

    // Neither credential nor userinfo is retained in CaptureInput::into_new output.
    let parsed: CaptureInput = serde_json::from_value(userinfo).unwrap();
    let new = parsed.into_new("local").unwrap();
    let dumped = serde_json::to_string(&new.request.options).unwrap();
    assert!(!dumped.contains("topsecret"), "{dumped}");
    assert!(!dumped.contains("alice"), "{dumped}");
}

#[tokio::test]
async fn capture_rejects_malformed_fixed_proxy_with_422_and_accepts_system_proxy() {
    let world = world().await;
    for bad_proxy in [
        json!({"type": "http", "bypass": []}),
        json!({"type": "http", "host": "   ", "port": 8080, "bypass": []}),
        json!({"type": "http", "host": "p.test/path", "port": 8080, "bypass": []}),
        json!({"type": "http", "host": "p.test", "port": 0, "bypass": []}),
        json!({"type": "http", "host": "p.test", "port": 70000, "bypass": []}),
    ] {
        let mut body = input("https://a.test/bad.zip");
        body["proxy"] = bad_proxy;
        let answer = call(
            &world,
            Method::POST,
            "/captures",
            Some("k-bad"),
            Some(&body),
        )
        .await;
        assert_eq!(code(&answer), (422, "link.invalid"));
        assert_eq!(answer.1["values"]["field"], "proxy");
    }
    assert_eq!(world.fake.count(), 0);

    let mut sys = input("https://a.test/sys.zip");
    sys["proxy"] = json!({"type": "system", "bypass": ["localhost"]});
    let ok = call(&world, Method::POST, "/captures", Some("k-sys"), Some(&sys)).await;
    assert_eq!(ok.0, 201);
    let added = world.fake.added.lock().unwrap();
    assert_eq!(added[0].request.options["proxy"]["type"], "system");
    assert_eq!(
        added[0].request.options["proxy"]["bypass"],
        json!(["localhost"])
    );
}

#[tokio::test]
async fn an_empty_page_is_no_page() {
    let world = world().await;
    let mut body = input("https://a.test/f.zip");
    body["page"] = json!("");
    call(&world, Method::POST, "/captures", Some("k"), Some(&body)).await;
    assert_eq!(world.fake.added.lock().unwrap()[0].request.page, None);
}

#[tokio::test]
async fn without_a_key_the_engine_makes_the_same_key_from_the_request() {
    let world = world().await;
    let body = input("https://a.test/f.zip");
    let one = call(&world, Method::POST, "/captures", None, Some(&body)).await;
    let two = call(&world, Method::POST, "/captures", None, Some(&body)).await;
    assert_eq!(one.1["id"], two.1["id"]);
    let other = call(
        &world,
        Method::POST,
        "/captures",
        None,
        Some(&input("https://a.test/g.zip")),
    )
    .await;
    assert_ne!(one.1["id"], other.1["id"]);
    assert_eq!(world.fake.count(), 2);
}

#[tokio::test]
async fn another_key_is_another_capture() {
    let world = world().await;
    let body = input("https://a.test/f.zip");
    let one = call(&world, Method::POST, "/captures", Some("a"), Some(&body)).await;
    let two = call(&world, Method::POST, "/captures", Some("b"), Some(&body)).await;
    assert_ne!(one.1["id"], two.1["id"]);
    assert_eq!(world.fake.count(), 2);
}

#[tokio::test]
async fn the_same_key_after_three_seconds_is_a_new_wish() {
    let world = world().await;
    let parse = |link: &str| {
        let body = serde_json::from_value::<CaptureInput>(input(link)).unwrap();
        body.into_new("local").unwrap()
    };
    let ask = |at: i64| {
        let (pool, downloads) = (world.pool.clone(), world.api.downloads.clone());
        let body = parse("https://a.test/f.zip");
        async move {
            offer(&pool, downloads.as_ref(), "k", body, at)
                .await
                .unwrap()
        }
    };
    let first = ask(10_000).await;
    let inside = ask(12_999).await;
    let later = ask(13_001).await;
    assert_eq!(first.id, inside.id);
    assert_ne!(first.id, later.id);
    assert_eq!(world.fake.count(), 2);
}

#[tokio::test]
async fn a_gate_that_says_no_refuses_the_capture_once() {
    let world = world().await;
    *world.fake.refuse.lock().unwrap() = Some(ControlError::Denied {
        code: "gate.denied".into(),
    });
    let body = input("https://a.test/f.zip");
    let one = call(&world, Method::POST, "/captures", Some("k"), Some(&body)).await;
    assert_eq!(code(&one), (403, "capture.refused"));
    assert_eq!(one.1["values"]["reason"], "gate.denied");
    assert_eq!(world.fake.count(), 0);
    assert_eq!(rows(&world).await, 1);
}

// The repeat is asked on a controlled clock: the window of the key is 3 s of the click's own time,
// not of the machine, so a busy machine cannot let it run out between the two asks.
#[tokio::test]
async fn the_same_key_after_a_refusal_is_refused_again_without_asking_the_gate() {
    let world = world().await;
    *world.fake.refuse.lock().unwrap() = Some(ControlError::Denied {
        code: "gate.denied".into(),
    });
    let ask = |at: i64| {
        let (pool, downloads) = (world.pool.clone(), world.api.downloads.clone());
        let body = serde_json::from_value::<CaptureInput>(input("https://a.test/f.zip"))
            .unwrap()
            .into_new("local")
            .unwrap();
        async move { offer(&pool, downloads.as_ref(), "k", body, at).await }
    };
    assert!(ask(10_000).await.is_err());
    assert!(ask(10_500).await.is_err());
    assert_eq!(world.fake.count(), 0);
    assert_eq!(rows(&world).await, 1);
}

#[tokio::test]
async fn a_failure_of_the_core_refuses_with_its_own_code() {
    let world = world().await;
    *world.fake.refuse.lock().unwrap() = Some(ControlError::NotFound);
    let answer = call(
        &world,
        Method::POST,
        "/captures",
        Some("k"),
        Some(&input("https://a.test/f.zip")),
    )
    .await;
    assert_eq!(code(&answer), (403, "capture.refused"));
    assert_eq!(answer.1["values"]["reason"], "download.missing");
}

#[tokio::test]
async fn input_that_is_not_a_capture_is_refused() {
    let world = world().await;
    let mut no_method = input("https://a.test/f.zip");
    no_method["method"] = json!("");
    let mut bad_body = input("https://a.test/f.zip");
    bad_body["body_base64"] = json!("***");
    for (body, field) in [
        (input("no scheme"), "link"),
        (no_method, "method"),
        (bad_body, "body_base64"),
        (json!({"link": 1}), "body"),
    ] {
        let answer = call(&world, Method::POST, "/captures", Some("k"), Some(&body)).await;
        assert_eq!(code(&answer), (422, "link.invalid"), "{field}");
        assert_eq!(answer.1["values"]["field"], field);
    }
    assert_eq!(rows(&world).await, 0);
}

#[tokio::test]
async fn get_follows_the_download_and_stays_receiving() {
    let world = world().await;
    let made = call(
        &world,
        Method::POST,
        "/captures",
        Some("k"),
        Some(&input("https://a.test/f.zip")),
    )
    .await;
    let path = format!("/captures/{}", made.1["id"].as_str().unwrap());
    let state = async |world: &support::World| call(world, Method::GET, &path, None, None).await;

    assert_eq!(state(&world).await.1["state"], "waiting");
    world.fake.set("dl_1", State::Running, 0, None);
    assert_eq!(state(&world).await.1["state"], "waiting");
    world.fake.set("dl_1", State::Running, 5, None);
    let receiving = state(&world).await;
    assert_eq!(receiving.1["state"], "receiving");
    assert_eq!(receiving.1["download_id"], "dl_1");
    // Confirmed is final, whatever happens to the download afterwards.
    world.fake.set("dl_1", State::Paused, 0, None);
    assert_eq!(state(&world).await.1["state"], "receiving");
}

#[tokio::test]
async fn a_download_that_failed_or_is_gone_before_data_is_refused() {
    let world = world().await;
    let made = call(
        &world,
        Method::POST,
        "/captures",
        Some("k"),
        Some(&input("https://a.test/f.zip")),
    )
    .await;
    let path = format!("/captures/{}", made.1["id"].as_str().unwrap());
    world
        .fake
        .set("dl_1", State::Failed, 0, Some(Failure::new("source.busy")));
    let failed = call(&world, Method::GET, &path, None, None).await;
    assert_eq!(failed.1["state"], "refused");
    assert_eq!(failed.1["reason"], "source.busy");
    *world.fake.gone.lock().unwrap() = true;
    let gone = call(&world, Method::GET, &path, None, None).await;
    assert_eq!(gone.1["state"], "refused");
    assert_eq!(gone.1["reason"], "download.missing");
}

#[tokio::test]
async fn a_finished_download_is_receiving() {
    let world = world().await;
    let made = call(
        &world,
        Method::POST,
        "/captures",
        Some("k"),
        Some(&input("https://a.test/f.zip")),
    )
    .await;
    world.fake.set("dl_1", State::Completed, 0, None);
    let path = format!("/captures/{}", made.1["id"].as_str().unwrap());
    let got = call(&world, Method::GET, &path, None, None).await;
    assert_eq!(got.1["state"], "receiving");
}

#[tokio::test]
async fn an_unknown_capture_is_missing_for_get_and_for_delete() {
    let world = world().await;
    let answer = call(&world, Method::GET, "/captures/cap_nothing", None, None).await;
    assert_eq!(code(&answer), (404, "capture.missing"));
    let dropped = call(&world, Method::DELETE, "/captures/cap_nothing", None, None).await;
    assert_eq!(code(&dropped), (404, "capture.missing"));
}

#[tokio::test]
async fn a_refused_capture_is_shown_and_can_be_dropped() {
    let world = world().await;
    *world.fake.refuse.lock().unwrap() = Some(ControlError::Denied { code: "x.y".into() });
    call(
        &world,
        Method::POST,
        "/captures",
        Some("k"),
        Some(&input("https://a.test/f.zip")),
    )
    .await;
    let id: String = world
        .pool
        .read(|db| Ok(db.query_row("SELECT id FROM capture_item", [], |r| r.get(0))?))
        .await
        .unwrap();
    let path = format!("/captures/{id}");
    let got = call(&world, Method::GET, &path, None, None).await;
    assert_eq!(
        (got.1["state"].as_str(), got.1["reason"].as_str()),
        (Some("refused"), Some("x.y"))
    );
    assert_eq!(got.1["download_id"], Value::Null);
    assert_eq!(call(&world, Method::DELETE, &path, None, None).await.0, 204);
    assert!(world.fake.removed.lock().unwrap().is_empty());
    assert_eq!(rows(&world).await, 0);
}

#[tokio::test]
async fn delete_before_data_drops_the_download_and_after_data_is_refused() {
    let world = world().await;
    let body = input("https://a.test/f.zip");
    let first = call(&world, Method::POST, "/captures", Some("a"), Some(&body)).await;
    let path = format!("/captures/{}", first.1["id"].as_str().unwrap());
    let answer = call(&world, Method::DELETE, &path, None, None).await;
    assert_eq!(answer.0, 204);
    assert_eq!(
        *world.fake.removed.lock().unwrap(),
        [("dl_1".to_owned(), Some(Removal::Delete))]
    );
    assert_eq!(call(&world, Method::GET, &path, None, None).await.0, 404);

    let second = call(&world, Method::POST, "/captures", Some("b"), Some(&body)).await;
    world.fake.set("dl_2", State::Running, 3, None);
    let path = format!("/captures/{}", second.1["id"].as_str().unwrap());
    let refused = call(&world, Method::DELETE, &path, None, None).await;
    assert_eq!(code(&refused), (409, "capture.confirmed"));
    assert_eq!(world.fake.removed.lock().unwrap().len(), 1);
    assert_eq!(call(&world, Method::GET, &path, None, None).await.0, 200);
}

#[test]
fn a_member_adds_and_drops_and_a_viewer_reads() {
    let guarded = routes();
    let needs = |method, path| guarded.needs[&(method, path)];
    assert_eq!(guarded.needs.len(), 3);
    assert_eq!(needs(Method::GET, "/captures/{id}"), Role::Viewer);
    assert_eq!(needs(Method::POST, "/captures"), Role::Member);
    assert_eq!(needs(Method::DELETE, "/captures/{id}"), Role::Member);
    assert_eq!(guarded.routes.module, "capture");
}

#[test]
fn the_code_matches_the_approved_api_file() {
    let code = serde_json::to_value(document(vec![routes().routes])).unwrap();
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../api/openapi.yaml");
    let approved: Value = serde_yaml_ng::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
    assert_eq!(compare(&code, &approved), Vec::<String>::new());
}

async fn sql(world: &support::World, text: &'static str) {
    world
        .pool
        .write(move |tx| Ok(tx.execute_batch(text)?))
        .await
        .unwrap();
}

#[tokio::test]
async fn a_download_that_failed_without_a_code_is_refused_with_a_general_one() {
    let world = world().await;
    let made = call(
        &world,
        Method::POST,
        "/captures",
        Some("k"),
        Some(&input("https://a.test/f.zip")),
    )
    .await;
    world.fake.set("dl_1", State::Failed, 0, None);
    let path = format!("/captures/{}", made.1["id"].as_str().unwrap());
    let got = call(&world, Method::GET, &path, None, None).await;
    assert_eq!(got.1["reason"], "download.failed");
}

#[tokio::test]
async fn a_store_that_fails_is_an_error_and_never_a_refusal() {
    let world = world().await;
    sql(&world, "DROP TABLE capture_item").await;
    let body = input("https://a.test/f.zip");
    let post = call(&world, Method::POST, "/captures", Some("k"), Some(&body)).await;
    let get = call(&world, Method::GET, "/captures/cap_x", None, None).await;
    let delete = call(&world, Method::DELETE, "/captures/cap_x", None, None).await;
    for answer in [post, get, delete] {
        assert_eq!(answer.0, 500);
    }
    assert_eq!(world.fake.count(), 0);
}

#[tokio::test]
async fn a_row_that_cannot_be_written_or_read_is_an_error() {
    let world = world().await;
    sql(
        &world,
        "CREATE TRIGGER no_update BEFORE UPDATE ON capture_item BEGIN SELECT RAISE(ABORT, 'x'); END",
    )
    .await;
    let body = input("https://a.test/f.zip");
    let post = call(&world, Method::POST, "/captures", Some("k"), Some(&body)).await;
    assert_eq!(post.0, 500);

    sql(
        &world,
        "INSERT INTO capture_item VALUES('cap_w', 'w', 'waiting', 'dl_1', NULL, 0)",
    )
    .await;
    world.fake.added.lock().unwrap().push(Default::default());
    world.fake.set("dl_1", State::Running, 4, None);
    let follow = call(&world, Method::GET, "/captures/cap_w", None, None).await;
    assert_eq!(follow.0, 500);

    sql(
        &world,
        "INSERT INTO capture_item VALUES('cap_d', 'd', 'odd', NULL, NULL, 0)",
    )
    .await;
    let damaged = call(&world, Method::GET, "/captures/cap_d", None, None).await;
    assert_eq!(damaged.0, 500);
    let again = call(&world, Method::POST, "/captures", Some("d"), Some(&body)).await;
    assert_eq!(again.0, 500);
}

#[tokio::test]
async fn a_row_that_cannot_be_removed_is_an_error() {
    let world = world().await;
    sql(
        &world,
        "INSERT INTO capture_item VALUES('cap_r', 'r', 'refused', NULL, 'x', 0)",
    )
    .await;
    sql(
        &world,
        "CREATE TRIGGER no_delete BEFORE DELETE ON capture_item BEGIN SELECT RAISE(ABORT, 'x'); END",
    )
    .await;
    let answer = call(&world, Method::DELETE, "/captures/cap_r", None, None).await;
    assert_eq!(answer.0, 500);
}

#[tokio::test]
async fn a_capture_whose_download_is_not_made_yet_is_waiting() {
    let world = world().await;
    sql(
        &world,
        "INSERT INTO capture_item VALUES('cap_n', 'n', 'waiting', NULL, NULL, 0)",
    )
    .await;
    let got = call(&world, Method::GET, "/captures/cap_n", None, None).await;
    assert_eq!(
        (got.1["state"].as_str(), got.1["download_id"].clone()),
        (Some("waiting"), Value::Null)
    );
}

#[tokio::test]
async fn the_feature_asks_the_core_for_nothing_but_add_get_and_remove() {
    let world = world().await;
    let made = call(
        &world,
        Method::POST,
        "/captures",
        Some("k"),
        Some(&input("https://a.test/f.zip")),
    )
    .await;
    let path = format!("/captures/{}", made.1["id"].as_str().unwrap());
    call(&world, Method::GET, &path, None, None).await;
    call(&world, Method::DELETE, &path, None, None).await;
    assert!(world.fake.other.lock().unwrap().is_empty());
}

fn known_codes() -> Vec<String> {
    let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../api/errors.toml");
    std::fs::read_to_string(file)
        .unwrap()
        .lines()
        .filter_map(|line| line.strip_prefix("[\"")?.strip_suffix("\"]"))
        .map(str::to_owned)
        .collect()
}

#[tokio::test]
async fn every_reason_of_a_refusal_is_a_code_of_the_error_file() {
    let known = known_codes();
    let mut reasons = Vec::new();
    for error in [
        ControlError::NotFound,
        ControlError::NotResumable,
        ControlError::Conflict { current: 2 },
    ] {
        let world = world().await;
        *world.fake.refuse.lock().unwrap() = Some(error);
        let body = input("https://a.test/f.zip");
        let answer = call(&world, Method::POST, "/captures", Some("k"), Some(&body)).await;
        reasons.push(answer.1["values"]["reason"].as_str().unwrap().to_owned());
    }
    let world = world().await;
    let body = input("https://a.test/f.zip");
    let made = call(&world, Method::POST, "/captures", Some("k"), Some(&body)).await;
    let path = format!("/captures/{}", made.1["id"].as_str().unwrap());
    world.fake.set("dl_1", State::Failed, 0, None);
    reasons.push(
        call(&world, Method::GET, &path, None, None).await.1["reason"]
            .as_str()
            .unwrap()
            .to_owned(),
    );
    *world.fake.gone.lock().unwrap() = true;
    reasons.push(
        call(&world, Method::GET, &path, None, None).await.1["reason"]
            .as_str()
            .unwrap()
            .to_owned(),
    );
    assert_eq!(reasons.len(), 5);
    for reason in reasons {
        assert!(
            known.contains(&reason),
            "{reason} is not in api/errors.toml"
        );
    }
}

#[tokio::test]
async fn a_download_that_cannot_be_removed_keeps_the_capture_and_answers_the_error() {
    for (error, status, wanted) in [
        (ControlError::NotResumable, 409, "download.not_resumable"),
        (
            ControlError::Denied { code: "x.y".into() },
            403,
            "gate.denied",
        ),
        (ControlError::Conflict { current: 4 }, 412, "revision.old"),
    ] {
        let world = world().await;
        let body = input("https://a.test/f.zip");
        let made = call(&world, Method::POST, "/captures", Some("k"), Some(&body)).await;
        let path = format!("/captures/{}", made.1["id"].as_str().unwrap());
        *world.fake.remove_error.lock().unwrap() = Some(error);
        let answer = call(&world, Method::DELETE, &path, None, None).await;
        assert_eq!(code(&answer), (status, wanted));
        assert_eq!(rows(&world).await, 1);
        // The wish is still there: without the fault the same call drops it.
        assert_eq!(call(&world, Method::DELETE, &path, None, None).await.0, 204);
    }
}

#[tokio::test]
async fn a_download_that_is_gone_already_does_not_stop_the_drop() {
    let world = world().await;
    let body = input("https://a.test/f.zip");
    let made = call(&world, Method::POST, "/captures", Some("k"), Some(&body)).await;
    let path = format!("/captures/{}", made.1["id"].as_str().unwrap());
    *world.fake.remove_error.lock().unwrap() = Some(ControlError::NotFound);
    assert_eq!(call(&world, Method::DELETE, &path, None, None).await.0, 204);
    assert_eq!(rows(&world).await, 0);
}
