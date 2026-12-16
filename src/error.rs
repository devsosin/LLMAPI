use std::time::Duration;

use thiserror::Error;

/// Classified failure. Messages never contain request bodies or keys.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum LlmError {
    #[error("authentication failed: {0}")]
    Auth(String),
    #[error("rate limited (retry after {retry_after:?})")]
    RateLimited { retry_after: Option<Duration> },
    #[error("request timed out")]
    Timeout,
    #[error("invalid request: {0}")]
    InvalidRequest(String),
    /// The model declined to answer.
    #[error("model refused: {0}")]
    Refused(String),
    /// A safety filter blocked the prompt or the answer.
    #[error("blocked by content filter: {0}")]
    Filtered(String),
    /// 5xx or provider overload.
    #[error("provider server error: {0}")]
    Server(String),
    /// The body or the structured output could not be parsed.
    #[error("could not parse response: {0}")]
    Parse(String),
    #[error("network error: {0}")]
    Network(String),
    /// The tier has no usable provider (not configured, key missing, adapter not compiled in).
    /// The server should run that tier as `AI_MODE=off`. Not retryable.
    #[error("unavailable: {0}")]
    Unavailable(String),
    /// Replay mode has no snapshot for this request. Record it once by hand (see README).
    #[error("no recording: {0}")]
    NoRecording(String),
    /// Missing key, unknown tier, adapter not compiled in, and similar setup problems.
    #[error("configuration error: {0}")]
    Config(String),
    /// The primary provider failed and the fallback failed too; both errors are kept.
    /// Retryable when the fallback's error is. `primary_error()` is what a circuit breaker counts.
    #[error("primary failed ({primary}); fallback failed ({fallback})")]
    FallbackFailed {
        primary: Box<LlmError>,
        fallback: Box<LlmError>,
    },
}

impl LlmError {
    /// Whether trying the same request again can reasonably succeed.
    pub fn is_retryable(&self) -> bool {
        match self {
            LlmError::FallbackFailed { fallback, .. } => fallback.is_retryable(),
            other => matches!(
                other,
                LlmError::RateLimited { .. }
                    | LlmError::Timeout
                    | LlmError::Server(_)
                    | LlmError::Network(_)
            ),
        }
    }

    /// The error of the primary provider: the first one of a [`LlmError::FallbackFailed`],
    /// otherwise `self`.
    pub fn primary_error(&self) -> &LlmError {
        match self {
            LlmError::FallbackFailed { primary, .. } => primary,
            other => other,
        }
    }

    /// Maps an HTTP error status to a class. `message` is the provider's error text.
    pub fn from_status(status: u16, retry_after: Option<Duration>, message: &str) -> Self {
        let message = truncate(message, 300);
        match status {
            401 | 403 => LlmError::Auth(message),
            429 => LlmError::RateLimited { retry_after },
            408 | 504 => LlmError::Timeout,
            500..=599 => LlmError::Server(message),
            _ => LlmError::InvalidRequest(message),
        }
    }
}

fn truncate(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

impl LlmError {
    /// Short stable name of the class (for metrics and logs).
    pub fn kind(&self) -> &'static str {
        match self {
            LlmError::Auth(_) => "auth",
            LlmError::RateLimited { .. } => "rate_limited",
            LlmError::Timeout => "timeout",
            LlmError::InvalidRequest(_) => "invalid_request",
            LlmError::Refused(_) => "refused",
            LlmError::Filtered(_) => "filtered",
            LlmError::Server(_) => "server",
            LlmError::Parse(_) => "parse",
            LlmError::Network(_) => "network",
            LlmError::Unavailable(_) => "unavailable",
            LlmError::NoRecording(_) => "no_recording",
            LlmError::Config(_) => "config",
            LlmError::FallbackFailed { .. } => "fallback_failed",
        }
    }
}
