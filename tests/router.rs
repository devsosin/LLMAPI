use std::{collections::HashMap, sync::Arc, time::Duration};

use llmapi::{
    LlmClient, LlmError, LlmRequest, MockClient, Provider, Router, RouterConfig, Thinking, Tier,
    TierStatus,
};

const EXAMPLE: &str = include_str!("../llmapi.example.toml");

fn mocks() -> (Arc<MockClient>, Arc<MockClient>) {
    (Arc::new(MockClient::new()), Arc::new(MockClient::new()))
}

fn router(cfg: &str, a: &Arc<MockClient>, b: &Arc<MockClient>) -> Router {
    let mut clients: HashMap<Provider, Arc<dyn LlmClient>> = HashMap::new();
    clients.insert(Provider::OpenAi, a.clone());
    clients.insert(Provider::Anthropic, b.clone());
    Router::new(RouterConfig::from_toml(cfg).expect("config"), clients).expect("router")
}

fn req(tier: Tier) -> LlmRequest {
    LlmRequest::new(tier).user("hi")
}

#[tokio::test]
async fn changing_only_the_config_moves_a_tier_to_another_provider() {
    let (openai, claude) = mocks();
    openai.push_text("from-openai");
    claude.push_text("from-claude");

    let on_openai = router(
        "[tiers.world]\nprovider='openai'\nmodel='m1'",
        &openai,
        &claude,
    );
    assert_eq!(
        on_openai.complete(req(Tier::World)).await.unwrap().text,
        "from-openai"
    );

    let on_claude = router(
        "[tiers.world]\nprovider='anthropic'\nmodel='m2'",
        &openai,
        &claude,
    );
    assert_eq!(
        on_claude.complete(req(Tier::World)).await.unwrap().text,
        "from-claude"
    );
    assert_eq!(openai.requests().len(), 1);
    assert_eq!(claude.requests().len(), 1);
}

#[tokio::test]
async fn tier_defaults_fill_only_unset_request_fields() {
    let (a, b) = mocks();
    a.push_text("x").push_text("y");
    let r = router(
        "[tiers.npc]\nprovider='openai'\nmodel='m'\nthinking='low'\nmax_output_tokens=50\ntimeout_secs=9",
        &a,
        &b,
    );
    r.complete(req(Tier::Npc)).await.unwrap();
    r.complete(req(Tier::Npc).max_output_tokens(7).thinking(Thinking::High))
        .await
        .unwrap();
    let seen = a.requests();
    assert_eq!(seen[0].thinking, Some(Thinking::Low));
    assert_eq!(seen[0].max_output_tokens, Some(50));
    assert_eq!(seen[0].timeout, Some(Duration::from_secs(9)));
    assert_eq!(seen[1].thinking, Some(Thinking::High));
    assert_eq!(seen[1].max_output_tokens, Some(7));
}

#[tokio::test]
async fn unconfigured_or_clientless_tier_is_unavailable_not_a_crash() {
    let (a, b) = mocks();
    let r = router("[tiers.world]\nprovider='gemini'\nmodel='m'", &a, &b);
    assert!(!r.is_available(Tier::World));
    assert!(!r.is_available(Tier::Chief));
    let e = r.complete(req(Tier::World)).await.unwrap_err();
    assert!(matches!(e, LlmError::Unavailable(_)), "{e:?}");
    assert!(!e.is_retryable());
    let e = r.complete(req(Tier::Chief)).await.unwrap_err();
    assert!(matches!(e, LlmError::Unavailable(_)));
    assert!(a.requests().is_empty() && b.requests().is_empty());
}

#[tokio::test]
async fn fallback_serves_on_retryable_or_auth_errors_only() {
    let cfg = "[tiers.world]\nprovider='openai'\nmodel='m'\n\
               fallback={provider='anthropic',model='f'}";
    let (a, b) = mocks();
    a.push_error(LlmError::Server("boom".into()));
    a.push_error(LlmError::Auth("bad".into()));
    a.push_error(LlmError::InvalidRequest("nope".into()));
    b.push_text("backup").push_text("backup2");
    let r = router(cfg, &a, &b);
    assert_eq!(r.complete(req(Tier::World)).await.unwrap().text, "backup");
    assert_eq!(r.complete(req(Tier::World)).await.unwrap().text, "backup2");
    let e = r.complete(req(Tier::World)).await.unwrap_err();
    assert_eq!(e, LlmError::InvalidRequest("nope".into()));
    assert_eq!(b.requests().len(), 2, "invalid request must not fall back");
}

#[test]
fn status_reports_provider_model_and_fallback() {
    let (a, b) = mocks();
    let r = router(
        "[tiers.world]\nprovider='openai'\nmodel='m'\nfallback={provider='anthropic',model='f'}",
        &a,
        &b,
    );
    assert_eq!(
        r.status(Tier::World),
        TierStatus::Available {
            provider: Provider::OpenAi,
            model: "m".into(),
            fallback: Some((Provider::Anthropic, "f".into())),
        }
    );
    assert_eq!(r.statuses().len(), 3);
}

#[test]
fn example_file_parses_and_has_no_key_values() {
    let cfg = RouterConfig::from_toml(EXAMPLE).expect("example parses");
    assert_eq!(cfg.tiers.len(), 3);
    assert_eq!(cfg.tiers[&Tier::Npc].provider, Provider::Gemini);
    assert_eq!(cfg.tiers[&Tier::World].thinking, Some(Thinking::High));
    assert!(!EXAMPLE.contains("sk-") && !EXAMPLE.contains("AIza"));
}

#[test]
fn json_config_matches_toml() {
    let json = r#"{"tiers":{"chief":{"provider":"gemini","model":"m"}}}"#;
    let cfg = RouterConfig::from_json(json).unwrap();
    assert_eq!(cfg.tiers[&Tier::Chief].provider, Provider::Gemini);
}

#[test]
fn env_overrides_change_provider_model_and_create_tiers() {
    let mut cfg = RouterConfig::from_toml(EXAMPLE).unwrap();
    let env: HashMap<&str, &str> = HashMap::from([
        ("LLM_WORLD_PROVIDER", "openai"),
        ("LLM_WORLD_MODEL", "other"),
        ("LLM_WORLD_FALLBACK_PROVIDER", "gemini"),
        ("LLM_NPC_TIMEOUT_SECS", "5"),
        ("LLM_NPC_THINKING", "Low"),
        ("LLM_CHIEF_MODEL", "  "),
    ]);
    cfg.apply_env(|k| env.get(k).map(|v| (*v).to_owned()))
        .unwrap();
    let w = &cfg.tiers[&Tier::World];
    assert_eq!((w.provider, w.model.as_str()), (Provider::OpenAi, "other"));
    // fallback was openai; the override moved it to gemini, which differs from the primary
    assert_eq!(w.fallback.as_ref().unwrap().provider, Provider::Gemini);
    assert_eq!(cfg.tiers[&Tier::Npc].timeout_secs, Some(5));
    assert_eq!(cfg.tiers[&Tier::Npc].thinking, Some(Thinking::Low));
    assert_eq!(
        cfg.tiers[&Tier::Chief].model.as_str(),
        "REPLACE-WITH-MID-MODEL"
    );

    let mut empty = RouterConfig::default();
    let only_provider = HashMap::from([("LLM_NPC_PROVIDER", "openai")]);
    let e = empty
        .apply_env(|k| only_provider.get(k).map(|v| (*v).to_owned()))
        .unwrap_err();
    assert!(matches!(e, LlmError::Config(_)));
    let both = HashMap::from([("LLM_NPC_PROVIDER", "openai"), ("LLM_NPC_MODEL", "m")]);
    empty
        .apply_env(|k| both.get(k).map(|v| (*v).to_owned()))
        .unwrap();
    assert_eq!(empty.tiers.len(), 1);
}

#[test]
fn invalid_configs_are_rejected() {
    let same =
        "[tiers.world]\nprovider='openai'\nmodel='m'\nfallback={provider='openai',model='f'}";
    assert!(RouterConfig::from_toml(same).is_err());
    assert!(RouterConfig::from_toml("[tiers.boss]\nprovider='openai'\nmodel='m'").is_err());
    assert!(RouterConfig::from_toml("[tiers.world]\nprovider='mystery'\nmodel='m'").is_err());
}

#[test]
fn from_config_without_keys_reports_unavailable_and_never_prints_values() {
    let cfg = RouterConfig::from_toml(EXAMPLE).unwrap();
    let r = Router::from_config(cfg, |_| None).unwrap();
    for (_, s) in r.statuses() {
        let TierStatus::Unavailable { reason } = s else {
            panic!("expected unavailable without keys");
        };
        assert!(
            reason.contains("_API_KEY") || reason.contains("not compiled"),
            "{reason}"
        );
    }
    let secret = "super-secret-value-123";
    let r = Router::from_config(RouterConfig::from_toml(EXAMPLE).unwrap(), |_| {
        Some(secret.to_owned())
    })
    .unwrap();
    assert!(!format!("{r:?}").contains(secret));
    assert!(!format!("{:?}", r.config()).contains(secret));
}

#[cfg(feature = "openai")]
#[tokio::test]
async fn from_config_builds_a_working_adapter_from_env_key() {
    let cfg = RouterConfig::from_toml(
        "[tiers.world]\nprovider='openai'\nmodel='m'\n[providers.openai]\napi_key_env='MY_KEY'\nbase_url='http://127.0.0.1:1'",
    )
    .unwrap();
    let r = Router::from_config(cfg, |k| (k == "MY_KEY").then(|| "fake".to_owned())).unwrap();
    assert!(r.is_available(Tier::World));
    // unreachable port: a network error proves the adapter was built and called
    let e = r.complete(req(Tier::World)).await.unwrap_err();
    assert!(matches!(e, LlmError::Network(_)), "{e:?}");
}

const FALLBACK_CFG: &str =
    "[tiers.world]\nprovider='openai'\nmodel='m1'\nfallback={provider='anthropic',model='m2'}";

#[tokio::test]
async fn fallback_answer_says_it_was_a_fallback_and_why() {
    let (a, b) = mocks();
    a.push_error(LlmError::Timeout);
    b.push_text("backup");
    let res = router(FALLBACK_CFG, &a, &b)
        .complete(req(Tier::World))
        .await
        .unwrap();
    let info = res.fallback.expect("fallback info");
    assert_eq!(info.primary_provider, Provider::OpenAi);
    assert_eq!(info.primary_model.as_str(), "m1");
    assert_eq!(info.primary_error, LlmError::Timeout);
}

#[tokio::test]
async fn primary_answer_has_no_fallback_info() {
    let (a, b) = mocks();
    a.push_text("main");
    let res = router(FALLBACK_CFG, &a, &b)
        .complete(req(Tier::World))
        .await
        .unwrap();
    assert!(res.fallback.is_none());
}

#[tokio::test]
async fn both_failing_keeps_the_primary_error() {
    let (a, b) = mocks();
    a.push_error(LlmError::Server("boom".into()));
    b.push_error(LlmError::Timeout);
    let e = router(FALLBACK_CFG, &a, &b)
        .complete(req(Tier::World))
        .await
        .unwrap_err();
    assert_eq!(e.kind(), "fallback_failed");
    assert!(e.is_retryable());
    assert_eq!(e.primary_error(), &LlmError::Server("boom".into()));
    assert!(e.to_string().contains("boom"));
}
