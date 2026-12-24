//! E-mail against a mail server that runs on this computer.
use crate::support::{Local, Names, Quirks, Smtp, Vault, certificate};
use std::collections::HashMap;
use std::sync::Arc;
use xd_core::lane::Endpoint;
use xd_platform_notify::{Email, Link, Notice, Notifier, NotifyError, Secure};

const PASSWORD: &str = "PW-MARK-777";

fn finished() -> Notice {
    Notice {
        title: "movie.mkv".into(),
        body: "đã xong\n.a line that starts with a dot".into(),
        download: None,
    }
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

fn email(server: &Smtp, port: u16) -> Email {
    let vault = Vault::with(&[("pw", PASSWORD)]);
    let endpoint = Endpoint {
        host: "localhost".into(),
        port,
    };
    let lane = Local::named(
        server.address,
        Names::Local(vec!["127.0.0.1".parse().unwrap()]),
    );
    Email::new(
        endpoint,
        "me@example.com",
        "pw",
        "you@example.com",
        vault,
        lane,
    )
}

fn quirks(replies: &[(&'static str, &'static str)]) -> Quirks {
    Quirks {
        replies: replies.iter().copied().collect::<HashMap<_, _>>(),
        ..Quirks::default()
    }
}

#[tokio::test]
async fn a_message_goes_over_starttls_with_a_sign_in() {
    let (der, acceptor) = certificate();
    let server = Smtp::start(Quirks {
        tls: Some(acceptor),
        ..Quirks::default()
    })
    .await;
    let link = Link::new("localhost", 587, Secure::Starttls).trusting(&der);
    email(&server, 587)
        .at(link)
        .send(&finished())
        .await
        .unwrap();
    let lines = server.box_.lines.lock().unwrap().clone();
    assert_eq!(lines.iter().filter(|l| l.starts_with("EHLO")).count(), 2);
    assert!(lines.contains(&"MAIL FROM:<me@example.com>".to_owned()));
    assert!(lines.contains(&"RCPT TO:<you@example.com>".to_owned()));
    let login = lines.iter().find(|l| l.starts_with("AUTH PLAIN ")).unwrap();
    assert!(login.len() > "AUTH PLAIN ".len());
    let mail = server.box_.mail.lock().unwrap().clone();
    assert!(mail.contains("Subject: movie.mkv"), "{mail}");
    assert!(mail.contains("\r\n..a line"), "{mail}");
    assert!(mail.ends_with("\r\n.\r\n"));
}

#[tokio::test]
async fn port_465_is_tls_from_the_first_byte_and_another_port_starts_plain() {
    let (der, acceptor) = certificate();
    let server = Smtp::start(Quirks {
        tls: Some(acceptor),
        implicit: true,
        ..Quirks::default()
    })
    .await;
    let link = Link::new("localhost", 465, Secure::Tls).trusting(&der);
    email(&server, 465)
        .at(link)
        .send(&finished())
        .await
        .unwrap();
    assert!(
        server
            .box_
            .lines
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.starts_with("AUTH"))
    );
    // On port 465 the default is TLS: the system does not know this certificate.
    let sent = email(&server, 465).send(&finished()).await;
    assert_eq!(sent, Err(unavailable("tls.failed")));
}

#[tokio::test]
async fn any_other_port_starts_plain_and_asks_for_tls() {
    let (_, acceptor) = certificate();
    let server = Smtp::start(Quirks {
        tls: Some(acceptor),
        ..Quirks::default()
    })
    .await;
    let sent = email(&server, 587).send(&finished()).await;
    assert_eq!(sent, Err(unavailable("tls.failed")));
    let lines = server.box_.lines.lock().unwrap().clone();
    assert_eq!(lines, ["EHLO xdownloader", "STARTTLS"]);
}

#[tokio::test]
async fn without_tls_nothing_is_signed_in() {
    let server = Smtp::start(Quirks::default()).await;
    let link = Link::new("localhost", 25, Secure::Plain);
    email(&server, 25).at(link).send(&finished()).await.unwrap();
    let lines = server.box_.lines.lock().unwrap().clone();
    assert!(!lines.iter().any(|l| l.starts_with("AUTH")), "{lines:?}");
    assert_eq!(*lines.last().unwrap(), "QUIT");
}

#[tokio::test]
async fn a_refused_sign_in_is_blocked_and_does_not_show_the_password() {
    let (der, acceptor) = certificate();
    let bad = format!("535 5.7.8 rejected {PASSWORD}\r\n");
    let bad: &'static str = Box::leak(bad.into_boxed_str());
    let server = Smtp::start(Quirks {
        tls: Some(acceptor),
        replies: [("AUTH", bad)].into(),
        ..Quirks::default()
    })
    .await;
    let link = Link::new("localhost", 587, Secure::Starttls).trusting(&der);
    let error = email(&server, 587)
        .at(link)
        .send(&finished())
        .await
        .unwrap_err();
    assert_eq!(error, blocked("5.7.8 rejected …"));
}

#[tokio::test]
async fn what_the_server_refuses_blocks_and_what_it_postpones_does_not() {
    let plain = || Link::new("localhost", 25, Secure::Plain);
    let cases = [
        (("greeting", "554 no service\r\n"), blocked("no service")),
        (("EHLO", "421 closing\r\n"), unavailable("closing")),
        (("MAIL", "452 full\r\n"), unavailable("full")),
        (("RCPT", "550 no such user\r\n"), blocked("no such user")),
        (("DATA", "554 no data\r\n"), blocked("no data")),
        (("STARTTLS", "454 not now\r\n"), unavailable("not now")),
    ];
    for ((word, text), expected) in cases {
        let server = Smtp::start(quirks(&[(word, text)])).await;
        let link = if word == "STARTTLS" {
            Link::new("localhost", 587, Secure::Starttls)
        } else {
            plain()
        };
        assert_eq!(
            email(&server, 25).at(link).send(&finished()).await,
            Err(expected),
            "{word}"
        );
    }
}

#[tokio::test]
async fn a_reply_that_is_not_smtp_is_unavailable() {
    let long: &'static str = Box::leak(format!("250 {}\r\n", "x".repeat(5000)).into_boxed_str());
    let cases = ["hello\r\n", "25\r\n", long];
    for text in cases {
        let server = Smtp::start(quirks(&[("greeting", text)])).await;
        let link = Link::new("localhost", 25, Secure::Plain);
        let sent = email(&server, 25).at(link).send(&finished()).await;
        assert_eq!(sent, Err(unavailable("smtp.reply")), "{text:?}");
    }
}

#[tokio::test]
async fn a_server_that_hangs_up_is_unavailable() {
    let server = Smtp::start(Quirks {
        close: true,
        ..Quirks::default()
    })
    .await;
    let link = Link::new("localhost", 25, Secure::Plain);
    let sent = email(&server, 25).at(link).send(&finished()).await;
    assert_eq!(sent, Err(unavailable("smtp.reply")));
}

#[tokio::test]
async fn a_reply_that_is_no_text_is_a_broken_connection() {
    let server = Smtp::start(Quirks {
        garbage: true,
        ..Quirks::default()
    })
    .await;
    let link = Link::new("localhost", 25, Secure::Plain);
    let sent = email(&server, 25).at(link).send(&finished()).await;
    assert_eq!(sent, Err(unavailable("network.broken")));
}

#[tokio::test(start_paused = true)]
async fn a_server_that_never_answers_is_given_up_after_a_limit() {
    let server = Smtp::start(Quirks {
        silent: true,
        ..Quirks::default()
    })
    .await;
    let link = Link::new("localhost", 25, Secure::Plain);
    let sent = email(&server, 25).at(link).send(&finished()).await;
    assert_eq!(sent, Err(unavailable("network.timeout")));
}

#[tokio::test]
async fn addresses_and_passwords_that_do_not_exist_block() {
    let server = Smtp::start(Quirks::default()).await;
    let link = || Link::new("localhost", 25, Secure::Plain);
    let lane = Local::to(server.address);
    let endpoint = || Endpoint {
        host: "localhost".into(),
        port: 25,
    };
    let vault = Vault::with(&[]);
    let new = |user: &str, to: &str| {
        Email::new(endpoint(), user, "pw", to, vault.clone(), lane.clone()).at(link())
    };
    assert_eq!(
        new("bad", "a@b.c").send(&finished()).await,
        Err(blocked("notify.address"))
    );
    assert_eq!(
        new("a@b.c", "bad").send(&finished()).await,
        Err(blocked("notify.address"))
    );
    let secure = Link::new("localhost", 587, Secure::Starttls);
    let sent = new("a@b.c", "a@b.c").at(secure).send(&finished()).await;
    assert_eq!(sent, Err(blocked("secrets.missing")));
    assert!(server.box_.lines.lock().unwrap().is_empty());
    let _: Arc<Local> = lane;
}
