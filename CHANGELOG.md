# Changelog

## Unreleased

- Cache write pricing: `Usage.cache_write_tokens` (subset of `input_tokens`, Anthropic `cache_creation`) and optional `ModelPrice.cache_write_micro_usd_per_mtok`; write tokens are priced at that price (default: the input price) instead of the plain input price. Replay snapshots recorded earlier still load (the field defaults to 0). New public fields: minor bump.

## Unreleased (planned v0.1.0)

- Crate renamed `llm` → `llmapi`; features `openai`, `anthropic`, `gemini`.
- New provider-agnostic API: `LlmClient`, `LlmRequest`, `LlmResponse`, `Usage`, `LlmError`, `Tier`, `ModelId`, `ApiKey`, `MockClient`.
- Old API moved to `llmapi::legacy` (deprecated).
- `scripts/verify.sh`, MIT license.
