//! [`Router`]: maps each [`Tier`] to a provider and model from configuration and is itself
//! an [`LlmClient`].

use std::{collections::HashMap, fmt, sync::Arc};

use crate::{
    FallbackInfo, LlmClient, LlmError, LlmRequest, LlmResponse, ModelId, Provider, RouterConfig,
    Tier, config::TierConfig,
};

/// Whether a tier can be served right now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TierStatus {
    Available {
        provider: Provider,
        model: ModelId,
        /// Backup target, when configured and usable.
        fallback: Option<(Provider, ModelId)>,
    },
    /// Not configured, key missing or adapter not compiled in. The server should run that
    /// tier as `AI_MODE=off`. `reason` never contains key values.
    Unavailable { reason: String },
}

type ClientResult = Result<Arc<dyn LlmClient>, String>;

/// Routes requests by tier. Cloning is cheap; share it as `Arc<Router>` or `Arc<dyn LlmClient>`.
#[derive(Clone)]
pub struct Router {
    config: RouterConfig,
    clients: HashMap<Provider, ClientResult>,
}

impl Router {
    /// Builds a router over injected clients (tests, custom wiring). The clients must already
    /// know the model for the tiers routed to them; config `model` is informational here.
    /// A provider without a client makes the tiers that need it unavailable.
    pub fn new(
        config: RouterConfig,
        clients: HashMap<Provider, Arc<dyn LlmClient>>,
    ) -> Result<Self, LlmError> {
        config.validate()?;
        let clients = clients.into_iter().map(|(p, c)| (p, Ok(c))).collect();
        Ok(Self { config, clients })
    }

    /// Builds the real adapters named in `config`, reading keys through `lookup`
    /// (usually `|k| std::env::var(k).ok()`). A missing key or an adapter that is not
    /// compiled in makes that provider unavailable instead of failing.
    pub fn from_config(
        config: RouterConfig,
        lookup: impl Fn(&str) -> Option<String>,
    ) -> Result<Self, LlmError> {
        config.validate()?;
        let mut clients: HashMap<Provider, ClientResult> = HashMap::new();
        for provider in [Provider::OpenAi, Provider::Gemini, Provider::Anthropic] {
            let mut models = crate::TierModels::new();
            let mut modes: Vec<(Tier, crate::ThinkingMode)> = Vec::new();
            for (tier, t) in &config.tiers {
                if t.provider == provider {
                    models = models.with(*tier, t.model.clone());
                    modes.push((*tier, t.thinking_mode));
                } else if let Some(fb) = t.fallback.as_ref().filter(|f| f.provider == provider) {
                    models = models.with(*tier, fb.model.clone());
                    modes.push((*tier, fb.thinking_mode));
                }
            }
            if models == crate::TierModels::new() {
                continue;
            }
            let pc = config.providers.get(&provider).cloned().unwrap_or_default();
            let var = pc.api_key_env.as_deref().unwrap_or(provider.env_var());
            let result = match lookup(var).filter(|v| !v.trim().is_empty()) {
                Some(v) => {
                    build_adapter(provider, crate::ApiKey::new(v), models, modes, pc.base_url)
                }
                None => Err(format!("environment variable {var} is not set")),
            };
            clients.insert(provider, result);
        }
        Ok(Self { config, clients })
    }

    pub fn config(&self) -> &RouterConfig {
        &self.config
    }

    pub fn status(&self, tier: Tier) -> TierStatus {
        let Some(t) = self.config.tiers.get(&tier) else {
            return TierStatus::Unavailable {
                reason: format!("tier {tier} is not configured"),
            };
        };
        let fallback = t
            .fallback
            .as_ref()
            .filter(|f| self.client(f.provider).is_ok())
            .map(|f| (f.provider, f.model.clone()));
        match self.client(t.provider) {
            Ok(_) => TierStatus::Available {
                provider: t.provider,
                model: t.model.clone(),
                fallback,
            },
            Err(reason) => match fallback {
                // primary down, backup usable: the backup serves the tier
                Some((provider, model)) => TierStatus::Available {
                    provider,
                    model,
                    fallback: None,
                },
                None => TierStatus::Unavailable {
                    reason: format!("tier {tier}: {reason}"),
                },
            },
        }
    }

    /// Provider and model that serve `tier` first (the primary, or the fallback when the primary is down).
    pub fn target(&self, tier: Tier) -> Option<(Provider, ModelId)> {
        match self.status(tier) {
            TierStatus::Available {
                provider, model, ..
            } => Some((provider, model)),
            TierStatus::Unavailable { .. } => None,
        }
    }

    /// Provider and model the config names for `tier`, whether or not a key is present.
    /// Stable input for replay keys.
    pub fn configured_target(&self, tier: Tier) -> Option<(Provider, ModelId)> {
        self.config
            .tiers
            .get(&tier)
            .map(|t| (t.provider, t.model.clone()))
    }

    /// Fallback provider and model the config names for `tier`, whether or not a key is present.
    pub fn configured_fallback(&self, tier: Tier) -> Option<(Provider, ModelId)> {
        let f = self.config.tiers.get(&tier)?.fallback.as_ref()?;
        Some((f.provider, f.model.clone()))
    }

    pub fn is_available(&self, tier: Tier) -> bool {
        matches!(self.status(tier), TierStatus::Available { .. })
    }

    /// Status of every tier, in `Tier::ALL` order.
    pub fn statuses(&self) -> Vec<(Tier, TierStatus)> {
        Tier::ALL.into_iter().map(|t| (t, self.status(t))).collect()
    }

    fn client(&self, provider: Provider) -> Result<&Arc<dyn LlmClient>, String> {
        match self.clients.get(&provider) {
            Some(Ok(c)) => Ok(c),
            Some(Err(reason)) => Err(format!("{provider}: {reason}")),
            None => Err(format!("{provider}: no client")),
        }
    }
}

#[async_trait::async_trait]
impl LlmClient for Router {
    /// Fills `thinking`, `max_output_tokens` and `timeout` from the tier config when the
    /// request leaves them unset, then calls the tier's provider. On a retryable error or
    /// an auth error the configured fallback is tried once; other errors are returned as-is.
    async fn complete(&self, mut req: LlmRequest) -> Result<LlmResponse, LlmError> {
        let tier = req.tier;
        let Some(t): Option<&TierConfig> = self.config.tiers.get(&tier) else {
            return Err(LlmError::Unavailable(format!(
                "tier {tier} is not configured"
            )));
        };
        req.thinking = req.thinking.or(t.thinking);
        req.max_output_tokens = req.max_output_tokens.or(t.max_output_tokens);
        req.timeout = req.timeout.or(t.timeout());

        let primary = self.client(t.provider);
        let backup = t.fallback.as_ref().map(|f| self.client(f.provider));
        match (primary, backup) {
            (Ok(p), Some(Ok(b))) => match p.complete(req.clone()).await {
                Err(e) if e.is_retryable() || matches!(e, LlmError::Auth(_)) => {
                    match b.complete(req).await {
                        Ok(mut res) => {
                            res.fallback = Some(FallbackInfo {
                                primary_provider: t.provider,
                                primary_model: t.model.clone(),
                                primary_error: e,
                            });
                            Ok(res)
                        }
                        Err(fallback) => Err(LlmError::FallbackFailed {
                            primary: Box::new(e),
                            fallback: Box::new(fallback),
                        }),
                    }
                }
                other => other,
            },
            (Ok(p), _) => p.complete(req).await,
            // primary has no usable client: the backup serves, and the record says why
            (Err(reason), Some(Ok(b))) => b.complete(req).await.map(|mut res| {
                res.fallback = Some(FallbackInfo {
                    primary_provider: t.provider,
                    primary_model: t.model.clone(),
                    primary_error: LlmError::Unavailable(reason),
                });
                res
            }),
            (Err(reason), _) => Err(LlmError::Unavailable(format!("tier {tier}: {reason}"))),
        }
    }
}

impl fmt::Debug for Router {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Router")
            .field("tiers", &self.statuses())
            .finish()
    }
}

#[allow(unused_variables)]
fn build_adapter(
    provider: Provider,
    key: crate::ApiKey,
    models: crate::TierModels,
    modes: Vec<(Tier, crate::ThinkingMode)>,
    base_url: Option<String>,
) -> ClientResult {
    match provider {
        #[cfg(feature = "openai")]
        Provider::OpenAi => {
            let mut c = crate::OpenAiClient::new(key, models);
            if let Some(u) = base_url {
                c = c.with_base_url(&u);
            }
            Ok(Arc::new(c))
        }
        #[cfg(feature = "gemini")]
        Provider::Gemini => {
            let mut c = crate::GeminiClient::new(key, models);
            for (tier, mode) in modes {
                c = c.with_tier_thinking_mode(tier, mode);
            }
            if let Some(u) = base_url {
                c = c.with_base_url(&u);
            }
            Ok(Arc::new(c))
        }
        #[cfg(feature = "anthropic")]
        Provider::Anthropic => {
            let mut c = crate::AnthropicClient::new(key, models);
            for (tier, mode) in modes {
                c = c.with_tier_thinking_mode(tier, mode);
            }
            if let Some(u) = base_url {
                c = c.with_base_url(&u);
            }
            Ok(Arc::new(c))
        }
        #[allow(unreachable_patterns)]
        _ => Err(format!(
            "adapter not compiled in (enable feature `{provider}`)"
        )),
    }
}
