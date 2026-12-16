use core::fmt;

use crate::{LlmError, Provider};

/// API key that never shows its value in `Debug`/`Display`.
#[derive(Clone)]
pub struct ApiKey(String);

impl ApiKey {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// Reads a key from an environment variable. The error names the variable, never a value.
    pub fn from_env(var: &str) -> Result<Self, LlmError> {
        match std::env::var(var) {
            Ok(v) if !v.trim().is_empty() => Ok(Self(v)),
            _ => Err(LlmError::Config(format!(
                "environment variable {var} is not set"
            ))),
        }
    }

    /// Reads the conventional variable of `provider` (`OPENAI_API_KEY`, `GOOGLE_API_KEY`, `ANTHROPIC_API_KEY`).
    pub fn from_env_for(provider: Provider) -> Result<Self, LlmError> {
        Self::from_env(provider.env_var())
    }

    /// The raw value, for building an auth header. Do not log it.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ApiKey(<redacted>)")
    }
}
