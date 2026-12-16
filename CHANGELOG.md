# Changelog

## Unreleased (planned v0.1.0)

- Crate renamed `llm` → `llmapi`; features `openai`, `anthropic`, `gemini`.
- New provider-agnostic API: `LlmClient`, `LlmRequest`, `LlmResponse`, `Usage`, `LlmError`, `Tier`, `ModelId`, `ApiKey`, `MockClient`.
- Old API moved to `llmapi::legacy` (deprecated).
- `scripts/verify.sh`, MIT license.
