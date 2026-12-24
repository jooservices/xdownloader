mod common;

use std::sync::atomic::{AtomicUsize, Ordering};

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use axum::response::{IntoResponse, Response};
use common::state;
use http_body_util::BodyExt;
use serde_json::Value;
use tower::ServiceExt;
use utoipa_axum::{router::OpenApiRouter, routes};
use xd_api_kit::{Actor, Guarded, Role, Routes, Via, assemble_guarded, may};

type Needs = std::collections::BTreeMap<(Method, &'static str), Role>;

fn actor(user: &str, role: Role) -> Actor {
    Actor {
        user: user.to_string(),
        role,
        via: Via::Api,
    }
}

/// The downloads of this test: `dl_1` belongs to `binh`, `dl_2` to `an`.
fn owner_of(id: &str) -> Option<&'static str> {
    match id {
        "dl_1" => Some("binh"),
        "dl_2" => Some("an"),
        _ => None,
    }
}

#[utoipa::path(get, path = "/downloads/{id}", params(("id" = String, Path)), responses((status = 200)))]
async fn read(actor: Actor, axum::extract::Path(id): axum::extract::Path<String>) -> Response {
    answer(&actor, Role::Viewer, &id)
}

#[utoipa::path(patch, path = "/downloads/{id}", params(("id" = String, Path)), responses((status = 200)))]
async fn change(actor: Actor, axum::extract::Path(id): axum::extract::Path<String>) -> Response {
    answer(&actor, Role::Member, &id)
}

#[utoipa::path(delete, path = "/downloads/{id}", params(("id" = String, Path)), responses((status = 200)))]
async fn remove(actor: Actor, axum::extract::Path(id): axum::extract::Path<String>) -> Response {
    answer(&actor, Role::Member, &id)
}

fn answer(actor: &Actor, needs: Role, id: &str) -> Response {
    match may(actor, needs, owner_of(id)) {
        Ok(()) => StatusCode::OK.into_response(),
        Err(problem) => problem.into_response(),
    }
}

#[utoipa::path(post, path = "/downloads", responses((status = 201)))]
async fn add() -> StatusCode {
    COUNT.fetch_add(1, Ordering::SeqCst);
    StatusCode::CREATED
}

static COUNT: AtomicUsize = AtomicUsize::new(0);

fn needs() -> Needs {
    [
        ((Method::GET, "/downloads/{id}"), Role::Viewer),
        ((Method::PATCH, "/downloads/{id}"), Role::Member),
        ((Method::DELETE, "/downloads/{id}"), Role::Member),
        ((Method::POST, "/downloads"), Role::Member),
    ]
    .into_iter()
    .collect()
}

fn guarded(needs: Needs) -> Guarded {
    Guarded {
        routes: Routes {
            module: "library",
            router: OpenApiRouter::new()
                .routes(routes!(read, change, remove))
                .routes(routes!(add)),
        },
        needs,
    }
}

async fn router(needs: Needs) -> (tempfile::TempDir, Router) {
    let (dir, state) = state().await;
    let (router, _) = assemble_guarded(vec![guarded(needs)], state);
    (dir, router)
}

async fn call(router: &Router, who: Option<Actor>, method: &str, uri: &str) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(uri)
        .body(Body::empty())
        .expect("request");
    if let Some(who) = who {
        request.extensions_mut().insert(who);
    }
    let response = router.clone().oneshot(request).await.expect("response");
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[test]
fn test_may_lets_the_owner_change_ac1() {
    let member = actor("an", Role::Member);
    assert_eq!(may(&member, Role::Member, Some("an")), Ok(()));
}

#[test]
fn test_may_hides_the_download_of_another_user_ac2() {
    let problem = may(&actor("an", Role::Member), Role::Member, Some("binh")).unwrap_err();
    assert_eq!(
        (problem.status, &*problem.code),
        (StatusCode::NOT_FOUND, "download.missing")
    );
}

#[test]
fn test_may_refuses_a_role_that_is_too_low_ac3() {
    let problem = may(&actor("guest", Role::Viewer), Role::Member, None).unwrap_err();
    assert_eq!(
        (problem.status, &*problem.code),
        (StatusCode::FORBIDDEN, "access.denied")
    );
}

#[test]
fn test_may_checks_the_role_before_the_owner() {
    let problem = may(&actor("guest", Role::Viewer), Role::Member, Some("binh")).unwrap_err();
    assert_eq!(problem.status, StatusCode::FORBIDDEN);
}

#[test]
fn test_admin_may_reach_every_download_and_a_viewer_reads_own() {
    assert_eq!(
        may(&actor("root", Role::Admin), Role::Admin, Some("binh")),
        Ok(())
    );
    assert_eq!(
        may(&actor("an", Role::Viewer), Role::Viewer, Some("an")),
        Ok(())
    );
}

#[test]
fn test_roles_are_ordered() {
    assert!(Role::Viewer < Role::Member && Role::Member < Role::Admin);
}

#[test]
fn test_every_way_in_is_a_distinct_value() {
    let all = [
        Via::Web,
        Via::Extension,
        Via::Cli,
        Via::Api,
        Via::Mcp,
        Via::Schedule,
        Via::Satellite,
    ];
    for (i, a) in all.iter().enumerate() {
        for (j, b) in all.iter().enumerate() {
            assert_eq!(a == b, i == j);
        }
    }
    assert_eq!(format!("{:?}", Via::Web), "Web");
}

#[tokio::test]
async fn test_member_changes_own_download_ac1() {
    let (_dir, router) = router(needs()).await;
    let (status, _) = call(
        &router,
        Some(actor("an", Role::Member)),
        "PATCH",
        "/api/v1/downloads/dl_2",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn test_member_gets_404_for_a_foreign_download_ac2() {
    let (_dir, router) = router(needs()).await;
    for method in ["GET", "PATCH", "DELETE"] {
        let (status, body) = call(
            &router,
            Some(actor("an", Role::Member)),
            method,
            "/api/v1/downloads/dl_1",
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{method}");
        assert_eq!(body["code"], "download.missing");
    }
}

#[tokio::test]
async fn test_viewer_cannot_add_and_nothing_changes_ac3() {
    let (_dir, router) = router(needs()).await;
    let before = COUNT.load(Ordering::SeqCst);
    let (status, body) = call(
        &router,
        Some(actor("guest", Role::Viewer)),
        "POST",
        "/api/v1/downloads",
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["code"], "access.denied");
    assert_eq!(COUNT.load(Ordering::SeqCst), before);
    let (status, _) = call(
        &router,
        Some(actor("an", Role::Member)),
        "POST",
        "/api/v1/downloads",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(COUNT.load(Ordering::SeqCst), before + 1);
}

#[tokio::test]
async fn test_viewer_reads_but_cannot_change() {
    let (_dir, router) = router(needs()).await;
    let who = || Some(actor("binh", Role::Viewer));
    assert_eq!(
        call(&router, who(), "GET", "/api/v1/downloads/dl_1")
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        call(&router, who(), "DELETE", "/api/v1/downloads/dl_1")
            .await
            .0,
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn test_a_request_without_actor_is_the_local_admin() {
    let (_dir, router) = router(needs()).await;
    assert_eq!(
        call(&router, None, "DELETE", "/api/v1/downloads/dl_1")
            .await
            .0,
        StatusCode::OK
    );
}

#[tokio::test]
async fn test_head_needs_the_role_of_get() {
    let (_dir, router) = router(needs()).await;
    let (status, _) = call(
        &router,
        Some(actor("an", Role::Viewer)),
        "HEAD",
        "/api/v1/downloads/dl_2",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

#[test]
fn test_local_actor_is_admin_by_web() {
    let local = Actor::local();
    assert_eq!(
        (local.user.as_str(), local.role, local.via),
        ("local", Role::Admin, Via::Web)
    );
}

#[tokio::test]
#[should_panic(expected = "GET /downloads/{id} has no role")]
async fn test_route_without_a_role_is_refused_ac4() {
    let mut without = needs();
    without.remove(&(Method::GET, "/downloads/{id}"));
    let _ = router(without).await;
}

#[utoipa::path(get, path = "/demo", responses((status = 200)))]
async fn demo() -> StatusCode {
    StatusCode::OK
}

#[tokio::test]
#[should_panic(expected = "GET /demo has no role")]
async fn test_route_demo_without_needs_names_the_route_ac4() {
    let (_dir, state) = state().await;
    let routes = Routes {
        module: "demo",
        router: OpenApiRouter::new().routes(routes!(demo)),
    };
    let _ = assemble_guarded(
        vec![Guarded {
            routes,
            needs: Needs::new(),
        }],
        state,
    );
}
