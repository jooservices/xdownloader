//! How a connection is made over the lane, and what goes wrong on the way.
use crate::chat::{finished, telegram_at};
use crate::support::{Local, Names, Say, Vault, Web, certificate};
use std::net::{IpAddr, Ipv4Addr};
use xd_core::lane::LaneError;
use xd_platform_notify::{Link, Notifier, NotifyError, Secure, Telegram};

fn unavailable(detail: &str) -> NotifyError {
    NotifyError::Unavailable {
        detail: Some(detail.to_owned()),
    }
}

fn channel(web: &Web, lane: std::sync::Arc<Local>, host: &str) -> Telegram {
    let vault = Vault::with(&[("t", "tok")]);
    let link = Link::new(host, web.address.port(), Secure::Plain);
    Telegram::new("t", "1", vault, lane).at(link)
}

#[tokio::test]
async fn a_name_is_looked_up_by_the_lane_and_the_address_is_used() {
    let web = Web::start(Say::Reply(200, "{}".into()), None).await;
    let lane = Local::to(web.address);
    channel(&web, lane.clone(), "chat.example")
        .send(&finished())
        .await
        .unwrap();
    let asked = lane.asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].host, "127.0.0.1");
    assert_eq!(asked[0].port, web.address.port());
}

#[tokio::test]
async fn a_lane_that_leaves_the_name_to_the_other_end_gets_the_name() {
    let web = Web::start(Say::Reply(200, "{}".into()), None).await;
    let lane = Local::named(web.address, Names::Other);
    channel(&web, lane.clone(), "chat.example")
        .send(&finished())
        .await
        .unwrap();
    assert_eq!(lane.asked.lock().unwrap()[0].host, "chat.example");
}

#[tokio::test]
async fn the_next_address_is_tried_when_the_first_does_not_answer() {
    let web = Web::start(Say::Reply(200, "{}".into()), None).await;
    let two = vec![
        IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)),
        IpAddr::V4(Ipv4Addr::LOCALHOST),
    ];
    let lane = Local::named(web.address, Names::Local(two));
    lane.failing.lock().unwrap().push(LaneError::Unreachable);
    channel(&web, lane.clone(), "chat.example")
        .send(&finished())
        .await
        .unwrap();
    assert_eq!(lane.asked.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn the_last_reason_of_the_lane_is_reported() {
    let web = Web::start(Say::Reply(200, "{}".into()), None).await;
    let cases = [
        (LaneError::Unreachable, "network.unreachable"),
        (LaneError::Refused, "network.refused"),
        (LaneError::QuotaUsed, "lane.quota_used"),
    ];
    for (error, code) in cases {
        let lane = Local::to(web.address);
        lane.failing.lock().unwrap().push(error);
        let sent = channel(&web, lane, "127.0.0.1").send(&finished()).await;
        assert_eq!(sent, Err(unavailable(code)));
    }
    let lane = Local::named(web.address, Names::Fail);
    let sent = channel(&web, lane, "chat.example").send(&finished()).await;
    assert_eq!(sent, Err(unavailable("network.refused")));
    let lane = Local::named(web.address, Names::Local(vec![]));
    let sent = channel(&web, lane, "chat.example").send(&finished()).await;
    assert_eq!(sent, Err(unavailable("network.unreachable")));
    assert!(web.got.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_server_that_hangs_up_or_floods_is_unavailable() {
    for say in [Say::Hang, Say::Flood] {
        let web = Web::start(say, None).await;
        let sent = telegram_at(&web).send(&finished()).await;
        assert_eq!(sent, Err(unavailable("network.broken")));
    }
}

#[tokio::test]
async fn a_server_that_hangs_up_before_http_is_unavailable() {
    let (listener, address) = crate::support::listen().await;
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            drop(socket);
        }
    });
    let vault = Vault::with(&[("t", "tok")]);
    let link = Link::new("127.0.0.1", address.port(), Secure::Plain);
    let channel = Telegram::new("t", "1", vault, Local::to(address)).at(link);
    assert_eq!(
        channel.send(&finished()).await,
        Err(unavailable("network.broken"))
    );
}

#[tokio::test(start_paused = true)]
async fn a_server_that_never_answers_is_given_up_after_a_limit() {
    let web = Web::start(Say::Silent, None).await;
    let sent = telegram_at(&web).send(&finished()).await;
    assert_eq!(sent, Err(unavailable("network.timeout")));
}

#[tokio::test]
async fn a_certificate_that_is_no_certificate_or_a_name_that_is_no_name_is_refused() {
    let (_, acceptor) = certificate();
    let web = Web::start(Say::Reply(200, "{}".into()), Some(acceptor)).await;
    let vault = Vault::with(&[("t", "tok")]);
    let tls = |link: Link| Telegram::new("t", "1", vault.clone(), Local::to(web.address)).at(link);
    let bad_root = Link::new("localhost", 1, Secure::Tls).trusting(b"nonsense");
    let sent = tls(bad_root).send(&finished()).await;
    assert_eq!(sent, Err(unavailable("tls.root")));
    let sent = tls(Link::new("a b", 1, Secure::Tls))
        .send(&finished())
        .await;
    assert_eq!(sent, Err(unavailable("tls.name")));
}
