use std::collections::HashMap;

use crate::{LlmError, ModelId, Tier};

/// Which provider model answers each [`Tier`]. Set from configuration, never hard-coded.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TierModels(HashMap<Tier, ModelId>);

impl TierModels {
    pub fn new() -> Self {
        Self::default()
    }

    /// Same model for every tier (handy in tests).
    pub fn all(model: impl Into<ModelId>) -> Self {
        let model = model.into();
        Self(Tier::ALL.into_iter().map(|t| (t, model.clone())).collect())
    }

    pub fn with(mut self, tier: Tier, model: impl Into<ModelId>) -> Self {
        self.0.insert(tier, model.into());
        self
    }

    pub fn get(&self, tier: Tier) -> Option<&ModelId> {
        self.0.get(&tier)
    }

    /// The model for `tier`, or [`LlmError::Config`] when none is configured.
    pub fn require(&self, tier: Tier) -> Result<&ModelId, LlmError> {
        self.get(tier)
            .ok_or_else(|| LlmError::Config(format!("no model configured for tier {tier}")))
    }
}
