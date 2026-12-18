//! Tier configuration: which provider and model answers each tier, loaded from TOML/JSON
//! and overridable by environment variables. Holds environment variable *names* for keys,
//! never key values.

use std::{collections::HashMap, time::Duration};

use serde::{Deserialize, Serialize};

use crate::{LlmError, ModelId, Provider, Thinking, ThinkingMode, Tier};

/// Backup target used when the primary provider fails with a retryable or auth error.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FallbackConfig {
    pub provider: Provider,
    pub model: ModelId,
    /// How `thinking` is sent to the fallback model (default `Level`).
    #[serde(default)]
    pub thinking_mode: ThinkingMode,
}

/// Settings of one tier. `thinking`, `max_output_tokens` and `timeout_secs` are defaults
/// applied only when the request leaves them unset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TierConfig {
    pub provider: Provider,
    pub model: ModelId,
    #[serde(default)]
    pub thinking: Option<Thinking>,
    /// How `thinking` is sent to this tier's model: `level` (default) or `budget`.
    #[serde(default)]
    pub thinking_mode: ThinkingMode,
    #[serde(default)]
    pub max_output_tokens: Option<u32>,
    #[serde(default)]
    pub timeout_secs: Option<u64>,
    #[serde(default)]
    pub fallback: Option<FallbackConfig>,
}

impl TierConfig {
    pub fn new(provider: Provider, model: impl Into<ModelId>) -> Self {
        Self {
            provider,
            model: model.into(),
            thinking: None,
            thinking_mode: ThinkingMode::default(),
            max_output_tokens: None,
            timeout_secs: None,
            fallback: None,
        }
    }

    pub fn timeout(&self) -> Option<Duration> {
        self.timeout_secs.map(Duration::from_secs)
    }
}

/// Per-provider connection settings (all optional).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderConfig {
    /// Name of the environment variable holding the key; default is the provider's
    /// conventional name (`OPENAI_API_KEY`, `ANTHROPIC_API_KEY`, `GOOGLE_API_KEY`).
    #[serde(default)]
    pub api_key_env: Option<String>,
    /// Alternative server (proxy, local mock).
    #[serde(default)]
    pub base_url: Option<String>,
}

/// Whole routing configuration.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouterConfig {
    #[serde(default)]
    pub tiers: HashMap<Tier, TierConfig>,
    #[serde(default)]
    pub providers: HashMap<Provider, ProviderConfig>,
}

impl RouterConfig {
    pub fn from_toml(text: &str) -> Result<Self, LlmError> {
        let cfg: Self = toml::from_str(text).map_err(|e| LlmError::Config(e.to_string()))?;
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn from_json(text: &str) -> Result<Self, LlmError> {
        let cfg: Self = serde_json::from_str(text).map_err(|e| LlmError::Config(e.to_string()))?;
        cfg.validate()?;
        Ok(cfg)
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

    /// Applies overrides from variables named `LLM_<TIER>_<FIELD>` (e.g. `LLM_WORLD_PROVIDER`,
    /// `LLM_NPC_MODEL`). Fields: `PROVIDER`, `MODEL`, `THINKING`, `THINKING_MODE`, `MAX_OUTPUT_TOKENS`,
    /// `TIMEOUT_SECS`, `FALLBACK_PROVIDER`, `FALLBACK_MODEL`. `PROVIDER` alone creates the
    /// tier when it is missing (then `MODEL` is required). An empty value is ignored.
    /// `lookup` is usually `|k| std::env::var(k).ok()`.
    pub fn apply_env(&mut self, lookup: impl Fn(&str) -> Option<String>) -> Result<(), LlmError> {
        let get = |tier: Tier, field: &str| {
            let name = format!("LLM_{}_{field}", tier.as_str().to_uppercase());
            lookup(&name)
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty())
                .map(|v| (name, v))
        };
        for tier in Tier::ALL {
            let provider = get(tier, "PROVIDER")
                .map(|(n, v)| parse_provider(&n, &v))
                .transpose()?;
            let model = get(tier, "MODEL");
            let fb_provider = get(tier, "FALLBACK_PROVIDER")
                .map(|(n, v)| parse_provider(&n, &v))
                .transpose()?;
            let fb_model = get(tier, "FALLBACK_MODEL");

            if let std::collections::hash_map::Entry::Vacant(v) = self.tiers.entry(tier) {
                match (provider, &model) {
                    (Some(p), Some((_, m))) => {
                        v.insert(TierConfig::new(p, m.as_str()));
                    }
                    (None, None) => {}
                    _ => {
                        return Err(LlmError::Config(format!(
                            "tier {tier} is not in the file: set both LLM_{0}_PROVIDER and LLM_{0}_MODEL",
                            tier.as_str().to_uppercase()
                        )));
                    }
                }
            }
            let Some(cfg) = self.tiers.get_mut(&tier) else {
                continue;
            };
            if let Some(p) = provider {
                cfg.provider = p;
            }
            if let Some((_, m)) = model {
                cfg.model = ModelId::new(m);
            }
            if let Some((n, v)) = get(tier, "THINKING") {
                cfg.thinking = Some(
                    serde_json::from_value(serde_json::Value::String(v.to_lowercase()))
                        .map_err(|_| LlmError::Config(format!("{n}: unknown thinking level")))?,
                );
            }
            if let Some((n, v)) = get(tier, "THINKING_MODE") {
                cfg.thinking_mode =
                    serde_json::from_value(serde_json::Value::String(v.to_lowercase()))
                        .map_err(|_| LlmError::Config(format!("{n}: expected level or budget")))?;
            }
            if let Some((n, v)) = get(tier, "MAX_OUTPUT_TOKENS") {
                cfg.max_output_tokens = Some(parse_num(&n, &v)?);
            }
            if let Some((n, v)) = get(tier, "TIMEOUT_SECS") {
                cfg.timeout_secs = Some(parse_num(&n, &v)?);
            }
            match (fb_provider, fb_model) {
                (Some(p), Some((_, m))) => {
                    cfg.fallback = Some(FallbackConfig {
                        provider: p,
                        model: ModelId::new(m),
                        thinking_mode: ThinkingMode::default(),
                    });
                }
                (Some(p), None) => {
                    if let Some(fb) = cfg.fallback.as_mut() {
                        fb.provider = p;
                    } else {
                        return Err(LlmError::Config(format!(
                            "LLM_{}_FALLBACK_PROVIDER needs LLM_{0}_FALLBACK_MODEL",
                            tier.as_str().to_uppercase()
                        )));
                    }
                }
                (None, Some((_, m))) => {
                    if let Some(fb) = cfg.fallback.as_mut() {
                        fb.model = ModelId::new(m);
                    }
                }
                (None, None) => {}
            }
        }
        self.validate()
    }

    /// A fallback on the same provider as the primary cannot work (one client per provider
    /// holds one model per tier).
    pub fn validate(&self) -> Result<(), LlmError> {
        for (tier, t) in &self.tiers {
            if t.model.as_str().is_empty() {
                return Err(LlmError::Config(format!("tier {tier}: empty model")));
            }
            if let Some(fb) = &t.fallback
                && fb.provider == t.provider
            {
                return Err(LlmError::Config(format!(
                    "tier {tier}: fallback provider must differ from the primary"
                )));
            }
        }
        Ok(())
    }
}

fn parse_provider(name: &str, v: &str) -> Result<Provider, LlmError> {
    serde_json::from_value(serde_json::Value::String(v.to_lowercase())).map_err(|_| {
        LlmError::Config(format!(
            "{name}: unknown provider (openai|gemini|anthropic)"
        ))
    })
}

fn parse_num<T: std::str::FromStr>(name: &str, v: &str) -> Result<T, LlmError> {
    v.parse()
        .map_err(|_| LlmError::Config(format!("{name}: not a number")))
}
