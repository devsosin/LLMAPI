# Changelog

## Unreleased

## v0.3.1

- `ThinkingMode::{Level, Budget}` (#33): how `Thinking` reaches the provider is now configured per tier (`thinking_mode` in `TierConfig`/`FallbackConfig`, `LLM_<TIER>_THINKING_MODE`, or `with_thinking_mode` / `with_tier_thinking_mode` on `AnthropicClient` and `GeminiClient`). New public fields on `TierConfig` and `FallbackConfig` (serde default `level`; struct-literal construction of `FallbackConfig` needs the new field).
- Anthropic: the default now sends `thinking: {type: adaptive}` + `output_config.effort` (Claude 4.7 and later reject the former `enabled`+`budget_tokens` with a 400); `ThinkingMode::Budget` keeps the legacy shape for Claude 4.5 and earlier. `usage.output_tokens_details.thinking_tokens` fills `Usage.reasoning_tokens`; `stop_reason` `model_context_window_exceeded` maps to `FinishReason::MaxTokens`, `tool_use`/`pause_turn` to `Other`; `AnthropicClient::with_api_version`.
- Gemini: `ThinkingMode::Budget` sends `thinkingConfig.thinkingBudget` (2.5 series) instead of `thinkingLevel`.
- README: thinking mapping table.
- README: install snippet and status now point at v0.3.1.

## v0.3.0

- Fallback records (#28): `FallbackNote.fallback_provider`/`fallback_model` (the answering fallback, or from `MeteredClient::with_fallback_hint` when both failed; `Router::configured_fallback` fits), `Totals.fallback_calls`, and replay snapshots keep the fallback info (primary provider, model, error kind; older snapshots still load). New public fields: minor bump.
- Removed the deprecated `llmapi::legacy` module and the `gpt` feature (the server only uses `openai`, `gemini`, `anthropic`); `dotenv` dev-dependency dropped. Breaking for anyone on `legacy`: pin v0.1.x.
- `LlmRequest::deadline(Instant)`: absolute deadline; each adapter call uses the smaller of `timeout` and the time left, so a fallback attempt only gets what remains. A passed deadline fails with `LlmError::Timeout`.
- `reqwest` is now an optional dependency pulled in by the adapter features only.
- Internal: one `LlmResponse` constructor for the adapters and the mock.
- `MockClient::deterministic()` now answers a request with a JSON schema with the smallest JSON that satisfies the schema (was `{"mock":"<hash8>"}`).
- README and CHANGELOG describe v0.1.x usage.
- Fallback visibility: `LlmResponse.fallback` (`FallbackInfo`: primary provider, model, error) and `UsageRecord.fallback` (`FallbackNote`). When the fallback also fails the Router returns `LlmError::FallbackFailed { primary, fallback }` (kind `fallback_failed`; `primary_error()` for circuit breakers). New struct fields and an error variant: minor bump.
- Cache write pricing: `Usage.cache_write_tokens` (subset of `input_tokens`, Anthropic `cache_creation`) and optional `ModelPrice.cache_write_micro_usd_per_mtok`; write tokens are priced at that price (default: the input price) instead of the plain input price. Replay snapshots recorded earlier still load (the field defaults to 0). New public fields: minor bump.

## v0.1.0

- Crate renamed `llm` → `llmapi`; features `openai`, `anthropic`, `gemini`.
- Provider-agnostic API: `LlmClient`, `LlmRequest`, `LlmResponse`, `Usage`, `LlmError`, `Tier`, `ModelId`, `ApiKey`.
- Adapters for OpenAI Responses, Anthropic and Gemini.
- `Router`: tier → provider/model from a TOML/JSON file plus `LLM_<TIER>_*` overrides, with one fallback per tier.
- Metering: `MeteredClient`, `UsageRecord`, `PriceTable`, `MemoryMeter` snapshots (per tier, model, day, month).
- `RecordReplayClient` with `ReplayMode::{Record, Replay, Passthrough}` and `request_key`.
- `MockClient` (scripted and deterministic, with delay, error and malformed-output injection).
- Old API moved to `llmapi::legacy` (deprecated).
- `scripts/verify.sh`, MIT license.
