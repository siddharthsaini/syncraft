#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
export SYNCRAFT_DATA_DIR="${SYNCRAFT_DATA_DIR:-$PWD/.syncraft-data}"
mkdir -p docs/screens "$SYNCRAFT_DATA_DIR"
for scene in login login-code offline home home-light home-hover account-menu settings-sunrise settings-hypr settings-ocean new-world world-play world-console world-members world-settings invitations settings error; do
  cargo run -q -p syncraft-app -- --snap "docs/screens/${scene}.png" --scene "$scene"
  echo "rendered $scene"
done
