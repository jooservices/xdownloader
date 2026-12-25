//! The providers against a server that speaks the form of OpenAI and the form of Anthropic.
mod support;

#[path = "extra/preview.rs"]
mod preview;

use serde_json::{Value, json};
use std::{net::IpAddr, time::Duration};
use support::{Loopback, Reply, Server, keys};
use tokio::{sync::watch, time::Instant};
use xd_assist::providers::{AiError, AiProvider, AnthropicForm, OpenAiForm, Question};
use xd_core::control::Stop;

fn stop() -> (watch::Sender<bool>, Stop) {
    let (sender, receiver) = watch::channel(false);
    (sender, Stop(receiver))
}

fn question(schema: Option<Value>) -> Question {
    Question {
        purpose: "rename",
        system: "You name files.".to_owned(),
        text: "Name this.".to_owned(),
        schema,
    }
}

fn chat(content: &Value, usage: &Value) -> String {
    json!({"choices": [{"message": {"content": content}}], "usage": usage}).to_string()
}

fn usage(input: u64, output: u64) -> Value {
    json!({"prompt_tokens": input, "completion_tokens": output})
}

fn ok(body: String) -> Reply {
    Reply::Json(200, body)
}

fn local(server: &Server, key_ref: Option<&str>) -> OpenAiForm {
    OpenAiForm::new(
        server.address(),
        "llama3".to_owned(),
        key_ref.map(str::to_owned),
        Loopback::new(),
        keys("sk-test"),
    )
}

async fn ask(provider: &dyn AiProvider) -> Result<xd_assist::providers::Answer, AiError> {
    let (_sender, stop) = stop();
    provider.ask(&question(None), stop).await
}

#[tokio::test]
async fn ac2_the_answer_and_the_tokens_are_those_of_the_server() {
    let server = Server::plain(ok(chat(&json!("report.pdf"), &usage(12, 34)))).await;
    let answer = ask(&local(&server, None)).await.expect("an answer");
    assert_eq!(answer.text, "report.pdf");
    assert_eq!(answer.input_tokens, 12);
    assert_eq!(answer.output_tokens, 34);
    let (head, body) = server.only();
    assert!(head.starts_with("post /v1/chat/completions http/1.1"));
    assert!(!head.contains("authorization"));
    assert_eq!(body["model"], "llama3");
    assert_eq!(body["messages"][0]["role"], "system");
    assert_eq!(body["messages"][0]["content"], "You name files.");
    assert_eq!(body["messages"][1]["role"], "user");
    assert_eq!(body["messages"][1]["content"], "Name this.");
    assert!(body.get("response_format").is_none());
}

#[tokio::test]
async fn a_key_is_opened_and_sent_as_bearer() {
    let server = Server::plain(ok(chat(&json!("a"), &usage(1, 1)))).await;
    ask(&local(&server, Some("key"))).await.expect("an answer");
    assert!(server.only().0.contains("authorization: bearer sk-test"));
}

#[tokio::test]
async fn an_address_with_a_slash_at_the_end_works() {
    let server = Server::plain(ok(chat(&json!("a"), &usage(1, 1)))).await;
    let provider = OpenAiForm::new(
        format!("{}/", server.address()),
        "m".to_owned(),
        None,
        Loopback::new(),
        keys("x"),
    );
    ask(&provider).await.expect("an answer");
    assert!(server.only().0.starts_with("post /v1/chat/completions "));
}

#[tokio::test]
async fn a_schema_asks_for_json_in_that_form() {
    let server = Server::plain(ok(chat(&json!("{}"), &usage(1, 1)))).await;
    let schema = json!({"type": "object"});
    let (_sender, stop) = stop();
    local(&server, None)
        .ask(&question(Some(schema.clone())), stop)
        .await
        .expect("an answer");
    let format = &server.only().1["response_format"];
    assert_eq!(format["type"], "json_schema");
    assert_eq!(format["json_schema"]["name"], "rename");
    assert_eq!(format["json_schema"]["schema"], schema);
}

#[tokio::test]
async fn a_missing_key_is_refused_before_anything_is_sent() {
    let server = Server::plain(ok(chat(&json!("a"), &usage(1, 1)))).await;
    let result = ask(&local(&server, Some("other"))).await;
    assert_eq!(result, Err(AiError::Refused(401)));
    assert!(server.seen.lock().expect("log").is_empty());
}

#[tokio::test]
async fn a_key_that_is_no_header_value_is_refused() {
    let server = Server::plain(ok(chat(&json!("a"), &usage(1, 1)))).await;
    let provider = OpenAiForm::new(
        server.address(),
        "m".to_owned(),
        Some("key".to_owned()),
        Loopback::new(),
        keys("bad\nkey"),
    );
    assert_eq!(ask(&provider).await, Err(AiError::Refused(401)));
}

#[tokio::test]
async fn statuses_become_codes() {
    let cases = [
        (429, AiError::Limit),
        (401, AiError::Refused(401)),
        (500, AiError::Refused(500)),
    ];
    for (status, expected) in cases {
        let server = Server::plain(Reply::Json(status, "{}".to_owned())).await;
        assert_eq!(ask(&local(&server, None)).await, Err(expected));
    }
}

#[tokio::test]
async fn answers_that_are_no_answer_are_bad() {
    let bodies = [
        "not json".to_owned(),
        "{}".to_owned(),
        chat(&json!(5), &usage(1, 1)),
        chat(&json!("a"), &json!({"completion_tokens": 1})),
        chat(&json!("a"), &json!({"prompt_tokens": 1})),
        chat(&json!("a"), &usage(u64::from(u32::MAX) + 1, 1)),
        chat(&json!("a"), &usage(1, u64::MAX)),
    ];
    for body in bodies {
        let server = Server::plain(ok(body)).await;
        assert_eq!(ask(&local(&server, None)).await, Err(AiError::BadAnswer));
    }
}

#[tokio::test]
async fn nobody_listening_is_unreachable() {
    let server = Server::plain(Reply::Close).await;
    let provider = local(&server, None);
    drop(server);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(ask(&provider).await, Err(AiError::Unreachable));
}

#[tokio::test]
async fn a_connection_that_breaks_is_unreachable() {
    for reply in [Reply::Close, Reply::Cut] {
        let server = Server::plain(reply).await;
        assert_eq!(ask(&local(&server, None)).await, Err(AiError::Unreachable));
    }
}

#[tokio::test]
async fn a_bad_address_is_unreachable() {
    let provider = OpenAiForm::new(
        "no address".to_owned(),
        "m".to_owned(),
        None,
        Loopback::new(),
        keys("x"),
    );
    assert_eq!(ask(&provider).await, Err(AiError::Unreachable));
}

#[tokio::test(start_paused = true)]
async fn ac1_no_answer_ends_after_sixty_seconds_and_other_work_goes_on() {
    let server = Server::plain(Reply::Silent).await;
    let provider = local(&server, None);
    let started = Instant::now();
    let other = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(1)).await;
        started.elapsed()
    });
    let result = ask(&provider).await;
    assert_eq!(result, Err(AiError::Unreachable));
    assert_eq!(started.elapsed(), Duration::from_secs(60));
    assert_eq!(other.await.expect("other work"), Duration::from_secs(1));
}

#[tokio::test(start_paused = true)]
async fn a_stop_ends_the_question_at_once() {
    let server = Server::plain(Reply::Silent).await;
    let provider = local(&server, None);
    let (sender, stop) = stop();
    let started = Instant::now();
    let asking = tokio::spawn(async move { provider.ask(&question(None), stop).await });
    tokio::time::sleep(Duration::from_secs(2)).await;
    sender.send(true).expect("a receiver");
    assert_eq!(asking.await.expect("task"), Err(AiError::Unreachable));
    assert_eq!(started.elapsed(), Duration::from_secs(2));
}

#[tokio::test]
async fn a_name_is_looked_up_through_the_lane() {
    let server = Server::plain(ok(chat(&json!("a"), &usage(1, 1)))).await;
    let address = format!("http://localhost:{}/v1", server.port);
    let lane = Loopback::resolving(IpAddr::from([127, 0, 0, 1]));
    let provider = OpenAiForm::new(address, "m".to_owned(), None, lane, keys("x"));
    ask(&provider).await.expect("an answer");
}

#[tokio::test]
async fn an_address_in_brackets_is_tried_without_them() {
    let provider = OpenAiForm::new(
        "http://[::1]:9/v1".to_owned(),
        "m".to_owned(),
        None,
        Loopback::new(),
        keys("x"),
    );
    assert_eq!(ask(&provider).await, Err(AiError::Unreachable));
}

#[tokio::test]
async fn a_secure_server_works_when_its_certificate_is_trusted() {
    let server = Server::tls(ok(chat(&json!("safe"), &usage(2, 3)))).await;
    let provider = OpenAiForm::new(
        server.secure_address(),
        "m".to_owned(),
        None,
        Loopback::new(),
        keys("x"),
    )
    .trusting(server.certificate.as_deref().expect("certificate"))
    .expect("a certificate");
    assert_eq!(ask(&provider).await.expect("an answer").text, "safe");
}

#[tokio::test]
async fn a_secure_server_is_unreachable_when_nobody_trusts_it() {
    let server = Server::tls(ok(chat(&json!("safe"), &usage(2, 3)))).await;
    let provider = OpenAiForm::new(
        server.secure_address(),
        "m".to_owned(),
        None,
        Loopback::new(),
        keys("x"),
    );
    assert_eq!(ask(&provider).await, Err(AiError::Unreachable));
}

#[tokio::test]
async fn a_name_that_cannot_be_checked_is_unreachable() {
    let provider = OpenAiForm::new(
        "https://a..b:9/v1".to_owned(),
        "m".to_owned(),
        None,
        Loopback::resolving(IpAddr::from([127, 0, 0, 1])),
        keys("x"),
    );
    assert_eq!(ask(&provider).await, Err(AiError::Unreachable));
}

#[tokio::test]
async fn a_certificate_that_is_none_is_refused() {
    let server = Server::plain(Reply::Close).await;
    let result = local(&server, None).trusting(b"not a certificate");
    assert!(matches!(result, Err(AiError::BadAnswer)));
    let result = AnthropicForm::new("m".to_owned(), "key".to_owned(), Loopback::new(), keys("x"))
        .trusting(b"not a certificate");
    assert!(matches!(result, Err(AiError::BadAnswer)));
}

#[tokio::test]
async fn embeddings_come_back_in_order() {
    let body = json!({"data": [{"embedding": [0.5, 1.0]}, {"embedding": [2.0]}]}).to_string();
    let server = Server::plain(ok(body)).await;
    let (_sender, stop) = stop();
    let texts = vec!["a".to_owned(), "b".to_owned()];
    let vectors = local(&server, Some("key"))
        .embed(&texts, stop)
        .await
        .expect("vectors");
    assert_eq!(vectors, vec![vec![0.5, 1.0], vec![2.0]]);
    let (head, body) = server.only();
    assert!(head.starts_with("post /v1/embeddings "));
    assert!(head.contains("authorization: bearer sk-test"));
    assert_eq!(body["input"], json!(["a", "b"]));
    assert_eq!(body["model"], "llama3");
}

#[tokio::test]
async fn no_texts_need_no_request() {
    let server = Server::plain(Reply::Close).await;
    let (_sender, stop) = stop();
    let vectors = local(&server, None).embed(&[], stop).await;
    assert_eq!(vectors, Ok(Vec::new()));
    assert!(server.seen.lock().expect("log").is_empty());
}

#[tokio::test]
async fn embeddings_that_do_not_fit_are_bad() {
    let bodies = [
        json!({}),
        json!({"data": [{"embedding": [1.0]}]}),
        json!({"data": [{}, {}]}),
        json!({"data": [{"embedding": 1}, {"embedding": [1.0]}]}),
        json!({"data": [{"embedding": ["x"]}, {"embedding": [1.0]}]}),
    ];
    for body in bodies {
        let server = Server::plain(ok(body.to_string())).await;
        let (_sender, stop) = stop();
        let texts = vec!["a".to_owned(), "b".to_owned()];
        let result = local(&server, None).embed(&texts, stop).await;
        assert_eq!(result, Err(AiError::BadAnswer));
    }
}

fn anthropic(server: &Server) -> AnthropicForm {
    AnthropicForm::new(
        "claude-test".to_owned(),
        "key".to_owned(),
        Loopback::new(),
        keys("sk-ant"),
    )
    .with_address(format!("http://127.0.0.1:{}", server.port))
}

fn message(blocks: &Value) -> String {
    json!({"content": blocks, "usage": {"input_tokens": 7, "output_tokens": 9}}).to_string()
}

#[tokio::test]
async fn anthropic_answers_with_text_and_tokens() {
    let blocks = json!([{"type": "thinking"}, {"type": "text", "text": "hello"}]);
    let server = Server::plain(ok(message(&blocks))).await;
    let answer = ask(&anthropic(&server)).await.expect("an answer");
    assert_eq!(answer.text, "hello");
    assert_eq!(answer.input_tokens, 7);
    assert_eq!(answer.output_tokens, 9);
    let (head, body) = server.only();
    assert!(head.starts_with("post /v1/messages http/1.1"));
    assert!(head.contains("x-api-key: sk-ant"));
    assert!(head.contains("anthropic-version: 2023-06-01"));
    assert_eq!(body["model"], "claude-test");
    assert_eq!(body["system"], "You name files.");
    assert_eq!(body["messages"][0]["role"], "user");
    assert_eq!(body["messages"][0]["content"], "Name this.");
    assert!(body["max_tokens"].as_u64().expect("a limit") > 0);
}

#[tokio::test]
async fn anthropic_gets_the_schema_in_the_system_text() {
    let server = Server::plain(ok(message(&json!([{"type": "text", "text": "{}"}])))).await;
    let (_sender, stop) = stop();
    anthropic(&server)
        .ask(&question(Some(json!({"type": "object"}))), stop)
        .await
        .expect("an answer");
    let system = server.only().1["system"].as_str().expect("text").to_owned();
    assert!(system.starts_with("You name files."));
    assert!(system.contains(r#"{"type":"object"}"#));
}

#[tokio::test]
async fn anthropic_refuses_what_it_cannot_read_and_what_the_server_refuses() {
    let bodies = [
        (200, message(&json!([{"type": "thinking"}]))),
        (200, message(&json!([{"type": "text"}]))),
        (
            200,
            json!({"content": [{"type": "text", "text": "a"}]}).to_string(),
        ),
        (529, "{}".to_owned()),
    ];
    let expected = [
        AiError::BadAnswer,
        AiError::BadAnswer,
        AiError::BadAnswer,
        AiError::Refused(529),
    ];
    for ((status, body), expected) in bodies.into_iter().zip(expected) {
        let server = Server::plain(Reply::Json(status, body)).await;
        assert_eq!(ask(&anthropic(&server)).await, Err(expected));
    }
}

#[tokio::test]
async fn anthropic_has_no_embeddings() {
    let server = Server::plain(Reply::Close).await;
    let (_sender, stop) = stop();
    let result = anthropic(&server).embed(&["a".to_owned()], stop).await;
    assert_eq!(result, Err(AiError::Refused(501)));
}

#[tokio::test]
async fn anthropic_missing_key_is_refused() {
    let server = Server::plain(Reply::Close).await;
    let provider = AnthropicForm::new(
        "m".to_owned(),
        "other".to_owned(),
        Loopback::new(),
        keys("x"),
    )
    .with_address(format!("http://127.0.0.1:{}", server.port));
    assert_eq!(ask(&provider).await, Err(AiError::Refused(401)));
}

#[tokio::test]
async fn the_default_address_of_anthropic_is_not_a_private_one() {
    let lane = Loopback::resolving(IpAddr::from([127, 0, 0, 1]));
    let provider = AnthropicForm::new("m".to_owned(), "key".to_owned(), lane, keys("x"));
    assert_eq!(ask(&provider).await, Err(AiError::Unreachable));
}

#[test]
fn every_error_has_its_code() {
    let codes = [
        (AiError::Off, "assist.off"),
        (AiError::Unreachable, "assist.unreachable"),
        (AiError::Refused(401), "assist.refused"),
        (AiError::Limit, "assist.limit"),
        (AiError::BadAnswer, "assist.bad_answer"),
        (AiError::NoSpeech, "assist.no_speech"),
    ];
    for (error, code) in codes {
        assert_eq!(error.code(), code);
    }
}

#[tokio::test]
async fn anthropic_works_through_a_gateway_with_its_own_certificate() {
    let blocks = json!([{"type": "text", "text": "safe"}]);
    let server = Server::tls(ok(message(&blocks))).await;
    let provider = AnthropicForm::new("m".to_owned(), "key".to_owned(), Loopback::new(), keys("k"))
        .with_address(format!("https://localhost:{}/", server.port))
        .trusting(server.certificate.as_deref().expect("certificate"))
        .expect("a certificate");
    assert_eq!(ask(&provider).await.expect("an answer").text, "safe");
}
