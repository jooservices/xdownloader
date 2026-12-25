//! The guard: an equal `Origin` for every change, the cookie among others, and what a store that
//! fails does.

use axum::http::{HeaderValue, Method, StatusCode};
use serde_json::json;

use crate::common::{HOST, ORIGIN, app};

const PASSWORD: &str = "a long enough password";

async fn cookie(app: &crate::common::App) -> String {
    app.user("u1", "ann", PASSWORD, "member").await;
    app.sign_in("ann", PASSWORD).await.cookie()
}

async fn delete(app: &crate::common::App, headers: &[(&str, &str)]) -> crate::common::Reply {
    app.call(Method::DELETE, "/api/v1/sessions/current", headers, None)
        .await
}

#[tokio::test]
async fn a_change_with_the_cookie_needs_an_equal_origin() {
    let app = app().await;
    let cookie = cookie(&app).await;
    let cases: [&[(&str, &str)]; 6] = [
        &[("host", HOST), ("cookie", &cookie)],
        &[
            ("host", HOST),
            ("cookie", &cookie),
            ("origin", "http://evil.test"),
        ],
        &[
            ("host", HOST),
            ("cookie", &cookie),
            ("origin", "http://xd.test:81"),
        ],
        &[("host", HOST), ("cookie", &cookie), ("origin", "xd.test")],
        &[
            ("host", HOST),
            ("cookie", &cookie),
            ("origin", ORIGIN),
            ("origin", ORIGIN),
        ],
        &[("cookie", &cookie), ("origin", ORIGIN)],
    ];
    for headers in cases {
        let reply = delete(&app, headers).await;
        assert_eq!(
            (reply.status, reply.code()),
            (StatusCode::FORBIDDEN, "access.origin"),
            "{headers:?}"
        );
    }
    assert_eq!(app.read(&cookie).await.status, StatusCode::OK);
}

#[tokio::test]
async fn an_origin_that_is_not_text_is_refused() {
    let app = app().await;
    let cookie = cookie(&app).await;
    let mut request = axum::http::Request::builder()
        .method(Method::DELETE)
        .uri("/api/v1/sessions/current")
        .header("host", HOST)
        .header("cookie", cookie)
        .body(axum::body::Body::empty())
        .unwrap();
    request
        .headers_mut()
        .insert("origin", HeaderValue::from_bytes(&[0xff, 0xfe]).unwrap());
    let answer = tower::ServiceExt::oneshot(app.router.clone(), request)
        .await
        .unwrap();
    assert_eq!(answer.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn the_same_address_over_https_and_another_port_are_equal_origins() {
    let app = app().await;
    let cookie = cookie(&app).await;
    let headers = [
        ("host", "xd.test:8443"),
        ("origin", "https://xd.test:8443"),
        ("cookie", &cookie),
    ];
    assert_eq!(delete(&app, &headers).await.status, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn reading_needs_no_origin_but_a_wrong_one_is_refused() {
    let app = app().await;
    let cookie = cookie(&app).await;
    assert_eq!(app.read(&cookie).await.status, StatusCode::OK);
    let headers = [
        ("host", HOST),
        ("cookie", cookie.as_str()),
        ("origin", "http://evil.test"),
    ];
    let reply = app
        .call(Method::GET, "/api/v1/downloads", &headers, None)
        .await;
    assert_eq!(
        (reply.status, reply.code()),
        (StatusCode::FORBIDDEN, "access.origin")
    );
}

#[tokio::test]
async fn the_sign_in_may_come_without_an_origin_but_not_with_another_one() {
    let app = app().await;
    app.user("u1", "ann", PASSWORD, "member").await;
    let body = json!({ "user": "ann", "password": PASSWORD });
    let path = "/api/v1/sessions";
    let with = |origin: &'static str| [("host", HOST), ("origin", origin)];
    let evil = app
        .call(Method::POST, path, &with("http://evil.test"), Some(&body))
        .await;
    assert_eq!(
        (evil.status, evil.code()),
        (StatusCode::FORBIDDEN, "access.origin")
    );
    assert_eq!(
        app.call(Method::POST, path, &with(ORIGIN), Some(&body))
            .await
            .status,
        StatusCode::CREATED
    );
    let bare = app
        .call(Method::POST, path, &[("host", HOST)], Some(&body))
        .await;
    assert_eq!(bare.status, StatusCode::CREATED);
}

#[tokio::test]
async fn the_session_cookie_is_found_among_other_cookies_and_headers() {
    let app = app().await;
    let session = cookie(&app).await;
    let mixed = format!("theme=dark; {session}; other=1");
    assert_eq!(app.read(&mixed).await.status, StatusCode::OK);
    let lookalike = session.replace("xdl_session", "xdl_session2");
    assert_eq!(app.read(&lookalike).await.status, StatusCode::UNAUTHORIZED);
    let headers = [
        ("host", HOST),
        ("cookie", "a=b"),
        ("cookie", session.as_str()),
    ];
    assert_eq!(
        app.call(Method::GET, "/api/v1/downloads", &headers, None)
            .await
            .status,
        StatusCode::OK
    );
}

#[tokio::test]
async fn a_cookie_that_is_not_text_is_no_session() {
    let app = app().await;
    let mut request = axum::http::Request::builder()
        .uri("/api/v1/downloads")
        .header("host", HOST)
        .body(axum::body::Body::empty())
        .unwrap();
    request
        .headers_mut()
        .insert("cookie", HeaderValue::from_bytes(&[0xff]).unwrap());
    let answer = tower::ServiceExt::oneshot(app.router.clone(), request)
        .await
        .unwrap();
    assert_eq!(answer.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_store_that_fails_is_an_error_of_the_store() {
    let app = app().await;
    let cookie = cookie(&app).await;
    app.pool
        .write(|tx| {
            tx.execute("DROP TABLE access_session", [])?;
            Ok(())
        })
        .await
        .unwrap();
    let reply = app.read(&cookie).await;
    assert_eq!(
        (reply.status, reply.code()),
        (StatusCode::INTERNAL_SERVER_ERROR, "store.failed")
    );
}
