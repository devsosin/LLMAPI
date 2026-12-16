use std::sync::{Arc, Mutex};

use llmapi::{
    FinishReason, LlmClient, LlmError, LlmRequest, LlmResponse, MemoryMeter, Meter, MeteredClient,
    MockClient, Mode, ModelPrice, Outcome, PriceTable, Provider, Tier, Usage, UsageRecord,
};

fn prices() -> PriceTable {
    PriceTable::from_toml(include_str!("../llmapi.prices.example.toml")).expect("prices")
}

fn response(model: &str, usage: Usage) -> LlmResponse {
    LlmResponse {
        text: "ok".into(),
        usage,
        latency: std::time::Duration::from_millis(5),
        tier: Tier::World,
        provider: Provider::Anthropic,
        model: model.into(),
        response_id: None,
        finish_reason: FinishReason::Stop,
        prompt_version: None,
        fallback: None,
    }
}

fn usage(input: u32, cached: u32, output: u32, reasoning: u32) -> Usage {
    Usage {
        input_tokens: input,
        cached_input_tokens: cached,
        output_tokens: output,
        reasoning_tokens: reasoning,
        cache_write_tokens: 0,
    }
}

const M: &str = "REPLACE-WITH-FRONTIER-MODEL";

#[test]
fn cost_counts_cached_and_reasoning_as_subsets() {
    let p = ModelPrice {
        input_micro_usd_per_mtok: 5_000_000,
        output_micro_usd_per_mtok: 25_000_000,
        cached_input_micro_usd_per_mtok: Some(500_000),
        cache_write_micro_usd_per_mtok: None,
    };
    // 1M input of which 400k cached: 600k*5 + 400k*0.5 = 3.2 USD; 100k output (40k reasoning) = 2.5 USD
    let c = p.cost_micro_usd(&usage(1_000_000, 400_000, 100_000, 40_000));
    assert_eq!(c, 3_200_000 + 2_500_000);
    // no cached price: cached tokens cost the normal input price
    let q = ModelPrice {
        cached_input_micro_usd_per_mtok: None,
        cache_write_micro_usd_per_mtok: None,
        ..p
    };
    assert_eq!(
        q.cost_micro_usd(&usage(1_000_000, 400_000, 0, 0)),
        5_000_000
    );
    // cached larger than input (bad data) is clamped, never negative
    assert_eq!(p.cost_micro_usd(&usage(10, 99, 0, 0)), 5); // clamped to 10 cached tokens
}

#[test]
fn price_table_loads_from_toml_and_json() {
    let t = prices();
    assert!(t.get(M).is_some() && t.as_of.is_some());
    let j = PriceTable::from_json(
        r#"{"as_of":"2026-12-16","models":{"m":{"input_micro_usd_per_mtok":1,"output_micro_usd_per_mtok":2}}}"#,
    )
    .unwrap();
    assert_eq!(
        j.cost_micro_usd("m", &usage(1_000_000, 0, 1_000_000, 0)),
        Some(3)
    );
    assert_eq!(j.cost_micro_usd("unknown", &usage(1, 0, 1, 0)), None);
    assert!(PriceTable::from_toml("models = 3").is_err());
}

#[tokio::test]
async fn per_tier_and_per_model_totals_with_cost() {
    let mock = MockClient::new();
    mock.push(Ok(response(M, usage(1_000_000, 0, 100_000, 10_000))));
    mock.push(Ok(response(M, usage(2_000_000, 1_000_000, 0, 0))));
    mock.push(Ok(response("no-price-model", usage(100, 0, 50, 0))));
    let c = MeteredClient::new(mock, Mode::Live, prices());
    c.complete(LlmRequest::new(Tier::World).user("a"))
        .await
        .unwrap();
    c.complete(LlmRequest::new(Tier::World).user("b"))
        .await
        .unwrap();
    c.complete(LlmRequest::new(Tier::Npc).user("c"))
        .await
        .unwrap();

    let s = c.meter().snapshot();
    assert_eq!(s.total.calls, 3);
    assert_eq!(s.by_tier[&Tier::World].calls, 2);
    assert_eq!(s.by_tier[&Tier::Npc].calls, 1);
    // call1: 5 + 2.5 USD; call2: 1M*5 + 1M*0.5 = 5.5 USD
    assert_eq!(
        s.by_tier[&Tier::World].cost_micro_usd,
        7_500_000 + 5_500_000
    );
    assert_eq!(s.by_tier[&Tier::World].reasoning_tokens, 10_000);
    assert_eq!(s.by_tier[&Tier::World].input_tokens, 3_000_000);
    assert_eq!(s.by_tier[&Tier::Npc].cost_micro_usd, 0);
    assert_eq!(s.by_tier[&Tier::Npc].unpriced_calls, 1);
    assert_eq!(s.by_model[M].calls, 2);
    assert_eq!(s.by_model["no-price-model"].output_tokens, 50);
    // all three calls fall in one UTC day and month
    assert_eq!(s.by_day.len(), 1);
    assert_eq!(s.by_month.values().next().unwrap().calls, 3);
    assert_eq!(
        s.by_tier_day[&Tier::World].values().next().unwrap().calls,
        2
    );
}

#[tokio::test]
async fn errors_and_timeouts_are_recorded() {
    let mock = MockClient::new();
    mock.push_error(LlmError::Timeout);
    mock.push_error(LlmError::Auth("x".into()));
    let c = MeteredClient::new(mock, Mode::Live, prices())
        .with_target_hint(|_| Some((Provider::OpenAi, "hinted".into())));
    let sink = Arc::new(Collect::default());
    let c = c.with_sink(sink.clone());
    assert!(
        c.complete(LlmRequest::new(Tier::Chief).user("a"))
            .await
            .is_err()
    );
    assert!(
        c.complete(LlmRequest::new(Tier::Chief).user("b"))
            .await
            .is_err()
    );

    let recs = sink.0.lock().unwrap();
    assert_eq!(recs[0].outcome, Outcome::Error("timeout"));
    assert_eq!(recs[1].outcome, Outcome::Error("auth"));
    assert_eq!(recs[0].provider, Some(Provider::OpenAi));
    assert_eq!(recs[0].model.as_ref().unwrap().as_str(), "hinted");
    let s = c.meter().snapshot();
    assert_eq!((s.total.calls, s.total.errors), (2, 2));
    assert_eq!(s.by_tier[&Tier::Chief].errors, 2);
}

#[tokio::test]
async fn replay_and_mock_cost_zero_but_report_live_estimate() {
    for mode in [Mode::Replay, Mode::Mock] {
        let mock = MockClient::new();
        mock.push(Ok(response(M, usage(1_000_000, 0, 0, 0))));
        let c = MeteredClient::new(mock, mode, prices());
        c.complete(LlmRequest::new(Tier::World).user("a"))
            .await
            .unwrap();
        let t = c.meter().snapshot().total;
        assert_eq!(t.cost_micro_usd, 0);
        assert_eq!(t.estimated_live_cost_micro_usd, 5_000_000);
        assert_eq!(t.simulated_calls, 1);
        assert_eq!(t.unpriced_calls, 0);
    }
}

#[tokio::test]
async fn record_has_prompt_hash_and_version_but_never_the_prompt() {
    let secret_prompt = "PRIVATE-PLAYER-TEXT-42";
    let mock = MockClient::new();
    mock.push(Ok(response(M, usage(1, 0, 1, 0))));
    let sink = Arc::new(Collect::default());
    let c = MeteredClient::new(mock, Mode::Live, prices()).with_sink(sink.clone());
    c.complete(
        LlmRequest::new(Tier::World)
            .system("s")
            .user(secret_prompt)
            .prompt_version("v7"),
    )
    .await
    .unwrap();
    let rec = sink.0.lock().unwrap()[0].clone();
    assert_eq!(rec.prompt_version.as_deref(), Some("v7"));
    assert_eq!(rec.prompt_hash.len(), 64);
    assert!(!format!("{rec:?}").contains(secret_prompt));
    assert_eq!(rec.mode, Mode::Live);
    assert!(rec.at_unix_secs > 1_700_000_000);
}

#[test]
fn memory_meter_sums_across_days_and_resets() {
    let m = MemoryMeter::new();
    let base = UsageRecord {
        tier: Tier::World,
        provider: Some(Provider::OpenAi),
        model: Some("m".into()),
        prompt_version: None,
        fallback: None,
        prompt_hash: String::new(),
        usage: usage(10, 0, 5, 0),
        cost_micro_usd: Some(100),
        estimated_live_cost_micro_usd: None,
        latency: std::time::Duration::ZERO,
        outcome: Outcome::Ok,
        mode: Mode::Live,
        at_unix_secs: 1_797_379_200, // 2026-12-16
    };
    m.record(&base);
    m.record(&UsageRecord {
        at_unix_secs: 1_797_379_200 + 86_400,
        ..base.clone()
    });
    m.record(&UsageRecord {
        at_unix_secs: 1_798_761_600,
        ..base
    }); // 2027-01-01
    let s = m.snapshot();
    assert_eq!(s.by_day["2026-12-16"].cost_micro_usd, 100);
    assert_eq!(s.by_day.len(), 3);
    assert_eq!(s.by_month["2026-12"].calls, 2);
    assert_eq!(s.by_month["2027-01"].calls, 1);
    assert_eq!(s.total.cost_micro_usd, 300);
    m.reset();
    assert_eq!(m.snapshot().total.calls, 0);
}

#[derive(Default)]
struct Collect(Mutex<Vec<UsageRecord>>);

impl Meter for Collect {
    fn record(&self, r: &UsageRecord) {
        self.0.lock().unwrap().push(r.clone());
    }
}

#[test]
fn cache_write_tokens_use_their_own_price() {
    let p = ModelPrice {
        input_micro_usd_per_mtok: 3_000_000,
        output_micro_usd_per_mtok: 15_000_000,
        cached_input_micro_usd_per_mtok: Some(300_000),
        cache_write_micro_usd_per_mtok: Some(3_750_000),
    };
    // 1M input = 200k fresh + 300k cached + 500k cache write; 100k output
    let u = Usage {
        input_tokens: 1_000_000,
        cached_input_tokens: 300_000,
        cache_write_tokens: 500_000,
        output_tokens: 100_000,
        reasoning_tokens: 0,
    };
    // 0.6 + 0.09 + 1.875 + 1.5 USD
    assert_eq!(
        p.cost_micro_usd(&u),
        600_000 + 90_000 + 1_875_000 + 1_500_000
    );
    // without a write price it falls back to the input price
    let q = ModelPrice {
        cache_write_micro_usd_per_mtok: None,
        ..p
    };
    assert_eq!(
        q.cost_micro_usd(&u),
        600_000 + 90_000 + 1_500_000 + 1_500_000
    );
    // inconsistent counts never underflow or over-charge input
    let bad = Usage {
        input_tokens: 10,
        cached_input_tokens: 8,
        cache_write_tokens: 50,
        ..Usage::default()
    };
    let _ = p.cost_micro_usd(&bad);
}

#[tokio::test]
async fn fallback_calls_are_marked_in_records() {
    use llmapi::{FallbackInfo, FallbackNote};
    let sink = Arc::new(Collect::default());
    let mock = MockClient::new();
    let mut ok = response("m2", usage(10, 5, 0, 0));
    ok.provider = Provider::Anthropic;
    ok.fallback = Some(FallbackInfo {
        primary_provider: Provider::OpenAi,
        primary_model: "m1".into(),
        primary_error: LlmError::Timeout,
    });
    mock.push(Ok(ok));
    mock.push_error(LlmError::FallbackFailed {
        primary: Box::new(LlmError::Server("x".into())),
        fallback: Box::new(LlmError::Auth("y".into())),
    });
    let c = MeteredClient::new(mock, Mode::Live, prices())
        .with_sink(sink.clone())
        .with_target_hint(|_| Some((Provider::OpenAi, "m1".into())))
        .with_fallback_hint(|_| Some((Provider::Anthropic, "m2".into())));
    c.complete(LlmRequest::new(Tier::Chief).user("a"))
        .await
        .unwrap();
    c.complete(LlmRequest::new(Tier::Chief).user("b"))
        .await
        .unwrap_err();
    let recs = sink.0.lock().unwrap();
    assert_eq!(
        recs[0].fallback,
        Some(FallbackNote {
            primary_provider: Some(Provider::OpenAi),
            primary_model: Some("m1".into()),
            primary_error: "timeout",
            fallback_provider: Some(Provider::Anthropic),
            fallback_model: Some("m2".into()),
            fallback_error: None,
        })
    );
    assert_eq!(recs[0].provider, Some(Provider::Anthropic));
    assert_eq!(recs[1].outcome, Outcome::Error("fallback_failed"));
    let n = recs[1].fallback.as_ref().unwrap();
    assert_eq!(
        (n.primary_error, n.fallback_error),
        ("server", Some("auth"))
    );
    assert_eq!(n.fallback_provider, Some(Provider::Anthropic));
    assert_eq!(n.fallback_model.as_ref().map(|m| m.as_str()), Some("m2"));
    assert_eq!(c.meter().snapshot().total.fallback_calls, 2);
}
