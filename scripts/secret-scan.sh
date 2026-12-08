#!/usr/bin/env bash
# Scan the complete Git history (every ref) for secrets, using the repository's gitleaks ruleset.
#
# CI runs the same scan on a fresh clone. Use this locally before opening a PR, or after importing
# history from another repository.
set -euo pipefail
cd "$(dirname "$0")/.."

gitleaks_bin="${GITLEAKS_BIN:-}"
if [[ -z "$gitleaks_bin" ]] && command -v gitleaks >/dev/null 2>&1; then
  gitleaks_bin="$(command -v gitleaks)"
fi
if [[ -z "$gitleaks_bin" ]]; then
  git_dir="$(git rev-parse --absolute-git-dir)"
  [[ -x "$git_dir/hooks-bin/gitleaks" ]] && gitleaks_bin="$git_dir/hooks-bin/gitleaks"
fi

if [[ -z "$gitleaks_bin" ]]; then
  echo "secret-scan: gitleaks is required. Run scripts/install-git-hooks.sh or" >&2
  echo "             install it with 'brew install gitleaks'." >&2
  exit 127
fi

echo "secret-scan: gitleaks $("$gitleaks_bin" version)"
"$gitleaks_bin" git . --config .gitleaks.toml --redact --no-banner --verbose --log-opts='--all'
