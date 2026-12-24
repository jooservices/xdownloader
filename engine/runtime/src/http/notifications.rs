//! `POST /notification-tests`: send one test message through a channel to the phone and say what
//! the service answered.
use std::collections::HashMap;
use std::sync::Arc;

use axum::http::StatusCode;
use axum::{Extension, Json};
use bytes::Bytes;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use xd_api_kit::Problem;
use xd_platform_notify::{Notice, Notifier};

use super::App;
use super::support::parse;
use super::wire::ProblemBody;

/// A way to reach the phone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    /// A bot of Telegram.
    Telegram,
    /// An incoming webhook of Slack.
    Slack,
    /// An SMTP server.
    Email,
}

/// The channels that are set up. A channel that is not in it is off.
#[derive(Default)]
pub struct Channels(HashMap<Channel, Arc<dyn Notifier>>);

impl Channels {
    /// This channel sends through `notifier`.
    #[must_use]
    pub fn with(mut self, channel: Channel, notifier: Arc<dyn Notifier>) -> Self {
        self.0.insert(channel, notifier);
        self
    }
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TestIn {
    channel: Channel,
}

#[derive(Serialize, ToSchema)]
pub struct TestAnswer {
    ok: bool,
    answer: String,
}

/// The one message of a test.
fn test_notice() -> Notice {
    Notice {
        title: "xDownloader".to_owned(),
        body: "Test".to_owned(),
        download: None,
    }
}

/// Sends a test message. The answer is what the channel said: `ok`, or the answer of the service
/// without any secret.
#[utoipa::path(
    post,
    path = "/notification-tests",
    request_body = TestIn,
    responses(
        (status = 200, description = "Done", body = TestAnswer),
        (status = 422, description = "channel.off", body = ProblemBody),
    ),
)]
pub(super) async fn test(
    Extension(app): Extension<Arc<App>>,
    body: Bytes,
) -> Result<Json<TestAnswer>, Problem> {
    let wanted: TestIn = parse(&body)?;
    let notifier = app.channels.0.get(&wanted.channel);
    let notifier =
        notifier.ok_or_else(|| Problem::new(StatusCode::UNPROCESSABLE_ENTITY, "channel.off"))?;
    let sent = notifier.send(&test_notice()).await;
    let answer = match sent {
        Ok(()) => TestAnswer {
            ok: true,
            answer: "ok".to_owned(),
        },
        Err(error) => TestAnswer {
            ok: false,
            answer: error.detail().unwrap_or_else(|| error.code()).to_owned(),
        },
    };
    Ok(Json(answer))
}
