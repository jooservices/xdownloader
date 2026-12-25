//! `POST /link-checks`: the answers, the errors and the match with the approved API file.
mod common;

use std::path::Path;
use std::sync::Arc;

use axum::Extension;
use axum::body::Bytes;
use axum::http::{Method, StatusCode};
use common::{TcpLane, WireSource};
use serde_json::{Value, json};
use xd_api_kit::{Problem, Role, compare, document};
use xd_feature_capture::app::alive::Checker;
use xd_feature_capture::http::link_checks::{LinkCheck, post, routes};
use xd_test_kit::FakeServer;

fn checker() -> Arc<Checker> {
    Arc::new(Checker::new(
        vec![Arc::new(WireSource::new())],
        Arc::new(TcpLane::default()),
    ))
}

async fn send(body: Value) -> Result<Vec<LinkCheck>, Problem> {
    let bytes = Bytes::from(body.to_string());
    post(Extension(checker()), bytes).await.map(|json| json.0)
}

async fn refused(body: Value) -> Problem {
    send(body).await.expect_err("refused")
}

#[tokio::test]
async fn the_answers_come_in_the_order_of_the_links() {
    let server = FakeServer::start(3).await;
    server.file("/here", 77);
    let here = format!("{}/here", server.url);
    let gone = format!("{}/gone", server.url);
    let answers = send(json!({ "links": [gone, here, gone] })).await.unwrap();
    let wanted = |link: &str, alive, size, code: Option<&str>| LinkCheck {
        link: link.into(),
        alive,
        size,
        code: code.map(String::from),
    };
    assert_eq!(
        answers,
        [
            wanted(&gone, Some(false), None, Some("source.missing")),
            wanted(&here, Some(true), Some(77), None),
            wanted(&gone, Some(false), None, Some("source.missing")),
        ]
    );
}

#[tokio::test]
async fn a_link_that_no_source_can_ask_is_not_known() {
    let checker = Arc::new(Checker::new(vec![], Arc::new(TcpLane::default())));
    let body = Bytes::from(json!({ "links": ["ftp://a.test/x"] }).to_string());
    let answers = post(Extension(checker), body).await.unwrap().0;
    assert_eq!(answers[0].alive, None);
    assert_eq!((answers[0].size, answers[0].code.clone()), (None, None));
}

#[tokio::test]
async fn no_links_give_an_empty_list() {
    assert!(send(json!({ "links": [] })).await.unwrap().is_empty());
}

#[tokio::test]
async fn a_link_that_is_not_an_address_is_refused_with_its_place() {
    for bad in [
        "",
        "no scheme",
        "://host",
        "1http://a.test",
        "http://",
        "http:///x",
        "http://a b",
        "ht_tp://a.test",
    ] {
        let problem = refused(json!({ "links": ["https://a.test/ok", bad] })).await;
        assert_eq!(problem.status, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
        assert_eq!(&*problem.code, "link.invalid", "{bad}");
        assert_eq!(problem.values["index"], "1", "{bad}");
    }
}

#[tokio::test]
async fn more_than_200_links_are_refused() {
    let links: Vec<String> = (0..201).map(|n| format!("https://a.test/{n}")).collect();
    let problem = refused(json!({ "links": links })).await;
    assert_eq!(&*problem.code, "link.invalid");
    assert_eq!(problem.values["most"], "200");
}

#[tokio::test]
async fn a_body_that_is_not_the_input_is_refused() {
    for body in [
        json!({}),
        json!({ "links": "x" }),
        json!({ "links": [], "more": 1 }),
    ] {
        assert_eq!(&*refused(body).await.code, "link.invalid");
    }
    let broken = post(Extension(checker()), Bytes::from("{")).await.err();
    assert_eq!(
        broken.map(|p| p.status),
        Some(StatusCode::UNPROCESSABLE_ENTITY)
    );
}

#[test]
fn a_member_may_ask_and_nothing_else_is_asked() {
    let guarded = routes(checker());
    let needs: Vec<_> = guarded.needs.iter().collect();
    assert_eq!(needs, [(&(Method::POST, "/link-checks"), &Role::Member)]);
    assert_eq!(guarded.routes.module, "capture");
}

#[test]
fn the_code_matches_the_approved_api_file() {
    let code = serde_json::to_value(document(vec![routes(checker()).routes])).unwrap();
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../api/openapi.yaml");
    let approved: Value = serde_yaml_ng::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
    assert_eq!(compare(&code, &approved), Vec::<String>::new());
}
