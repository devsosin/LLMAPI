//! How a server holds one client and calls by tier. Runs offline with `MockClient`;
//! once the provider adapters land, swap it for the real client built from config.
//!
//! `cargo run --example server_usage`

use std::sync::Arc;

use llmapi::{JsonSchema, LlmClient, LlmRequest, MockClient, Thinking, Tier};
use serde::Deserialize;
use serde_json::json;

#[derive(Debug, Deserialize)]
struct Decision {
    action: String,
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mock = MockClient::new();
    mock.push_text(r#"{"action":"open the northern gate"}"#);
    let client: Arc<dyn LlmClient> = Arc::new(mock);

    let request = LlmRequest::new(Tier::World)
        .system("You are the world of a shared RPG. Propose only; the server validates.")
        .user("The harvest failed. What happens next?")
        .json_schema(JsonSchema::new(
            "decision",
            json!({
                "type": "object",
                "properties": { "action": { "type": "string" } },
                "required": ["action"],
                "additionalProperties": false
            }),
        ))
        .max_output_tokens(800)
        .thinking(Thinking::High)
        .prompt_version("world-v1");

    let response = client.complete(request).await?;
    let decision: Decision = response.json()?;
    println!(
        "{} (tier {}, {} tokens)",
        decision.action,
        response.tier,
        response.usage.total_tokens()
    );
    Ok(())
}
