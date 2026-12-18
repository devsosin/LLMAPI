//! Anthropic Messages API adapter (`POST /v1/messages`).

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    ApiKey, FinishReason, LlmClient, LlmError, LlmRequest, LlmResponse, Provider, Role, Thinking,
    ThinkingMode, Tier, TierModels, Usage,
    http::{DEFAULT_TIMEOUT, Http},
};

const DEFAULT_BASE_URL: &str = "https://api.anthropic.com";
const API_VERSION: &str = "2023-06-01";
/// `max_tokens` is required by the API; used when the request sets none.
const DEFAULT_MAX_TOKENS: u32 = 16_384;
/// Extended thinking needs a budget of at least this many tokens.
const MIN_THINKING_BUDGET: u32 = 1_024;

/// [`LlmClient`] for the Anthropic Messages API. Structured output uses
/// `output_config.format`; [`Thinking`] maps per [`ThinkingMode`] (default
/// `Level` = adaptive thinking + effort; `Budget` for Claude 4.5 and earlier, optionally per tier).
#[derive(Debug, Clone)]
pub struct AnthropicClient {
    http: Http,
    key: ApiKey,
    models: TierModels,
    default_max_tokens: u32,
    api_version: String,
    mode: ThinkingMode,
    tier_modes: HashMap<Tier, ThinkingMode>,
}

impl AnthropicClient {
    pub fn new(key: ApiKey, models: TierModels) -> Self {
        Self {
            http: Http::new(DEFAULT_BASE_URL, DEFAULT_TIMEOUT),
            key,
            models,
            default_max_tokens: DEFAULT_MAX_TOKENS,
            api_version: API_VERSION.to_owned(),
            mode: ThinkingMode::default(),
            tier_modes: HashMap::new(),
        }
    }

    /// Reads `ANTHROPIC_API_KEY`.
    pub fn from_env(models: TierModels) -> Result<Self, LlmError> {
        Ok(Self::new(
            ApiKey::from_env_for(Provider::Anthropic)?,
            models,
        ))
    }

    /// Points the client at another server (a local mock in tests, a proxy).
    pub fn with_base_url(mut self, base_url: &str) -> Self {
        self.http.set_base_url(base_url);
        self
    }

    /// Default per-call deadline; a request's own `timeout` wins.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.http.timeout = timeout;
        self
    }

    /// Thinking mode for every tier without its own (see [`Self::with_tier_thinking_mode`]).
    pub fn with_thinking_mode(mut self, mode: ThinkingMode) -> Self {
        self.mode = mode;
        self
    }

    /// Thinking mode for one tier, for tiers whose models are of different generations.
    pub fn with_tier_thinking_mode(mut self, tier: Tier, mode: ThinkingMode) -> Self {
        self.tier_modes.insert(tier, mode);
        self
    }

    /// Overrides the `anthropic-version` header (default `2023-06-01`).
    pub fn with_api_version(mut self, version: &str) -> Self {
        self.api_version = version.to_owned();
        self
    }

    /// `max_tokens` sent when a request has no `max_output_tokens`.
    pub fn with_default_max_tokens(mut self, n: u32) -> Self {
        self.default_max_tokens = n;
        self
    }
}

#[async_trait::async_trait]
impl LlmClient for AnthropicClient {
    async fn complete(&self, req: LlmRequest) -> Result<LlmResponse, LlmError> {
        let model = self.models.require(req.tier)?.clone();
        let mode = self.tier_modes.get(&req.tier).copied().unwrap_or(self.mode);
        let body = build_body(model.as_str(), &req, self.default_max_tokens, mode)?;
        let started = Instant::now();
        let text = self
            .http
            .post_json(
                "/v1/messages",
                &[
                    ("x-api-key", self.key.expose()),
                    ("anthropic-version", self.api_version.as_str()),
                ],
                &body,
                req.effective_timeout(),
            )
            .await?;
        let mut resp = parse_response(&text)?;
        resp.latency = started.elapsed();
        resp.tier = req.tier;
        resp.model = model;
        resp.prompt_version = req.prompt_version;
        Ok(resp)
    }
}

fn build_body(
    model: &str,
    req: &LlmRequest,
    default_max: u32,
    mode: ThinkingMode,
) -> Result<Value, LlmError> {
    let max_tokens = req.max_output_tokens.unwrap_or(default_max);
    let messages: Vec<Value> = req
        .messages
        .iter()
        .map(|m| {
            let role = match m.role {
                Role::User => "user",
                Role::Assistant => "assistant",
            };
            json!({"role": role, "content": m.content})
        })
        .collect();
    let mut body = json!({"model": model, "max_tokens": max_tokens, "messages": messages});
    if let Some(system) = &req.system {
        body["system"] = json!(system);
    }
    let mut output_config = serde_json::Map::new();
    if let Some(t) = req.thinking {
        match mode {
            ThinkingMode::Level => {
                body["thinking"] = json!({"type": "adaptive"});
                let effort = match t {
                    Thinking::Minimal | Thinking::Low => "low",
                    Thinking::Medium => "medium",
                    Thinking::High => "high",
                };
                output_config.insert("effort".into(), json!(effort));
            }
            ThinkingMode::Budget => {
                let want = match t {
                    Thinking::Minimal => 1_024,
                    Thinking::Low => 2_048,
                    Thinking::Medium => 4_096,
                    Thinking::High => 8_192,
                };
                // the budget must stay below max_tokens
                let budget = want.min(max_tokens.saturating_sub(1));
                if budget < MIN_THINKING_BUDGET {
                    return Err(LlmError::InvalidRequest(format!(
                        "max_output_tokens {max_tokens} is too small for extended thinking (needs > {MIN_THINKING_BUDGET})"
                    )));
                }
                body["thinking"] = json!({"type": "enabled", "budget_tokens": budget});
            }
        }
    }
    if let Some(s) = &req.json_schema {
        output_config.insert(
            "format".into(),
            json!({"type": "json_schema", "schema": s.schema}),
        );
    }
    if !output_config.is_empty() {
        body["output_config"] = Value::Object(output_config);
    }
    Ok(body)
}

#[derive(Deserialize)]
struct RawResponse {
    id: Option<String>,
    #[serde(default)]
    content: Vec<RawBlock>,
    stop_reason: Option<String>,
    usage: Option<RawUsage>,
}

#[derive(Deserialize)]
struct RawOutputDetails {
    #[serde(default)]
    thinking_tokens: u32,
}

#[derive(Deserialize)]
struct RawBlock {
    #[serde(rename = "type")]
    kind: Option<String>,
    text: Option<String>,
}

#[derive(Deserialize)]
struct RawUsage {
    #[serde(default)]
    input_tokens: u32,
    #[serde(default)]
    output_tokens: u32,
    #[serde(default)]
    cache_creation_input_tokens: u32,
    #[serde(default)]
    cache_read_input_tokens: u32,
    output_tokens_details: Option<RawOutputDetails>,
}

/// Parses a Messages body. The caller adds tier, model and latency.
fn parse_response(body: &str) -> Result<LlmResponse, LlmError> {
    let raw: RawResponse =
        serde_json::from_str(body).map_err(|e| LlmError::Parse(format!("messages body: {e}")))?;

    let text: String = raw
        .content
        .iter()
        .filter(|b| b.kind.as_deref() == Some("text"))
        .filter_map(|b| b.text.as_deref())
        .collect();
    let stop = raw.stop_reason.as_deref();
    if stop == Some("refusal") {
        return Err(LlmError::Refused("model declined to answer".into()));
    }
    let finish_reason = match stop {
        Some("end_turn" | "stop_sequence") | None => FinishReason::Stop,
        // `model_context_window_exceeded`: the answer was cut by the context window
        Some("max_tokens" | "model_context_window_exceeded") => FinishReason::MaxTokens,
        // `tool_use`, `pause_turn`, and values added later
        Some(_) => FinishReason::Other,
    };
    if text.is_empty() && finish_reason != FinishReason::MaxTokens {
        return Err(LlmError::Parse("response has no text block".into()));
    }
    // Anthropic's `input_tokens` excludes cached prompt tokens; fold them in so that
    // `cached_input_tokens` is a subset of `input_tokens` like on the other providers.
    let usage = raw
        .usage
        .map(|u| Usage {
            input_tokens: u
                .input_tokens
                .saturating_add(u.cache_read_input_tokens)
                .saturating_add(u.cache_creation_input_tokens),
            output_tokens: u.output_tokens,
            cached_input_tokens: u.cache_read_input_tokens,
            // `output_tokens` already includes thinking; `thinking_tokens` is its breakdown
            reasoning_tokens: u
                .output_tokens_details
                .map_or(0, |d| d.thinking_tokens)
                .min(u.output_tokens),
            cache_write_tokens: u.cache_creation_input_tokens,
        })
        .unwrap_or_default();

    Ok(LlmResponse::parsed(
        Provider::Anthropic,
        text,
        usage,
        raw.id,
        finish_reason,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const OK: &str = include_str!("../tests/fixtures/anthropic_ok.json");

    #[test]
    fn parses_text_blocks_skips_thinking_and_maps_usage() {
        let r = parse_response(OK).expect("parse");
        assert_eq!(r.text, "{\"action\":\"rest\"}");
        assert_eq!(r.response_id.as_deref(), Some("msg_fixture1"));
        assert_eq!(
            r.usage,
            Usage {
                input_tokens: 130,
                output_tokens: 50,
                cached_input_tokens: 80,
                reasoning_tokens: 12,
                cache_write_tokens: 30,
            }
        );
    }

    #[test]
    fn refusal_truncation_and_garbage() {
        assert!(matches!(
            parse_response(r#"{"stop_reason":"refusal","content":[]}"#),
            Err(LlmError::Refused(_))
        ));
        let cut = parse_response(
            r#"{"stop_reason":"max_tokens","content":[{"type":"text","text":"{\"a"}],"extra":1}"#,
        )
        .expect("parse");
        assert_eq!(cut.finish_reason, FinishReason::MaxTokens);
        assert!(matches!(parse_response("[]"), Err(LlmError::Parse(_))));
        assert!(matches!(
            parse_response(r#"{"stop_reason":"end_turn","content":[]}"#),
            Err(LlmError::Parse(_))
        ));
    }
}
