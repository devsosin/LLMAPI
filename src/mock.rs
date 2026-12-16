use std::{collections::VecDeque, sync::Mutex};

use crate::{FinishReason, LlmClient, LlmError, LlmRequest, LlmResponse, ModelId, Provider, Usage};

/// Scripted client for tests: returns queued results in order and records every request.
#[derive(Default)]
pub struct MockClient {
    queue: Mutex<VecDeque<Result<LlmResponse, LlmError>>>,
    seen: Mutex<Vec<LlmRequest>>,
}

impl MockClient {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&self, result: Result<LlmResponse, LlmError>) -> &Self {
        lock(&self.queue).push_back(result);
        self
    }

    /// Queues a successful answer with the given text and zero usage.
    pub fn push_text(&self, text: &str) -> &Self {
        self.push(Ok(LlmResponse {
            text: text.to_owned(),
            usage: Usage::default(),
            latency: std::time::Duration::ZERO,
            tier: crate::Tier::Npc,
            provider: Provider::OpenAi,
            model: ModelId::new("mock"),
            response_id: None,
            finish_reason: FinishReason::Stop,
            prompt_version: None,
        }))
    }

    pub fn push_error(&self, err: LlmError) -> &Self {
        self.push(Err(err))
    }

    /// Requests received so far.
    pub fn requests(&self) -> Vec<LlmRequest> {
        lock(&self.seen).clone()
    }
}

#[async_trait::async_trait]
impl LlmClient for MockClient {
    async fn complete(&self, req: LlmRequest) -> Result<LlmResponse, LlmError> {
        let tier = req.tier;
        let version = req.prompt_version.clone();
        lock(&self.seen).push(req);
        let next = lock(&self.queue).pop_front();
        match next {
            Some(Ok(mut r)) => {
                r.tier = tier;
                r.prompt_version = version;
                Ok(r)
            }
            Some(Err(e)) => Err(e),
            None => Err(LlmError::Config("MockClient queue is empty".into())),
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}
