//! Sending a test message to the phone.
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::json;
use xd_platform_notify::fake::FakeNotifier;
use xd_platform_notify::{Notice, Notifier, NotifyError};
use xd_runtime::http::{Channel, Channels};

use crate::common::{Parts, rig_with_channels};

const TESTS: &str = "/api/v1/notification-tests";

/// A channel whose service refuses, or is away.
struct Says(NotifyError);

#[async_trait]
impl Notifier for Says {
    async fn send(&self, _: &Notice) -> Result<(), NotifyError> {
        Err(self.0.clone())
    }
}

#[tokio::test]
async fn a_channel_that_is_set_up_gets_one_test_message_and_says_ok() {
    let fake = Arc::new(FakeNotifier::default());
    let channels = Channels::default().with(Channel::Telegram, fake.clone());
    let rig = rig_with_channels(Parts::default(), channels).await;
    let answer = rig.post(TESTS, &json!({ "channel": "telegram" })).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    assert_eq!(answer.body, json!({ "ok": true, "answer": "ok" }));
    let sent = fake.sent.lock().unwrap().clone();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].download, None);
}

#[tokio::test]
async fn the_answer_of_the_service_is_shown_and_a_silent_one_by_its_code() {
    let refused = NotifyError::Blocked {
        detail: Some("Unauthorized".into()),
    };
    let away = NotifyError::Unavailable { detail: None };
    let channels = Channels::default()
        .with(Channel::Slack, Arc::new(Says(refused)))
        .with(Channel::Email, Arc::new(Says(away)));
    let rig = rig_with_channels(Parts::default(), channels).await;
    let slack = rig.post(TESTS, &json!({ "channel": "slack" })).await;
    assert_eq!(slack.status, 200, "{}", slack.body);
    assert_eq!(slack.body, json!({ "ok": false, "answer": "Unauthorized" }));
    let email = rig.post(TESTS, &json!({ "channel": "email" })).await;
    assert_eq!(
        email.body,
        json!({ "ok": false, "answer": "notify.unavailable" })
    );
}

#[tokio::test]
async fn a_channel_that_is_not_set_up_is_off() {
    let rig = rig_with_channels(Parts::default(), Channels::default()).await;
    let answer = rig.post(TESTS, &json!({ "channel": "telegram" })).await;
    assert_eq!(answer.status, 422, "{}", answer.body);
    assert_eq!(answer.body["code"], "channel.off");
}

#[tokio::test]
async fn a_body_that_is_not_a_channel_is_refused() {
    let rig = rig_with_channels(Parts::default(), Channels::default()).await;
    for body in [
        json!({ "channel": "sms" }),
        json!({}),
        json!({ "channel": "slack", "x": 1 }),
    ] {
        let answer = rig.post(TESTS, &body).await;
        assert_eq!(answer.status, 422, "{}", answer.body);
    }
}
