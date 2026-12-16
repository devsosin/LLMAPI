//! Stable hashing of prompts (SHA-256, hex). Used so logs and snapshots can refer to a
//! prompt without storing its text.

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::{LlmRequest, Message};

#[derive(Serialize)]
struct PromptView<'a> {
    system: &'a Option<String>,
    messages: &'a [Message],
}

/// Hash of the prompt text only (system + messages). Same prompt, same hash, on every run.
pub(crate) fn prompt_hash(req: &LlmRequest) -> String {
    let view = PromptView {
        system: &req.system,
        messages: &req.messages,
    };
    // Serializing plain strings cannot fail; an empty string would still be a stable value.
    let json = serde_json::to_string(&view).unwrap_or_default();
    sha256_hex(json.as_bytes())
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}
