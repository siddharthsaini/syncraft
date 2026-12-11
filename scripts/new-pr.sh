#!/usr/bin/env bash
set -euo pipefail

# Create the next coded feature branch (SC-<N>-<slug>) by finding the highest SC-<N> across
# git history, local/remote branches, and (when `gh` is available) GitHub PRs.
if [[ $# -ne 1 ]]; then
  echo "usage: scripts/new-pr.sh <kebab-case-slug>" >&2
  exit 2
fi

slug="$1"
if [[ ! "$slug" =~ ^[a-z0-9]+(-[a-z0-9]+)*$ ]]; then
  echo "error: slug must be lowercase kebab-case (e.g. 'self-updater'), got '$slug'" >&2
  exit 2
fi

cd "$(dirname "$0")/.."

max=0
record_num() {
  local n="$1"
  if [[ "$n" =~ ^[0-9]+$ ]] && (( 10#$n > max )); then
    max=$((10#$n))
  fi
}

# 1. Existing commit subjects: `SC-<N>: ...`
while IFS= read -r n; do
  [[ -n "$n" ]] && record_num "$n"
done < <(git log --all --format='%s' 2>/dev/null | sed -nE 's/^SC-([0-9]+):.*/\1/p' || true)

# 2. Existing local and remote branches: `SC-<N>-...`
while IFS= read -r n; do
  [[ -n "$n" ]] && record_num "$n"
done < <(git for-each-ref --format='%(refname:short)' refs/heads refs/remotes 2>/dev/null | sed -nE 's#^(.*/)?SC-([0-9]+)-.*#\2#p' || true)

# 3. GitHub PR titles and head branches (best-effort; works offline without failing).
if command -v gh >/dev/null 2>&1; then
  while IFS= read -r n; do
    [[ -n "$n" ]] && record_num "$n"
  done < <(gh pr list --state all --limit 500 --json title,headRefName --jq '.[].title, .[].headRefName' 2>/dev/null | sed -nE 's/^SC-([0-9]+)[: -].*/\1/p' || true)
fi

next=$((max + 1))
branch="SC-${next}-${slug}"

if git show-ref --verify --quiet "refs/heads/${branch}"; then
  echo "error: branch '${branch}' already exists" >&2
  exit 1
fi

git switch -c "$branch"
echo "Created branch ${branch}"
echo "Commit messages: git commit -m \"SC-${next}: <summary>\""
echo "Open PR:         gh pr create --base master --title \"SC-${next}: ${slug//-/ }\""
