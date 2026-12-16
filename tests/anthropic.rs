#![cfg(feature = "anthropic")]

mod common;

use std::sync::Arc;

use common::{Conformance, FAKE_KEY, MockServer, Reply, request};
use llmapi::{
    AnthropicClient, ApiKey, FinishReason, JsonSchema, LlmClient, LlmError, Provider, Thinking,
    Tier, TierModels,
};
use serde_json::json;

const OK: &str = include_str!("fixtures/anthropic_ok.json");

fn client(url: &str) -> AnthropicClient {
    let models = TierModels::new()
        .with(Tier::World, "world-model")
        .with(Tier::Chief, "chief-model");
    AnthropicClient::new(ApiKey::new(FAKE_KEY), models).with_base_url(url)
}

#[tokio::test]
async fn conformance_suite() {
    Conformance {
        make: |url: &str| Arc::new(client(url)) as Arc<dyn LlmClient>,
        ok_body: OK.to_owned(),
        expected_text: "{\"action\":\"rest\"}".to_owned(),
    }
    .run_all()
    .await;
}

#[tokio::test]
async fn request_shape_and_response_metadata() {
    let s = MockServer::start(vec![Reply::json(200, OK)]).await;
    let schema = JsonSchema::new("decision", json!({"type":"object"}));
    let r = client(&s.url)
        .complete(
            request()
                .json_schema(schema)
                .max_output_tokens(4000)
                .thinking(Thinking::Low),
        )
        .await
        .expect("ok");
    assert_eq!(r.provider, Provider::Anthropic);
    assert_eq!(r.model.as_str(), "world-model");
    assert_eq!(r.finish_reason, FinishReason::Stop);
    assert_eq!(r.usage.cached_input_tokens, 80);
    assert_eq!(r.usage.input_tokens, 130);

    let rec = &s.requests()[0];
    assert_eq!(rec.path, "/v1/messages");
    assert_eq!(rec.header("x-api-key"), Some(FAKE_KEY));
    let b = rec.json();
    assert_eq!(rec.header("anthropic-version"), Some("2023-06-01"));
    assert_eq!(b["model"], "world-model");
    assert_eq!(b["system"], "sys");
    assert_eq!(b["messages"][0]["role"], "user");
    assert_eq!(b["max_tokens"], 4000);
    assert_eq!(
        b["thinking"],
        json!({"type": "enabled", "budget_tokens": 2048})
    );
    assert_eq!(b["output_config"]["format"]["type"], "json_schema");
    assert_eq!(b["output_config"]["format"]["schema"]["type"], "object");
}

/// Live call; costs money. Run by hand: `ANTHROPIC_API_KEY=... ANTHROPIC_TEST_MODEL=... cargo test --features anthropic -- --ignored`.
#[tokio::test]
#[ignore]
async fn live_call() {
    let model = std::env::var("ANTHROPIC_TEST_MODEL").expect("ANTHROPIC_TEST_MODEL");
    let c = AnthropicClient::from_env(TierModels::all(model.as_str())).expect("key");
    let r = c
        .complete(
            llmapi::LlmRequest::new(Tier::Npc)
                .user("Say hi")
                .max_output_tokens(50),
        )
        .await
        .expect("live");
    assert!(!r.text.is_empty());
}

#[tokio::test]
async fn refusal_default_max_tokens_and_small_thinking_budget() {
    let refused = r#"{"stop_reason":"refusal","content":[]}"#;
    let s = MockServer::start(vec![Reply::json(200, refused)]).await;
    let e = client(&s.url)
        .complete(request())
        .await
        .expect_err("refused");
    assert!(matches!(e, LlmError::Refused(_)));
    assert_eq!(s.requests()[0].json()["max_tokens"], 16384);

    // thinking cannot fit into a tiny max_tokens: rejected locally, no network call
    let s = MockServer::start(vec![Reply::json(200, OK)]).await;
    let e = client(&s.url)
        .complete(request().max_output_tokens(500).thinking(Thinking::Low))
        .await
        .expect_err("too small");
    assert!(matches!(e, LlmError::InvalidRequest(_)));
    assert!(s.requests().is_empty());
}
