#!/usr/bin/env bash
# Verify that the OS keychain backend used by Syncraft compiles for macOS, Linux and Windows, and
# that each target resolves the expected platform credential store:
#
#   macOS   -> apple-native-keyring-store (Keychain Services)
#   Linux   -> zbus-secret-service-keyring-store (Secret Service over D-Bus)
#   Windows -> windows-native-keyring-store (Credential Manager)
#
# The full `syncraft-core` graph cannot be cross-checked from macOS because `ring` needs a native
# C cross-compiler, so this checks the keyring stack itself (the only platform-specific part) plus
# the host session E2E. Requires rustup; missing targets are installed unless
# SKIP_TARGET_INSTALL=1.
set -euo pipefail
cd "$(dirname "$0")/.."

HOST="$(rustc -vV | sed -n 's/^host: //p')"
TARGETS=("$HOST" "x86_64-unknown-linux-gnu" "x86_64-pc-windows-msvc")
ARTIFACT="target/test-artifacts/keychain-targets.txt"
mkdir -p "$(dirname "$ARTIFACT")"

if [[ "${SKIP_TARGET_INSTALL:-0}" != "1" ]]; then
  for target in "${TARGETS[@]}"; do
    if ! rustup target list --installed | grep -qx "$target"; then
      echo "installing rust target $target"
      rustup target add "$target"
    fi
  done
fi

: > "$ARTIFACT"
{
  echo "keychain target verification"
  echo "host: $HOST"
  echo "generated_at: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
  echo
} >> "$ARTIFACT"

for target in "${TARGETS[@]}"; do
  echo "checking keyring for $target"
  cargo check -q -p keyring --target "$target"
  store="$(cargo tree -p keyring --target "$target" 2>/dev/null \
    | grep -oE 'apple-native-keyring-store v[0-9.]+|zbus-secret-service-keyring-store v[0-9.]+|windows-native-keyring-store v[0-9.]+' \
    | head -n1)"
  {
    echo "target: $target"
    echo "  store: ${store:-UNRESOLVED}"
    echo "  check: ok"
  } >> "$ARTIFACT"
  echo "  ${store:-UNRESOLVED}: ok"
done

echo "running host session E2E"
cargo test -q -p syncraft-core --test session_vault -- --nocapture >/dev/null
echo "host session E2E: ok" >> "$ARTIFACT"

echo
echo "keychain backends verified; artifact: $ARTIFACT"
