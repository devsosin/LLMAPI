use crate::{LlmError, LlmRequest, LlmResponse};

/// One call interface for every provider. Object safe: store it as `Arc<dyn LlmClient>`.
///
/// Implementations must not retry on their own and must return the classified
/// [`LlmError`] so the caller decides about retries, budgets and circuit breaking.
#[async_trait::async_trait]
pub trait LlmClient: Send + Sync {
    /// Sends one request and returns text plus token usage.
    async fn complete(&self, req: LlmRequest) -> Result<LlmResponse, LlmError>;
}

/// Lets `Arc<dyn LlmClient>` (or `Arc<Router>`) be wrapped by [`MeteredClient`](crate::MeteredClient)
/// and [`RecordReplayClient`](crate::RecordReplayClient).
#[async_trait::async_trait]
impl<T: LlmClient + ?Sized> LlmClient for std::sync::Arc<T> {
    async fn complete(&self, req: LlmRequest) -> Result<LlmResponse, LlmError> {
        (**self).complete(req).await
    }
}
