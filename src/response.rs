use std::{ops::Add, time::Duration};

use serde::de::DeserializeOwned;

use crate::{LlmError, ModelId, Provider, Tier};

/// Token counts. `cached_input_tokens` and `reasoning_tokens` are subsets already
/// counted in `input_tokens` / `output_tokens` where the provider reports them, else 0.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Usage {
    pub input_tokens: u32,
    pub output_tokens: u32,
    pub cached_input_tokens: u32,
    pub reasoning_tokens: u32,
}

impl Usage {
    pub fn total_tokens(&self) -> u32 {
        self.input_tokens.saturating_add(self.output_tokens)
    }
}

impl Add for Usage {
    type Output = Usage;

    fn add(self, rhs: Usage) -> Usage {
        Usage {
            input_tokens: self.input_tokens.saturating_add(rhs.input_tokens),
            output_tokens: self.output_tokens.saturating_add(rhs.output_tokens),
            cached_input_tokens: self
                .cached_input_tokens
                .saturating_add(rhs.cached_input_tokens),
            reasoning_tokens: self.reasoning_tokens.saturating_add(rhs.reasoning_tokens),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinishReason {
    Stop,
    /// Cut by `max_output_tokens`; structured output may be incomplete JSON.
    MaxTokens,
    Other,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LlmResponse {
    /// Answer text; the JSON document when a schema was requested.
    pub text: String,
    pub usage: Usage,
    pub latency: Duration,
    pub tier: Tier,
    pub provider: Provider,
    pub model: ModelId,
    pub response_id: Option<String>,
    pub finish_reason: FinishReason,
    pub prompt_version: Option<String>,
}

impl LlmResponse {
    /// Parses `text` as JSON into `T`. Fails with [`LlmError::Parse`] (message without the body).
    pub fn json<T: DeserializeOwned>(&self) -> Result<T, LlmError> {
        serde_json::from_str(&self.text).map_err(|e| LlmError::Parse(e.to_string()))
    }
}
