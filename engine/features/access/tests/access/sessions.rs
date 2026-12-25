//! Sign-in, the cookie, the slow-down after wrong tries, the start code, sign-out and the end of a
//! session after 30 days without use.

use std::net::SocketAddr;

use axum::http::{Method, StatusCode};
use serde_json::json;

use crate::common::{HOST, START, app, build};

const PASSWORD: &str = "a long enough password";

#[tokio::test]
async fn the_right_password_starts_a_session_and_the_list_can_be_read() {
    let app = app().await;
    app.user("u1", "ann", PASSWORD, "member").await;
    let reply = app.sign_in("ann", PASSWORD).await;
    assert_eq!(reply.status, StatusCode::CREATED);
    let line = reply.headers["set-cookie"].to_str().unwrap();
    assert!(line.starts_with("xdl_session="), "{line}");
    assert!(
        line.ends_with("; HttpOnly; SameSite=Strict; Path=/"),
        "{line}"
    );
    let value = reply.cookie();
    assert_eq!(value.len(), "xdl_session=".len() + 64);
    assert_eq!(app.read(&value).await.status, StatusCode::OK);
}

#[tokio::test]
async fn a_request_without_a_session_or_with_a_made_up_one_is_refused() {
    let app = app().await;
    let none = app
        .call(Method::GET, "/api/v1/downloads", &[("host", HOST)], None)
        .await;
    assert_eq!(
        (none.status, none.code()),
        (StatusCode::UNAUTHORIZED, "session.refused")
    );
    let made_up = app.read(&format!("xdl_session={}", "ab".repeat(32))).await;
    assert_eq!(made_up.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn the_cookie_is_secure_over_https() {
    let app = build(|accounts| accounts.over_https()).await;
    app.user("u1", "ann", PASSWORD, "member").await;
    let reply = app.sign_in("ann", PASSWORD).await;
    let line = reply.headers["set-cookie"].to_str().unwrap();
    assert!(line.ends_with("; Path=/; Secure"), "{line}");
}

#[tokio::test]
async fn only_the_hash_of_the_cookie_is_stored() {
    let app = app().await;
    app.user("u1", "ann", PASSWORD, "member").await;
    let reply = app.sign_in("ann", PASSWORD).await;
    let token = reply.cookie().replace("xdl_session=", "");
    let stored: Vec<u8> = app
        .pool
        .read(|db| Ok(db.query_row("SELECT hash FROM access_session", [], |r| r.get(0))?))
        .await
        .unwrap();
    assert_eq!(stored.len(), 32);
    assert_ne!(stored, token.as_bytes());
    assert_ne!(
        stored,
        (0..32)
            .map(|i| u8::from_str_radix(&token[2 * i..2 * i + 2], 16).unwrap())
            .collect::<Vec<u8>>()
    );
}

#[tokio::test]
async fn two_sign_ins_make_two_different_sessions() {
    let app = app().await;
    app.user("u1", "ann", PASSWORD, "member").await;
    let one = app.sign_in("ann", PASSWORD).await.cookie();
    let two = app.sign_in("ann", PASSWORD).await.cookie();
    assert_ne!(one, two);
    assert_eq!(app.sessions().await, 2);
}

#[tokio::test]
async fn five_wrong_passwords_make_the_sixth_try_wait_also_with_the_right_one() {
    let app = app().await;
    app.user("u1", "ann", PASSWORD, "member").await;
    for _ in 0..5 {
        let reply = app.sign_in("ann", "wrong").await;
        assert_eq!(
            (reply.status, reply.code()),
            (StatusCode::UNAUTHORIZED, "session.refused")
        );
    }
    let reply = app.sign_in("ann", PASSWORD).await;
    assert_eq!(
        (reply.status, reply.code()),
        (StatusCode::TOO_MANY_REQUESTS, "session.wait")
    );
    assert_eq!(reply.body["values"]["seconds"], "30");
    assert_eq!(reply.headers["retry-after"], "30");
    assert_eq!(app.sessions().await, 0);
}

#[tokio::test]
async fn the_wait_counts_down_then_doubles() {
    let app = app().await;
    app.user("u1", "ann", PASSWORD, "member").await;
    for _ in 0..5 {
        app.sign_in("ann", "wrong").await;
    }
    app.later(10);
    let reply = app.sign_in("ann", PASSWORD).await;
    assert_eq!(reply.headers["retry-after"], "20");
    app.later(20);
    let wrong = app.sign_in("ann", "wrong").await;
    assert_eq!(wrong.status, StatusCode::UNAUTHORIZED);
    let reply = app.sign_in("ann", PASSWORD).await;
    assert_eq!(reply.headers["retry-after"], "60");
    app.later(60);
    assert_eq!(
        app.sign_in("ann", PASSWORD).await.status,
        StatusCode::CREATED
    );
    // A right try starts the name again.
    for _ in 0..5 {
        app.sign_in("ann", "wrong").await;
    }
    assert_eq!(
        app.sign_in("ann", PASSWORD).await.headers["retry-after"],
        "30"
    );
}

#[tokio::test]
async fn a_name_that_does_not_exist_is_refused_and_slowed_down_the_same_way() {
    let app = app().await;
    app.user("u1", "ann", PASSWORD, "member").await;
    let wrong = app.sign_in("ann", "wrong").await;
    let unknown = app.sign_in("nobody", "wrong").await;
    assert_eq!(wrong.status, unknown.status);
    assert_eq!(wrong.body["code"], unknown.body["code"]);
    assert_eq!(wrong.body["values"], unknown.body["values"]);
    for _ in 0..4 {
        app.sign_in("nobody", "wrong").await;
    }
    let reply = app.sign_in("nobody", "wrong").await;
    assert_eq!(
        (reply.status, reply.code()),
        (StatusCode::TOO_MANY_REQUESTS, "session.wait")
    );
}

#[tokio::test]
async fn the_name_is_counted_without_regard_to_capitals() {
    let app = app().await;
    app.user("u1", "ann", PASSWORD, "member").await;
    for name in ["ann", "ANN", "Ann", "aNn", "anN"] {
        app.sign_in(name, "wrong").await;
    }
    assert_eq!(
        app.sign_in("ann", PASSWORD).await.status,
        StatusCode::TOO_MANY_REQUESTS
    );
}

#[tokio::test]
async fn five_wrong_tries_from_one_address_slow_down_every_name_from_it() {
    let app = app().await;
    app.user("u1", "ann", PASSWORD, "member").await;
    app.user("u2", "bob", PASSWORD, "member").await;
    let here: SocketAddr = "10.0.0.7:5000".parse().unwrap();
    let there: SocketAddr = "10.0.0.8:5000".parse().unwrap();
    let body = |name: &str, password: &str| json!({ "user": name, "password": password });
    let post = |name: &'static str, password: &'static str, from: SocketAddr| {
        let app = &app;
        async move {
            app.call_from(
                Method::POST,
                "/api/v1/sessions",
                &[("host", HOST)],
                Some(&body(name, password)),
                Some(from),
            )
            .await
        }
    };
    for name in ["a", "b", "c", "d", "e"] {
        assert_eq!(
            post(name, "wrong", here).await.status,
            StatusCode::UNAUTHORIZED
        );
    }
    let waiting = post("bob", PASSWORD, here).await;
    assert_eq!(waiting.status, StatusCode::TOO_MANY_REQUESTS);
    // The port does not matter, another address does.
    let same_address: SocketAddr = "10.0.0.7:6000".parse().unwrap();
    assert_eq!(
        post("bob", PASSWORD, same_address).await.status,
        StatusCode::TOO_MANY_REQUESTS
    );
    assert_eq!(
        post("bob", PASSWORD, there).await.status,
        StatusCode::CREATED
    );
}

#[tokio::test]
async fn a_right_password_does_not_clear_the_tries_of_the_address() {
    let app = app().await;
    app.user("u1", "ann", PASSWORD, "member").await;
    let here: SocketAddr = "10.0.0.7:5000".parse().unwrap();
    let send = |user: &'static str, password: &'static str| {
        let app = &app;
        async move {
            app.call_from(
                Method::POST,
                "/api/v1/sessions",
                &[("host", HOST)],
                Some(&json!({ "user": user, "password": password })),
                Some(here),
            )
            .await
        }
    };
    for name in ["a", "b", "c", "d"] {
        send(name, "wrong").await;
    }
    assert_eq!(send("ann", PASSWORD).await.status, StatusCode::CREATED);
    send("e", "wrong").await;
    assert_eq!(
        send("ann", PASSWORD).await.status,
        StatusCode::TOO_MANY_REQUESTS
    );
}

#[tokio::test]
async fn a_body_that_is_no_sign_in_is_refused_like_a_wrong_password() {
    let app = app().await;
    let headers = [("host", HOST)];
    for body in [
        json!("text"),
        json!({}),
        json!({ "user": "ann" }),
        json!({ "user": "ann", "password": "x", "extra": 1 }),
        json!({ "start_code": "x", "user": "ann" }),
    ] {
        let reply = app
            .call(Method::POST, "/api/v1/sessions", &headers, Some(&body))
            .await;
        assert_eq!(
            (reply.status, reply.code()),
            (StatusCode::UNAUTHORIZED, "session.refused")
        );
    }
    let empty = app
        .call(Method::POST, "/api/v1/sessions", &headers, None)
        .await;
    assert_eq!(empty.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_start_code_works_once_and_opens_the_session_of_the_local_user() {
    let app = app().await;
    app.codes.make("good");
    let body = json!({ "start_code": "good" });
    let headers = [("host", HOST)];
    let reply = app
        .call(Method::POST, "/api/v1/sessions", &headers, Some(&body))
        .await;
    assert_eq!(reply.status, StatusCode::CREATED);
    assert_eq!(app.read(&reply.cookie()).await.status, StatusCode::OK);
    let again = app
        .call(Method::POST, "/api/v1/sessions", &headers, Some(&body))
        .await;
    assert_eq!(
        (again.status, again.code()),
        (StatusCode::UNAUTHORIZED, "session.refused")
    );
}

#[tokio::test]
async fn signing_out_ends_the_session_and_the_cookie() {
    let app = app().await;
    app.user("u1", "ann", PASSWORD, "member").await;
    let cookie = app.sign_in("ann", PASSWORD).await.cookie();
    let other = app.sign_in("ann", PASSWORD).await.cookie();
    let out = app
        .change(Method::DELETE, "/api/v1/sessions/current", &cookie, None)
        .await;
    assert_eq!(out.status, StatusCode::NO_CONTENT);
    let line = out.headers["set-cookie"].to_str().unwrap();
    assert!(
        line.starts_with("xdl_session=;") && line.ends_with("; Max-Age=0"),
        "{line}"
    );
    assert_eq!(app.read(&cookie).await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(app.read(&other).await.status, StatusCode::OK);
}

#[tokio::test]
async fn a_session_ends_after_thirty_days_without_use() {
    let app = app().await;
    app.user("u1", "ann", PASSWORD, "member").await;
    let cookie = app.sign_in("ann", PASSWORD).await.cookie();
    let day = 24 * 3600;
    app.later(29 * day);
    assert_eq!(app.read(&cookie).await.status, StatusCode::OK);
    // Use moves the end: 29 + 29 days after the start, but 29 days after the last use.
    app.later(29 * day);
    assert_eq!(app.read(&cookie).await.status, StatusCode::OK);
    app.later(30 * day + 1);
    assert_eq!(app.read(&cookie).await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(app.sessions().await, 0);
}

#[tokio::test]
async fn use_within_a_minute_is_not_written_again() {
    let app = app().await;
    app.user("u1", "ann", PASSWORD, "member").await;
    let cookie = app.sign_in("ann", PASSWORD).await.cookie();
    app.later(30);
    assert_eq!(app.read(&cookie).await.status, StatusCode::OK);
    let used: i64 = app
        .pool
        .read(|db| Ok(db.query_row("SELECT used_at FROM access_session", [], |r| r.get(0))?))
        .await
        .unwrap();
    assert_eq!(used, START);
}

#[tokio::test]
async fn a_new_session_forgets_the_ones_that_have_ended() {
    let app = app().await;
    app.user("u1", "ann", PASSWORD, "member").await;
    app.sign_in("ann", PASSWORD).await;
    app.later(31 * 24 * 3600);
    app.sign_in("ann", PASSWORD).await;
    assert_eq!(app.sessions().await, 1);
}

#[tokio::test]
async fn a_session_of_a_user_that_is_gone_is_refused() {
    let app = app().await;
    app.user("u1", "ann", PASSWORD, "member").await;
    let cookie = app.sign_in("ann", PASSWORD).await.cookie();
    app.pool
        .write(|tx| {
            tx.execute("DELETE FROM access_user", [])?;
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(app.read(&cookie).await.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn the_system_clock_is_used_when_the_test_gives_none() {
    let dir = tempfile::TempDir::new().unwrap();
    let pool = xd_store_kit::open(&dir.path().join("xd.db")).await.unwrap();
    xd_feature_access::prepare(&pool).await.unwrap();
    let codes = std::sync::Arc::new(crate::common::Codes::default());
    codes.make("c");
    let accounts = xd_feature_access::Accounts::new(pool.clone(), codes);
    let cookie = accounts.start("c").await.unwrap();
    assert_eq!(cookie.len(), 64);
    let created: i64 = pool
        .read(|db| Ok(db.query_row("SELECT created_at FROM access_session", [], |r| r.get(0))?))
        .await
        .unwrap();
    assert!(created > START, "{created}");
}
