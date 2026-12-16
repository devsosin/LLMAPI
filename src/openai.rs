//! OpenAI Responses API adapter (`POST /v1/responses`).

use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    ApiKey, FinishReason, LlmClient, LlmError, LlmRequest, LlmResponse, Provider, Role, Thinking,
    TierModels, Usage,
    http::{DEFAULT_TIMEOUT, Http},
};

const DEFAULT_BASE_URL: &str = "https://api.openai.com";

/// [`LlmClient`] for the OpenAI Responses API. Structured output uses `text.format`,
/// reasoning effort uses `reasoning.effort`.
#[derive(Debug, Clone)]
pub struct OpenAiClient {
    http: Http,
    key: ApiKey,
    models: TierModels,
}

impl OpenAiClient {
    pub fn new(key: ApiKey, models: TierModels) -> Self {
        Self {
            http: Http::new(DEFAULT_BASE_URL, DEFAULT_TIMEOUT),
            key,
            models,
        }
    }

    /// Reads `OPENAI_API_KEY`.
    pub fn from_env(models: TierModels) -> Result<Self, LlmError> {
        Ok(Self::new(ApiKey::from_env_for(Provider::OpenAi)?, models))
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
impl LlmClient for OpenAiClient {
    async fn complete(&self, req: LlmRequest) -> Result<LlmResponse, LlmError> {
        let model = self.models.require(req.tier)?.clone();
        let body = build_body(model.as_str(), &req);
        let auth = format!("Bearer {}", self.key.expose());
        let started = Instant::now();
        let text = self
            .http
            .post_json(
                "/v1/responses",
                &[("authorization", auth.as_str())],
                &body,
                req.timeout,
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

fn build_body(model: &str, req: &LlmRequest) -> Value {
    let input: Vec<Value> = req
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
    let mut body = json!({"model": model, "input": input, "store": false});
    if let Some(system) = &req.system {
        body["instructions"] = json!(system);
    }
    if let Some(n) = req.max_output_tokens {
        body["max_output_tokens"] = json!(n);
    }
    if let Some(t) = req.thinking {
        let effort = match t {
            Thinking::Minimal => "minimal",
            Thinking::Low => "low",
            Thinking::Medium => "medium",
            Thinking::High => "high",
        };
        body["reasoning"] = json!({"effort": effort});
    }
    if let Some(s) = &req.json_schema {
        body["text"] = json!({"format": {
            "type": "json_schema",
            "name": s.name,
            "schema": s.schema,
            "strict": true,
        }});
    }
    body
}

#[derive(Deserialize)]
struct RawResponse {
    id: Option<String>,
    status: Option<String>,
    error: Option<RawError>,
    incomplete_details: Option<RawIncomplete>,
    #[serde(default)]
    output: Vec<RawItem>,
    usage: Option<RawUsage>,
}

#[derive(Deserialize)]
struct RawError {
    message: Option<String>,
}

#[derive(Deserialize)]
struct RawIncomplete {
    reason: Option<String>,
}

#[derive(Deserialize)]
struct RawItem {
    #[serde(rename = "type")]
    kind: Option<String>,
    #[serde(default)]
    content: Vec<RawContent>,
}

#[derive(Deserialize)]
struct RawContent {
    #[serde(rename = "type")]
    kind: Option<String>,
    text: Option<String>,
    refusal: Option<String>,
}

#[derive(Deserialize)]
struct RawUsage {
    #[serde(default)]
    input_tokens: u32,
    #[serde(default)]
    output_tokens: u32,
    input_tokens_details: Option<RawInputDetails>,
    output_tokens_details: Option<RawOutputDetails>,
}

#[derive(Deserialize)]
struct RawInputDetails {
    #[serde(default)]
    cached_tokens: u32,
}

#[derive(Deserialize)]
struct RawOutputDetails {
    #[serde(default)]
    reasoning_tokens: u32,
}

/// Parses a Responses body. Fills provider-side fields; the caller adds tier, model and latency.
fn parse_response(body: &str) -> Result<LlmResponse, LlmError> {
    let raw: RawResponse =
        serde_json::from_str(body).map_err(|e| LlmError::Parse(format!("responses body: {e}")))?;

    if raw.status.as_deref() == Some("failed") {
        let msg = raw.error.and_then(|e| e.message).unwrap_or_default();
        return Err(LlmError::Server(msg));
    }
    let incomplete = raw
        .incomplete_details
        .as_ref()
        .and_then(|d| d.reason.as_deref());
    if incomplete == Some("content_filter") {
        return Err(LlmError::Filtered("response cut by content filter".into()));
    }

    let mut text = String::new();
    let mut refusal = None;
    for item in raw
        .output
        .iter()
        .filter(|i| i.kind.as_deref() == Some("message"))
    {
        for c in &item.content {
            match c.kind.as_deref() {
                Some("output_text") => text.push_str(c.text.as_deref().unwrap_or_default()),
                Some("refusal") => refusal = c.refusal.clone().or(refusal),
                _ => {}
            }
        }
    }
    if text.is_empty() {
        if let Some(r) = refusal {
            return Err(LlmError::Refused(r));
        }
        if incomplete != Some("max_output_tokens") {
            return Err(LlmError::Parse("response has no output text".into()));
        }
    }

    let finish_reason = match (raw.status.as_deref(), incomplete) {
        (Some("incomplete"), Some("max_output_tokens")) => FinishReason::MaxTokens,
        (Some("incomplete"), _) => FinishReason::Other,
        _ => FinishReason::Stop,
    };
    let usage = raw
        .usage
        .map(|u| Usage {
            input_tokens: u.input_tokens,
            output_tokens: u.output_tokens,
            cached_input_tokens: u.input_tokens_details.map_or(0, |d| d.cached_tokens),
            reasoning_tokens: u.output_tokens_details.map_or(0, |d| d.reasoning_tokens),
            cache_write_tokens: 0,
        })
        .unwrap_or_default();

    Ok(LlmResponse {
        text,
        usage,
        latency: Duration::ZERO,
        tier: crate::Tier::World,
        provider: Provider::OpenAi,
        model: crate::ModelId::new(""),
        response_id: raw.id,
        finish_reason,
        prompt_version: None,
        fallback: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const OK: &str = include_str!("../tests/fixtures/openai_ok.json");

    #[test]
    fn parses_message_after_reasoning_item_and_usage() {
        let r = parse_response(OK).expect("parse");
        assert_eq!(r.text, "{\"action\":\"rest\"}");
        assert_eq!(r.response_id.as_deref(), Some("resp_fixture1"));
        assert_eq!(r.finish_reason, FinishReason::Stop);
        assert_eq!(
            r.usage,
            Usage {
                input_tokens: 120,
                output_tokens: 40,
                cached_input_tokens: 64,
                reasoning_tokens: 25,
                cache_write_tokens: 0,
            }
        );
    }

    #[test]
    fn unknown_fields_and_missing_usage_are_tolerated() {
        let r = parse_response(
            r#"{"status":"completed","weird":1,"output":[{"type":"message","annotations":[1],"content":[{"type":"output_text","text":"hi","logprobs":[{"a":1}]}]}]}"#,
        )
        .expect("parse");
        assert_eq!(r.text, "hi");
        assert_eq!(r.usage, Usage::default());
    }

    #[test]
    fn refusal_incomplete_and_garbage() {
        let refused = parse_response(
            r#"{"status":"completed","output":[{"type":"message","content":[{"type":"refusal","refusal":"no"}]}]}"#,
        );
        assert_eq!(refused.unwrap_err(), LlmError::Refused("no".into()));
        let cut = parse_response(
            r#"{"status":"incomplete","incomplete_details":{"reason":"max_output_tokens"},"output":[{"type":"message","content":[{"type":"output_text","text":"{\"a\""}]}]}"#,
        )
        .expect("parse");
        assert_eq!(cut.finish_reason, FinishReason::MaxTokens);
        assert!(matches!(parse_response("nope"), Err(LlmError::Parse(_))));
        assert!(matches!(
            parse_response(r#"{"status":"completed","output":[]}"#),
            Err(LlmError::Parse(_))
        ));
    }
}
