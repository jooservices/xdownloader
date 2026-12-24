//! The start code: the Web UI gets its cookie without ever reading the key file.
use std::collections::BTreeSet;
use std::time::Duration;

use axum::http::Method;
use xd_runtime::http::{Access, LocalKey};

use crate::common::Answer;
use crate::guarded::{EVIL, Guarded, HOST, guarded};

const LIST: &str = "/api/v1/downloads";

/// Opens the start address of the engine as the browser does.
async fn open(g: &Guarded, code: &str) -> Answer {
    g.ask(&format!("/start?code={code}"), &[("host", HOST)])
        .await
}

/// The parts of the cookie that the answer sets: the first is name and value.
fn cookie(a: &Answer) -> Vec<String> {
    let all = a.header("set-cookie");
    all.split("; ").map(str::to_owned).collect()
}

/// The value of the session cookie that the answer sets.
fn session(a: &Answer) -> String {
    let first = cookie(a).remove(0);
    let value = first.strip_prefix("xdl_session=");
    value.expect("the cookie xdl_session").to_owned()
}

// AC4
#[tokio::test]
async fn a_start_code_works_once_and_sets_the_session_cookie() {
    let g = guarded().await;
    let code = g.access.issue_code();
    assert_eq!(code.len(), 32);
    let first = open(&g, &code).await;
    assert_eq!(first.status, 303, "{}", first.body);
    assert_eq!(first.header("location"), "/");
    let value = session(&first);
    assert_eq!(value.len(), 64);
    assert!(value.bytes().all(|b| b.is_ascii_hexdigit()), "{value}");
    assert_eq!(
        cookie(&first)[1..],
        ["HttpOnly", "SameSite=Strict", "Path=/"]
    );
    open(&g, &code).await.problem(401, "session.refused");
}

#[tokio::test]
async fn the_cookie_opens_the_routes_like_the_key_and_a_made_up_one_does_not() {
    let g = guarded().await;
    let value = session(&open(&g, &g.access.issue_code()).await);
    let mine = format!("xdl_session={value}");
    let among_others = format!("a=b; xdl_session={value}; c=d");
    let made_up = format!("xdl_session={}", "0".repeat(64));
    // An EventSource sends the cookie by itself, and nothing else.
    for cookie in [&mine, &among_others] {
        let a = g.ask(LIST, &[("host", HOST), ("cookie", cookie)]).await;
        assert_eq!(a.status, 200, "{cookie}: {}", a.body);
    }
    // Some clients split the cookies over several headers.
    let split = [("host", HOST), ("cookie", "a=b"), ("cookie", &mine)];
    assert_eq!(g.ask(LIST, &split).await.status, 200);
    let a = g.ask(LIST, &[("host", HOST), ("cookie", &made_up)]).await;
    a.problem(401, "access.no_key");
    // The cookie does not make a foreign page local.
    let foreign_host = [("host", "evil.com"), ("cookie", &mine)];
    g.ask(LIST, &foreign_host)
        .await
        .problem(403, "access.origin");
    let foreign_origin = [("host", HOST), ("origin", EVIL), ("cookie", &mine)];
    g.ask(LIST, &foreign_origin)
        .await
        .problem(403, "access.origin");
}

#[tokio::test]
async fn a_start_code_is_no_cookie_and_a_cookie_is_no_start_code() {
    let g = guarded().await;
    let code = g.access.issue_code();
    let as_cookie = format!("xdl_session={code}");
    let a = g.ask(LIST, &[("host", HOST), ("cookie", &as_cookie)]).await;
    a.problem(401, "access.no_key");
    let value = session(&open(&g, &code).await);
    open(&g, &value).await.problem(401, "session.refused");
}

#[tokio::test]
async fn every_start_makes_its_own_cookie() {
    let g = guarded().await;
    let first = session(&open(&g, &g.access.issue_code()).await);
    let second = session(&open(&g, &g.access.issue_code()).await);
    assert_ne!(first, second);
    for value in [first, second] {
        let cookie = format!("xdl_session={value}");
        let a = g.ask(LIST, &[("host", HOST), ("cookie", &cookie)]).await;
        assert_eq!(a.status, 200, "{}", a.body);
    }
}

#[tokio::test]
async fn a_start_code_is_good_for_thirty_seconds_and_no_longer() {
    let g = guarded().await;
    tokio::time::pause();
    let early = g.access.issue_code();
    let late = g.access.issue_code();
    tokio::time::advance(Duration::from_secs(29)).await;
    assert_eq!(open(&g, &early).await.status, 303);
    tokio::time::advance(Duration::from_secs(1)).await;
    open(&g, &late).await.problem(401, "session.refused");
    // Even a code that came too late is spent.
    assert!(g.access.codes.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_new_code_forgets_the_ones_that_ended() {
    let g = guarded().await;
    tokio::time::pause();
    let old = g.access.issue_code();
    tokio::time::advance(Duration::from_secs(29)).await;
    let young = g.access.issue_code();
    tokio::time::advance(Duration::from_secs(2)).await;
    let newest = g.access.issue_code();
    let kept: BTreeSet<_> = g.access.codes.lock().unwrap().keys().cloned().collect();
    assert_eq!(kept, BTreeSet::from([young, newest]));
    assert!(!kept.contains(&old));
}

#[tokio::test]
async fn a_code_that_is_missing_wrong_or_repeated_is_refused_and_spends_nothing() {
    let g = guarded().await;
    let code = g.access.issue_code();
    let twice = format!("/start?code={code}&code={code}");
    let bad = [
        "/start",
        "/start?",
        "/start?code=",
        "/start?code=wrong",
        "/start?other=1",
        &twice,
    ];
    for uri in bad {
        g.ask(uri, &[("host", HOST)])
            .await
            .problem(401, "session.refused");
    }
    assert_eq!(open(&g, &code).await.status, 303);
}

#[tokio::test]
async fn host_and_origin_are_checked_before_the_code_is_spent() {
    let g = guarded().await;
    let code = g.access.issue_code();
    let uri = format!("/start?code={code}");
    g.ask(&uri, &[("host", "evil.com")])
        .await
        .problem(403, "access.origin");
    g.ask(&uri, &[("host", HOST), ("origin", EVIL)])
        .await
        .problem(403, "access.origin");
    assert_eq!(open(&g, &code).await.status, 303);
}

#[tokio::test]
async fn the_start_route_takes_a_get_and_nothing_else() {
    let g = guarded().await;
    let code = g.access.issue_code();
    let uri = format!("/start?code={code}");
    for method in [Method::POST, Method::PUT, Method::DELETE] {
        let a = g.call(method, &uri, &[("host", HOST)], None).await;
        assert_eq!(a.status, 405);
    }
    assert_eq!(open(&g, &code).await.status, 303);
}

#[tokio::test]
async fn a_panic_somewhere_else_does_not_close_the_engine() {
    let g = guarded().await;
    let access = g.access.clone();
    let _ = std::thread::spawn(move || {
        let _held = access.codes.lock().unwrap();
        panic!("poison");
    })
    .join();
    let code = g.access.issue_code();
    assert_eq!(open(&g, &code).await.status, 303);
}

#[test]
fn a_code_is_32_hexadecimal_characters_and_never_the_same_twice() {
    let access = Access::new(LocalKey("0".repeat(64)), 17480);
    let codes: BTreeSet<String> = (0..50).map(|_| access.issue_code()).collect();
    assert_eq!(codes.len(), 50);
    for code in &codes {
        assert_eq!(code.len(), 32);
        assert!(code.bytes().all(|b| b.is_ascii_hexdigit()), "{code}");
    }
    assert_eq!(access.codes.lock().unwrap().len(), 50);
}

#[test]
fn the_start_address_names_the_port_and_a_fresh_code() {
    let access = Access::new(LocalKey("0".repeat(64)), 17483);
    let address = access.start_address();
    let code = address.strip_prefix("http://127.0.0.1:17483/start?code=");
    let code = code.expect("the start address");
    assert_eq!(code.len(), 32);
    assert!(access.codes.lock().unwrap().contains_key(code));
}
