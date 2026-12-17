#![cfg(feature = "anthropic")]

mod common;

use std::sync::Arc;

use common::{Conformance, FAKE_KEY, MockServer, Reply, request};
use llmapi::{
    AnthropicClient, ApiKey, FinishReason, JsonSchema, LlmClient, LlmError, Provider, Thinking,
    ThinkingMode, Tier, TierModels,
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
    assert_eq!(b["thinking"], json!({"type": "adaptive"}));
    assert_eq!(b["output_config"]["effort"], "low");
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
        .with_thinking_mode(ThinkingMode::Budget)
        .complete(request().max_output_tokens(500).thinking(Thinking::Low))
        .await
        .expect_err("too small");
    assert!(matches!(e, LlmError::InvalidRequest(_)));
    assert!(s.requests().is_empty());
}

#[tokio::test]
async fn budget_mode_and_per_tier_mode_use_extended_thinking() {
    let s = MockServer::start(vec![Reply::json(200, OK), Reply::json(200, OK)]).await;
    let c = client(&s.url)
        .with_thinking_mode(ThinkingMode::Budget)
        .with_tier_thinking_mode(Tier::Chief, ThinkingMode::Level);
    c.complete(request().max_output_tokens(4000).thinking(Thinking::Low))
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
    assert_eq!(
        world["thinking"],
        json!({"type": "enabled", "budget_tokens": 2048})
    );
    assert!(world["output_config"].is_null());
    let chief = recs[1].json();
    assert_eq!(chief["thinking"], json!({"type": "adaptive"}));
    assert_eq!(chief["output_config"]["effort"], "high");
}

#[tokio::test]
async fn effort_and_schema_share_output_config_and_no_thinking_sends_neither() {
    let s = MockServer::start(vec![Reply::json(200, OK), Reply::json(200, OK)]).await;
    let schema = JsonSchema::new("d", json!({"type":"object"}));
    client(&s.url)
        .complete(request().json_schema(schema).thinking(Thinking::Medium))
        .await
        .expect("ok");
    client(&s.url).complete(request()).await.expect("ok");
    let recs = s.requests();
    let b = recs[0].json();
    assert_eq!(b["output_config"]["effort"], "medium");
    assert_eq!(b["output_config"]["format"]["type"], "json_schema");
    let plain = recs[1].json();
    assert!(plain["thinking"].is_null());
    assert!(plain["output_config"].is_null());
}

#[tokio::test]
async fn thinking_tokens_stop_reasons_and_api_version() {
    let body = |stop: &str| {
        format!(
            r#"{{"stop_reason":"{stop}","content":[{{"type":"text","text":"x"}}],"usage":{{"input_tokens":5,"output_tokens":10,"output_tokens_details":{{"thinking_tokens":99}}}}}}"#
        )
    };
    let s = MockServer::start(vec![
        Reply::json(200, &body("model_context_window_exceeded")),
        Reply::json(200, &body("tool_use")),
    ])
    .await;
    let c = client(&s.url).with_api_version("2099-01-01");
    let cut = c.complete(request()).await.expect("ok");
    assert_eq!(cut.finish_reason, FinishReason::MaxTokens);
    // thinking_tokens is clamped to output_tokens (subset invariant)
    assert_eq!(cut.usage.reasoning_tokens, 10);
    let tool = c.complete(request()).await.expect("ok");
    assert_eq!(tool.finish_reason, FinishReason::Other);
    assert_eq!(
        s.requests()[0].header("anthropic-version"),
        Some("2099-01-01")
    );
}
