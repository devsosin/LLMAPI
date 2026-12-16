use core::fmt;

use serde::Deserialize;

use crate::legacy::types::Thinking;
#[derive(Deserialize, Debug)]
pub enum GeminiModel {
    // $2 / $12 (<200,000 tokens)
    // $4 / $18 (>200,000 tokens)
    #[serde(rename(deserialize = "gemini-3.1-pro-preview"))]
    Gemini3_1ProPreview,

    // Deprecate
    // $2 / $12 (<200,000 tokens)
    // $4 / $18 (>200,000 tokens)
    #[serde(rename(deserialize = "gemini-3-pro-preview"))]
    Gemini3ProPreview,

    // $0.50 / $3
    #[serde(rename(deserialize = "gemini-3-flash-preview"))]
    Gemini3FlashPreview,

    // $0.25 / $1.5 (minimal default)
    #[serde(rename(deserialize = "gemini-3.1-flash-lite-preview"))]
    Gemini3_1FlashLitePreview,

    #[serde(rename(deserialize = "gemini-2.5-flash-image"))]
    Gemini2_5FlashImage,
}

impl fmt::Display for GeminiModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            GeminiModel::Gemini3ProPreview => "gemini-3-pro-preview",
            GeminiModel::Gemini3FlashPreview => "gemini-3-flash-preview",
            GeminiModel::Gemini2_5FlashImage => "gemini-2.5-flash-image",
            GeminiModel::Gemini3_1FlashLitePreview => "gemini-3.1-flash-lite-preview",
            GeminiModel::Gemini3_1ProPreview => "gemini-3.1-pro-preview",
        };
        f.write_str(name)
    }
}

impl GeminiModel {
    pub fn check_thinking(&self, thinking: &Thinking) -> bool {
        match self {
            GeminiModel::Gemini3ProPreview => {
                thinking.eq(&Thinking::High) || thinking.eq(&Thinking::Low)
            }
            GeminiModel::Gemini3_1FlashLitePreview => true, // 모두 지원
            GeminiModel::Gemini2_5FlashImage => false,
            _ => true,
        }
    }
}
