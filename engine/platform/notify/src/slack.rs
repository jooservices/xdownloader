//! Slack: one message to a channel through an incoming webhook.
use crate::link::{Link, Secure};
use crate::outcome::{secret, verdict};
use crate::{Notice, Notifier, NotifyError, web};
use async_trait::async_trait;
use serde_json::json;
use std::sync::Arc;
use url::Url;
use xd_core::control::Secrets;
use xd_core::lane::Lane;

/// Sends notices to a Slack channel. The address of the webhook is the secret `hook_ref`: it works as a password.
pub struct Slack {
    hook_ref: String,
    secrets: Arc<dyn Secrets>,
    lane: Arc<dyn Lane>,
    root: Option<Vec<u8>>,
}

impl Slack {
    /// Reads the address of the webhook from `secrets` when it sends; the connection goes over `lane`.
    pub fn new(hook_ref: &str, secrets: Arc<dyn Secrets>, lane: Arc<dyn Lane>) -> Self {
        Self {
            hook_ref: hook_ref.to_owned(),
            secrets,
            lane,
            root: None,
        }
    }

    /// Trust only this certificate (DER) of the server, for a test.
    #[must_use]
    pub fn trusting(mut self, certificate: &[u8]) -> Self {
        self.root = Some(certificate.to_vec());
        self
    }

    /// The server, its name for the `Host` header and the path of a webhook address.
    fn target(&self, hook: &str) -> Option<(Link, String, String)> {
        let url = Url::parse(hook).ok()?;
        let secure = match url.scheme() {
            "https" => Secure::Tls,
            "http" => Secure::Plain,
            _ => return None,
        };
        let host = url.host_str()?;
        let port = url.port_or_known_default()?;
        let link = Link::new(host.trim_matches(['[', ']']), port, secure);
        let link = self.root.iter().fold(link, |link, der| link.trusting(der));
        let path = url[url::Position::BeforePath..].to_owned();
        let authority = url[url::Position::BeforeHost..url::Position::AfterPort].to_owned();
        Some((link, authority, path))
    }
}

/// What Slack says about a refusal is a short word such as `invalid_token`.
fn said(body: &str) -> Option<String> {
    Some(body.trim().to_owned()).filter(|text| !text.is_empty())
}

#[async_trait]
impl Notifier for Slack {
    async fn send(&self, notice: &Notice) -> Result<(), NotifyError> {
        let hook = secret(self.secrets.as_ref(), &self.hook_ref).await?;
        let Some((link, authority, path)) = self.target(&hook) else {
            return Err(NotifyError::Blocked {
                detail: Some("notify.address".to_owned()),
            });
        };
        let body = json!({ "text": format!("{}\n{}", notice.title, notice.body) });
        let sent = web::post(self.lane.as_ref(), &link, &authority, &path, &body).await;
        verdict(sent, &[&hook, path.trim_matches('/')], said)
    }
}
