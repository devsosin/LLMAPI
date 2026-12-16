//! Price table loaded from configuration. No prices are built into the crate.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::{LlmError, Usage};

/// Price of one model in micro-USD (1e-6 USD) per million tokens, e.g. $3.00/M = `3_000_000`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelPrice {
    pub input_micro_usd_per_mtok: u64,
    pub output_micro_usd_per_mtok: u64,
    /// Price of cached input tokens; defaults to the normal input price.
    #[serde(default)]
    pub cached_input_micro_usd_per_mtok: Option<u64>,
    /// Price of tokens written to the cache (Anthropic cache creation, usually above the input
    /// price); defaults to the normal input price.
    #[serde(default)]
    pub cache_write_micro_usd_per_mtok: Option<u64>,
}

impl ModelPrice {
    /// Cost of `usage` in micro-USD. `cached_input_tokens` and `cache_write_tokens` are part of `input_tokens` and
    /// `reasoning_tokens` are part of `output_tokens`, so neither is added again.
    /// Each component is rounded to the nearest micro-USD.
    pub fn cost_micro_usd(&self, usage: &Usage) -> u64 {
        let cached = usage.cached_input_tokens.min(usage.input_tokens);
        let write = usage.cache_write_tokens.min(usage.input_tokens - cached);
        let fresh = usage.input_tokens - cached - write;
        let write_price = self
            .cache_write_micro_usd_per_mtok
            .unwrap_or(self.input_micro_usd_per_mtok);
        let cached_price = self
            .cached_input_micro_usd_per_mtok
            .unwrap_or(self.input_micro_usd_per_mtok);
        part(fresh, self.input_micro_usd_per_mtok)
            + part(cached, cached_price)
            + part(write, write_price)
            + part(usage.output_tokens, self.output_micro_usd_per_mtok)
    }
}

fn part(tokens: u32, per_mtok: u64) -> u64 {
    let v = u128::from(tokens) * u128::from(per_mtok);
    u64::try_from((v + 500_000) / 1_000_000).unwrap_or(u64::MAX)
}

/// Model name → price, plus the date the prices were taken (for audits).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PriceTable {
    /// Free-form date the prices were checked, e.g. `2026-12-16`.
    #[serde(default)]
    pub as_of: Option<String>,
    #[serde(default)]
    pub models: HashMap<String, ModelPrice>,
}

impl PriceTable {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with(mut self, model: impl Into<String>, price: ModelPrice) -> Self {
        self.models.insert(model.into(), price);
        self
    }

    pub fn from_toml(text: &str) -> Result<Self, LlmError> {
        toml::from_str(text).map_err(|e| LlmError::Config(e.to_string()))
    }

    pub fn from_json(text: &str) -> Result<Self, LlmError> {
        serde_json::from_str(text).map_err(|e| LlmError::Config(e.to_string()))
    }

    /// Reads a `.toml` or `.json` file (by extension; anything else is parsed as TOML).
    pub fn from_file(path: impl AsRef<std::path::Path>) -> Result<Self, LlmError> {
        let path = path.as_ref();
        let text = std::fs::read_to_string(path)
            .map_err(|e| LlmError::Config(format!("cannot read {}: {e}", path.display())))?;
        if path.extension().is_some_and(|e| e == "json") {
            Self::from_json(&text)
        } else {
            Self::from_toml(&text)
        }
    }

    pub fn get(&self, model: &str) -> Option<&ModelPrice> {
        self.models.get(model)
    }

    /// Cost in micro-USD, or `None` when the model has no price.
    pub fn cost_micro_usd(&self, model: &str, usage: &Usage) -> Option<u64> {
        self.get(model).map(|p| p.cost_micro_usd(usage))
    }
}
