//! The preview is the text that is sent, and an assistant that is off sends nothing.
use std::sync::{Arc, Mutex};

use super::support::{Loopback, Reply, Server, keys};
use async_trait::async_trait;
use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::sync::watch;
use tower::ServiceExt;
use xd_api_kit::{Actor, ApiState, Role, Via, assemble_guarded};
use xd_assist::providers::{AiError, OpenAiForm};
use xd_assist::{Assist, Brief, Drafts, KnownNames, ask, preview, routes, switched_on};
use xd_core::control::{
    ControlError, Desired, Downloads, Events, Failure, New, Page, Patch, Query, Snapshot, Stop,
};
use xd_core::files::Removal;

const LINK: &str = "https://files.example/secret/report.pdf?token=abc";
const FILE: &str = "report.pdf";

struct Log {
    text: String,
    known: KnownNames,
    seen: Mutex<Vec<(String, Option<String>)>>,
}

#[async_trait]
impl Drafts for Log {
    async fn draft(&self, purpose: &str, subject: Option<&str>) -> Brief {
        self.seen
            .lock()
            .expect("seen")
            .push((purpose.to_owned(), subject.map(str::to_owned)));
        Brief {
            text: self.text.clone(),
            known: self.known.clone(),
        }
    }
}

fn names() -> KnownNames {
    KnownNames {
        links: vec![LINK.to_owned()],
        files: vec![FILE.to_owned()],
        users: vec!["ada".to_owned()],
        folders: vec!["C:/Users/ada/Downloads".to_owned()],
    }
}

fn log_text() -> String {
    format!("failed {LINK} saved as C:/Users/ada/Downloads/{FILE} for ada")
}

fn matter() -> Arc<Log> {
    Arc::new(Log {
        text: log_text(),
        known: names(),
        seen: Mutex::new(Vec::new()),
    })
}

fn stop() -> (watch::Sender<bool>, Stop) {
    let (sender, receiver) = watch::channel(false);
    (sender, Stop(receiver))
}

fn form(server: &Server) -> OpenAiForm {
    OpenAiForm::new(
        server.address(),
        "llama3".to_owned(),
        None,
        Loopback::new(),
        keys("sk-test"),
    )
}

fn quiet(server: &Server) {
    assert!(server.seen.lock().expect("log").is_empty());
}

fn answer_body() -> String {
    json!({
        "choices": [{"message": {"content": "see LINK_1 and FILE_1"}}],
        "usage": {"prompt_tokens": 3, "completion_tokens": 4}
    })
    .to_string()
}

struct NoDownloads;

#[async_trait]
impl Downloads for NoDownloads {
    async fn add(&self, _: New) -> Result<String, ControlError> {
        Err(ControlError::NotFound)
    }
    async fn set(&self, _: &str, _: Desired, _: Option<u64>) -> Result<(), ControlError> {
        Err(ControlError::NotFound)
    }
    async fn hold(&self, _: &str, _: Failure) -> Result<(), ControlError> {
        Err(ControlError::NotFound)
    }
    async fn clear(&self, _: &str, _: &str) -> Result<(), ControlError> {
        Err(ControlError::NotFound)
    }
    async fn patch(&self, _: &str, _: Patch, _: Option<u64>) -> Result<(), ControlError> {
        Err(ControlError::NotFound)
    }
    async fn remove(
        &self,
        _: &str,
        _: Option<Removal>,
        _: Option<u64>,
    ) -> Result<(), ControlError> {
        Err(ControlError::NotFound)
    }
    async fn get(&self, _: &str) -> Option<Snapshot> {
        None
    }
    async fn list(&self, _: Query) -> Page {
        Page::default()
    }
}

async fn mounted(assist: Arc<Assist>) -> (TempDir, Router) {
    let dir = TempDir::new().expect("temp dir");
    let pool = xd_store_kit::open(&dir.path().join("engine.db"))
        .await
        .expect("open");
    let (sender, _) = tokio::sync::broadcast::channel(4);
    let state = ApiState {
        downloads: Arc::new(NoDownloads),
        pool,
        events: Events(sender),
    };
    let (router, _) = assemble_guarded(vec![routes(assist)], state);
    (dir, router)
}

fn member() -> Actor {
    Actor {
        user: "ada".to_owned(),
        role: Role::Member,
        via: Via::Web,
    }
}

fn viewer() -> Actor {
    Actor {
        user: "ada".to_owned(),
        role: Role::Viewer,
        via: Via::Web,
    }
}

async fn post(router: &Router, body: &Value, actor: Actor) -> (StatusCode, Value, String) {
    let mut request = Request::builder()
        .method("POST")
        .uri("/api/v1/ai-previews")
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .expect("request");
    request.extensions_mut().insert(actor);
    let response = router.clone().oneshot(request).await.expect("response");
    let status = response.status();
    let kind = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_owned();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        kind,
    )
}

fn on(server: &Server, drafts: Arc<Log>, provider: &str) -> Arc<Assist> {
    Arc::new(Assist::from_settings(
        &json!({"enabled": true, "provider": provider}),
        Arc::new(form(server)),
        drafts,
    ))
}

fn hides(text: &str) {
    assert!(!text.contains(LINK), "{text}");
    assert!(!text.contains(FILE), "{text}");
}

#[test]
fn the_assistant_is_off_unless_the_setting_is_true() {
    assert!(!switched_on(&json!({})));
    assert!(!switched_on(&json!({"enabled": false})));
    assert!(!switched_on(&json!({"enabled": "yes"})));
    assert!(!switched_on(&json!({"enabled": null})));
    assert!(switched_on(&json!({"enabled": true})));
}

#[tokio::test]
async fn a_missing_provider_name_is_empty_and_a_real_one_is_kept() {
    let server = Server::plain(Reply::Close).await;
    let drafts = matter();
    let missing = Assist::from_settings(
        &json!({"enabled": true}),
        Arc::new(form(&server)),
        drafts.clone(),
    );
    let named = Assist::from_settings(
        &json!({"enabled": true, "provider": 5}),
        Arc::new(form(&server)),
        drafts.clone(),
    );
    let ollama = on(&server, drafts, "ollama");
    let shown = preview(&missing, "explain", None).await.expect("a preview");
    assert_eq!(shown.provider, "");
    let shown = preview(&named, "explain", None).await.expect("a preview");
    assert_eq!(shown.provider, "");
    let shown = preview(&ollama, "explain", Some("dl_log"))
        .await
        .expect("a preview");
    assert_eq!(shown.provider, "ollama");
    quiet(&server);
}

#[tokio::test]
async fn ac1_the_preview_is_the_text_the_server_receives_and_neither_has_the_private_names() {
    let server = Server::plain(Reply::Json(200, answer_body())).await;
    let drafts = matter();
    let assist = on(&server, drafts.clone(), "ollama");
    let (_dir, router) = mounted(Arc::clone(&assist)).await;
    let (status, body, kind) = post(
        &router,
        &json!({"purpose": "explain", "subject": "dl_log"}),
        member(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(kind, "application/json");
    assert_eq!(body["provider"], "ollama");
    let shown = body["text"].as_str().expect("text").to_owned();
    hides(&shown);
    quiet(&server);

    let (_hold, end) = stop();
    let answer = ask(&assist, "explain", Some("dl_log"), end)
        .await
        .expect("an answer");
    let (head, sent) = server.only();
    let sent_text = sent["messages"][1]["content"].as_str().expect("content");
    assert_eq!(sent_text, shown);
    hides(sent_text);
    hides(&sent.to_string());
    assert!(head.starts_with("post /v1/chat/completions "));
    assert_eq!(sent["messages"][1]["role"], "user");
    assert!(
        !sent["messages"][0]["content"]
            .as_str()
            .expect("system")
            .contains(LINK)
    );
    assert_eq!(answer.text, format!("see {LINK} and {FILE}"));
    assert_eq!(answer.input_tokens, 3);
    assert_eq!(answer.output_tokens, 4);
    let seen = drafts.seen.lock().expect("seen");
    assert_eq!(
        seen.as_slice(),
        [
            ("explain".to_owned(), Some("dl_log".to_owned())),
            ("explain".to_owned(), Some("dl_log".to_owned())),
        ]
    );
}

#[tokio::test]
async fn a_preview_without_a_subject_uses_the_same_hidden_text() {
    let server = Server::plain(Reply::Json(200, answer_body())).await;
    let drafts = matter();
    let assist = on(&server, drafts.clone(), "openai");
    let (_dir, router) = mounted(Arc::clone(&assist)).await;
    let (status, body, _) = post(&router, &json!({"purpose": "rename"}), member()).await;
    assert_eq!(status, StatusCode::OK);
    let shown = preview(&assist, "rename", None).await.expect("preview");
    assert_eq!(body["text"], shown.text);
    assert_eq!(body["provider"], "openai");
    hides(shown.text.as_str());
    quiet(&server);
    assert_eq!(
        drafts.seen.lock().expect("seen").as_slice(),
        [("rename".to_owned(), None), ("rename".to_owned(), None),]
    );
}

#[tokio::test]
async fn ac2_an_off_assistant_sends_nothing_and_says_why() {
    let server = Server::plain(Reply::Json(200, answer_body())).await;
    let drafts = matter();
    let assist = Arc::new(Assist::off(Arc::new(form(&server)), drafts.clone()));
    let (_hold, end) = stop();
    assert_eq!(
        ask(&assist, "explain", Some("dl_log"), end).await,
        Err(AiError::Off)
    );
    let err = preview(&assist, "explain", Some("dl_log"))
        .await
        .expect_err("off");
    assert_eq!(err, AiError::Off);
    assert_eq!(err.code(), "assist.off");
    quiet(&server);
    assert!(drafts.seen.lock().expect("seen").is_empty());

    let (_dir, router) = mounted(assist).await;
    let (status, body, kind) = post(
        &router,
        &json!({"purpose": "explain", "subject": "dl_log"}),
        member(),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(kind, "application/problem+json");
    assert_eq!(body["type"], "about:blank");
    assert_eq!(body["status"], 409);
    assert_eq!(body["code"], "assist.off");
    assert_eq!(body["values"], json!({}));
    assert!(body["request_id"].as_str().expect("id").starts_with("req_"));
    quiet(&server);
    assert!(drafts.seen.lock().expect("seen").is_empty());
}

#[tokio::test]
async fn a_setting_that_is_not_true_is_the_same_refusal() {
    let server = Server::plain(Reply::Close).await;
    let drafts = matter();
    for settings in [
        json!({}),
        json!({"enabled": false}),
        json!({"enabled": null}),
    ] {
        let assist = Assist::from_settings(&settings, Arc::new(form(&server)), drafts.clone());
        let (_hold, end) = stop();
        assert_eq!(ask(&assist, "explain", None, end).await, Err(AiError::Off));
    }
    quiet(&server);
}

#[tokio::test]
async fn a_viewer_is_refused_and_a_damaged_body_names_the_field() {
    let server = Server::plain(Reply::Close).await;
    let assist = on(&server, matter(), "ollama");
    let (_dir, router) = mounted(assist).await;
    let (status, body, _) = post(&router, &json!({"purpose": "explain"}), viewer()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["code"], "access.denied");
    let (status, body, kind) = post(
        &router,
        &json!({"purpose": "explain", "extra": 1}),
        member(),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(kind, "application/problem+json");
    assert_eq!(body["code"], "setting.invalid");
    assert_eq!(body["values"], json!({"field": "purpose"}));
    let (status, body, _) = post(&router, &json!("nope"), member()).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["code"], "setting.invalid");
    quiet(&server);
}

#[tokio::test]
async fn a_provider_that_refuses_is_returned_after_the_hidden_text_was_sent() {
    let server = Server::plain(Reply::Json(500, "{}".to_owned())).await;
    let assist = on(&server, matter(), "ollama");
    let (_hold, end) = stop();
    let result = ask(&assist, "explain", None, end).await;
    assert_eq!(result, Err(AiError::Refused(500)));
    let sent = server.only().1["messages"][1]["content"]
        .as_str()
        .expect("content")
        .to_owned();
    hides(&sent);
}

#[tokio::test]
async fn a_null_subject_is_absent() {
    let server = Server::plain(Reply::Close).await;
    let drafts = matter();
    let assist = on(&server, drafts.clone(), "ollama");
    let (_dir, router) = mounted(assist).await;
    let (status, _, _) = post(
        &router,
        &json!({"purpose": "explain", "subject": null}),
        member(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        drafts.seen.lock().expect("seen").as_slice(),
        [("explain".to_owned(), None)]
    );
    quiet(&server);
}
