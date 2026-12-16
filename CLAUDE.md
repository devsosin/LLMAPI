# LLMAPI — Rust LLM client crate

Provider-agnostic async LLM client used by living-world-server (`crates/ai-client`) as a git dependency pinned by tag. Public repo, default branch `master`, MIT. Workspace context: `../docs/design/07, 13, 16`, decisions D-102 (provider-agnostic `LlmClient`, `AI_MODE`), D-104 (budget, timeout, circuit breaker), D-108 (call cadence).

## Stack

- Rust edition 2024, crate `llmapi`, `tokio` + `reqwest` 0.12 + `serde`.
- Provider adapters are cargo features `openai`, `anthropic`, `gemini` (no default features). The adapters land in issues #3–#5; until then the features are empty. `gpt` is the deprecated pre-0.1 adapter.
- Tiers: World = frontier, Chief = next, NPC = small. Models are plain `ModelId` strings set by config, never enums.

## Structure

```text
src/lib.rs        # re-exports (public API)
src/client.rs     # LlmClient trait (async_trait, dyn-safe, Send)
src/request.rs    # LlmRequest builder, Message, Role, Thinking, JsonSchema
src/response.rs   # LlmResponse, Usage, FinishReason
src/error.rs      # LlmError (classified, is_retryable, from_status)
src/types.rs      # Tier, Provider, ModelId
src/key.rs        # ApiKey (redacted Debug, from_env)
src/mock.rs       # MockClient (scripted results, records requests)
src/legacy/       # deprecated pre-0.1 API (LLMAPI, AuthedGPTAPI, AuthedGeminiAPI)
tests/api.rs      # keyless tests; tests/legacy_*.rs are #[ignore] live calls
```

## Commands

- `scripts/verify.sh` = fmt check, clippy `-D warnings`, test for every feature combination. Needs no keys.

## Rules

- Keys come from environment variables only (`OPENAI_API_KEY`, `GOOGLE_API_KEY`, `ANTHROPIC_API_KEY`). Never write key values into code, tests, fixtures, logs or `Debug` output. `.env` is git-ignored.
- Tests must not spend money: use `MockClient`, mock servers or recorded fixtures; live-call tests are `#[ignore]` and run by hand (explicit record run only).
- No `unwrap()`/`println!` in library code; return a typed `LlmError`. No built-in retries: policy belongs to the server.
- Check the providers' official docs for request fields and model IDs at implementation time; model lists age fast.
- Roadmap and order: GitHub issues #1–#10. Commit messages in English. Never force-push; PRs target `master`.
