use std::{ops::Add, time::Duration};

use serde::de::DeserializeOwned;

use crate::{LlmError, ModelId, Provider, Tier};

/// Token counts with a fixed meaning for every provider (metering relies on it):
///
/// - `input_tokens`: all prompt tokens, including cached ones.
/// - `cached_input_tokens`: the part of `input_tokens` served from the provider cache
///   (Anthropic: the adapter reports `input + cache_read + cache_creation` as `input_tokens`
///   and `cache_read` as cached). Always `<= input_tokens`; 0 when not reported.
/// - `output_tokens`: all generated tokens, including reasoning ones.
/// - `cache_write_tokens`: the part of `input_tokens` written to the provider cache at a
///   (usually higher) write price; only Anthropic reports it, 0 elsewhere. Disjoint from
///   `cached_input_tokens`: `cached + cache_write <= input`.
/// - `reasoning_tokens`: the part of `output_tokens` spent on thinking (Gemini `thoughts` are
///   added to both; Anthropic does not report it, so 0). Always `<= output_tokens`.
///
/// Cost = `(input - cached - cache_write) * input_price`, plus `cached * cached_price`, plus
/// `cache_write * cache_write_price`, plus `output * output_price`;
/// never add cached or reasoning tokens on top of input/output.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Usage {
    pub input_tokens: u32,
    pub output_tokens: u32,
    pub cached_input_tokens: u32,
    pub reasoning_tokens: u32,
    pub cache_write_tokens: u32,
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
            cache_write_tokens: self
                .cache_write_tokens
                .saturating_add(rhs.cache_write_tokens),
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
    /// Set when the primary provider failed and the tier's fallback served this answer:
    /// `provider`/`model` above are the fallback's, this says what failed first.
    pub fallback: Option<FallbackInfo>,
}

/// Why a response came from the fallback instead of the primary target.
#[derive(Debug, Clone, PartialEq)]
pub struct FallbackInfo {
    pub primary_provider: Provider,
    pub primary_model: ModelId,
    pub primary_error: LlmError,
}

impl LlmResponse {
    /// Response as an adapter builds it: `tier`, `model`, `latency` and `prompt_version` are
    /// filled by the adapter's `complete` after parsing.
    pub(crate) fn parsed(
        provider: Provider,
        text: String,
        usage: Usage,
        response_id: Option<String>,
        finish_reason: FinishReason,
    ) -> Self {
        Self {
            text,
            usage,
            latency: Duration::ZERO,
            tier: Tier::World,
            provider,
            model: ModelId::new(""),
            response_id,
            finish_reason,
            prompt_version: None,
            fallback: None,
        }
    }

    /// Parses `text` as JSON into `T`. Fails with [`LlmError::Parse`] (message without the body).
    pub fn json<T: DeserializeOwned>(&self) -> Result<T, LlmError> {
        serde_json::from_str(&self.text).map_err(|e| LlmError::Parse(e.to_string()))
    }
}
