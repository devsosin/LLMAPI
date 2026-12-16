#!/usr/bin/env bash
# Local CI: fmt, clippy -D warnings, tests for every feature combination. No API keys needed.
set -euo pipefail
cd "$(dirname "$0")/.."

cargo fmt --check

combos=("" "openai" "anthropic" "gemini" "gpt" "openai,anthropic,gemini,gpt")
for f in "${combos[@]}"; do
  label="${f:-<none>}"
  echo "== features: $label"
  if [ -z "$f" ]; then args=(); else args=(--features "$f"); fi
  cargo clippy --all-targets "${args[@]}" -- -D warnings
  cargo test "${args[@]}"
done
echo "verify: ok"
