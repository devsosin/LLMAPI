//! `thinking_mode` in the router config reaches the adapters (mock servers, no keys).
#![cfg(all(feature = "anthropic", feature = "gemini"))]

mod common;

use common::{MockServer, Reply};
use llmapi::{LlmClient, LlmRequest, Router, RouterConfig, Thinking, ThinkingMode, Tier};
use serde_json::json;

const ANTHROPIC_OK: &str = include_str!("fixtures/anthropic_ok.json");
const GEMINI_OK: &str = include_str!("fixtures/gemini_ok.json");

#[test]
fn thinking_mode_parses_defaults_to_level_and_env_overrides_it() {
    let mut cfg = RouterConfig::from_toml(
        "[tiers.world]\nprovider='anthropic'\nmodel='m'\n\
         [tiers.chief]\nprovider='gemini'\nmodel='g'\nthinking_mode='budget'\n\
         fallback={provider='anthropic', model='old', thinking_mode='budget'}",
    )
    .expect("config");
    assert_eq!(cfg.tiers[&Tier::World].thinking_mode, ThinkingMode::Level);
    assert_eq!(cfg.tiers[&Tier::Chief].thinking_mode, ThinkingMode::Budget);
    assert_eq!(
        cfg.tiers[&Tier::Chief]
            .fallback
            .as_ref()
            .expect("fb")
            .thinking_mode,
        ThinkingMode::Budget
    );
    cfg.apply_env(|k| (k == "LLM_WORLD_THINKING_MODE").then(|| "Budget".to_owned()))
        .expect("env");
    assert_eq!(cfg.tiers[&Tier::World].thinking_mode, ThinkingMode::Budget);
    assert!(
        cfg.apply_env(|k| (k == "LLM_WORLD_THINKING_MODE").then(|| "x".to_owned()))
            .is_err()
    );
}

#[tokio::test]
async fn router_builds_adapters_with_the_configured_mode_per_tier() {
    let claude = MockServer::start(vec![
        Reply::json(200, ANTHROPIC_OK),
        Reply::json(200, ANTHROPIC_OK),
    ])
    .await;
    let gemini = MockServer::start(vec![Reply::json(200, GEMINI_OK)]).await;
    let cfg = RouterConfig::from_toml(&format!(
        "[tiers.world]\nprovider='anthropic'\nmodel='new'\n\
         [tiers.chief]\nprovider='gemini'\nmodel='g25'\nthinking_mode='budget'\n\
         [tiers.npc]\nprovider='anthropic'\nmodel='old'\nthinking_mode='budget'\n\
         [providers.anthropic]\nbase_url='{}'\n[providers.gemini]\nbase_url='{}'",
        claude.url, gemini.url
    ))
    .expect("config");
    let router = Router::from_config(cfg, |_| Some("fake-key".to_owned())).expect("router");

    let ask = |tier| {
        LlmRequest::new(tier)
            .user("hi")
            .thinking(Thinking::Medium)
            .max_output_tokens(8000)
    };
    router.complete(ask(Tier::World)).await.expect("world");
    router.complete(ask(Tier::Npc)).await.expect("npc");
    router.complete(ask(Tier::Chief)).await.expect("chief");

    let c = claude.requests();
    assert_eq!(c[0].json()["thinking"], json!({"type": "adaptive"}));
    assert_eq!(c[0].json()["output_config"]["effort"], "medium");
    assert_eq!(
        c[1].json()["thinking"],
        json!({"type": "enabled", "budget_tokens": 4096})
    );
    let g = gemini.requests()[0].json();
    assert_eq!(
        g["generationConfig"]["thinkingConfig"],
        json!({"thinkingBudget": 8192})
    );
}
