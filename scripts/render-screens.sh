#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
export SYNCRAFT_DATA_DIR="${SYNCRAFT_DATA_DIR:-$PWD/.syncraft-data}"
mkdir -p docs/screens "$SYNCRAFT_DATA_DIR"
for scene in login login-code offline home home-light account-menu new-world new-world-link new-world-folder world-play world-console world-performance world-members world-settings invitations settings error busy quit update-optional update-forced update-downloading update-failed; do
  cargo run -q -p syncraft-app -- --snap "docs/screens/${scene}.png" --scene "$scene"
  echo "rendered $scene"
done
# The Linux window frame (a 32 px bar drawn by the app when the compositor leaves it to the client),
# drawn on every platform so the shot can be made and reviewed anywhere.
SYNCRAFT_CLIENT_CHROME=1 cargo run -q -p syncraft-app -- --snap "docs/screens/window-chrome.png" --scene home
echo "rendered window-chrome"
