use std::{collections::VecDeque, sync::Mutex, time::Duration};

use crate::{
    FinishReason, LlmClient, LlmError, LlmRequest, LlmResponse, ModelId, Provider, Usage,
    hash::request_key, mock_schema::minimal_value,
};

/// Client for tests. Two ways to use it, combinable:
///
/// - **Scripted**: `push*` queues results returned in order.
/// - **Deterministic**: after [`MockClient::deterministic`], an empty queue yields an answer
///   derived from the request hash (same request, same text, any run). With a JSON schema
///   the text is the smallest JSON value satisfying the schema (required properties only,
///   `minItems`, `enum`/`const`, `minimum`, `minLength`, local `$ref`, first `oneOf`/`anyOf`),
///   otherwise `mock:<hash8>`.
///
/// Injection options apply to every call: [`with_delay`](Self::with_delay),
/// [`with_error`](Self::with_error), [`with_malformed_output`](Self::with_malformed_output).
/// Every request is recorded.
#[derive(Default)]
pub struct MockClient {
    queue: Mutex<VecDeque<Result<LlmResponse, LlmError>>>,
    seen: Mutex<Vec<LlmRequest>>,
    deterministic: bool,
    delay: Option<Duration>,
    error: Option<LlmError>,
    malformed: bool,
}

impl MockClient {
    pub fn new() -> Self {
        Self::default()
    }

    /// Answers from the request hash when the queue is empty.
    pub fn deterministic() -> Self {
        Self {
            deterministic: true,
            ..Self::default()
        }
    }

    /// Waits this long before every answer (to test timeouts and cancellation).
    pub fn with_delay(mut self, delay: Duration) -> Self {
        self.delay = Some(delay);
        self
    }

    /// Fails every call with `err` (queued results are not consumed).
    pub fn with_error(mut self, err: LlmError) -> Self {
        self.error = Some(err);
        self
    }

    /// Makes deterministic answers invalid JSON, to test the caller's parse-failure path.
    pub fn with_malformed_output(mut self) -> Self {
        self.malformed = true;
        self
    }

    pub fn push(&self, result: Result<LlmResponse, LlmError>) -> &Self {
        lock(&self.queue).push_back(result);
        self
    }

    /// Queues a successful answer with the given text and zero usage.
    pub fn push_text(&self, text: &str) -> &Self {
        self.push(Ok(answer(text.to_owned(), Usage::default())))
    }

    pub fn push_error(&self, err: LlmError) -> &Self {
        self.push(Err(err))
    }

    /// Requests received so far.
    pub fn requests(&self) -> Vec<LlmRequest> {
        lock(&self.seen).clone()
    }

    fn generate(&self, req: &LlmRequest) -> LlmResponse {
        let short: String = request_key(req, None).chars().take(8).collect();
        let text = if self.malformed {
            format!("{{not json {short}")
        } else if let Some(schema) = &req.json_schema {
            minimal_value(&schema.schema, &schema.schema, 0).to_string()
        } else {
            format!("mock:{short}")
        };
        // rough, deterministic token counts: 1 token per 4 chars
        let prompt_chars = req.system.as_deref().map_or(0, str::len)
            + req.messages.iter().map(|m| m.content.len()).sum::<usize>();
        let usage = Usage {
            input_tokens: tokens(prompt_chars),
            output_tokens: tokens(text.len()),
            cached_input_tokens: 0,
            reasoning_tokens: 0,
            cache_write_tokens: 0,
        };
        answer(text, usage)
    }
}

fn tokens(chars: usize) -> u32 {
    u32::try_from(chars.div_ceil(4).max(1)).unwrap_or(u32::MAX)
}

fn answer(text: String, usage: Usage) -> LlmResponse {
    LlmResponse {
        text,
        usage,
        latency: Duration::ZERO,
        tier: crate::Tier::Npc,
        provider: Provider::OpenAi,
        model: ModelId::new("mock"),
        response_id: None,
        finish_reason: FinishReason::Stop,
        prompt_version: None,
        fallback: None,
    }
}

#[async_trait::async_trait]
impl LlmClient for MockClient {
    async fn complete(&self, req: LlmRequest) -> Result<LlmResponse, LlmError> {
        lock(&self.seen).push(req.clone());
        if let Some(d) = self.delay {
            tokio::time::sleep(d).await;
        }
        if let Some(e) = &self.error {
            return Err(e.clone());
        }
        let next = lock(&self.queue).pop_front();
        let result = match next {
            Some(r) => r,
            None if self.deterministic => Ok(self.generate(&req)),
            None => Err(LlmError::Config("MockClient queue is empty".into())),
        };
        result.map(|mut r| {
            r.tier = req.tier;
            r.prompt_version = req.prompt_version;
            r
        })
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}
