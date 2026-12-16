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

/// Stable key of a request for record/replay snapshots (SHA-256 hex).
///
/// Covers provider, model, `prompt_version`, system, messages, schema, thinking and
/// `max_output_tokens`, serialized with sorted keys. Excludes anything that varies per run
/// or is not part of the request's meaning: keys, headers, timeouts, request ids, tier.
/// Changing this format invalidates all snapshots; bump `KEY_VERSION` then.
pub fn request_key(req: &LlmRequest, target: Option<(crate::Provider, &crate::ModelId)>) -> String {
    use serde_json::json;
    let (provider, model) = match target {
        Some((p, m)) => (json!(p.as_str()), json!(m.as_str())),
        None => (serde_json::Value::Null, serde_json::Value::Null),
    };
    let doc = json!({
        "v": KEY_VERSION,
        "provider": provider,
        "model": model,
        "prompt_version": req.prompt_version,
        "system": req.system,
        "messages": req.messages.iter()
            .map(|m| json!({"role": m.role, "content": m.content}))
            .collect::<Vec<_>>(),
        "schema": req.json_schema.as_ref().map(|s| json!({"name": s.name, "schema": s.schema})),
        "thinking": req.thinking,
        "max_output_tokens": req.max_output_tokens,
    });
    sha256_hex(canonical(&doc).as_bytes())
}

const KEY_VERSION: u32 = 1;

/// JSON with object keys sorted at every level, independent of crate features.
fn canonical(v: &serde_json::Value) -> String {
    use serde_json::Value;
    match v {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let parts: Vec<String> = keys
                .into_iter()
                .map(|k| {
                    let key = serde_json::to_string(k).unwrap_or_default();
                    format!("{key}:{}", canonical(&map[k]))
                })
                .collect();
            format!("{{{}}}", parts.join(","))
        }
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(canonical).collect();
            format!("[{}]", parts.join(","))
        }
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}
