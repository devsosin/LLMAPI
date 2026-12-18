# llmapi

Provider-agnostic async LLM client for Rust. One client, calls by **tier**, structured (JSON schema) output and token usage back. Built for the [Living World](https://github.com/devsosin/living-world-server) server; usable on its own.

License: MIT.

## Status

- `v0.3.x` is usable: core API (`LlmClient`, `LlmRequest`, `LlmResponse`, `Usage`, `LlmError`), the OpenAI Responses (`openai`), Claude (`anthropic`) and Gemini (`gemini`) adapters, the tier `Router`, metering (`MeteredClient`), `RecordReplayClient` and `MockClient`.

## Install (git tag)

```toml
llmapi = { git = "https://github.com/devsosin/LLMAPI", tag = "v0.3.1", default-features = false, features = ["openai", "gemini", "anthropic"] }
```

Pin the latest `v0.3.x` tag; see `CHANGELOG.md` for what each tag changes.

## Usage

```rust
let client: Arc<dyn LlmClient> = /* built from config */;

let req = LlmRequest::new(Tier::World)
    .system("...")
    .user("...")
    .json_schema(JsonSchema::new("decision", schema_json))
    .max_output_tokens(800)
    .thinking(Thinking::High)
    .timeout(Duration::from_secs(60))
    .prompt_version("world-v1");

let res = client.complete(req).await?;     // Result<LlmResponse, LlmError>
let decision: Decision = res.json()?;       // structured output
let used = res.usage;                       // input/output/cached/reasoning tokens
```

A runnable offline example: `cargo run --example server_usage`.

### Tier routing (`Router`)

`Router` is an `LlmClient` that maps each tier to a provider and model from a TOML/JSON file plus `LLM_<TIER>_*` environment overrides (see `llmapi.example.toml`). The file holds only key *variable names*; a missing key or an adapter that is not compiled in makes the tier `TierStatus::Unavailable` (calls return `LlmError::Unavailable`), so the server can fall to `AI_MODE=off`.

```rust
let mut cfg = RouterConfig::from_file("llmapi.toml")?;
cfg.apply_env(|k| std::env::var(k).ok())?;
let router = Router::from_config(cfg, |k| std::env::var(k).ok())?;
if !router.is_available(Tier::World) { /* run that tier as AI_MODE=off */ }
let client: Arc<dyn LlmClient> = Arc::new(router);
```

### Thinking (`Thinking` + `ThinkingMode`)

`Thinking::{Minimal, Low, Medium, High}` is provider-neutral; the model generation decides how it is sent, so it is configured (`thinking_mode` per tier, in the file or `LLM_<TIER>_THINKING_MODE`; the fallback entry has its own), never guessed from the model name:

| Provider | `level` (default) | `budget` |
|---|---|---|
| OpenAI | `reasoning.effort` (mode ignored) | same |
| Anthropic | `thinking: {type: adaptive}` + `output_config.effort` (`Minimal`/`Low` → `low`); Claude 4.6+ | `thinking: {type: enabled, budget_tokens}` 1024/2048/4096/8192; Claude 4.5 and earlier (4.7+ answer 400) |
| Gemini | `thinkingConfig.thinkingLevel` `MINIMAL`..`HIGH` (Gemini 3+; supported levels differ per model) | `thinkingConfig.thinkingBudget` 512/2048/8192/16384 (2.5 series) |

A level or mode the model does not accept comes back as `InvalidRequest`. Direct clients: `AnthropicClient::with_thinking_mode` / `with_tier_thinking_mode` (same on `GeminiClient`). Anthropic reports thinking tokens in `usage.output_tokens_details.thinking_tokens`, which fills `Usage.reasoning_tokens`.

### Metering (`MeteredClient`)

`MeteredClient::new(router, Mode::Live, prices)` wraps any `LlmClient` and records one `UsageRecord` per call (tier, provider, model, prompt version and prompt *hash*, tokens, `cost_micro_usd`, latency, outcome, mode), including failed and timed-out calls. Prices come from a `PriceTable` file (`llmapi.prices.example.toml`, micro-USD per million tokens, `as_of` date); a model without a price gets cost `None` and `unpriced_calls` is counted. Replay and mock calls cost 0 and report `estimated_live_cost_micro_usd`. `client.meter().snapshot()` returns totals per tier, model, UTC day and UTC month (also per tier × day/month); `with_sink(Arc<dyn Meter>)` forwards every record to the server's DB or log.


### Mock, record and replay

- `MockClient::new()` is scripted (`push_text`, `push_error`). `MockClient::deterministic()` answers from the request hash when the queue is empty (`mock:<hash8>`; when a schema is set, the smallest JSON that satisfies it: required properties only, `minItems`, `enum`/`const`, `minimum`, `minLength`, local `$ref`, first `oneOf`/`anyOf`) and offers `with_delay`, `with_error`, `with_malformed_output`.
- `RecordReplayClient::new(inner, dir, mode)` with `ReplayMode::{Record, Replay, Passthrough}`. **Replay** reads `<dir>/<key>.json` only, never calls `inner`, and returns `LlmError::NoRecording` (naming the key) when the snapshot is missing. **Record** serves an existing snapshot, otherwise calls `inner` once and saves the answer (`overwrite(true)` re-records). Failed calls are never saved. Snapshots hold response text, usage, latency, finish reason, tier/provider/model and `prompt_version`; no prompt text, headers or keys.
- The key is `request_key(...)`: SHA-256 of provider, model, `prompt_version`, system, messages, schema, thinking and `max_output_tokens` with sorted JSON keys (not timeout, tier or any key/header). Pass `with_target(|t| router.configured_target(t))` so provider and model are part of the key even when no API key is present.
- `RecordReplayClient::from_env(inner, lookup)` reads `LLM_REPLAY_MODE` (`record|replay|passthrough`) and `LLM_REPLAY_DIR`; unset means `None`, so recording never switches on by itself.
- **Recording by hand (once)**: set the provider key env var and `LLM_REPLAY_MODE=record LLM_REPLAY_DIR=<dir>`, run the scenario, commit the new files in `<dir>`. Then use `replay` in tests and e2e. Change the prompt or `prompt_version` and the old snapshot no longer matches: record again.
- Wrap in `MeteredClient::new(client, replay.metering_mode(), prices)` to meter replayed calls at cost 0 with a live estimate.
- **Tiers**: `World` (frontier), `Chief` (next), `Npc` (small). The caller maps each tier to a provider and a `ModelId` string by configuration, so a new model needs no code change.
- **Errors**: `LlmError` is classified (`Auth`, `RateLimited{retry_after}`, `Timeout`, `InvalidRequest`, `Refused`, `Filtered`, `Server`, `Parse`, `Network`, `Config`); `is_retryable()` tells whether a retry can help. The crate never retries by itself: retries, budget and circuit breaking are the server's policy.
- **Fallback**: on a retryable or auth error the Router tries the tier fallback once. A fallback answer has `response.fallback = Some(FallbackInfo{..})` and its `UsageRecord.fallback` is set. If both fail the error is `LlmError::FallbackFailed`; `err.primary_error()` is the primary provider error (count that for a circuit breaker).
- **Tests**: use `MockClient` (scripted results, records requests). Tests never call real APIs.

## Environment variables

Keys are read only from the environment (`ApiKey::from_env_for(provider)`); a `.env` file is git-ignored. `ApiKey` never prints its value.

```
OPENAI_API_KEY=...
GOOGLE_API_KEY=...
ANTHROPIC_API_KEY=...
```

## Development

```
scripts/verify.sh   # fmt, clippy -D warnings, tests for every feature combination; needs no keys
```

Live-call tests are `#[ignore]` and run by hand (record runs only).

## Versioning

- `0.x`: a public API change bumps the minor version. Consumers pin a git tag; upgrading is one tag change.
- `v0.1.0` was the first version the server consumes; `v0.3.0` adds fallback records, absolute `deadline`, cache-write pricing and removes `llmapi::legacy`. Changes per tag are listed in `CHANGELOG.md`.
