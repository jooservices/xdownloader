//! Off by default. A feature that asks sends only the hidden text, and the answer gets the real names.
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;
use xd_core::control::Stop;

use crate::domain::hide::{Hidden, KnownNames, hide_for_ai, put_back};
use crate::providers::{AiError, AiProvider, Answer, Question};

/// Words that carry no private name. The hidden text is the whole question.
const SYSTEM: &str = "Answer about the text. The names in it are placeholders.";

/// What [`preview`] shows: the provider, and the text that would be sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preview {
    /// The provider named in the settings, such as `ollama`.
    pub provider: String,
    /// [`Hidden::text`]. Nothing else is added.
    pub text: String,
}

/// The text a purpose would send for a subject, before private names are hidden.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Brief {
    /// The log, or whatever else would be sent.
    pub text: String,
    /// The private names in [`Self::text`].
    pub known: KnownNames,
}

/// Where the text of a purpose and a subject comes from.
#[async_trait]
pub trait Drafts: Send + Sync {
    /// The text for `purpose` and `subject`. `subject` is absent when the request has none.
    async fn draft(&self, purpose: &str, subject: Option<&str>) -> Brief;
}

/// The assistant. It is off until [`Self::from_settings`] sees `enabled: true`.
pub struct Assist {
    enabled: bool,
    provider: String,
    ai: Arc<dyn AiProvider>,
    drafts: Arc<dyn Drafts>,
}

impl Assist {
    /// An assistant that refuses every question. `provider` is kept for when it is switched on.
    #[must_use]
    pub fn off(ai: Arc<dyn AiProvider>, drafts: Arc<dyn Drafts>) -> Self {
        Self {
            enabled: false,
            provider: String::new(),
            ai,
            drafts,
        }
    }

    /// Reads `enabled` and `provider`. Missing, null and any value that is not `true` mean off.
    #[must_use]
    pub fn from_settings(
        settings: &Value,
        ai: Arc<dyn AiProvider>,
        drafts: Arc<dyn Drafts>,
    ) -> Self {
        Self {
            enabled: switched_on(settings),
            provider: text_at(settings, "provider"),
            ai,
            drafts,
        }
    }
}

/// Whether the setting `enabled` is `true`. Anything else, including a missing key, is off.
#[must_use]
pub fn switched_on(settings: &Value) -> bool {
    settings
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn text_at(settings: &Value, key: &str) -> String {
    settings
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned()
}

/// The hidden text that would be sent. Sends nothing.
///
/// # Errors
/// [`AiError::Off`] when the assistant is off: `assist.off`.
pub async fn preview(
    assist: &Assist,
    purpose: &str,
    subject: Option<&str>,
) -> Result<Preview, AiError> {
    let hidden = prepare(assist, purpose, subject).await?;
    Ok(Preview {
        provider: assist.provider.clone(),
        text: hidden.text,
    })
}

/// Asks, the way a feature does. The same hidden text that [`preview`] shows is what is sent.
///
/// # Errors
/// [`AiError::Off`] when the assistant is off, before anything is sent. Otherwise the error of the
/// provider.
pub async fn ask(
    assist: &Assist,
    purpose: &str,
    subject: Option<&str>,
    stop: Stop,
) -> Result<Answer, AiError> {
    let hidden = prepare(assist, purpose, subject).await?;
    let mut answer = assist.ai.ask(&question(&hidden.text), stop).await?;
    answer.text = put_back(&answer.text, &hidden.names);
    Ok(answer)
}

async fn prepare(assist: &Assist, purpose: &str, subject: Option<&str>) -> Result<Hidden, AiError> {
    if !assist.enabled {
        return Err(AiError::Off);
    }
    let brief = assist.drafts.draft(purpose, subject).await;
    Ok(hide_for_ai(&brief.text, &brief.known))
}

fn question(text: &str) -> Question {
    Question {
        purpose: "assist",
        system: SYSTEM.to_owned(),
        text: text.to_owned(),
        schema: None,
    }
}
