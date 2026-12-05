#!/usr/bin/env bash
# check — the full local gate: fmt, clippy -D warnings, workspace tests, no inline test modules.
# Usage: scripts/check.sh
# One line per stage ("fmt ok" ...); last line "CHECK OK", or "CHECK FAIL <stage>" and exit 1.
set -euo pipefail

log="$(mktemp)"
trap 'rm -f "$log"' EXIT

# On failure, name what failed (CI has no other window into a hidden stage), then the verdict.
stage_fail() {
  if [ -s "$log" ]; then
    grep -E -A2 '^test .* FAILED|panicked at|^error(\[|:)' "$log" | head -60 >&2 || true
  fi
  echo "CHECK FAIL $1" >&2
  exit 1
}

# Unit tests live in src/<file>_tests.rs, wired with #[path]; an inline `mod tests {` in src breaks that.
no_inline_test_modules() {
  local hits
  hits="$(find crates -type f -name '*.rs' -path '*/src/*' \
    ! -path '*/tests/*' ! -name '*_tests.rs' ! -name 'test_support.rs' -print0 |
    xargs -0 -r grep -lF -- 'mod tests {' || true)"
  if [ -n "$hits" ]; then
    echo "$hits" >&2
    return 1
  fi
}

cargo fmt --all -- --check >/dev/null 2>&1 || stage_fail fmt
echo "fmt ok"

cargo clippy --workspace --all-targets -- -D warnings >"$log" 2>&1 || stage_fail clippy
echo "clippy ok"

cargo test --workspace --no-fail-fast >"$log" 2>&1 || stage_fail test
echo "test ok"

: >"$log"
no_inline_test_modules || stage_fail "no inline test modules"
echo "no inline test modules ok"

echo "CHECK OK"
