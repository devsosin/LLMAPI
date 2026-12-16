# LLMAPI — Rust LLM client crate

Provider adapters (OpenAI Responses, Gemini; Claude planned) used by living-world-server (`crates/ai-client`) as a git dependency pinned by tag. Public repo, default branch `master`. Workspace context: `../docs/design/07, 13, 16`, decisions D-102 (provider-agnostic `LlmClient`, `AI_MODE`), D-104 (budget, timeout, circuit breaker), D-108 (call cadence).

## Stack

- Rust edition 2024, crate name `llm` (rename to `llmapi` pending, issue #2), `tokio` + `reqwest` 0.12 + `serde`.
- Providers are cargo features: `gpt`, `gemini` (no default features, so a plain `cargo build` compiles no adapter).

## Structure

```text
src/lib.rs, client.rs   # LLMAPI HTTP client, AuthedGPTAPI / AuthedGeminiAPI wrappers
src/traits.rs, types.rs # TextGenerationService, AgentTextRequest/Response, Thinking
src/gpt/                # OpenAI /v1/responses (feature gpt, currently does not compile)
src/gemini/             # Gemini v1beta generateContent + batch (feature gemini)
tests/                  # live-call tests, need real keys (to be made #[ignore])
```

## Commands

- `cargo build --features gemini` works; `--features gpt` fails to compile until issue #1 is fixed.
- `cargo test` runs 0 tests without features. Tests under `tests/` call real APIs.
- Target check (issue #1): `scripts/verify.sh` = fmt, clippy `-D warnings`, test, all feature combinations.

## Rules

- Keys come from environment variables only (`OPENAI_API_KEY`, `GOOGLE_API_KEY`, `ANTHROPIC_API_KEY`). Never write key values into code, tests, fixtures, logs or `Debug` output. `.env` is git-ignored.
- Tests must not spend money: use mock or recorded fixtures; live-call tests are `#[ignore]` and run by hand.
- No `unwrap()`/`println!` in library code; return a typed error.
- Roadmap and order: GitHub issues #1–#10. Commit messages in English. Never force-push; PRs target `master`.
