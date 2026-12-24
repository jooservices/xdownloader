//! Telegram: one message to one chat through the bot API.
use crate::link::{Link, Secure};
use crate::outcome::{secret, verdict};
use crate::{Notice, Notifier, NotifyError, web};
use async_trait::async_trait;
use serde_json::{Value, json};
use std::sync::Arc;
use xd_core::control::Secrets;
use xd_core::lane::Lane;

const HOST: &str = "api.telegram.org";

/// Sends notices to a Telegram chat. The token of the bot is in the secure store under `token_ref`.
pub struct Telegram {
    token_ref: String,
    chat: String,
    secrets: Arc<dyn Secrets>,
    lane: Arc<dyn Lane>,
    link: Link,
}

impl Telegram {
    /// Reads the token from `secrets` when it sends; the connection goes over `lane`.
    pub fn new(
        token_ref: &str,
        chat: &str,
        secrets: Arc<dyn Secrets>,
        lane: Arc<dyn Lane>,
    ) -> Self {
        Self {
            token_ref: token_ref.to_owned(),
            chat: chat.to_owned(),
            secrets,
            lane,
            link: Link::new(HOST, 443, Secure::Tls),
        }
    }

    /// Another server in the place of Telegram, for a test.
    #[must_use]
    pub fn at(mut self, link: Link) -> Self {
        self.link = link;
        self
    }
}

/// What the bot API says about a refusal: its `description`, or the whole text.
fn said(body: &str) -> Option<String> {
    let reply: Value = serde_json::from_str(body).ok()?;
    reply["description"].as_str().map(str::to_owned)
}

#[async_trait]
impl Notifier for Telegram {
    async fn send(&self, notice: &Notice) -> Result<(), NotifyError> {
        let token = secret(self.secrets.as_ref(), &self.token_ref).await?;
        let text = format!("{}\n{}", notice.title, notice.body);
        let body = json!({ "chat_id": self.chat, "text": text });
        let path = format!("/bot{token}/sendMessage");
        let host = &self.link.server.host;
        let sent = web::post(self.lane.as_ref(), &self.link, host, &path, &body).await;
        verdict(sent, &[&token], said)
    }
}
