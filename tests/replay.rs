use std::{path::PathBuf, sync::Arc, time::Duration};

use llmapi::{
    FinishReason, JsonSchema, LlmClient, LlmError, LlmRequest, LlmResponse, MeteredClient,
    MockClient, Mode, ModelPrice, PriceTable, Provider, RecordReplayClient, ReplayMode, Thinking,
    Tier, Usage, request_key,
};
use serde_json::json;

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/replay");

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("llmapi-replay-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn target(_: Tier) -> Option<(Provider, llmapi::ModelId)> {
    Some((Provider::Anthropic, "claude-example".into()))
}

fn fixture_request() -> LlmRequest {
    LlmRequest::new(Tier::World)
        .system("You are the world engine.")
        .user("Decide what happens at dawn.")
        .json_schema(JsonSchema::new("decision", json!({"type":"object"})))
        .thinking(Thinking::Low)
        .max_output_tokens(500)
        .prompt_version("world-v1")
}

fn recorded_response() -> LlmResponse {
    LlmResponse {
        text: "{\"action\":\"rest\"}".into(),
        usage: Usage {
            input_tokens: 120,
            output_tokens: 30,
            cached_input_tokens: 20,
            reasoning_tokens: 10,
            cache_write_tokens: 0,
        },
        latency: Duration::from_millis(850),
        tier: Tier::World,
        provider: Provider::Anthropic,
        model: "claude-example".into(),
        response_id: Some("resp_should_not_be_saved".into()),
        finish_reason: FinishReason::Stop,
        prompt_version: Some("world-v1".into()),
        fallback: None,
    }
}

#[test]
fn key_is_pinned_and_ignores_runtime_fields() {
    let m = llmapi::ModelId::new("claude-example");
    let t = Some((Provider::Anthropic, &m));
    let base = request_key(&fixture_request(), t);
    // Pinned: changing the key format invalidates every stored snapshot (bump the version).
    assert_eq!(
        base,
        "3c4e586a58ff3ecd1d0c55c1f8e29a9100e46b5ffe28ca1a7f626148fdf2a664"
    );
    // timeout and tier are not part of the key
    let same = fixture_request().timeout(Duration::from_secs(1));
    assert_eq!(request_key(&same, t), base);
    let mut other_tier = fixture_request();
    other_tier.tier = Tier::Chief;
    assert_eq!(request_key(&other_tier, t), base);
    // every meaningful field changes it
    let variants: Vec<LlmRequest> = vec![
        fixture_request().system("other"),
        fixture_request().user("more"),
        fixture_request().prompt_version("world-v2"),
        fixture_request().max_output_tokens(501),
        fixture_request().thinking(Thinking::High),
        fixture_request().json_schema(JsonSchema::new("decision", json!({"type":"array"}))),
        fixture_request().json_schema(JsonSchema::new("other", json!({"type":"object"}))),
    ];
    for v in variants {
        assert_ne!(request_key(&v, t), base);
    }
    assert_ne!(request_key(&fixture_request(), None), base);
    let m2 = llmapi::ModelId::new("other-model");
    assert_ne!(
        request_key(&fixture_request(), Some((Provider::Anthropic, &m2))),
        base
    );
    assert_ne!(
        request_key(&fixture_request(), Some((Provider::OpenAi, &m))),
        base
    );
}

#[test]
fn key_does_not_depend_on_json_key_order() {
    let a = fixture_request().json_schema(JsonSchema::new(
        "s",
        serde_json::from_str(r#"{"type":"object","properties":{"a":{},"b":{}}}"#).unwrap(),
    ));
    let b = fixture_request().json_schema(JsonSchema::new(
        "s",
        serde_json::from_str(r#"{"properties":{"b":{},"a":{}},"type":"object"}"#).unwrap(),
    ));
    assert_eq!(request_key(&a, None), request_key(&b, None));
}

#[tokio::test]
async fn record_then_replay_roundtrip_keeps_usage_and_hides_secrets() {
    let dir = tmp("roundtrip");
    let mock = MockClient::new();
    mock.push(Ok(recorded_response()));
    let rec = RecordReplayClient::new(mock, &dir, ReplayMode::Record).with_target(target);
    let live = rec.complete(fixture_request()).await.unwrap();
    assert_eq!(live.usage.input_tokens, 120);

    let files: Vec<_> = std::fs::read_dir(&dir).unwrap().collect();
    assert_eq!(files.len(), 1, "one snapshot, no leftover temp file");
    let text = std::fs::read_to_string(files[0].as_ref().unwrap().path()).unwrap();
    for forbidden in [
        "authorization",
        "api_key",
        "api-key",
        "Bearer",
        "x-api-key",
        "resp_should_not_be_saved",
        "headers",
        "Decide what happens",
        "You are the world engine",
    ] {
        assert!(
            !text.to_lowercase().contains(&forbidden.to_lowercase()),
            "snapshot leaks {forbidden}"
        );
    }

    // replay with an inner client that must never be called
    let never = MockClient::new().with_error(LlmError::Config("must not be called".into()));
    let replay = RecordReplayClient::new(never, &dir, ReplayMode::Replay).with_target(target);
    let r = replay
        .complete(fixture_request().prompt_version("world-v1"))
        .await
        .unwrap();
    assert_eq!(r.text, live.text);
    assert_eq!(r.usage, live.usage);
    assert_eq!(r.model.as_str(), "claude-example");
    assert_eq!(r.provider, Provider::Anthropic);
    assert_eq!(r.finish_reason, FinishReason::Stop);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn replay_without_snapshot_fails_clearly_and_never_calls_inner() {
    let dir = tmp("missing");
    let inner = Arc::new(MockClient::new());
    inner.push_text("should not be used");
    let replay = RecordReplayClient::new(inner.clone(), &dir, ReplayMode::Replay);
    let e = replay.complete(fixture_request()).await.unwrap_err();
    let LlmError::NoRecording(msg) = &e else {
        panic!("{e:?}")
    };
    assert!(msg.contains(&replay.key_for(&fixture_request())));
    assert!(
        !msg.contains("Decide what happens"),
        "prompt text must not be in the message"
    );
    assert!(!e.is_retryable());
    assert!(inner.requests().is_empty());
}

#[tokio::test]
async fn record_calls_inner_once_per_key_unless_overwrite() {
    let dir = tmp("once");
    let inner = Arc::new(MockClient::deterministic());
    let rec = RecordReplayClient::new(inner.clone(), &dir, ReplayMode::Record);
    let a = rec.complete(fixture_request()).await.unwrap();
    let b = rec.complete(fixture_request()).await.unwrap();
    assert_eq!(a.text, b.text);
    assert_eq!(inner.requests().len(), 1);
    rec.complete(fixture_request().user("different"))
        .await
        .unwrap();
    assert_eq!(inner.requests().len(), 2);
    let again = RecordReplayClient::new(inner.clone(), &dir, ReplayMode::Record).overwrite(true);
    again.complete(fixture_request()).await.unwrap();
    assert_eq!(inner.requests().len(), 3);
    // inner errors are not recorded
    let failing = RecordReplayClient::new(
        MockClient::new().with_error(LlmError::Timeout),
        &dir,
        ReplayMode::Record,
    );
    assert_eq!(
        failing
            .complete(fixture_request().user("x"))
            .await
            .unwrap_err(),
        LlmError::Timeout
    );
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn passthrough_reads_and_writes_nothing() {
    let dir = tmp("pass");
    let inner = MockClient::deterministic();
    let c = RecordReplayClient::new(inner, &dir, ReplayMode::Passthrough);
    c.complete(fixture_request()).await.unwrap();
    assert!(!dir.exists());
}

#[test]
fn from_env_never_enables_recording_by_accident() {
    let none = |_: &str| None::<String>;
    assert!(
        RecordReplayClient::from_env(MockClient::new(), none)
            .unwrap()
            .is_none()
    );
    let bad = |k: &str| (k == "LLM_REPLAY_MODE").then(|| "yes".to_owned());
    assert!(RecordReplayClient::from_env(MockClient::new(), bad).is_err());
    let no_dir = |k: &str| (k == "LLM_REPLAY_MODE").then(|| "replay".to_owned());
    assert!(RecordReplayClient::from_env(MockClient::new(), no_dir).is_err());
    let ok = |k: &str| match k {
        "LLM_REPLAY_MODE" => Some("Replay".to_owned()),
        "LLM_REPLAY_DIR" => Some("/x".to_owned()),
        _ => None,
    };
    let c = RecordReplayClient::from_env(MockClient::new(), ok)
        .unwrap()
        .unwrap();
    assert_eq!(c.mode(), ReplayMode::Replay);
    assert_eq!(c.metering_mode(), Mode::Replay);
}

#[tokio::test]
async fn checked_in_fixture_replays_without_network_and_meters() {
    let replay = RecordReplayClient::new(MockClient::new(), FIXTURES, ReplayMode::Replay)
        .with_target(target);
    let prices = PriceTable::new().with(
        "claude-example",
        ModelPrice {
            input_micro_usd_per_mtok: 1_000_000,
            output_micro_usd_per_mtok: 5_000_000,
            cached_input_micro_usd_per_mtok: None,
            cache_write_micro_usd_per_mtok: None,
        },
    );
    let metered = MeteredClient::new(replay, Mode::Replay, prices);
    let r = metered
        .complete(fixture_request())
        .await
        .expect("fixture present");
    assert_eq!(r.text, "{\"action\":\"rest\"}");
    let t = metered.meter().snapshot().total;
    assert_eq!(t.input_tokens, 120);
    assert_eq!(t.cost_micro_usd, 0);
    assert!(t.estimated_live_cost_micro_usd > 0);
}

/// Regenerates `tests/fixtures/replay` (offline: uses a mock, no network, no key).
#[tokio::test]
#[ignore = "rewrites checked-in fixtures; run by hand when the key format changes"]
async fn regenerate_fixture() {
    let _ = std::fs::remove_dir_all(FIXTURES);
    let mock = MockClient::new();
    mock.push(Ok(recorded_response()));
    let rec = RecordReplayClient::new(mock, FIXTURES, ReplayMode::Record).with_target(target);
    rec.complete(fixture_request()).await.unwrap();
}

#[tokio::test]
async fn fallback_info_survives_record_and_replay() {
    use llmapi::FallbackInfo;
    let dir = tmp("fallback");
    let mut resp = recorded_response();
    resp.fallback = Some(FallbackInfo {
        primary_provider: Provider::OpenAi,
        primary_model: "m1".into(),
        primary_error: LlmError::Timeout,
    });
    let mock = MockClient::new();
    mock.push(Ok(resp));
    let rec = RecordReplayClient::new(mock, &dir, ReplayMode::Record).with_target(target);
    rec.complete(fixture_request()).await.unwrap();

    let replay =
        RecordReplayClient::new(MockClient::new(), &dir, ReplayMode::Replay).with_target(target);
    let got = replay.complete(fixture_request()).await.unwrap();
    let f = got.fallback.expect("fallback restored");
    assert_eq!(f.primary_provider, Provider::OpenAi);
    assert_eq!(f.primary_model.as_str(), "m1");
    assert_eq!(f.primary_error.kind(), "timeout");
    let _ = std::fs::remove_dir_all(&dir);
}
