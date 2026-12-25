//! Tags, notes and the source page of a download, and the routes of `/tags`.

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;
use xd_api_kit::{Actor, ApiState, Role, Via, assemble};
use xd_core::control::Events;
use xd_feature_library::{Text, TextChange, clean_tag, prepare, save_text, tags_routes, text_of};
use xd_store_kit::Pool;

mod common;
use common::Fake;

struct Api {
    _dir: TempDir,
    pool: Pool,
    router: Router,
}

async fn api() -> Api {
    let dir = TempDir::new().unwrap();
    let pool = xd_store_kit::open(&dir.path().join("xd.db")).await.unwrap();
    prepare(&pool).await.unwrap();
    let state = ApiState {
        downloads: Arc::new(Fake::default()),
        pool: pool.clone(),
        events: Events(tokio::sync::broadcast::channel(4).0),
    };
    let (router, _) = assemble(vec![tags_routes()], state);
    Api {
        _dir: dir,
        pool,
        router,
    }
}

fn asked(role: Role, method: Method, uri: &str) -> Request<Body> {
    let actor = Actor {
        user: "tester".to_owned(),
        role,
        via: Via::Web,
    };
    let mut request = Request::new(Body::empty());
    *request.method_mut() = method;
    *request.uri_mut() = format!("/api/v1{uri}").parse().unwrap();
    request.extensions_mut().insert(actor);
    request
}

async fn call(api: &Api, role: Role, method: Method, uri: &str) -> (StatusCode, Value) {
    let answer = api
        .router
        .clone()
        .oneshot(asked(role, method, uri))
        .await
        .unwrap();
    let status = answer.status();
    let text = answer.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&text).unwrap_or(Value::Null))
}

fn tags(list: &[&str]) -> TextChange {
    TextChange {
        tags: Some(list.iter().map(|t| (*t).to_owned()).collect()),
        ..TextChange::default()
    }
}

async fn problem_of(api: &Api, id: &str, change: TextChange) -> (StatusCode, String) {
    let problem = save_text(&api.pool, id, change).await.unwrap_err();
    (problem.status, problem.code.to_string())
}

#[tokio::test]
async fn a_removed_tag_leaves_the_files_ac1() {
    let api = api().await;
    for id in ["d1", "d2", "d3"] {
        let change = TextChange {
            tags: Some(vec!["Linux".to_owned(), "iso".to_owned()]),
            note: Some(format!("note {id}")),
            page_url: Some(format!("https://example.org/{id}")),
        };
        save_text(&api.pool, id, change).await.unwrap();
    }
    let (status, _) = call(&api, Role::Admin, Method::DELETE, "/tags/Linux").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    for id in ["d1", "d2", "d3"] {
        let text = text_of(&api.pool, id).await.unwrap();
        assert_eq!(
            text,
            Text {
                tags: vec!["iso".to_owned()],
                note: format!("note {id}"),
                page_url: Some(format!("https://example.org/{id}")),
            }
        );
    }
    let (_, list) = call(&api, Role::Viewer, Method::GET, "/tags").await;
    assert_eq!(list, json!([{"name": "iso", "count": 3}]));
}

#[tokio::test]
async fn a_tag_of_only_spaces_is_refused_ac2() {
    let api = api().await;
    save_text(&api.pool, "d1", tags(&["keep"])).await.unwrap();
    for list in [
        vec!["  "],
        vec!["ok", " \t "],
        vec![""],
        vec!["ok", &"x".repeat(41)],
    ] {
        assert_eq!(
            problem_of(&api, "d1", tags(&list)).await,
            (StatusCode::UNPROCESSABLE_ENTITY, "tag.empty".to_owned()),
            "{list:?}"
        );
    }
    let kept = text_of(&api.pool, "d1").await.unwrap();
    assert_eq!(kept.tags, vec!["keep".to_owned()]);
}

#[tokio::test]
async fn a_tag_has_one_to_forty_characters() {
    assert_eq!(clean_tag(&"x".repeat(40)), Some("x".repeat(40)));
    assert_eq!(clean_tag(&"x".repeat(41)), None);
    assert_eq!(clean_tag(&"é".repeat(40)), Some("é".repeat(40)));
    assert_eq!(clean_tag("  Linux \n"), Some("Linux".to_owned()));
    assert_eq!(clean_tag(" "), None);
    assert_eq!(clean_tag(""), None);
}

#[tokio::test]
async fn a_tag_is_kept_in_the_form_nfc() {
    let api = api().await;
    let decomposed = "Tie\u{302}\u{301}ng"; // e + circumflex + acute
    let composed = "Ti\u{1ebf}ng";
    assert_eq!(clean_tag(decomposed), Some(composed.to_owned()));
    save_text(&api.pool, "d1", tags(&[decomposed, composed]))
        .await
        .unwrap();
    assert_eq!(
        text_of(&api.pool, "d1").await.unwrap().tags,
        vec![composed.to_owned()]
    );
    let uri = format!("/tags/{}", "Tie%CC%82%CC%81ng");
    let (status, _) = call(&api, Role::Admin, Method::DELETE, &uri).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn the_counts_are_the_downloads_of_each_tag() {
    let api = api().await;
    save_text(&api.pool, "d1", tags(&["b", "a", "a"]))
        .await
        .unwrap();
    save_text(&api.pool, "d2", tags(&["b"])).await.unwrap();
    let (status, list) = call(&api, Role::Viewer, Method::GET, "/tags").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        list,
        json!([{"name": "a", "count": 1}, {"name": "b", "count": 2}])
    );
}

#[tokio::test]
async fn a_tag_that_is_not_there_is_missing() {
    let api = api().await;
    save_text(&api.pool, "d1", tags(&["a"])).await.unwrap();
    for name in ["none", "%20%20", "linux"] {
        let (status, problem) =
            call(&api, Role::Admin, Method::DELETE, &format!("/tags/{name}")).await;
        assert_eq!(
            (status, problem["code"].clone()),
            (StatusCode::NOT_FOUND, json!("tag.missing")),
            "{name}"
        );
    }
}

#[tokio::test]
async fn only_an_admin_removes_a_tag() {
    let api = api().await;
    save_text(&api.pool, "d1", tags(&["a"])).await.unwrap();
    let (status, problem) = call(&api, Role::Member, Method::DELETE, "/tags/a").await;
    assert_eq!(
        (status, problem["code"].clone()),
        (StatusCode::FORBIDDEN, json!("access.denied"))
    );
    assert_eq!(text_of(&api.pool, "d1").await.unwrap().tags, ["a"]);
}

#[tokio::test]
async fn a_patch_changes_only_the_fields_it_sends() {
    let api = api().await;
    assert_eq!(text_of(&api.pool, "d1").await.unwrap(), Text::default());
    let note = TextChange {
        note: Some("hello".to_owned()),
        ..TextChange::default()
    };
    save_text(&api.pool, "d1", note).await.unwrap();
    save_text(&api.pool, "d1", tags(&["a"])).await.unwrap();
    let page = TextChange {
        page_url: Some(" https://example.org/p ".to_owned()),
        ..TextChange::default()
    };
    save_text(&api.pool, "d1", page).await.unwrap();
    let text = text_of(&api.pool, "d1").await.unwrap();
    assert_eq!(
        text,
        Text {
            tags: vec!["a".to_owned()],
            note: "hello".to_owned(),
            page_url: Some("https://example.org/p".to_owned()),
        }
    );
    save_text(&api.pool, "d1", tags(&[])).await.unwrap();
    let clear = TextChange {
        page_url: Some(String::new()),
        note: Some(String::new()),
        ..TextChange::default()
    };
    save_text(&api.pool, "d1", clear).await.unwrap();
    assert_eq!(text_of(&api.pool, "d1").await.unwrap(), Text::default());
    save_text(&api.pool, "d1", TextChange::default())
        .await
        .unwrap();
}

async fn break_table(api: &Api, sql: &'static str) {
    api.pool
        .write(move |tx| {
            tx.execute_batch(sql)?;
            Ok(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn a_failing_database_is_an_error() {
    let api = api().await;
    break_table(&api, "DROP TABLE library_tag").await;
    let (status, problem) = call(&api, Role::Admin, Method::DELETE, "/tags/a").await;
    assert_eq!(
        (status, problem["code"].clone()),
        (StatusCode::INTERNAL_SERVER_ERROR, json!("store.failed"))
    );
    let (status, _) = call(&api, Role::Viewer, Method::GET, "/tags").await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(text_of(&api.pool, "d1").await.is_err());
    let (status, _) = problem_of(&api, "d1", tags(&["a"])).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
}
