use serde::Serialize;

use crate::legacy::{gpt::models::GptModel, types::Thinking};

#[derive(Serialize)]
pub struct GptRequestBody {
    model: GptModel,
    reasoning: Option<ReasoningConfig>,
    instructions: String,
    input: String,
}

#[derive(Serialize)]
struct ReasoningConfig {
    effort: String,
}

impl GptRequestBody {
    pub fn new(model: GptModel, instructions: &str, input: &str, thinking: &Thinking) -> Self {
        Self {
            reasoning: if model.is_reasoning() {
                Some(ReasoningConfig {
                    effort: match thinking {
                        Thinking::High => "high",
                        Thinking::Medium => "medium",
                        Thinking::Low => "low",
                        Thinking::Minimal => "minimal",
                    }
                    .into(),
                })
            } else {
                None
            },
            instructions: instructions.into(),
            input: input.into(),
            model,
        }
    }
}
