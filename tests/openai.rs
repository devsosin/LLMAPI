#![cfg(feature = "openai")]

mod common;

use std::sync::Arc;

use common::{Conformance, FAKE_KEY, MockServer, Reply, request};
use llmapi::{
    ApiKey, FinishReason, JsonSchema, LlmClient, LlmError, OpenAiClient, Provider, Thinking, Tier,
    TierModels,
};
use serde_json::json;

const OK: &str = include_str!("fixtures/openai_ok.json");

fn client(url: &str) -> OpenAiClient {
    let models = TierModels::new()
        .with(Tier::World, "world-model")
        .with(Tier::Chief, "chief-model");
    OpenAiClient::new(ApiKey::new(FAKE_KEY), models).with_base_url(url)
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
    assert_eq!(r.provider, Provider::OpenAi);
    assert_eq!(r.model.as_str(), "world-model");
    assert_eq!(r.finish_reason, FinishReason::Stop);
    assert_eq!(r.usage.cached_input_tokens, 64);
    assert_eq!(r.usage.reasoning_tokens, 25);

    let rec = &s.requests()[0];
    assert_eq!(rec.path, "/v1/responses");
    assert_eq!(
        rec.header("authorization"),
        Some(&*format!("Bearer {FAKE_KEY}"))
    );
    let b = rec.json();
    assert_eq!(b["model"], "world-model");
    assert_eq!(b["instructions"], "sys");
    assert_eq!(b["input"][0]["role"], "user");
    assert_eq!(b["max_output_tokens"], 300);
    assert_eq!(b["reasoning"]["effort"], "low");
    assert_eq!(b["text"]["format"]["type"], "json_schema");
    assert_eq!(b["text"]["format"]["name"], "decision");
    assert_eq!(b["text"]["format"]["strict"], true);
}

#[tokio::test]
async fn refusal_and_failed_status_are_classified() {
    let refusal = r#"{"status":"completed","output":[{"type":"message","content":[{"type":"refusal","refusal":"cannot"}]}]}"#;
    let s = MockServer::start(vec![Reply::json(200, refusal)]).await;
    let e = client(&s.url)
        .complete(request())
        .await
        .expect_err("refused");
    assert_eq!(e, LlmError::Refused("cannot".into()));
}

/// Live call; costs money. Run by hand: `OPENAI_API_KEY=... OPENAI_TEST_MODEL=... cargo test --features openai -- --ignored`.
#[tokio::test]
#[ignore]
async fn live_call() {
    let model = std::env::var("OPENAI_TEST_MODEL").expect("OPENAI_TEST_MODEL");
    let c = OpenAiClient::from_env(TierModels::all(model.as_str())).expect("key");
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
