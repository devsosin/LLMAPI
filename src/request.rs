use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::Tier;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    pub role: Role,
    pub content: String,
}

/// Provider-neutral reasoning effort. Adapters map it to the closest supported value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Thinking {
    Minimal,
    Low,
    Medium,
    High,
}

/// How [`Thinking`] is expressed to the provider. Which one a model accepts depends on the
/// model, so it is configured, never guessed from the model name.
///
/// - `Level` (default): named level. Anthropic `thinking: {type: adaptive}` + `output_config.effort`
///   (Claude 4.6+; 4.7 and later reject `Budget`), Gemini `thinkingConfig.thinkingLevel` (Gemini 3+).
/// - `Budget`: token budget. Anthropic `thinking: {type: enabled, budget_tokens}` (Claude 4.5 and
///   earlier reject `Level`), Gemini `thinkingConfig.thinkingBudget` (2.5 series).
///
/// OpenAI always uses `reasoning.effort` and ignores this.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThinkingMode {
    #[default]
    Level,
    Budget,
}

/// JSON Schema the answer must follow (structured output).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JsonSchema {
    /// Identifier required by OpenAI only (letters, digits, `_`, `-`); Gemini and Anthropic ignore it.
    pub name: String,
    pub schema: Value,
}

impl JsonSchema {
    pub fn new(name: impl Into<String>, schema: Value) -> Self {
        Self {
            name: name.into(),
            schema,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct LlmRequest {
    pub tier: Tier,
    pub system: Option<String>,
    pub messages: Vec<Message>,
    pub json_schema: Option<JsonSchema>,
    pub max_output_tokens: Option<u32>,
    pub thinking: Option<Thinking>,
    /// Per-call deadline; `None` uses the client default.
    pub timeout: Option<Duration>,
    /// Absolute deadline for this call. Each provider attempt gets `min(timeout, time left)`.
    pub deadline: Option<Instant>,
    /// Caller's prompt version label, echoed back on the response for logs and replay keys.
    pub prompt_version: Option<String>,
}

impl LlmRequest {
    pub fn new(tier: Tier) -> Self {
        Self {
            tier,
            system: None,
            messages: Vec::new(),
            json_schema: None,
            max_output_tokens: None,
            thinking: None,
            timeout: None,
            deadline: None,
            prompt_version: None,
        }
    }

    pub fn system(mut self, text: impl Into<String>) -> Self {
        self.system = Some(text.into());
        self
    }

    pub fn user(mut self, text: impl Into<String>) -> Self {
        self.messages.push(Message {
            role: Role::User,
            content: text.into(),
        });
        self
    }

    pub fn assistant(mut self, text: impl Into<String>) -> Self {
        self.messages.push(Message {
            role: Role::Assistant,
            content: text.into(),
        });
        self
    }

    pub fn json_schema(mut self, schema: JsonSchema) -> Self {
        self.json_schema = Some(schema);
        self
    }

    pub fn max_output_tokens(mut self, n: u32) -> Self {
        self.max_output_tokens = Some(n);
        self
    }

    pub fn thinking(mut self, thinking: Thinking) -> Self {
        self.thinking = Some(thinking);
        self
    }

    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }

    /// Sets an absolute deadline; a fallback attempt only gets the time that is left.
    pub fn deadline(mut self, deadline: Instant) -> Self {
        self.deadline = Some(deadline);
        self
    }

    /// Time budget for one provider attempt: the smaller of `timeout` and the time until
    /// `deadline`. `None` when neither is set (client default applies).
    pub fn effective_timeout(&self) -> Option<Duration> {
        let left = self
            .deadline
            .map(|d| d.saturating_duration_since(Instant::now()));
        match (self.timeout, left) {
            (Some(t), Some(l)) => Some(t.min(l)),
            (t, l) => t.or(l),
        }
    }

    pub fn prompt_version(mut self, version: impl Into<String>) -> Self {
        self.prompt_version = Some(version.into());
        self
    }
}
