//! Provider-agnostic async LLM client.
//!
//! Hold one [`LlmClient`] (e.g. `Arc<dyn LlmClient>`), build an [`LlmRequest`] for a
//! [`Tier`], and read text, token [`Usage`] and metadata from the [`LlmResponse`].
//! Provider failures are classified into [`LlmError`]; retry, budget and circuit
//! policy belong to the caller.
//!
//! API keys come from environment variables and are wrapped in [`ApiKey`], which
//! never prints its value.

#[cfg(feature = "anthropic")]
mod anthropic;
mod client;
mod config;
mod error;
#[cfg(feature = "gemini")]
mod gemini;
mod hash;
#[cfg(any(feature = "openai", feature = "anthropic", feature = "gemini"))]
#[allow(dead_code)] // each adapter feature uses a subset
mod http;
mod key;
mod meter;
mod mock;
mod mock_schema;
mod models;
#[cfg(feature = "openai")]
mod openai;
mod price;
mod replay;
mod request;
mod response;
mod router;
mod types;

#[deprecated(
    note = "pre-0.1 API; use `LlmClient`. Removed after the adapters are rebuilt (LLM-3..5)"
)]
pub mod legacy;

#[cfg(feature = "anthropic")]
pub use anthropic::AnthropicClient;
pub use client::LlmClient;
pub use config::{FallbackConfig, ProviderConfig, RouterConfig, TierConfig};
pub use error::LlmError;
#[cfg(feature = "gemini")]
pub use gemini::GeminiClient;
pub use hash::request_key;
pub use key::ApiKey;
pub use meter::{
    FallbackNote, MemoryMeter, Meter, MeterSnapshot, MeteredClient, Mode, Outcome, Totals,
    UsageRecord,
};
pub use mock::MockClient;
pub use models::TierModels;
#[cfg(feature = "openai")]
pub use openai::OpenAiClient;
pub use price::{ModelPrice, PriceTable};
pub use replay::{RecordReplayClient, ReplayMode};
pub use request::{JsonSchema, LlmRequest, Message, Role, Thinking};
pub use response::{FallbackInfo, FinishReason, LlmResponse, Usage};
pub use router::{Router, TierStatus};
pub use types::{ModelId, Provider, Tier};
