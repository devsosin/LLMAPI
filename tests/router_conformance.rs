//! The shared adapter conformance suite, run through `Router::from_config` (real adapters
//! behind the router, mock HTTP server). Proves the router adds no behavior drift.
#![cfg(feature = "openai")]

mod common;

use std::sync::Arc;

use common::{Conformance, FAKE_KEY};
use llmapi::{LlmClient, Router, RouterConfig};

const OK: &str = include_str!("fixtures/openai_ok.json");

fn router(url: &str) -> Arc<dyn LlmClient> {
    let toml = format!(
        "[tiers.world]\nprovider='openai'\nmodel='world-model'\n\
         [tiers.chief]\nprovider='openai'\nmodel='chief-model'\n\
         [providers.openai]\napi_key_env='TEST_KEY'\nbase_url='{url}'"
    );
    let cfg = RouterConfig::from_toml(&toml).expect("config");
    let r = Router::from_config(cfg, |k| (k == "TEST_KEY").then(|| FAKE_KEY.to_owned()))
        .expect("router");
    Arc::new(r)
}

#[tokio::test]
async fn router_passes_the_conformance_suite() {
    Conformance {
        make: router,
        ok_body: OK.to_owned(),
        expected_text: "{\"action\":\"rest\"}".to_owned(),
    }
    .run_all()
    .await;
}
