# Changelog

## Unreleased

- Fallback visibility: `LlmResponse.fallback` (`FallbackInfo`: primary provider, model, error) and `UsageRecord.fallback` (`FallbackNote`). When the fallback also fails the Router returns `LlmError::FallbackFailed { primary, fallback }` (kind `fallback_failed`; `primary_error()` for circuit breakers). New struct fields and an error variant: minor bump.

## Unreleased (planned v0.1.0)

- Crate renamed `llm` → `llmapi`; features `openai`, `anthropic`, `gemini`.
- New provider-agnostic API: `LlmClient`, `LlmRequest`, `LlmResponse`, `Usage`, `LlmError`, `Tier`, `ModelId`, `ApiKey`, `MockClient`.
- Old API moved to `llmapi::legacy` (deprecated).
- `scripts/verify.sh`, MIT license.
