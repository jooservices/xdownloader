//! `PUT /me/password`: the new password works, every other session ends, and a wrong old password
//! is a wrong try.

use axum::http::{Method, StatusCode};
use serde_json::json;

use crate::common::app;

const OLD: &str = "the old password";
const NEW: &str = "the new password";
const PATH: &str = "/api/v1/me/password";

#[tokio::test]
async fn a_changed_password_ends_the_other_sessions_and_keeps_this_one() {
    let app = app().await;
    app.user("u1", "ann", OLD, "member").await;
    app.user("u2", "bob", OLD, "member").await;
    let a = app.sign_in("ann", OLD).await.cookie();
    let b = app.sign_in("ann", OLD).await.cookie();
    let bob = app.sign_in("bob", OLD).await.cookie();
    let body = json!({ "old": OLD, "new": NEW });
    let reply = app.change(Method::PUT, PATH, &a, Some(&body)).await;
    assert_eq!(reply.status, StatusCode::NO_CONTENT);
    let gone = app.read(&b).await;
    assert_eq!(
        (gone.status, gone.code()),
        (StatusCode::UNAUTHORIZED, "session.refused")
    );
    assert_eq!(app.read(&a).await.status, StatusCode::OK);
    assert_eq!(app.read(&bob).await.status, StatusCode::OK);
    assert_eq!(
        app.sign_in("ann", OLD).await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(app.sign_in("ann", NEW).await.status, StatusCode::CREATED);
}

#[tokio::test]
async fn a_wrong_old_password_changes_nothing() {
    let app = app().await;
    app.user("u1", "ann", OLD, "member").await;
    let cookie = app.sign_in("ann", OLD).await.cookie();
    let body = json!({ "old": "not it", "new": NEW });
    let reply = app.change(Method::PUT, PATH, &cookie, Some(&body)).await;
    assert_eq!(
        (reply.status, reply.code()),
        (StatusCode::UNAUTHORIZED, "session.refused")
    );
    assert_eq!(app.sign_in("ann", OLD).await.status, StatusCode::CREATED);
}

#[tokio::test]
async fn wrong_old_passwords_make_the_next_try_wait() {
    let app = app().await;
    app.user("u1", "ann", OLD, "member").await;
    let cookie = app.sign_in("ann", OLD).await.cookie();
    let wrong = json!({ "old": "not it", "new": NEW });
    for _ in 0..5 {
        app.change(Method::PUT, PATH, &cookie, Some(&wrong)).await;
    }
    let right = json!({ "old": OLD, "new": NEW });
    let reply = app.change(Method::PUT, PATH, &cookie, Some(&right)).await;
    assert_eq!(
        (reply.status, reply.code()),
        (StatusCode::TOO_MANY_REQUESTS, "session.wait")
    );
    assert_eq!(reply.headers["retry-after"], "30");
    app.later(30);
    let reply = app.change(Method::PUT, PATH, &cookie, Some(&right)).await;
    assert_eq!(reply.status, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn a_weak_new_password_is_refused() {
    let app = app().await;
    app.user("u1", "ann", OLD, "member").await;
    let cookie = app.sign_in("ann", OLD).await.cookie();
    for body in [
        json!({ "old": OLD, "new": "short" }),
        json!({ "old": OLD, "new": OLD }),
        json!({ "old": OLD }),
        json!({ "old": OLD, "new": NEW, "extra": true }),
        json!("text"),
    ] {
        let reply = app.change(Method::PUT, PATH, &cookie, Some(&body)).await;
        assert_eq!(
            (reply.status, reply.code()),
            (StatusCode::UNPROCESSABLE_ENTITY, "password.weak")
        );
    }
    assert_eq!(app.sign_in("ann", OLD).await.status, StatusCode::CREATED);
}

#[tokio::test]
async fn the_local_session_has_no_password_to_change() {
    let app = app().await;
    app.codes.make("start");
    let body = json!({ "start_code": "start" });
    let cookie = app
        .call(
            Method::POST,
            "/api/v1/sessions",
            &[("host", crate::common::HOST)],
            Some(&body),
        )
        .await
        .cookie();
    let body = json!({ "old": "", "new": NEW });
    let reply = app.change(Method::PUT, PATH, &cookie, Some(&body)).await;
    assert_eq!(
        (reply.status, reply.code()),
        (StatusCode::UNAUTHORIZED, "session.refused")
    );
}

#[tokio::test]
async fn a_store_that_fails_is_a_store_error() {
    let app = app().await;
    app.user("u1", "ann", OLD, "member").await;
    let cookie = app.sign_in("ann", OLD).await.cookie();
    app.pool
        .write(|tx| {
            tx.execute(
                "ALTER TABLE access_user RENAME COLUMN password_hash TO other",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let body = json!({ "old": OLD, "new": NEW });
    let reply = app.change(Method::PUT, PATH, &cookie, Some(&body)).await;
    assert_eq!(reply.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(reply.code(), "store.failed");
}
