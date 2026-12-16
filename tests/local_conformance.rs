//! Behavior every non-HTTP client must share with the adapters: same request metadata echo,
//! Usage invariants, error pass-through, usable from spawned tasks. No network.

use std::{collections::HashMap, sync::Arc, time::Duration};

use llmapi::{
    JsonSchema, LlmClient, LlmError, LlmRequest, MockClient, Provider, RecordReplayClient,
    ReplayMode, Router, RouterConfig, Tier,
};
use serde_json::json;

fn req() -> LlmRequest {
    LlmRequest::new(Tier::World)
        .system("s")
        .user("PROMPT-MARKER")
        .prompt_version("p1")
}

async fn check_success(c: &Arc<dyn LlmClient>) {
    let r = c.complete(req()).await.expect("ok");
    assert_eq!(r.tier, Tier::World);
    assert_eq!(r.prompt_version.as_deref(), Some("p1"));
    assert!(r.usage.input_tokens > 0 && r.usage.output_tokens > 0);
    assert!(r.usage.cached_input_tokens <= r.usage.input_tokens);
    assert!(r.usage.reasoning_tokens <= r.usage.output_tokens);
    let c2 = c.clone();
    tokio::spawn(async move { c2.complete(req()).await })
        .await
        .expect("join")
        .expect("ok in task");
}

fn recording_dir(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("llmapi-lc-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

#[tokio::test]
async fn mock_client_conforms() {
    let c: Arc<dyn LlmClient> = Arc::new(MockClient::deterministic());
    check_success(&c).await;
}

#[tokio::test]
async fn replay_client_conforms() {
    let dir = recording_dir("replay");
    // record once from a mock, then serve only from disk
    let rec = RecordReplayClient::new(MockClient::deterministic(), &dir, ReplayMode::Record);
    rec.complete(req()).await.unwrap();
    let replay: Arc<dyn LlmClient> = Arc::new(RecordReplayClient::new(
        MockClient::new(),
        &dir,
        ReplayMode::Replay,
    ));
    check_success(&replay).await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn router_over_mocks_conforms() {
    let cfg = RouterConfig::from_toml("[tiers.world]\nprovider='openai'\nmodel='m'").unwrap();
    let mut clients: HashMap<Provider, Arc<dyn LlmClient>> = HashMap::new();
    clients.insert(Provider::OpenAi, Arc::new(MockClient::deterministic()));
    let router: Arc<dyn LlmClient> = Arc::new(Router::new(cfg, clients).unwrap());
    check_success(&router).await;
    // unconfigured tier: classified, no panic
    let e = router
        .complete(LlmRequest::new(Tier::Npc).user("x"))
        .await
        .unwrap_err();
    assert!(matches!(e, LlmError::Unavailable(_)));
}

#[tokio::test]
async fn mock_answers_are_deterministic_and_follow_the_schema_flag() {
    let m = MockClient::deterministic();
    let a = m.complete(req()).await.unwrap();
    let b = m.complete(req()).await.unwrap();
    assert_eq!(a.text, b.text);
    assert!(a.text.starts_with("mock:"));
    assert_ne!(a.text, m.complete(req().user("other")).await.unwrap().text);
    let j = m
        .complete(req().json_schema(JsonSchema::new("s", json!({"type":"object"}))))
        .await
        .unwrap();
    let v: serde_json::Value = j.json().expect("schema answers are JSON");
    assert!(v["mock"].is_string());
}

#[tokio::test]
async fn mock_injects_errors_delay_and_malformed_output() {
    let failing =
        MockClient::deterministic().with_error(LlmError::RateLimited { retry_after: None });
    assert!(matches!(
        failing.complete(req()).await,
        Err(LlmError::RateLimited { .. })
    ));
    let slow = MockClient::deterministic().with_delay(Duration::from_millis(300));
    let timed_out = tokio::time::timeout(Duration::from_millis(50), slow.complete(req())).await;
    assert!(timed_out.is_err());
    let bad = MockClient::deterministic().with_malformed_output();
    let r = bad
        .complete(req().json_schema(JsonSchema::new("s", json!({}))))
        .await
        .unwrap();
    assert!(matches!(
        r.json::<serde_json::Value>(),
        Err(LlmError::Parse(_))
    ));
    // scripted results still win over the deterministic fallback
    let scripted = MockClient::deterministic();
    scripted.push_text("scripted");
    assert_eq!(scripted.complete(req()).await.unwrap().text, "scripted");
    assert!(
        scripted
            .complete(req())
            .await
            .unwrap()
            .text
            .starts_with("mock:")
    );
}
