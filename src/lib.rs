//! Provider-agnostic async LLM client.
//!
//! Hold one [`LlmClient`] (e.g. `Arc<dyn LlmClient>`), build an [`LlmRequest`] for a
//! [`Tier`], and read text, token [`Usage`] and metadata from the [`LlmResponse`].
//! Provider failures are classified into [`LlmError`]; retry, budget and circuit
//! policy belong to the caller.
//!
//! API keys come from environment variables and are wrapped in [`ApiKey`], which
//! never prints its value.

mod client;
mod error;
mod key;
mod mock;
mod request;
mod response;
mod types;

#[deprecated(
    note = "pre-0.1 API; use `LlmClient`. Removed after the adapters are rebuilt (LLM-3..5)"
)]
pub mod legacy;

pub use client::LlmClient;
pub use error::LlmError;
pub use key::ApiKey;
pub use mock::MockClient;
pub use request::{JsonSchema, LlmRequest, Message, Role, Thinking};
pub use response::{FinishReason, LlmResponse, Usage};
pub use types::{ModelId, Provider, Tier};
