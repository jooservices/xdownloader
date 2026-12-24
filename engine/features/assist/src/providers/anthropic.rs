//! The form of Anthropic.
use super::{AiError, AiProvider, Answer, Question, count_at, open_key, wire::Client};
use async_trait::async_trait;
use hyper::header::HeaderName;
use serde_json::{Value, json};
use std::sync::Arc;
use xd_core::{
    control::{Secrets, Stop},
    lane::Lane,
    source::Purpose,
};

/// The address of the service.
const ADDRESS: &str = "https://api.anthropic.com";
/// The answer may have at most this many tokens.
const MAX_TOKENS: u32 = 4096;

/// The service of Anthropic, with a key of the user.
pub struct AnthropicForm {
    address: String,
    model: String,
    key_ref: String,
    secrets: Arc<dyn Secrets>,
    client: Client,
}

impl AnthropicForm {
    /// `key_ref` is a reference to the key in the secret store. The address is fixed, so it is
    /// no private one.
    pub fn new(
        model: String,
        key_ref: String,
        lane: Arc<dyn Lane>,
        secrets: Arc<dyn Secrets>,
    ) -> Self {
        Self {
            address: ADDRESS.to_owned(),
            model,
            key_ref,
            secrets,
            client: Client::new(lane, Purpose::Page),
        }
    }

    /// Uses a gateway the user chose instead of the service; the home network is allowed then.
    pub fn with_address(mut self, address: String) -> Self {
        self.address = address.trim_end_matches('/').to_owned();
        self.client = self.client.with_purpose(Purpose::User);
        self
    }

    /// Trusts only this certificate (DER), for a gateway with a certificate of its own.
    ///
    /// # Errors
    /// `BadAnswer` when the bytes are no certificate.
    pub fn trusting(mut self, certificate: &[u8]) -> Result<Self, AiError> {
        self.client = self.client.trusting(certificate)?;
        Ok(self)
    }
}

#[async_trait]
impl AiProvider for AnthropicForm {
    async fn ask(&self, question: &Question, stop: Stop) -> Result<Answer, AiError> {
        let key = open_key(&self.secrets, &self.key_ref).await?;
        let headers = [
            (HeaderName::from_static("x-api-key"), key),
            (
                HeaderName::from_static("anthropic-version"),
                "2023-06-01".to_owned(),
            ),
        ];
        let body = json!({
            "model": self.model,
            "max_tokens": MAX_TOKENS,
            "system": system(question),
            "messages": [{"role": "user", "content": question.text}],
        });
        let link = format!("{}/v1/messages", self.address);
        let reply = self.client.post(&link, &headers, &body, stop).await?;
        Ok(Answer {
            text: text_of(&reply)?,
            input_tokens: count_at(&reply, "/usage/input_tokens")?,
            output_tokens: count_at(&reply, "/usage/output_tokens")?,
        })
    }

    /// The service has no embeddings: `Refused(501)`.
    async fn embed(&self, _texts: &[String], _stop: Stop) -> Result<Vec<Vec<f32>>, AiError> {
        Err(AiError::Refused(501))
    }
}

/// The rules, and the form the answer must have.
fn system(question: &Question) -> String {
    match &question.schema {
        Some(schema) => format!(
            "{}\n\nAnswer only with JSON that matches this schema: {schema}",
            question.system
        ),
        None => question.system.clone(),
    }
}

/// The text of the first block of type `text`.
fn text_of(reply: &Value) -> Result<String, AiError> {
    reply
        .get("content")
        .and_then(Value::as_array)
        .and_then(|blocks| {
            blocks
                .iter()
                .find(|block| block.get("type").and_then(Value::as_str) == Some("text"))
        })
        .and_then(|block| block.get("text"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or(AiError::BadAnswer)
}
