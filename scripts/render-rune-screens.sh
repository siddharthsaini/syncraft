#!/usr/bin/env bash
# Experimental Rune frontend. Kept for comparison with the primary GPUI client.
set -euo pipefail
cd "$(dirname "$0")/.."
export SYNCRAFT_DATA_DIR="${SYNCRAFT_DATA_DIR:-$PWD/.syncraft-data}"
mkdir -p docs/rune-screens "$SYNCRAFT_DATA_DIR"
for scene in login login-code offline home home-light new-world world-play world-console world-members world-settings invitations settings error; do
  cargo run -q --manifest-path crates/syncraft-rune/Cargo.toml -- --snap "docs/rune-screens/${scene}.png" --scene "$scene"
  echo "rendered $scene"
done
