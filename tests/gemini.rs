#![cfg(feature = "gemini")]

mod common;

use std::sync::Arc;

use common::{Conformance, FAKE_KEY, MockServer, Reply, request};
use llmapi::{
    ApiKey, FinishReason, GeminiClient, JsonSchema, LlmClient, LlmError, Provider, Thinking,
    ThinkingMode, Tier, TierModels,
};
use serde_json::json;

const OK: &str = include_str!("fixtures/gemini_ok.json");

fn client(url: &str) -> GeminiClient {
    let models = TierModels::new()
        .with(Tier::World, "world-model")
        .with(Tier::Chief, "chief-model");
    GeminiClient::new(ApiKey::new(FAKE_KEY), models).with_base_url(url)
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
                .max_output_tokens(300)
                .thinking(Thinking::Low),
        )
        .await
        .expect("ok");
    assert_eq!(r.provider, Provider::Gemini);
    assert_eq!(r.model.as_str(), "world-model");
    assert_eq!(r.finish_reason, FinishReason::Stop);
    assert_eq!(r.usage.cached_input_tokens, 30);
    assert_eq!(r.usage.reasoning_tokens, 15);

    let rec = &s.requests()[0];
    assert_eq!(rec.path, "/v1beta/models/world-model:generateContent");
    assert_eq!(rec.header("x-goog-api-key"), Some(FAKE_KEY));
    let b = rec.json();
    assert_eq!(b["systemInstruction"]["parts"][0]["text"], "sys");
    assert_eq!(b["contents"][0]["role"], "user");
    let cfg = &b["generationConfig"];
    assert_eq!(cfg["maxOutputTokens"], 300);
    assert_eq!(cfg["responseMimeType"], "application/json");
    assert_eq!(cfg["responseJsonSchema"]["type"], "object");
    assert_eq!(cfg["thinkingConfig"]["thinkingLevel"], "LOW");
}

#[tokio::test]
async fn blocked_prompt_is_filtered_not_a_panic() {
    let blocked = r#"{"promptFeedback":{"blockReason":"PROHIBITED_CONTENT"}}"#;
    let s = MockServer::start(vec![Reply::json(200, blocked)]).await;
    let e = client(&s.url)
        .complete(request())
        .await
        .expect_err("blocked");
    assert!(matches!(e, LlmError::Filtered(_)));
}

/// Live call; costs money. Run by hand: `GOOGLE_API_KEY=... GEMINI_TEST_MODEL=... cargo test --features gemini -- --ignored`.
#[tokio::test]
#[ignore]
async fn live_call() {
    let model = std::env::var("GEMINI_TEST_MODEL").expect("GEMINI_TEST_MODEL");
    let c = GeminiClient::from_env(TierModels::all(model.as_str())).expect("key");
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
async fn budget_mode_sends_thinking_budget_not_level_and_tier_override_wins() {
    let s = MockServer::start(vec![Reply::json(200, OK), Reply::json(200, OK)]).await;
    let c = client(&s.url)
        .with_thinking_mode(ThinkingMode::Budget)
        .with_tier_thinking_mode(Tier::Chief, ThinkingMode::Level);
    c.complete(request().thinking(Thinking::Medium))
        .await
        .expect("world");
    c.complete(
        llmapi::LlmRequest::new(Tier::Chief)
            .user("hi")
            .thinking(Thinking::High),
    )
    .await
    .expect("chief");
    let recs = s.requests();
    let world = recs[0].json();
    let tc = &world["generationConfig"]["thinkingConfig"];
    assert_eq!(tc["thinkingBudget"], 8192);
    assert!(tc["thinkingLevel"].is_null());
    let chief = recs[1].json();
    let tc = &chief["generationConfig"]["thinkingConfig"];
    assert_eq!(tc["thinkingLevel"], "HIGH");
    assert!(tc["thinkingBudget"].is_null());
}
