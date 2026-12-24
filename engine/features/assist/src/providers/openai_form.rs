//! The form of OpenAI, which Ollama and LM Studio speak as well.
use super::{AiError, AiProvider, Answer, Question, count_at, open_key, text_at, wire::Client};
use async_trait::async_trait;
use hyper::header::AUTHORIZATION;
use serde_json::{Value, json};
use std::sync::Arc;
use xd_core::{
    control::{Secrets, Stop},
    lane::Lane,
    source::Purpose,
};

/// A server in the form of OpenAI: Ollama, LM Studio, OpenAI itself.
pub struct OpenAiForm {
    address: String,
    model: String,
    key_ref: Option<String>,
    secrets: Arc<dyn Secrets>,
    client: Client,
}

impl OpenAiForm {
    /// `address` is the base of the API, such as `http://127.0.0.1:11434/v1`. The user chose it,
    /// so the home network is allowed. `key_ref` is a reference to the key in the secret store.
    pub fn new(
        address: String,
        model: String,
        key_ref: Option<String>,
        lane: Arc<dyn Lane>,
        secrets: Arc<dyn Secrets>,
    ) -> Self {
        Self {
            address: address.trim_end_matches('/').to_owned(),
            model,
            key_ref,
            secrets,
            client: Client::new(lane, Purpose::User),
        }
    }

    /// Trusts only this certificate (DER), for a server with a certificate of its own.
    ///
    /// # Errors
    /// `BadAnswer` when the bytes are no certificate.
    pub fn trusting(mut self, certificate: &[u8]) -> Result<Self, AiError> {
        self.client = self.client.trusting(certificate)?;
        Ok(self)
    }

    async fn send(&self, path: &str, body: &Value, stop: Stop) -> Result<Value, AiError> {
        let mut headers = Vec::new();
        if let Some(reference) = &self.key_ref {
            let key = open_key(&self.secrets, reference).await?;
            headers.push((AUTHORIZATION, format!("Bearer {key}")));
        }
        let link = format!("{}{path}", self.address);
        self.client.post(&link, &headers, body, stop).await
    }
}

#[async_trait]
impl AiProvider for OpenAiForm {
    async fn ask(&self, question: &Question, stop: Stop) -> Result<Answer, AiError> {
        let mut body = json!({
            "model": self.model,
            "messages": [
                {"role": "system", "content": question.system},
                {"role": "user", "content": question.text},
            ],
        });
        if let Some(schema) = &question.schema {
            body["response_format"] = json!({
                "type": "json_schema",
                "json_schema": {"name": question.purpose, "schema": schema, "strict": true},
            });
        }
        let reply = self.send("/chat/completions", &body, stop).await?;
        Ok(Answer {
            text: text_at(&reply, "/choices/0/message/content")?,
            input_tokens: count_at(&reply, "/usage/prompt_tokens")?,
            output_tokens: count_at(&reply, "/usage/completion_tokens")?,
        })
    }

    async fn embed(&self, texts: &[String], stop: Stop) -> Result<Vec<Vec<f32>>, AiError> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        let body = json!({"model": self.model, "input": texts});
        let reply = self.send("/embeddings", &body, stop).await?;
        vectors(&reply, texts.len())
    }
}

/// The vectors of the answer, when there is one for every text.
fn vectors(reply: &Value, wanted: usize) -> Result<Vec<Vec<f32>>, AiError> {
    reply
        .get("data")
        .and_then(Value::as_array)
        .and_then(|items| {
            items
                .iter()
                .map(|item| item.get("embedding").and_then(floats))
                .collect::<Option<Vec<_>>>()
        })
        .filter(|all| all.len() == wanted)
        .ok_or(AiError::BadAnswer)
}

fn floats(value: &Value) -> Option<Vec<f32>> {
    value
        .as_array()?
        .iter()
        .map(|number| number.as_f64().map(|float| float as f32))
        .collect()
}
