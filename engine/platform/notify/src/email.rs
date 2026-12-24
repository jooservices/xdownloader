//! E-mail: one message through an SMTP server.
use crate::link::{Link, Secure, unavailable};
use crate::outcome::{hidden, secret};
use crate::smtp::{Account, deliver};
use crate::{Notice, Notifier, NotifyError};
use async_trait::async_trait;
use lettre::Message;
use lettre::message::Mailbox;
use std::sync::Arc;
use std::time::Duration;
use xd_core::control::Secrets;
use xd_core::lane::{Endpoint, Lane};

/// The longest the whole conversation with the server may take.
const LIMIT: Duration = Duration::from_secs(30);

fn address<E>(_: E) -> NotifyError {
    NotifyError::Blocked {
        detail: Some("notify.address".to_owned()),
    }
}

/// Sends notices by e-mail. `user` is the login and the sender address; the password is the secret `password_ref`.
pub struct Email {
    user: String,
    password_ref: String,
    to: String,
    secrets: Arc<dyn Secrets>,
    lane: Arc<dyn Lane>,
    link: Link,
}

impl Email {
    /// Port 465 is TLS from the first byte, any other port switches to TLS with STARTTLS.
    pub fn new(
        server: Endpoint,
        user: &str,
        password_ref: &str,
        to: &str,
        secrets: Arc<dyn Secrets>,
        lane: Arc<dyn Lane>,
    ) -> Self {
        let secure = if server.port == 465 {
            Secure::Tls
        } else {
            Secure::Starttls
        };
        Self {
            user: user.to_owned(),
            password_ref: password_ref.to_owned(),
            to: to.to_owned(),
            secrets,
            lane,
            link: Link::new(&server.host, server.port, secure),
        }
    }

    /// Another way to reach the server, for a relay on the same computer or for a test.
    #[must_use]
    pub fn at(mut self, link: Link) -> Self {
        self.link = link;
        self
    }

    /// The mail with its headers; text with other letters than ASCII is coded by the library.
    fn mail(&self, notice: &Notice) -> Result<Vec<u8>, NotifyError> {
        let from: Mailbox = self.user.parse().map_err(address)?;
        let to: Mailbox = self.to.parse().map_err(address)?;
        let message = Message::builder()
            .from(from)
            .to(to)
            .subject(notice.title.clone())
            .body(notice.body.clone())
            .map_err(address)?;
        Ok(message.formatted())
    }
}

#[async_trait]
impl Notifier for Email {
    async fn send(&self, notice: &Notice) -> Result<(), NotifyError> {
        let mail = self.mail(notice)?;
        let password = match self.link.secure {
            Secure::Plain => None,
            Secure::Tls | Secure::Starttls => {
                Some(secret(self.secrets.as_ref(), &self.password_ref).await?)
            }
        };
        let account = password.as_deref().map(|password| Account {
            user: &self.user,
            password,
        });
        let envelope = (self.user.as_str(), self.to.as_str(), mail.as_slice());
        let sent = deliver(self.lane.as_ref(), &self.link, account, envelope);
        tokio::time::timeout(LIMIT, sent)
            .await
            .unwrap_or_else(|_| Err(unavailable("network.timeout")))
            .map_err(|error| hidden(error, &[password.as_deref().unwrap_or_default()]))
    }
}
