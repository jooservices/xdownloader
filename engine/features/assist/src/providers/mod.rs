//! The AI providers: one trait, two forms of speaking to a server.
mod anthropic;
mod openai_form;
mod wire;

use async_trait::async_trait;
use serde_json::Value;
use std::sync::Arc;
use xd_core::control::{Secrets, Stop};

pub use anthropic::AnthropicForm;
pub use openai_form::OpenAiForm;

/// What the AI said, and what it cost.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    /// The text of the answer.
    pub text: String,
    /// Tokens the server counted for the question.
    pub input_tokens: u32,
    /// Tokens the server counted for the answer.
    pub output_tokens: u32,
}

/// What to ask.
#[derive(Clone, Debug, PartialEq)]
pub struct Question {
    /// What the answer is for, such as `rename`; it names the schema.
    pub purpose: &'static str,
    /// The rules for the AI.
    pub system: String,
    /// The question.
    pub text: String,
    /// When set, the answer must be JSON of this form.
    pub schema: Option<Value>,
}

/// Why there is no answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AiError {
    /// The AI is switched off: `assist.off`.
    Off,
    /// Nobody answered within 60 seconds, or the connection is not possible: `assist.unreachable`.
    Unreachable,
    /// The server or the key store said no, with this status: `assist.refused`.
    Refused(u16),
    /// The server says too many requests: `assist.limit`.
    Limit,
    /// The answer cannot be read: `assist.bad_answer`.
    BadAnswer,
    /// There is no speech model: `assist.no_speech`.
    NoSpeech,
}

impl AiError {
    /// The stable code of the error.
    pub fn code(self) -> &'static str {
        match self {
            Self::Off => "assist.off",
            Self::Unreachable => "assist.unreachable",
            Self::Refused(_) => "assist.refused",
            Self::Limit => "assist.limit",
            Self::BadAnswer => "assist.bad_answer",
            Self::NoSpeech => "assist.no_speech",
        }
    }
}

/// An AI that can answer a question and turn texts into vectors. Other tickets never call it
/// directly: they call `ask_safely`.
#[async_trait]
pub trait AiProvider: Send + Sync {
    /// Asks one question. Ends at once when `stop` fires, and after 60 seconds at the latest.
    async fn ask(&self, question: &Question, stop: Stop) -> Result<Answer, AiError>;
    /// Turns each text into a vector, in the same order.
    async fn embed(&self, texts: &[String], stop: Stop) -> Result<Vec<Vec<f32>>, AiError>;
}

/// The text of the key a reference stands for; a key that cannot be opened is a refusal.
async fn open_key(secrets: &Arc<dyn Secrets>, reference: &str) -> Result<String, AiError> {
    secrets
        .open(reference)
        .await
        .map(|secret| secret.0)
        .map_err(|_| AiError::Refused(401))
}

/// A text at this JSON pointer.
fn text_at(value: &Value, pointer: &str) -> Result<String, AiError> {
    value
        .pointer(pointer)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or(AiError::BadAnswer)
}

/// A count at this JSON pointer.
fn count_at(value: &Value, pointer: &str) -> Result<u32, AiError> {
    value
        .pointer(pointer)
        .and_then(Value::as_u64)
        .and_then(|count| u32::try_from(count).ok())
        .ok_or(AiError::BadAnswer)
}
