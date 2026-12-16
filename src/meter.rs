//! Token and cost metering: one [`UsageRecord`] per call, a [`Meter`] sink hook for the
//! server (DB, logs) and an in-memory aggregate with daily and monthly totals.

use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use crate::{
    LlmClient, LlmError, LlmRequest, LlmResponse, ModelId, PriceTable, Provider, Tier, Usage,
    hash::prompt_hash,
};

/// Where a call's answer came from. Only `Live` calls cost money.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mode {
    Live,
    Replay,
    Mock,
}

/// How a call ended: `Ok`, or the [`LlmError::kind`] of the failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Outcome {
    Ok,
    Error(&'static str),
}

/// Facts about one call. Never holds prompt text or keys, only a hash of the prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageRecord {
    pub tier: Tier,
    /// `None` when the call failed and the wrapper does not know the target
    /// (see [`MeteredClient::with_target_hint`]).
    pub provider: Option<Provider>,
    pub model: Option<ModelId>,
    pub prompt_version: Option<String>,
    /// SHA-256 (hex) of system + messages.
    pub prompt_hash: String,
    pub usage: Usage,
    /// Cost in micro-USD. `Some(0)` for replay, mock and failed calls; `None` for a live call
    /// whose model has no price (tokens are still recorded).
    pub cost_micro_usd: Option<u64>,
    /// For replay and mock calls: what the call would have cost live (`None` = no price).
    pub estimated_live_cost_micro_usd: Option<u64>,
    pub latency: Duration,
    pub outcome: Outcome,
    pub mode: Mode,
    /// Seconds since the Unix epoch (UTC) when the call finished.
    pub at_unix_secs: u64,
    /// Set when the tier's fallback was tried after the primary failed.
    pub fallback: Option<FallbackNote>,
}

/// A call that went to the fallback. When it answered, `provider`/`model` of the record are the
/// fallback's; when both failed the outcome is `Error("fallback_failed")` and `provider`/`model`
/// are the primary target (from the hint).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FallbackNote {
    pub primary_provider: Option<Provider>,
    pub primary_model: Option<ModelId>,
    /// [`LlmError::kind`] of the primary failure (what a circuit breaker counts).
    pub primary_error: &'static str,
    /// The fallback target. When it answered, the record's `provider`/`model`; when both failed,
    /// from [`MeteredClient::with_fallback_hint`] (`None` without a hint).
    pub fallback_provider: Option<Provider>,
    pub fallback_model: Option<ModelId>,
    /// [`LlmError::kind`] of the fallback failure; `None` when the fallback answered.
    pub fallback_error: Option<&'static str>,
}

/// Sink for usage records. Must not block for long: it runs on the call path.
pub trait Meter: Send + Sync {
    fn record(&self, record: &UsageRecord);
}

/// Sums over a set of calls.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Totals {
    pub calls: u64,
    pub errors: u64,
    /// Calls that went to the fallback (answered or not), including both-failed calls.
    pub fallback_calls: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cached_input_tokens: u64,
    pub reasoning_tokens: u64,
    /// Real spend: live calls only.
    pub cost_micro_usd: u64,
    /// Live calls whose model had no price (their cost is missing from `cost_micro_usd`).
    pub unpriced_calls: u64,
    /// Replay and mock calls.
    pub simulated_calls: u64,
    /// What the replay and mock calls would have cost live (priced models only).
    pub estimated_live_cost_micro_usd: u64,
}

impl Totals {
    fn add(&mut self, r: &UsageRecord) {
        self.calls += 1;
        if r.outcome != Outcome::Ok {
            self.errors += 1;
        }
        if r.fallback.is_some() {
            self.fallback_calls += 1;
        }
        self.input_tokens += u64::from(r.usage.input_tokens);
        self.output_tokens += u64::from(r.usage.output_tokens);
        self.cached_input_tokens += u64::from(r.usage.cached_input_tokens);
        self.reasoning_tokens += u64::from(r.usage.reasoning_tokens);
        match (r.mode, r.cost_micro_usd) {
            (Mode::Live, Some(c)) => self.cost_micro_usd += c,
            (Mode::Live, None) => self.unpriced_calls += 1,
            _ => self.simulated_calls += 1,
        }
        self.estimated_live_cost_micro_usd += r.estimated_live_cost_micro_usd.unwrap_or(0);
    }
}

/// Copy of the aggregates at one moment. Days are `YYYY-MM-DD`, months `YYYY-MM` (UTC).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MeterSnapshot {
    pub total: Totals,
    pub by_tier: HashMap<Tier, Totals>,
    pub by_model: HashMap<String, Totals>,
    pub by_day: BTreeMap<String, Totals>,
    pub by_month: BTreeMap<String, Totals>,
    pub by_tier_day: HashMap<Tier, BTreeMap<String, Totals>>,
    pub by_tier_month: HashMap<Tier, BTreeMap<String, Totals>>,
}

/// Default sink: keeps aggregates in memory (bounded by tiers × models × days).
#[derive(Debug, Default)]
pub struct MemoryMeter {
    inner: Mutex<MeterSnapshot>,
}

impl MemoryMeter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn snapshot(&self) -> MeterSnapshot {
        lock(&self.inner).clone()
    }

    /// Clears the aggregates (e.g. after the server persisted a period).
    pub fn reset(&self) {
        *lock(&self.inner) = MeterSnapshot::default();
    }
}

impl Meter for MemoryMeter {
    fn record(&self, r: &UsageRecord) {
        let (day, month) = day_and_month(r.at_unix_secs);
        let model = r.model.as_ref().map_or("unknown", ModelId::as_str);
        let mut s = lock(&self.inner);
        s.total.add(r);
        s.by_tier.entry(r.tier).or_default().add(r);
        s.by_model.entry(model.to_owned()).or_default().add(r);
        s.by_day.entry(day.clone()).or_default().add(r);
        s.by_month.entry(month.clone()).or_default().add(r);
        s.by_tier_day
            .entry(r.tier)
            .or_default()
            .entry(day)
            .or_default()
            .add(r);
        s.by_tier_month
            .entry(r.tier)
            .or_default()
            .entry(month)
            .or_default()
            .add(r);
    }
}

type TargetHint = Arc<dyn Fn(Tier) -> Option<(Provider, ModelId)> + Send + Sync>;

/// Wraps any [`LlmClient`] (usually the [`Router`](crate::Router)) and records every call,
/// successful or not, in an in-memory [`MemoryMeter`] plus optional extra sinks.
pub struct MeteredClient<C> {
    inner: C,
    mode: Mode,
    prices: PriceTable,
    memory: Arc<MemoryMeter>,
    sinks: Vec<Arc<dyn Meter>>,
    hint: Option<TargetHint>,
    fallback_hint: Option<TargetHint>,
}

impl<C: LlmClient> MeteredClient<C> {
    /// `mode` says what `inner` is: `Live` for real adapters, `Replay`/`Mock` otherwise.
    pub fn new(inner: C, mode: Mode, prices: PriceTable) -> Self {
        Self {
            inner,
            mode,
            prices,
            memory: Arc::new(MemoryMeter::new()),
            sinks: Vec::new(),
            hint: None,
            fallback_hint: None,
        }
    }

    /// Adds a sink (the server's DB or log writer).
    pub fn with_sink(mut self, sink: Arc<dyn Meter>) -> Self {
        self.sinks.push(sink);
        self
    }

    /// Tells the wrapper which provider/model a tier targets, so failed calls (which have no
    /// response) still carry them. `Router::target` fits.
    pub fn with_target_hint(
        mut self,
        hint: impl Fn(Tier) -> Option<(Provider, ModelId)> + Send + Sync + 'static,
    ) -> Self {
        self.hint = Some(Arc::new(hint));
        self
    }

    /// Tells the wrapper which fallback a tier has, so a both-failed call records the fallback
    /// target too. `Router::configured_fallback` fits.
    pub fn with_fallback_hint(
        mut self,
        hint: impl Fn(Tier) -> Option<(Provider, ModelId)> + Send + Sync + 'static,
    ) -> Self {
        self.fallback_hint = Some(Arc::new(hint));
        self
    }

    /// The built-in aggregate; call `snapshot()` on it for daily/monthly totals.
    pub fn meter(&self) -> Arc<MemoryMeter> {
        self.memory.clone()
    }

    fn emit(&self, record: &UsageRecord) {
        self.memory.record(record);
        for s in &self.sinks {
            s.record(record);
        }
    }
}

#[async_trait::async_trait]
impl<C: LlmClient> LlmClient for MeteredClient<C> {
    async fn complete(&self, req: LlmRequest) -> Result<LlmResponse, LlmError> {
        let tier = req.tier;
        let prompt_version = req.prompt_version.clone();
        let hash = prompt_hash(&req);
        let started = Instant::now();
        let result = self.inner.complete(req).await;
        let at_unix_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let record = match &result {
            Ok(r) => {
                let priced = self.prices.cost_micro_usd(r.model.as_str(), &r.usage);
                let (cost, estimate) = match self.mode {
                    Mode::Live => (priced, None),
                    _ => (Some(0), priced),
                };
                UsageRecord {
                    tier,
                    provider: Some(r.provider),
                    model: Some(r.model.clone()),
                    prompt_version,
                    prompt_hash: hash,
                    usage: r.usage,
                    cost_micro_usd: cost,
                    estimated_live_cost_micro_usd: estimate,
                    latency: r.latency,
                    outcome: Outcome::Ok,
                    mode: self.mode,
                    at_unix_secs,
                    fallback: r.fallback.as_ref().map(|f| FallbackNote {
                        primary_provider: Some(f.primary_provider),
                        primary_model: Some(f.primary_model.clone()),
                        primary_error: f.primary_error.kind(),
                        fallback_provider: Some(r.provider),
                        fallback_model: Some(r.model.clone()),
                        fallback_error: None,
                    }),
                }
            }
            Err(e) => {
                let target = self.hint.as_ref().and_then(|h| h(tier));
                let provider = target.as_ref().map(|t| t.0);
                let model = target.map(|t| t.1);
                let fallback = match e {
                    LlmError::FallbackFailed { primary, fallback } => {
                        let fb = self.fallback_hint.as_ref().and_then(|h| h(tier));
                        Some(FallbackNote {
                            primary_provider: provider,
                            primary_model: model.clone(),
                            primary_error: primary.kind(),
                            fallback_provider: fb.as_ref().map(|t| t.0),
                            fallback_model: fb.map(|t| t.1),
                            fallback_error: Some(fallback.kind()),
                        })
                    }
                    _ => None,
                };
                UsageRecord {
                    tier,
                    provider,
                    model,
                    fallback,
                    prompt_version,
                    prompt_hash: hash,
                    usage: Usage::default(),
                    cost_micro_usd: Some(0),
                    estimated_live_cost_micro_usd: None,
                    latency: started.elapsed(),
                    outcome: Outcome::Error(e.kind()),
                    mode: self.mode,
                    at_unix_secs,
                }
            }
        };
        self.emit(&record);
        result
    }
}

/// UTC `(YYYY-MM-DD, YYYY-MM)` of a Unix timestamp (civil-from-days, no date crate).
fn day_and_month(unix_secs: u64) -> (String, String) {
    let days = i64::try_from(unix_secs / 86_400).unwrap_or(0);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    (format!("{y:04}-{m:02}-{d:02}"), format!("{y:04}-{m:02}"))
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

#[cfg(test)]
mod tests {
    use super::day_and_month;

    #[test]
    fn unix_time_to_utc_dates() {
        assert_eq!(day_and_month(0).0, "1970-01-01");
        assert_eq!(day_and_month(951_782_400).0, "2000-02-29");
        assert_eq!(day_and_month(1_797_379_200).0, "2026-12-16");
        assert_eq!(day_and_month(1_798_761_599).1, "2026-12");
        assert_eq!(day_and_month(1_798_761_600).0, "2027-01-01");
    }
}
