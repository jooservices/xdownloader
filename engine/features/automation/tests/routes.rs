//! The routes of `/webhooks` through the real router.

use std::sync::atomic::Ordering;

use axum::http::Method;
use serde_json::{Value, json};
use xd_api_kit::{Actor, Role, Via};
use xd_core::control::SecretError;

mod common;
use common::{Receiver, World, call, world, world_with};

async fn add(world: &World, url: &str) -> (String, String) {
    let body = json!({"url": url, "events": ["completed"]}).to_string();
    let (status, answer) = call(world, Method::POST, "/webhooks", Some(&body)).await;
    assert_eq!(status, 201);
    (
        answer["webhook"]["id"].as_str().unwrap().to_owned(),
        answer["secret"].as_str().unwrap().to_owned(),
    )
}

fn code(answer: &(u16, Value)) -> (u16, &str) {
    (answer.0, answer.1["code"].as_str().unwrap_or(""))
}

#[tokio::test]
async fn a_webhook_is_added_listed_changed_and_removed() {
    let world = world().await;
    assert_eq!(
        call(&world, Method::GET, "/webhooks", None).await.1,
        json!([])
    );

    let body =
        json!({"url": "https://example.org/in", "events": ["completed", "schedule.started"]});
    let (status, made) = call(&world, Method::POST, "/webhooks", Some(&body.to_string())).await;
    assert_eq!(status, 201);
    let id = made["webhook"]["id"].as_str().unwrap().to_owned();
    assert!(id.starts_with("wh_") && id.len() == 35);
    let secret = made["secret"].as_str().unwrap();
    assert!(secret.starts_with("whsec_") && secret.len() == 38);
    assert_eq!(
        world.vault.value(&format!("webhook/{id}")).as_deref(),
        Some(secret)
    );
    assert_eq!(
        made["webhook"],
        json!({"id": id, "url": "https://example.org/in", "events": ["completed", "schedule.started"],
               "enabled": true, "last_status": null})
    );

    let (_, all) = call(&world, Method::GET, "/webhooks", None).await;
    assert_eq!(all, json!([made["webhook"].clone()]));
    assert!(!all.to_string().contains(secret));

    let change = json!({"url": "http://127.0.0.1:9/x", "events": ["failed"], "enabled": false});
    let (status, changed) = call(
        &world,
        Method::PATCH,
        &format!("/webhooks/{id}"),
        Some(&change.to_string()),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(changed["url"], "http://127.0.0.1:9/x");
    assert_eq!(changed["events"], json!(["failed"]));
    assert_eq!(changed["enabled"], false);
    let (_, same) = call(
        &world,
        Method::PATCH,
        &format!("/webhooks/{id}"),
        Some("{}"),
    )
    .await;
    assert_eq!(same, changed);

    assert_eq!(
        call(&world, Method::DELETE, &format!("/webhooks/{id}"), None)
            .await
            .0,
        204
    );
    assert_eq!(world.vault.value(&format!("webhook/{id}")), None);
    assert_eq!(
        call(&world, Method::GET, "/webhooks", None).await.1,
        json!([])
    );
}

#[tokio::test]
async fn a_bad_address_or_event_list_is_refused_with_its_field() {
    let world = world().await;
    let post = |body: Value| {
        let world = &world;
        async move { call(world, Method::POST, "/webhooks", Some(&body.to_string())).await }
    };
    let seen = |answer: &(u16, Value)| {
        (
            answer.0,
            answer.1["code"].as_str().unwrap().to_owned(),
            answer.1["values"]["field"].as_str().unwrap().to_owned(),
        )
    };
    for url in ["ftp://example.org/x", "not a url", "mailto:a@b.c"] {
        let answer = post(json!({"url": url, "events": ["completed"]})).await;
        assert_eq!(
            seen(&answer),
            (422, "webhook.invalid".to_owned(), "url".to_owned()),
            "{url}"
        );
    }
    for events in [json!([]), json!(["done"]), json!(["completed", "x"])] {
        let answer = post(json!({"url": "https://example.org", "events": events})).await;
        assert_eq!(seen(&answer).2, "events");
    }
    for body in [
        json!({"url": "https://example.org"}),
        json!({"url": "https://example.org", "events": ["completed"], "x": 1}),
    ] {
        assert_eq!(seen(&post(body).await).2, "body");
    }
    assert_eq!(
        call(&world, Method::GET, "/webhooks", None).await.1,
        json!([])
    );
}

#[tokio::test]
async fn a_bad_change_is_refused_and_leaves_the_webhook_as_it_was() {
    let world = world().await;
    let (id, _) = add(&world, "https://example.org/in").await;
    let path = format!("/webhooks/{id}");
    for (body, field) in [
        (r#"{"url":"ftp://x"}"#, "url"),
        (r#"{"events":[]}"#, "events"),
        (r#"{"enabled":"yes"}"#, "body"),
        (r"nonsense", "body"),
    ] {
        let answer = call(&world, Method::PATCH, &path, Some(body)).await;
        assert_eq!(code(&answer), (422, "webhook.invalid"));
        assert_eq!(answer.1["values"]["field"], field);
    }
    let (_, all) = call(&world, Method::GET, "/webhooks", None).await;
    assert_eq!(all[0]["url"], "https://example.org/in");
}

#[tokio::test]
async fn a_webhook_that_is_not_there_answers_404() {
    let world = world().await;
    let missing = (404, "webhook.missing");
    assert_eq!(
        code(&call(&world, Method::PATCH, "/webhooks/nope", Some("{}")).await),
        missing
    );
    assert_eq!(
        code(&call(&world, Method::DELETE, "/webhooks/nope", None).await),
        missing
    );
    assert_eq!(
        code(&call(&world, Method::POST, "/webhooks/nope/tests", None).await),
        missing
    );
}

#[tokio::test]
async fn a_secret_that_cannot_be_stored_stops_the_adding() {
    let world = world().await;
    *world.vault.fail.lock().unwrap() = Some(SecretError::Locked);
    let body = json!({"url": "https://example.org", "events": ["completed"]}).to_string();
    let answer = call(&world, Method::POST, "/webhooks", Some(&body)).await;
    assert_eq!(code(&answer), (503, "secrets.locked"));
    assert_eq!(
        call(&world, Method::GET, "/webhooks", None).await.1,
        json!([])
    );
}

#[tokio::test]
async fn a_test_message_shows_the_status_or_the_problem() {
    let world = world().await;
    let receiver = Receiver::start().await;
    let (id, secret) = add(&world, &receiver.url()).await;
    let path = format!("/webhooks/{id}/tests");

    let (status, answer) = call(&world, Method::POST, &path, None).await;
    assert_eq!(
        (status, answer),
        (200, json!({"status": 200, "problem": null}))
    );
    assert_eq!(receiver.count(), 1);
    let got = receiver.last();
    assert_eq!(got.header("X-XDL-Event"), "0");
    let sign = xd_feature_automation::signature(
        &xd_core::control::Secret(secret),
        got.header("X-XDL-Time").parse().unwrap(),
        &got.body,
    );
    assert_eq!(got.header("X-XDL-Signature"), format!("sha256={sign}"));

    receiver.status.store(500, Ordering::SeqCst);
    assert_eq!(
        call(&world, Method::POST, &path, None).await.1,
        json!({"status": 500, "problem": null})
    );

    receiver.down.store(true, Ordering::SeqCst);
    let (_, down) = call(&world, Method::POST, &path, None).await;
    assert_eq!(down["status"], Value::Null);
    assert_eq!(down["problem"]["code"], "source.unreachable");
}

#[tokio::test]
async fn a_test_message_names_the_reason_when_it_cannot_be_sent() {
    let world = world().await;
    let (id, _) = add(&world, "http://127.0.0.1:9/x").await;
    let path = format!("/webhooks/{id}/tests");
    for (error, wanted) in [
        (SecretError::Locked, "secrets.locked"),
        (SecretError::Denied, "secrets.denied"),
    ] {
        *world.vault.fail.lock().unwrap() = Some(error);
        assert_eq!(
            call(&world, Method::POST, &path, None).await.1["problem"]["code"],
            wanted
        );
    }
    *world.vault.fail.lock().unwrap() = None;
    world.vault.items.lock().unwrap().clear();
    assert_eq!(
        call(&world, Method::POST, &path, None).await.1["problem"]["code"],
        "secrets.missing"
    );

    let none = world_with(Vec::new()).await;
    let (id, _) = add(&none, "http://127.0.0.1:9/x").await;
    let answer = call(&none, Method::POST, &format!("/webhooks/{id}/tests"), None).await;
    assert_eq!(answer.1["problem"]["code"], "lane.none");
}

#[tokio::test]
async fn a_stored_address_that_is_no_link_is_a_problem_of_the_test() {
    let world = world().await;
    let (id, _) = add(&world, "http://127.0.0.1:9/x").await;
    let hook = id.clone();
    world
        .pool
        .write(move |tx| {
            tx.execute(
                "UPDATE automation_webhook SET json = json_set(json, '$.url', 'no link') WHERE id = ?1",
                [hook],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let answer = call(&world, Method::POST, &format!("/webhooks/{id}/tests"), None).await;
    assert_eq!(answer.1["problem"]["code"], "source.bad_link");
}

#[tokio::test]
async fn a_damaged_row_is_a_failure_of_the_store() {
    let world = world().await;
    world
        .pool
        .write(|tx| {
            tx.execute(
                "INSERT INTO automation_webhook(id, json, secret_ref) VALUES ('x', 'oops', 'r')",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(call(&world, Method::GET, "/webhooks", None).await.0, 500);
    assert_eq!(
        call(&world, Method::PATCH, "/webhooks/x", Some("{}"))
            .await
            .0,
        500
    );
}

#[tokio::test]
async fn only_an_admin_may_use_the_routes() {
    let world = world().await;
    for role in [Role::Viewer, Role::Member] {
        let actor = Actor {
            user: "u".into(),
            role,
            via: Via::Web,
        };
        let answer = common::call_as(&world, Method::GET, "/webhooks", None, Some(actor)).await;
        assert_eq!(code(&answer), (403, "access.denied"));
    }
    let admin = Actor {
        user: "a".into(),
        role: Role::Admin,
        via: Via::Web,
    };
    assert_eq!(
        common::call_as(&world, Method::GET, "/webhooks", None, Some(admin))
            .await
            .0,
        200
    );
}

#[tokio::test]
async fn a_store_that_fails_is_a_failure_of_every_route() {
    let world = world().await;
    let (id, _) = add(&world, "https://example.org/in").await;
    world
        .pool
        .write(|tx| {
            tx.execute("DROP TABLE automation_webhook", [])?;
            Ok(())
        })
        .await
        .unwrap();
    let path = format!("/webhooks/{id}");
    for (method, uri) in [
        (Method::GET, "/webhooks".to_owned()),
        (Method::PATCH, path.clone()),
        (Method::DELETE, path.clone()),
        (Method::POST, format!("{path}/tests")),
    ] {
        let answer = call(&world, method, &uri, Some("{}")).await;
        assert_eq!(code(&answer), (500, "store.failed"), "{uri}");
    }
    let body = json!({"url": "https://example.org", "events": ["completed"]}).to_string();
    assert_eq!(
        call(&world, Method::POST, "/webhooks", Some(&body)).await.0,
        500
    );
}
