//! Telegram and Slack.
use crate::support::{Local, Say, Vault, Web, certificate};
use std::sync::Arc;
use xd_core::control::SecretError;
use xd_platform_notify::{Link, Notice, Notifier, NotifyError, Secure, Slack, Telegram};

const MARK: &str = "MARK-123:SECRET";

pub fn finished() -> Notice {
    Notice {
        title: "movie.mkv".into(),
        body: "đã xong".into(),
        download: Some("dl_1".into()),
    }
}

fn plain(web: &Web) -> Link {
    Link::new("127.0.0.1", web.address.port(), Secure::Plain)
}

pub fn telegram_at(web: &Web) -> Telegram {
    telegram(web, MARK)
}

fn telegram(web: &Web, token: &str) -> Telegram {
    let vault = Vault::with(&[("telegram", token)]);
    Telegram::new("telegram", "-100", vault, Local::to(web.address)).at(plain(web))
}

fn blocked(detail: &str) -> NotifyError {
    NotifyError::Blocked {
        detail: Some(detail.to_owned()),
    }
}

fn unavailable(detail: &str) -> NotifyError {
    NotifyError::Unavailable {
        detail: Some(detail.to_owned()),
    }
}

#[tokio::test]
async fn a_finished_file_arrives_once_with_its_name_and_result() {
    let web = Web::start(Say::Reply(200, r#"{"ok":true}"#.into()), None).await;
    telegram(&web, MARK).send(&finished()).await.unwrap();
    let got = web.got.lock().unwrap().clone();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].path, format!("/bot{MARK}/sendMessage"));
    assert_eq!(got[0].host, "127.0.0.1");
    let body: serde_json::Value = serde_json::from_str(&got[0].body).unwrap();
    assert_eq!(body["chat_id"], "-100");
    let text = body["text"].as_str().unwrap();
    assert!(
        text.contains("movie.mkv") && text.contains("đã xong"),
        "{text}"
    );
}

#[tokio::test]
async fn a_wrong_token_shows_the_answer_of_the_service_and_not_the_token() {
    let said = format!(r#"{{"ok":false,"error_code":401,"description":"Unauthorized {MARK}"}}"#);
    let web = Web::start(Say::Reply(401, said), None).await;
    let error = telegram(&web, MARK).send(&finished()).await.unwrap_err();
    assert_eq!(error, blocked("Unauthorized …"));
    assert_eq!(error.code(), "notify.blocked");
    assert!(!format!("{error:?}").contains(MARK));
}

#[tokio::test]
async fn an_answer_without_a_description_is_shown_by_its_status() {
    let web = Web::start(Say::Reply(502, "<html>".into()), None).await;
    let error = telegram(&web, MARK).send(&finished()).await.unwrap_err();
    assert_eq!(error, unavailable("http.502"));
    let web = Web::start(Say::Reply(400, r#"{"ok":false}"#.into()), None).await;
    let error = telegram(&web, MARK).send(&finished()).await.unwrap_err();
    assert_eq!(error, blocked("http.400"));
}

#[tokio::test]
async fn a_token_that_is_not_in_the_store_blocks_before_anything_is_sent() {
    let web = Web::start(Say::Reply(200, "{}".into()), None).await;
    let vault = Arc::new(Vault(
        [
            ("locked".to_owned(), Err(SecretError::Locked)),
            ("denied".to_owned(), Err(SecretError::Denied)),
        ]
        .into(),
    ));
    for (name, code) in [
        ("locked", "secrets.locked"),
        ("denied", "secrets.denied"),
        ("none", "secrets.missing"),
    ] {
        let channel = Telegram::new(name, "1", vault.clone(), Local::to(web.address));
        assert_eq!(channel.send(&finished()).await, Err(blocked(code)));
    }
    assert!(web.got.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_token_that_cannot_be_an_address_is_refused() {
    let web = Web::start(Say::Reply(200, "{}".into()), None).await;
    let error = telegram(&web, "has space").send(&finished()).await;
    assert_eq!(error, Err(blocked("notify.address")));
}

#[tokio::test]
async fn telegram_over_tls_reaches_the_real_name_by_default() {
    let (der, acceptor) = certificate();
    let web = Web::start(Say::Reply(200, "{}".into()), Some(acceptor)).await;
    let link = Link::new("localhost", web.address.port(), Secure::Tls).trusting(&der);
    telegram(&web, MARK)
        .at(link)
        .send(&finished())
        .await
        .unwrap();
    assert_eq!(web.first().host, "localhost");
    // Without the extra certificate the system does not know this server.
    let vault = Vault::with(&[("t", MARK)]);
    let channel = Telegram::new("t", "1", vault, Local::to(web.address));
    assert_eq!(
        channel.send(&finished()).await,
        Err(unavailable("tls.failed"))
    );
}

fn slack(web: &Web, hook: &str) -> Slack {
    let vault = Vault::with(&[("hook", hook)]);
    Slack::new("hook", vault, Local::to(web.address))
}

#[tokio::test]
async fn slack_posts_to_the_path_of_the_webhook() {
    let web = Web::start(Say::Reply(200, "ok".into()), None).await;
    let hook = format!(
        "http://127.0.0.1:{}/services/T0/B0/MARKXYZ",
        web.address.port()
    );
    slack(&web, &hook).send(&finished()).await.unwrap();
    let got = web.first();
    assert_eq!(got.path, "/services/T0/B0/MARKXYZ");
    assert_eq!(got.host, format!("127.0.0.1:{}", web.address.port()));
    assert!(got.body.contains("movie.mkv") && got.body.contains("đã xong"));
}

#[tokio::test]
async fn slack_shows_its_word_and_hides_the_webhook() {
    let web = Web::start(
        Say::Reply(403, "invalid_token services/T0/B0/MARKXYZ".into()),
        None,
    )
    .await;
    let hook = format!(
        "http://127.0.0.1:{}/services/T0/B0/MARKXYZ",
        web.address.port()
    );
    let error = slack(&web, &hook).send(&finished()).await.unwrap_err();
    assert_eq!(error, blocked("invalid_token …"));
    let web = Web::start(Say::Reply(404, " ".into()), None).await;
    let hook = format!("http://127.0.0.1:{}/x", web.address.port());
    assert_eq!(
        slack(&web, &hook).send(&finished()).await,
        Err(blocked("http.404"))
    );
}

#[tokio::test]
async fn slack_over_tls_trusts_the_given_certificate_only() {
    let (der, acceptor) = certificate();
    let web = Web::start(Say::Reply(200, "ok".into()), Some(acceptor)).await;
    let hook = format!("https://localhost:{}/services/a", web.address.port());
    let channel = slack(&web, &hook);
    assert_eq!(
        channel.send(&finished()).await,
        Err(unavailable("tls.failed"))
    );
    slack(&web, &hook)
        .trusting(&der)
        .send(&finished())
        .await
        .unwrap();
}

#[tokio::test]
async fn a_webhook_that_is_no_web_address_is_refused() {
    let web = Web::start(Say::Reply(200, "ok".into()), None).await;
    for hook in ["not a link", "ftp://example.com/x", "mailto:a@b.c"] {
        let sent = slack(&web, hook).send(&finished()).await;
        assert_eq!(sent, Err(blocked("notify.address")), "{hook}");
    }
    let missing = Slack::new("none", Vault::with(&[]), Local::to(web.address));
    assert_eq!(
        missing.send(&finished()).await,
        Err(blocked("secrets.missing"))
    );
}

#[tokio::test]
async fn a_server_with_an_address_in_brackets_is_found() {
    let web = Web::start(Say::Reply(200, "ok".into()), None).await;
    let hook = format!("http://[::1]:{}/x", web.address.port());
    slack(&web, &hook).send(&finished()).await.unwrap();
}
