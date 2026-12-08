#!/usr/bin/env bash
# E2E check for the tracked pre-commit secret guard.
#
# Builds a throwaway repository, installs the real `.githooks/pre-commit` with the real
# `.gitleaks.toml`, and proves that a staged credential is rejected while a clean commit succeeds.
# Writes `target/test-artifacts/secret-guard.txt`.
#
# Requires gitleaks on PATH, or `GITLEAKS_BIN=/path/to/gitleaks`.
set -euo pipefail
cd "$(dirname "$0")/.."
root="$(pwd)"

GITLEAKS="${GITLEAKS_BIN:-}"
if [[ -z "$GITLEAKS" ]]; then
  GITLEAKS="$(command -v gitleaks || true)"
fi
if [[ -z "$GITLEAKS" ]] && [[ -x "$(git rev-parse --absolute-git-dir)/hooks-bin/gitleaks" ]]; then
  GITLEAKS="$(git rev-parse --absolute-git-dir)/hooks-bin/gitleaks"
fi
if [[ -z "$GITLEAKS" || ! -x "$GITLEAKS" ]]; then
  echo "verify-secret-guard: gitleaks is required (set GITLEAKS_BIN or install it)." >&2
  exit 127
fi

artifact="$root/target/test-artifacts/secret-guard.txt"
mkdir -p "$(dirname "$artifact")"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

git init -q "$work"
cp .gitleaks.toml "$work/"
mkdir -p "$work/.githooks" "$work/bin"
cp .githooks/pre-commit "$work/.githooks/pre-commit"
chmod +x "$work/.githooks/pre-commit"
# The hook finds tools on PATH; expose gitleaks under its normal name.
ln -s "$GITLEAKS" "$work/bin/gitleaks"

cd "$work"
git config user.name "secret-guard"
git config user.email "secret-guard@example.com"
git config core.hooksPath .githooks
export PATH="$work/bin:$PATH"

fail=0
log() { printf '%s\n' "$*"; }

# A well-known gitleaks fixture key (valid checksum, never a real credential), assembled at
# runtime so this script does not itself contain a token-shaped literal.
printf 'aws_access_key_id = AKIA%s\n' 'QYLPMN5HHHFPZAM2' > secret.txt
git add -A
if git commit -q -m "should be blocked" >/dev/null 2>&1; then
  log "FAIL: pre-commit allowed a staged AWS key to be committed"
  fail=1
else
  log "PASS: pre-commit blocked the staged AWS key"
  git reset -q
fi
commits_after_block="$(git rev-list --all --count)"
if [[ "$commits_after_block" != "0" ]]; then
  log "FAIL: repository contains $commits_after_block commit(s) after the blocked attempt"
  fail=1
fi

rm -f secret.txt
printf 'fn main() {}\n' > clean.rs
git add -A
if git commit -q -m "clean change" >/dev/null 2>&1; then
  log "PASS: pre-commit allowed a clean commit"
else
  log "FAIL: pre-commit rejected a clean commit"
  fail=1
fi

{
  echo "secret guard E2E"
  echo "generated_at: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
  echo "gitleaks: $("$GITLEAKS" version)"
  echo "config: .gitleaks.toml"
  echo "hook: .githooks/pre-commit"
  echo "blocked_staged_credential: $([[ "$fail" == "0" ]] && echo yes || echo no)"
  echo "commits_after_blocked_attempt: $commits_after_block"
  echo "clean_commit_allowed: $([[ "$fail" == "0" ]] && echo yes || echo no)"
  echo "result: $([[ "$fail" == "0" ]] && echo pass || echo FAIL)"
} > "$artifact"

cat "$artifact"
exit "$fail"
