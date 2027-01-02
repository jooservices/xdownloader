//! XDWL-305: a site that asks "are you human?" holds the download for a person.
mod lane;
mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use axum::http::{HeaderMap, HeaderValue, Method};
use lane::TcpLane;
use serde_json::Value;
use support::{World, call, call_api, input, world};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use xd_core::control::{ControlError, Event, Failure, State};
use xd_core::source::Request;
use xd_feature_capture::app::challenge::{Challenges, Looker};
use xd_feature_capture::domain::challenge::{
    BUSY, EVENT, HUMAN_CHECK, held_event, is_challenge, look_wanted,
};
use xd_feature_capture::domain::fallback::{REFUSED, RETURN_EVENT, Try};
use xd_feature_capture::http::captures::routes_checking;
use xd_store_kit::stored_events;

fn headers(name: &'static str, value: &'static str) -> HeaderMap {
    let mut map = HeaderMap::new();
    map.insert(name, HeaderValue::from_static(value));
    map
}

// ---------- is_challenge ----------

#[test]
fn a_403_or_503_with_cf_mitigated_challenge_is_a_check() {
    let mitigated = headers("cf-mitigated", "challenge");
    assert!(is_challenge(403, &mitigated, b""));
    assert!(is_challenge(503, &mitigated, b""));
    assert!(is_challenge(
        403,
        &headers("CF-Mitigated", "Challenge"),
        b""
    ));
}

#[test]
fn another_status_or_another_header_value_is_no_check() {
    let mitigated = headers("cf-mitigated", "challenge");
    assert!(!is_challenge(200, &mitigated, b"<html>"));
    assert!(!is_challenge(404, &mitigated, b""));
    assert!(!is_challenge(403, &headers("cf-mitigated", "other"), b""));
    assert!(!is_challenge(403, &HeaderMap::new(), b"Forbidden"));
}

#[test]
fn a_page_that_loads_a_check_script_is_a_check() {
    let none = HeaderMap::new();
    for page in [
        &b"<script src=\"https://challenges.cloudflare.com/turnstile/v0/api.js\">"[..],
        b"<script src=\"https://js.HCAPTCHA.com/1/api.js\">",
        b"<script src=\"https://www.google.com/recaptcha/api.js\">",
    ] {
        assert!(is_challenge(403, &none, page));
        assert!(is_challenge(200, &none, page));
    }
    assert!(!is_challenge(
        200,
        &none,
        b"<script src=\"https://example.com/a.js\">"
    ));
    assert!(!is_challenge(200, &none, b"hcaptcha"));
}

#[test]
fn only_the_last_refusal_and_a_busy_server_are_looked_at() {
    let refused = Failure::new(REFUSED);
    assert!(look_wanted(&refused, Some(Try::Browser)));
    assert!(!look_wanted(&refused, Some(Try::FullHeaders)));
    assert!(!look_wanted(&refused, None));
    assert!(look_wanted(&Failure::new(BUSY), None));
    assert!(!look_wanted(&Failure::new("disk.full"), Some(Try::Browser)));
}

#[test]
fn the_held_event_names_the_capture_and_the_download_only() {
    let Event::Module {
        name,
        version,
        subject,
        data,
    } = held_event("cap_1", "dl_1")
    else {
        panic!("a module event");
    };
    assert_eq!(
        (name.as_str(), version, subject.as_str()),
        (EVENT, 1, "cap_1")
    );
    assert_eq!(data, serde_json::json!({ "download_id": "dl_1" }));
}

// ---------- Looker over a real socket ----------

/// Answers every request with `status`, `extra` header lines and `body`.
async fn serve(status: u16, extra: &'static str, body: &'static str) -> String {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                if stream.read_u8().await.map(|byte| head.push(byte)).is_err() {
                    break;
                }
            }
            let reply = format!(
                "HTTP/1.1 {status} Test\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(reply.as_bytes()).await;
            let _ = stream.shutdown().await;
        }
    });
    format!("http://127.0.0.1:{port}/file.zip")
}

fn looker() -> Looker {
    Looker::new(Arc::new(TcpLane::default()))
}

fn get(link: &str) -> Request {
    Request {
        link: link.to_owned(),
        ..Request::default()
    }
}

#[tokio::test]
async fn the_looker_sees_a_cloudflare_check_by_its_header() {
    let link = serve(403, "cf-mitigated: challenge\r\n", "").await;
    assert!(looker().present(&get(&link)).await);
    let link = serve(503, "cf-mitigated: challenge\r\n", "").await;
    assert!(looker().present(&get(&link)).await);
}

#[tokio::test]
async fn the_looker_sees_a_check_script_in_the_page() {
    let link = serve(200, "", "<script src=\"https://hcaptcha.com/1/api.js\">").await;
    assert!(looker().present(&get(&link)).await);
}

#[tokio::test]
async fn the_looker_sees_no_check_in_a_plain_refusal_or_a_file() {
    let link = serve(403, "", "Forbidden").await;
    assert!(!looker().present(&get(&link)).await);
    let link = serve(200, "", "file bytes").await;
    assert!(!looker().present(&get(&link)).await);
}

#[tokio::test]
async fn the_looker_does_not_ask_again_with_a_form_and_ignores_bad_links() {
    let link = serve(403, "cf-mitigated: challenge\r\n", "").await;
    let post = Request {
        method: "POST".to_owned(),
        ..get(&link)
    };
    assert!(!looker().present(&post).await);
    assert!(!looker().present(&get("ftp://host/file")).await);
    assert!(!looker().present(&get("not a link")).await);
}

#[tokio::test]
async fn the_looker_sees_nothing_when_the_server_is_not_there() {
    let port = {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        listener.local_addr().unwrap().port()
    };
    assert!(
        !looker()
            .present(&get(&format!("http://127.0.0.1:{port}/f")))
            .await
    );
}

// ---------- the ladder holds instead of giving back ----------

struct Stub(AtomicBool);

#[async_trait]
impl Challenges for Stub {
    async fn present(&self, _request: &Request) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

async fn ask(
    world: &World,
    stub: bool,
    method: Method,
    uri: &str,
    key: Option<&str>,
) -> (u16, Value) {
    let routes = routes_checking(Arc::new(Stub(AtomicBool::new(stub))));
    let body = key.map(|_| input("https://a.test/f.zip"));
    call_api(&world.api, routes, method, uri, key, body.as_ref()).await
}

/// Offers a capture and fails its first three downloads with a refusal (plain, full headers,
/// browser-like), so the ladder is used up.
async fn used_up(world: &World, stub: bool, key: &str) -> String {
    let (status, made) = ask(world, stub, Method::POST, "/captures", Some(key)).await;
    assert_eq!(status, 201);
    let id = made["id"].as_str().unwrap().to_owned();
    let refused = || Some(Failure::new(REFUSED).with("status", 403));
    world.fake.set("dl_1", State::Failed, 0, refused());
    let (_, second) = ask(world, stub, Method::GET, &format!("/captures/{id}"), None).await;
    assert_eq!(second["state"], "waiting");
    world.fake.set("dl_2", State::Failed, 0, refused());
    let (_, third) = ask(world, stub, Method::GET, &format!("/captures/{id}"), None).await;
    assert_eq!(third["state"], "waiting");
    world.fake.set("dl_3", State::Failed, 0, refused());
    id
}

async fn kinds(world: &World) -> Vec<String> {
    stored_events(&world.pool)
        .await
        .unwrap()
        .into_iter()
        .filter_map(|stored| match stored.event {
            Event::Module { name, .. } => Some(name),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn ac1_a_check_page_holds_the_download_and_the_browser_does_not_get_it_back() {
    let world = world().await;
    let id = used_up(&world, true, "k").await;
    let (_, shown) = ask(&world, true, Method::GET, &format!("/captures/{id}"), None).await;
    assert_eq!(shown["state"], "receiving");
    assert_eq!(shown["reason"], HUMAN_CHECK);
    assert_eq!(shown["download_id"], "dl_3");
    let other = world.fake.other.lock().unwrap().clone();
    assert!(other.contains(&"set dl_3".to_owned()), "{other:?}");
    assert!(
        other.contains(&format!("hold {HUMAN_CHECK} dl_3")),
        "{other:?}"
    );
    assert_eq!(kinds(&world).await, vec![EVENT.to_owned()]);
    assert_eq!(world.fake.count(), 3, "the held download is not replaced");
    // Receiving is final: a repeated look changes nothing.
    let (_, again) = ask(&world, true, Method::GET, &format!("/captures/{id}"), None).await;
    assert_eq!(again, shown);
    assert_eq!(kinds(&world).await.len(), 1);
}

#[tokio::test]
async fn a_refusal_that_is_no_check_goes_back_to_the_browser() {
    let world = world().await;
    let id = used_up(&world, false, "k").await;
    let (_, shown) = ask(&world, false, Method::GET, &format!("/captures/{id}"), None).await;
    assert_eq!(shown["state"], "refused");
    assert_eq!(shown["reason"], REFUSED);
    assert_eq!(kinds(&world).await, vec![RETURN_EVENT.to_owned()]);
}

#[tokio::test]
async fn a_check_is_not_looked_for_before_the_ways_are_used_up() {
    let world = world().await;
    let (_, made) = ask(&world, true, Method::POST, "/captures", Some("k")).await;
    let id = made["id"].as_str().unwrap().to_owned();
    world.fake.set(
        "dl_1",
        State::Failed,
        0,
        Some(Failure::new(REFUSED).with("status", 403)),
    );
    let (_, shown) = ask(&world, true, Method::GET, &format!("/captures/{id}"), None).await;
    assert_eq!(shown["state"], "waiting");
    assert_eq!(shown["download_id"], "dl_2");
    assert!(kinds(&world).await.is_empty());
}

#[tokio::test]
async fn a_busy_server_with_a_check_holds_the_download_at_once() {
    let world = world().await;
    let (_, made) = ask(&world, true, Method::POST, "/captures", Some("k")).await;
    let id = made["id"].as_str().unwrap().to_owned();
    world
        .fake
        .set("dl_1", State::Failed, 0, Some(Failure::new(BUSY)));
    let (_, shown) = ask(&world, true, Method::GET, &format!("/captures/{id}"), None).await;
    assert_eq!(shown["state"], "receiving");
    assert_eq!(shown["reason"], HUMAN_CHECK);
    assert_eq!(shown["download_id"], "dl_1");
}

#[tokio::test]
async fn a_busy_server_without_a_check_is_refused_as_before() {
    let world = world().await;
    let (_, made) = ask(&world, false, Method::POST, "/captures", Some("k")).await;
    let id = made["id"].as_str().unwrap().to_owned();
    world
        .fake
        .set("dl_1", State::Failed, 0, Some(Failure::new(BUSY)));
    let (_, shown) = ask(&world, false, Method::GET, &format!("/captures/{id}"), None).await;
    assert_eq!(shown["state"], "refused");
    assert_eq!(shown["reason"], BUSY);
}

#[tokio::test]
async fn a_core_that_will_not_hold_gives_the_download_back_to_the_browser() {
    let world = world().await;
    let (_, made) = ask(&world, true, Method::POST, "/captures", Some("k")).await;
    let id = made["id"].as_str().unwrap().to_owned();
    world
        .fake
        .set("dl_1", State::Failed, 0, Some(Failure::new(BUSY)));
    *world.fake.hold_error.lock().unwrap() = Some(ControlError::NotFound);
    let (_, shown) = ask(&world, true, Method::GET, &format!("/captures/{id}"), None).await;
    assert_eq!(shown["state"], "refused");
    assert_eq!(shown["reason"], BUSY);
    assert!(kinds(&world).await.is_empty());
}

#[tokio::test]
async fn a_capture_that_changed_meanwhile_is_not_marked_held() {
    let world = world().await;
    let (_, made) = ask(&world, true, Method::POST, "/captures", Some("k")).await;
    let id = made["id"].as_str().unwrap().to_owned();
    world
        .pool
        .write(|tx| {
            tx.execute_batch(
                "CREATE TRIGGER keep_waiting BEFORE UPDATE OF state ON capture_item \
                 WHEN NEW.state = 'receiving' BEGIN SELECT RAISE(IGNORE); END",
            )?;
            Ok(())
        })
        .await
        .unwrap();
    world
        .fake
        .set("dl_1", State::Failed, 0, Some(Failure::new(BUSY)));
    let (_, shown) = ask(&world, true, Method::GET, &format!("/captures/{id}"), None).await;
    assert_eq!(shown["state"], "waiting");
    assert!(kinds(&world).await.is_empty());
}

#[tokio::test]
async fn a_failure_that_is_neither_refused_nor_busy_is_not_looked_at() {
    let world = world().await;
    let (_, made) = ask(&world, true, Method::POST, "/captures", Some("k")).await;
    let id = made["id"].as_str().unwrap().to_owned();
    world
        .fake
        .set("dl_1", State::Failed, 0, Some(Failure::new("disk.full")));
    let (_, shown) = ask(&world, true, Method::GET, &format!("/captures/{id}"), None).await;
    assert_eq!(shown["state"], "refused");
    assert_eq!(shown["reason"], "disk.full");
}

#[tokio::test]
async fn routes_that_look_at_nothing_refuse_a_busy_server_as_before() {
    let world = world().await;
    let body = input("https://a.test/f.zip");
    let (_, made) = call(&world, Method::POST, "/captures", Some("k"), Some(&body)).await;
    let id = made["id"].as_str().unwrap().to_owned();
    world
        .fake
        .set("dl_1", State::Failed, 0, Some(Failure::new(BUSY)));
    let (_, shown) = call(&world, Method::GET, &format!("/captures/{id}"), None, None).await;
    assert_eq!(shown["state"], "refused");
    assert_eq!(world.fake.count(), 1);
}
