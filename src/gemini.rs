//! Gemini `generateContent` adapter (`POST /v1beta/models/{model}:generateContent`).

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

const DEFAULT_BASE_URL: &str = "https://generativelanguage.googleapis.com";

/// [`LlmClient`] for the Gemini API. Structured output uses `responseMimeType` +
/// `responseJsonSchema`; [`Thinking`] maps per [`ThinkingMode`] (default `Level` = `thinkingLevel`, Gemini 3+;
/// `Budget` = `thinkingBudget` tokens 512 / 2048 / 8192 / 16384 for Minimal..High, the 2.5 series, optionally per tier).
#[derive(Debug, Clone)]
pub struct GeminiClient {
    http: Http,
    key: ApiKey,
    models: TierModels,
    mode: ThinkingMode,
    tier_modes: HashMap<Tier, ThinkingMode>,
}

impl GeminiClient {
    pub fn new(key: ApiKey, models: TierModels) -> Self {
        Self {
            http: Http::new(DEFAULT_BASE_URL, DEFAULT_TIMEOUT),
            key,
            models,
            mode: ThinkingMode::default(),
            tier_modes: HashMap::new(),
        }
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

    /// Reads `GOOGLE_API_KEY`.
    pub fn from_env(models: TierModels) -> Result<Self, LlmError> {
        Ok(Self::new(ApiKey::from_env_for(Provider::Gemini)?, models))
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
}

#[async_trait::async_trait]
impl LlmClient for GeminiClient {
    async fn complete(&self, req: LlmRequest) -> Result<LlmResponse, LlmError> {
        let model = self.models.require(req.tier)?.clone();
        if model.as_str().is_empty() || model.as_str().contains(['/', '?', ':']) {
            return Err(LlmError::Config("invalid Gemini model id".into()));
        }
        let mode = self.tier_modes.get(&req.tier).copied().unwrap_or(self.mode);
        let body = build_body(&req, mode);
        let path = format!("/v1beta/models/{}:generateContent", model.as_str());
        let started = Instant::now();
        let text = self
            .http
            .post_json(
                &path,
                &[("x-goog-api-key", self.key.expose())],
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

fn build_body(req: &LlmRequest, mode: ThinkingMode) -> Value {
    let contents: Vec<Value> = req
        .messages
        .iter()
        .map(|m| {
            let role = match m.role {
                Role::User => "user",
                Role::Assistant => "model",
            };
            json!({"role": role, "parts": [{"text": m.content}]})
        })
        .collect();
    let mut body = json!({"contents": contents});
    if let Some(system) = &req.system {
        body["systemInstruction"] = json!({"parts": [{"text": system}]});
    }
    let mut cfg = serde_json::Map::new();
    if let Some(n) = req.max_output_tokens {
        cfg.insert("maxOutputTokens".into(), json!(n));
    }
    if let Some(s) = &req.json_schema {
        cfg.insert("responseMimeType".into(), json!("application/json"));
        cfg.insert("responseJsonSchema".into(), s.schema.clone());
    }
    if let Some(t) = req.thinking {
        let thinking = match mode {
            ThinkingMode::Level => {
                let level = match t {
                    Thinking::Minimal => "MINIMAL",
                    Thinking::Low => "LOW",
                    Thinking::Medium => "MEDIUM",
                    Thinking::High => "HIGH",
                };
                json!({"thinkingLevel": level})
            }
            ThinkingMode::Budget => {
                let budget = match t {
                    Thinking::Minimal => 512,
                    Thinking::Low => 2_048,
                    Thinking::Medium => 8_192,
                    Thinking::High => 16_384,
                };
                json!({"thinkingBudget": budget})
            }
        };
        cfg.insert("thinkingConfig".into(), thinking);
    }
    if !cfg.is_empty() {
        body["generationConfig"] = Value::Object(cfg);
    }
    body
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawResponse {
    response_id: Option<String>,
    #[serde(default)]
    candidates: Vec<RawCandidate>,
    prompt_feedback: Option<RawFeedback>,
    usage_metadata: Option<RawUsage>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawCandidate {
    content: Option<RawContent>,
    finish_reason: Option<String>,
}

#[derive(Deserialize)]
struct RawContent {
    #[serde(default)]
    parts: Vec<RawPart>,
}

#[derive(Deserialize)]
struct RawPart {
    text: Option<String>,
    /// `true` for thought summaries, which are not part of the answer.
    #[serde(default)]
    thought: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawFeedback {
    block_reason: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawUsage {
    #[serde(default)]
    prompt_token_count: u32,
    #[serde(default)]
    candidates_token_count: u32,
    #[serde(default)]
    thoughts_token_count: u32,
    #[serde(default)]
    cached_content_token_count: u32,
}

/// Parses a `generateContent` body. The caller adds tier, model and latency.
fn parse_response(body: &str) -> Result<LlmResponse, LlmError> {
    let raw: RawResponse = serde_json::from_str(body)
        .map_err(|e| LlmError::Parse(format!("generateContent body: {e}")))?;

    if let Some(reason) = raw
        .prompt_feedback
        .as_ref()
        .and_then(|f| f.block_reason.as_deref())
        .filter(|r| *r != "BLOCK_REASON_UNSPECIFIED")
    {
        return Err(LlmError::Filtered(format!("prompt blocked: {reason}")));
    }
    let Some(cand) = raw.candidates.into_iter().next() else {
        return Err(LlmError::Parse("response has no candidates".into()));
    };
    let finish = cand.finish_reason.as_deref();
    if matches!(
        finish,
        Some(
            "SAFETY" | "BLOCKLIST" | "PROHIBITED_CONTENT" | "SPII" | "RECITATION" | "IMAGE_SAFETY"
        )
    ) {
        return Err(LlmError::Filtered(format!(
            "answer blocked: {}",
            finish.unwrap_or_default()
        )));
    }
    let finish_reason = match finish {
        Some("STOP") | None => FinishReason::Stop,
        Some("MAX_TOKENS") => FinishReason::MaxTokens,
        Some(_) => FinishReason::Other,
    };
    let text: String = cand
        .content
        .map(|c| c.parts)
        .unwrap_or_default()
        .into_iter()
        .filter(|p| !p.thought)
        .filter_map(|p| p.text)
        .collect();
    if text.is_empty() && finish_reason != FinishReason::MaxTokens {
        return Err(LlmError::Parse("response has no output text".into()));
    }
    let usage = raw
        .usage_metadata
        .map(|u| Usage {
            input_tokens: u.prompt_token_count,
            // thoughts are billed as output tokens
            output_tokens: u
                .candidates_token_count
                .saturating_add(u.thoughts_token_count),
            cached_input_tokens: u.cached_content_token_count,
            reasoning_tokens: u.thoughts_token_count,
            cache_write_tokens: 0,
        })
        .unwrap_or_default();

    Ok(LlmResponse::parsed(
        Provider::Gemini,
        text,
        usage,
        raw.response_id,
        finish_reason,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const OK: &str = include_str!("../tests/fixtures/gemini_ok.json");

    #[test]
    fn parses_text_skips_thoughts_and_maps_usage() {
        let r = parse_response(OK).expect("parse");
        assert_eq!(r.text, "{\"action\":\"rest\"}");
        assert_eq!(r.response_id.as_deref(), Some("resp-g1"));
        assert_eq!(
            r.usage,
            Usage {
                input_tokens: 100,
                output_tokens: 45,
                cached_input_tokens: 30,
                reasoning_tokens: 15,
                cache_write_tokens: 0,
            }
        );
    }

    #[test]
    fn blocks_empty_and_truncated() {
        assert!(matches!(
            parse_response(r#"{"promptFeedback":{"blockReason":"SAFETY"}}"#),
            Err(LlmError::Filtered(_))
        ));
        assert!(matches!(
            parse_response(r#"{"candidates":[{"finishReason":"SAFETY"}]}"#),
            Err(LlmError::Filtered(_))
        ));
        assert!(matches!(parse_response("{}"), Err(LlmError::Parse(_))));
        assert!(matches!(
            parse_response(r#"{"candidates":[{"finishReason":"STOP","content":{"parts":[]}}]}"#),
            Err(LlmError::Parse(_))
        ));
        let cut = parse_response(
            r#"{"candidates":[{"finishReason":"MAX_TOKENS","content":{"parts":[{"text":"{\"a"}]}}],"unknownField":1}"#,
        )
        .expect("parse");
        assert_eq!(cut.finish_reason, FinishReason::MaxTokens);
        assert_eq!(cut.usage, Usage::default());
    }
}
