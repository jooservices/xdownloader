//! Signed webhooks: the signature, the body, the times of the tries and the delivery of stored
//! events to a receiver.

use std::sync::atomic::Ordering;

use axum::http::Method;
use serde_json::{Value, json};
use xd_core::control::{Event, Secret};
use xd_feature_automation::app::webhook::{
    event_name, hmac_sha256, is_event_name, payload, wait_after,
};
use xd_feature_automation::{FAILED, deliver_due, signature};
use xd_store_kit::{Pool, StoredEvent, append, stored_events};

mod common;
use common::{Receiver, World, world};

const T0: i64 = 1_766_475_000;

fn completed() -> Event {
    Event::Completed { id: "d1".into() }
}

async fn tell(pool: &Pool, event: Event) -> StoredEvent {
    let id = pool
        .write(move |tx| append(tx, &event))
        .await
        .expect("append");
    stored_events(pool)
        .await
        .unwrap()
        .into_iter()
        .find(|stored| stored.id == id)
        .expect("stored")
}

/// Adds a webhook through the routes and gives its id and secret.
async fn add(world: &World, url: &str, events: &[&str]) -> (String, String) {
    let (status, body) = common::call(
        world,
        Method::POST,
        "/webhooks",
        Some(&json!({"url": url, "events": events}).to_string()),
    )
    .await;
    assert_eq!(status, 201);
    let id = body["webhook"]["id"].as_str().unwrap().to_owned();
    (id, body["secret"].as_str().unwrap().to_owned())
}

async fn waiting(world: &World) -> Vec<(i64, Option<i64>)> {
    world
        .pool
        .read(|db| {
            let mut s =
                db.prepare("SELECT tries, next_at FROM automation_delivery ORDER BY event_id")?;
            let rows = s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            Ok(rows.map(Result::unwrap).collect())
        })
        .await
        .unwrap()
}

async fn last_status(world: &World, id: &str) -> Value {
    let (_, hooks) = common::call(world, Method::GET, "/webhooks", None).await;
    hooks
        .as_array()
        .unwrap()
        .iter()
        .find(|hook| hook["id"] == id)
        .unwrap()["last_status"]
        .clone()
}

#[test]
fn the_signature_is_the_hmac_of_the_time_a_dot_and_the_body() {
    let secret = Secret("whsec_abc".into());
    assert_eq!(
        signature(&secret, T0, br#"{"a":1}"#),
        "560f6c878bed223572eb6dc4c128709df487f560ea8794ad5c33d2a02c4cac8b"
    );
}

#[test]
fn a_key_longer_than_a_block_is_hashed_first() {
    let secret = Secret("k".repeat(100));
    assert_eq!(
        signature(&secret, 5, b"x"),
        "32ae5b0fbc158e21baf1bce34b983fb362d24bbd9c393c0fd69ac02a1024c2da"
    );
}

/// RFC 4231 test case 2, through the same HMAC-SHA256 the webhook signature uses.
#[test]
fn rfc_4231_case_2_is_the_published_hmac_sha256() {
    assert_eq!(
        hmac_sha256(b"Jefe", b"what do ya want for nothing?"),
        "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
    );
}

#[test]
fn the_body_has_the_number_the_time_and_the_event() {
    let body: Value =
        serde_json::from_slice(&payload(12, 1_766_475_000_999, &completed())).unwrap();
    assert_eq!(
        body,
        json!({"id": 12, "at": "2025-12-23T07:30:00Z", "event": {"kind": "completed", "id": "d1"}})
    );
    let far: Value = serde_json::from_slice(&payload(1, i64::MAX, &completed())).unwrap();
    assert_eq!(far["at"], "");
}

#[test]
fn every_event_has_its_name() {
    let failure = xd_core::control::Failure::new("disk.full");
    let module = Event::Module {
        name: "schedule.started".into(),
        version: 1,
        subject: "s".into(),
        data: Value::Null,
    };
    let events = [
        completed(),
        Event::Failed {
            id: "d".into(),
            failure,
        },
        Event::Changed {
            id: "d".into(),
            revision: 2,
        },
        Event::Removed { id: "d".into() },
        module,
    ];
    let names = events.iter().map(event_name).collect::<Vec<_>>();
    assert_eq!(
        names,
        [
            "completed",
            "failed",
            "changed",
            "removed",
            "schedule.started"
        ]
    );
}

#[test]
fn a_name_is_one_of_four_or_a_module_event() {
    for good in [
        "completed",
        "failed",
        "changed",
        "removed",
        "schedule.started",
    ] {
        assert!(is_event_name(good), "{good}");
    }
    for bad in ["", "done", ".started", "schedule.", "Completed"] {
        assert!(!is_event_name(bad), "{bad}");
    }
}

#[test]
fn the_waits_are_10_seconds_1_5_30_minutes_2_6_24_hours_and_then_nothing() {
    let waits: Vec<Option<i64>> = (0..=9).map(wait_after).collect();
    assert_eq!(
        waits,
        [
            None,
            Some(10),
            Some(60),
            Some(300),
            Some(1800),
            Some(7200),
            Some(21600),
            Some(86400),
            None,
            None
        ]
    );
}

#[tokio::test]
async fn a_receiver_that_answers_200_gets_the_event_once() {
    let world = world().await;
    let receiver = Receiver::start().await;
    let (id, secret) = add(&world, &receiver.url(), &["completed"]).await;
    assert_eq!(world.vault.value(&format!("webhook/{id}")), Some(secret));
    let stored = tell(&world.pool, completed()).await;
    xd_feature_automation::app::delivery::enqueue(&world.pool, stored)
        .await
        .unwrap();

    assert_eq!(
        deliver_due(&world.pool, &world.sender, T0 * 2)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        deliver_due(&world.pool, &world.sender, T0 * 4)
            .await
            .unwrap(),
        0
    );
    assert_eq!(receiver.count(), 1);
    assert_eq!(last_status(&world, &id).await, 200);
    assert_eq!(waiting(&world).await, [(1, None)]);
}

#[tokio::test]
async fn a_receiver_that_is_down_gets_the_same_event_later_with_a_signature_that_fits() {
    let world = world().await;
    let receiver = Receiver::start().await;
    receiver.down.store(true, Ordering::SeqCst);
    let (id, secret) = add(&world, &receiver.url(), &["completed"]).await;
    let stored = tell(&world.pool, completed()).await;
    let number = stored.id;
    let start = stored.at / 1000;
    xd_feature_automation::app::delivery::enqueue(&world.pool, stored)
        .await
        .unwrap();

    assert_eq!(
        deliver_due(&world.pool, &world.sender, start)
            .await
            .unwrap(),
        1
    );
    assert_eq!(waiting(&world).await, [(1, Some(start + 10))]);
    assert_eq!(
        deliver_due(&world.pool, &world.sender, start + 9)
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        deliver_due(&world.pool, &world.sender, start + 10)
            .await
            .unwrap(),
        1
    );
    assert_eq!(waiting(&world).await, [(2, Some(start + 70))]);

    receiver.down.store(false, Ordering::SeqCst);
    assert_eq!(
        deliver_due(&world.pool, &world.sender, start + 70)
            .await
            .unwrap(),
        1
    );
    assert_eq!(receiver.count(), 1);
    let got = receiver.last();
    assert_eq!(got.header("X-XDL-Event"), number.to_string());
    let time = got.header("X-XDL-Time");
    assert_eq!(time, (start + 70).to_string());
    let expected = signature(&Secret(secret), time.parse().unwrap(), &got.body);
    assert_eq!(got.header("X-XDL-Signature"), format!("sha256={expected}"));
    let body: Value = serde_json::from_slice(&got.body).unwrap();
    assert_eq!(body["id"], number);
    assert_eq!(body["event"], json!({"kind": "completed", "id": "d1"}));
    assert_eq!(last_status(&world, &id).await, 200);
    assert_eq!(waiting(&world).await, [(3, None)]);
}

#[tokio::test]
async fn after_the_last_try_the_status_stays_and_the_failure_is_told() {
    let world = world().await;
    let receiver = Receiver::start().await;
    receiver.status.store(503, Ordering::SeqCst);
    let (id, _) = add(&world, &receiver.url(), &["completed"]).await;
    let stored = tell(&world.pool, completed()).await;
    let (number, mut now) = (stored.id, stored.at / 1000);
    xd_feature_automation::app::delivery::enqueue(&world.pool, stored)
        .await
        .unwrap();

    let mut times = Vec::new();
    for _ in 0..8 {
        assert_eq!(
            deliver_due(&world.pool, &world.sender, now).await.unwrap(),
            1
        );
        let (_, next) = waiting(&world).await[0];
        times.push(next.map(|at| at - now));
        now = next.unwrap_or(now);
    }
    assert_eq!(
        times,
        [10, 60, 300, 1800, 7200, 21600, 86400]
            .map(Some)
            .into_iter()
            .chain([None])
            .collect::<Vec<_>>()
    );
    assert_eq!(receiver.count(), 8);
    assert_eq!(
        deliver_due(&world.pool, &world.sender, now + 999_999)
            .await
            .unwrap(),
        0
    );
    assert_eq!(last_status(&world, &id).await, 503);

    let told: Vec<StoredEvent> = stored_events(&world.pool)
        .await
        .unwrap()
        .into_iter()
        .filter(|stored| matches!(&stored.event, Event::Module { name, .. } if name == FAILED))
        .collect();
    assert_eq!(told.len(), 1);
    let Event::Module { subject, data, .. } = &told[0].event else {
        unreachable!()
    };
    assert_eq!(subject, &id);
    assert_eq!(data, &json!({"event_id": number, "status": 503}));
}

#[tokio::test]
async fn a_receiver_that_never_answered_leaves_the_status_empty() {
    let world = world().await;
    let receiver = Receiver::start().await;
    receiver.down.store(true, Ordering::SeqCst);
    let (id, _) = add(&world, &receiver.url(), &["completed"]).await;
    let stored = tell(&world.pool, completed()).await;
    let start = stored.at / 1000;
    xd_feature_automation::app::delivery::enqueue(&world.pool, stored)
        .await
        .unwrap();
    deliver_due(&world.pool, &world.sender, start)
        .await
        .unwrap();
    assert_eq!(last_status(&world, &id).await, Value::Null);
}

#[tokio::test(start_paused = true)]
async fn a_receiver_has_ten_seconds_to_answer() {
    let world = world().await;
    let receiver = Receiver::start().await;
    receiver.silent.store(true, Ordering::SeqCst);
    let (id, _) = add(&world, &receiver.url(), &["completed"]).await;
    let stored = tell(&world.pool, completed()).await;
    let start = stored.at / 1000;
    xd_feature_automation::app::delivery::enqueue(&world.pool, stored)
        .await
        .unwrap();
    let begun = tokio::time::Instant::now();
    assert_eq!(
        deliver_due(&world.pool, &world.sender, start)
            .await
            .unwrap(),
        1
    );
    assert_eq!(begun.elapsed().as_secs(), 10);
    assert_eq!(waiting(&world).await, [(1, Some(start + 10))]);
    assert_eq!(last_status(&world, &id).await, Value::Null);
}

#[tokio::test]
async fn only_enabled_webhooks_that_ask_for_the_event_get_it_and_only_once() {
    let world = world().await;
    let receiver = Receiver::start().await;
    let (_, _) = add(&world, &receiver.url(), &["failed"]).await;
    let (off, _) = add(&world, &receiver.url(), &["completed"]).await;
    let (on, _) = add(&world, &receiver.url(), &["completed", "automation.x"]).await;
    common::call(
        &world,
        Method::PATCH,
        &format!("/webhooks/{off}"),
        Some(r#"{"enabled":false}"#),
    )
    .await;

    let stored = tell(&world.pool, completed()).await;
    let start = stored.at / 1000;
    xd_feature_automation::app::delivery::enqueue(&world.pool, stored.clone())
        .await
        .unwrap();
    xd_feature_automation::app::delivery::enqueue(&world.pool, stored)
        .await
        .unwrap();
    assert_eq!(
        deliver_due(&world.pool, &world.sender, start)
            .await
            .unwrap(),
        1
    );
    assert_eq!(receiver.count(), 1);
    assert_eq!(last_status(&world, &on).await, 200);

    let module = Event::Module {
        name: "automation.x".into(),
        version: 1,
        subject: "s".into(),
        data: Value::Null,
    };
    let stored = tell(&world.pool, module).await;
    xd_feature_automation::app::delivery::enqueue(&world.pool, stored)
        .await
        .unwrap();
    assert_eq!(
        deliver_due(&world.pool, &world.sender, start + 5)
            .await
            .unwrap(),
        1
    );
    assert_eq!(receiver.count(), 2);
}

#[tokio::test]
async fn a_message_for_a_webhook_that_is_switched_off_waits_until_it_is_on() {
    let world = world().await;
    let receiver = Receiver::start().await;
    let (id, _) = add(&world, &receiver.url(), &["completed"]).await;
    let stored = tell(&world.pool, completed()).await;
    let start = stored.at / 1000;
    xd_feature_automation::app::delivery::enqueue(&world.pool, stored)
        .await
        .unwrap();
    common::call(
        &world,
        Method::PATCH,
        &format!("/webhooks/{id}"),
        Some(r#"{"enabled":false}"#),
    )
    .await;
    assert_eq!(
        deliver_due(&world.pool, &world.sender, start)
            .await
            .unwrap(),
        0
    );
    common::call(
        &world,
        Method::PATCH,
        &format!("/webhooks/{id}"),
        Some(r#"{"enabled":true}"#),
    )
    .await;
    assert_eq!(
        deliver_due(&world.pool, &world.sender, start)
            .await
            .unwrap(),
        1
    );
}

#[tokio::test]
async fn a_message_whose_event_has_left_the_outbox_is_dropped() {
    let world = world().await;
    let receiver = Receiver::start().await;
    let (id, _) = add(&world, &receiver.url(), &["completed"]).await;
    let hook = id.clone();
    world
        .pool
        .write(move |tx| {
            tx.execute(
                "INSERT INTO automation_delivery(webhook, event_id, tries, next_at) VALUES (?1, 999, 0, 1)",
                [hook],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(deliver_due(&world.pool, &world.sender, 5).await.unwrap(), 1);
    assert_eq!(deliver_due(&world.pool, &world.sender, 5).await.unwrap(), 0);
    assert_eq!(receiver.count(), 0);
}

#[tokio::test]
async fn the_engine_loop_sends_a_stored_event_by_itself() {
    let world = world().await;
    let receiver = Receiver::start().await;
    add(&world, &receiver.url(), &["completed"]).await;
    let (halt, watch) = tokio::sync::watch::channel(false);
    let task = tokio::spawn(xd_feature_automation::run(
        world.pool.clone(),
        world.sender.clone(),
        xd_core::control::Stop(watch),
    ));
    tell(&world.pool, completed()).await;
    for _ in 0..100 {
        if receiver.count() == 1 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(receiver.count(), 1);
    halt.send(true).unwrap();
    task.await.unwrap();
    assert_eq!(receiver.count(), 1);
}
