#!/usr/bin/env bash
# Install the tracked pre-commit secret scan for this clone.
#
# `core.hooksPath` is local configuration and is never committed, so run this once per clone. If
# gitleaks is not on PATH, a pinned release is downloaded into `.git/hooks-bin/` and verified
# against the release checksums — no sudo or system package manager needed.
#
# Environment:
#   GITLEAKS_VERSION=8.30.1     release to download when gitleaks is absent
#   SKIP_GITLEAKS_DOWNLOAD=1    only configure the hook, never download
set -euo pipefail
cd "$(dirname "$0")/.."
root="$(pwd)"
git_dir="$(git rev-parse --absolute-git-dir)"
version="${GITLEAKS_VERSION:-8.30.1}"

chmod +x .githooks/pre-commit scripts/secret-scan.sh scripts/verify-secret-guard.sh
git config core.hooksPath .githooks
echo "core.hooksPath = $(git config --get core.hooksPath)"

if command -v gitleaks >/dev/null 2>&1; then
  echo "gitleaks: $(gitleaks version) ($(command -v gitleaks))"
  exit 0
fi

local_bin="$git_dir/hooks-bin/gitleaks"
if [[ -x "$local_bin" ]]; then
  echo "gitleaks: $("$local_bin" version) ($local_bin)"
  exit 0
fi

if [[ "${SKIP_GITLEAKS_DOWNLOAD:-0}" == "1" ]]; then
  echo "gitleaks: not installed — the hook will warn and skip until it is."
  exit 0
fi

case "$(uname -s)-$(uname -m)" in
  Darwin-arm64) platform="darwin_arm64" ;;
  Darwin-x86_64) platform="darwin_x64" ;;
  Linux-x86_64) platform="linux_x64" ;;
  Linux-aarch64 | Linux-arm64) platform="linux_arm64" ;;
  *)
    echo "gitleaks: no prebuilt binary for $(uname -s)-$(uname -m)." >&2
    echo "          install it yourself (https://github.com/gitleaks/gitleaks/releases)." >&2
    exit 0
    ;;
esac

asset="gitleaks_${version}_${platform}.tar.gz"
base="https://github.com/gitleaks/gitleaks/releases/download/v${version}"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

echo "gitleaks: downloading ${asset}"
curl --fail --silent --show-error --location --retry 3 --output "$tmp/$asset" "$base/$asset"
curl --fail --silent --show-error --location --retry 3 --output "$tmp/checksums.txt" \
  "$base/gitleaks_${version}_checksums.txt"

expected="$(awk -v a="$asset" '$2 == a { print $1 }' "$tmp/checksums.txt")"
if [[ -z "$expected" ]]; then
  echo "gitleaks: ${asset} is missing from the release checksums; refusing to install." >&2
  exit 1
fi
if command -v sha256sum >/dev/null 2>&1; then
  actual="$(sha256sum "$tmp/$asset" | awk '{ print $1 }')"
else
  actual="$(shasum -a 256 "$tmp/$asset" | awk '{ print $1 }')"
fi
if [[ "$actual" != "$expected" ]]; then
  echo "gitleaks: checksum mismatch for ${asset}; refusing to install." >&2
  exit 1
fi

tar --extract --gzip --file "$tmp/$asset" --directory "$tmp" gitleaks
mkdir -p "$git_dir/hooks-bin"
install -m 0755 "$tmp/gitleaks" "$local_bin"
echo "gitleaks: $("$local_bin" version) ($local_bin)"
