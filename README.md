<p align="center">
  <img src="crates/syncraft-app/logo/logo-main.png" width="184" alt="Syncraft logo" />
</p>

<h1 align="center">Syncraft</h1>

<p align="center"><b>Play Minecraft Java worlds with friends — no port forwarding, no terminal.</b></p>

<p align="center">
  <a href="https://github.com/siddharthsaini/syncraft/actions/workflows/ci.yml"><img src="https://github.com/siddharthsaini/syncraft/actions/workflows/ci.yml/badge.svg" alt="CI: fmt, clippy, tests" /></a>
  <a href="https://github.com/siddharthsaini/syncraft/actions/workflows/release.yml"><img src="https://github.com/siddharthsaini/syncraft/actions/workflows/release.yml/badge.svg" alt="Release builds" /></a>
  <a href="https://github.com/siddharthsaini/syncraft/releases"><img src="https://img.shields.io/github/v/release/siddharthsaini/syncraft?color=7c3aed&amp;label=release&amp;logo=github" alt="Latest release" /></a>
  <img src="https://img.shields.io/badge/rust-1.91%2B-orange.svg?logo=rust" alt="Rust 1.91+" />
  <img src="https://img.shields.io/badge/UI-GPUI_Fast-blue.svg" alt="GPUI Fast UI" />
  <img src="https://img.shields.io/github/license/siddharthsaini/syncraft?color=blue" alt="GPL-3.0 license" />
  <img src="https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux-lightgrey" alt="Windows, macOS and Linux" />
</p>

<p align="center">
  <a href="#features">Features</a> ·
  <a href="#setup">Setup</a> ·
  <a href="#screenshots">Screenshots</a> ·
  <a href="#how-it-works">How it works</a> ·
  <a href="#development">Development</a> ·
  <a href="#testing">Testing</a> ·
  <a href="#docs">Docs</a>
</p>

Syncraft is a native desktop app that turns a private GitHub repository into a shared Minecraft Java
world. The host runs the official Minecraft server on their own machine, friends join from their own
copies of the app, and the save lives in Git instead of on a rented server. An encrypted peer-to-peer
link (iroh) carries the connection, so nobody has to open a port, forward a router or rent a host.

The Minecraft server listens only on `127.0.0.1`. Game traffic reaches it only through the
authenticated bridge, and a host lock in the repository makes sure two people cannot host the same
world at once.

Built in Rust with [GPUI Fast](https://crates.io/crates/gpui-fast) for macOS, Windows and Linux —
no Electron, no webview, no telemetry.

![Syncraft home screen](docs/screens/home.png)

> [!NOTE]
> Worlds are stored in private GitHub repositories, so every player needs a GitHub account. Released
> builds embed the public GitHub App Client ID: the first sign-in is just **Continue with GitHub** in
> the browser.

## Features

- **Your world is a private GitHub repository.** Each world gets its own private `syncraft-<slug>`
  repo containing the save, the world settings, the member list and a small host lock. Syncraft
  creates it for you and keeps it in sync. It only touches repositories named `syncraft-*` that
  carry a `syncraft.toml` marker.
- **One host at a time, without a race.** Starting a session pushes the host lock, so a second
  player cannot host the same world by accident. If the host disappears, everyone can see who holds
  the lock and for how long; it can be taken over after 12 hours with an explicit confirmation.
- **No port forwarding and no router setup.** The Minecraft server never leaves the host's
  computer. Friends connect through an encrypted iroh QUIC bridge and join at a local `localhost`
  address. There is no public port, no Minecraft whitelist and no hosted backend.
- **Invite friends by GitHub username.** Adding a member grants them push access to the private
  world repo and writes them into the world. Their request shows up in the Requests tab, or they can
  paste a `syncraft:invite/...` link when GitHub hides a private invitation.
- **The real vanilla Minecraft server.** Pick any Mojang release (snapshots are optional) and, for
  a new world, a seed. Syncraft downloads the official server jar and a matching Temurin Java
  runtime, verifies both checksums, installs them atomically and enforces `127.0.0.1` plus online
  mode on every start. An existing world can move to a newer server version from Settings, and any
  member of the world can make that change.
- **Everything you need while you play.** A live console with command input and follow-scroll, a
  performance monitor for RAM, CPU, uptime and world size, member management, server rename,
  switching an existing world's Minecraft version, game mode, difficulty, rules, limits, port, RAM
  and MOTD — all in one window.
- **Safe syncing, with no surprises.** Normal pushes fast-forward or rebase. A rejected push is kept
  locally and never forced. Force push exists only as an explicit recovery action and saves a
  rescue tag of GitHub first. Large files warn at 50 MB and block at 100 MB, line endings are
  protected, and deleting a local copy refuses to throw away unpushed work.
- **A native app that respects your machine.** GPUI Fast, not Electron or a webview. Choose system,
  light or dark appearance, five accents, optional frosted glass with transparency and blur, and a
  Linux window frame drawn by the app. A single keychain entry stores the session, and quitting
  while hosting saves and pushes before the app closes.
- **Keeps hosting from the menu bar.** Closing the window does not stop the world. Syncraft drops
  the GPUI window, keeps the server and its iroh bridge running, and shows a menu bar icon with the
  live status, Start/Stop/Restart, **Open servers**, **Open settings**, **Open data folder** and
  **Quit Syncraft**. On macOS the Dock icon goes away while the window is closed; a real Quit
  (⌘Q, Ctrl+Q, the tray item, or Force Quit) leaves no background process behind.
- **Signed in-app updates.** Running copies check GitHub Releases, verify an ed25519-signed
  manifest, download the build for their platform, check its SHA-256, swap it atomically and
  restart. Updates are optional unless the release marks itself mandatory (or is below the
  minimum supported version), and a forced update never stops a hosted world until the user
  confirms. No Developer ID, no Authenticode: the trust root is Syncraft's own public key.
- **Private by default.** No telemetry, no hosted backend, no webview and no client secret in the
  binary. Tokens never appear in logs, remote URLs, `.git/config`, command lines or error messages.

## Setup

Everyone installs Syncraft. One person **hosts** the world; everyone else joins as a **guest**
(the hostee). Both roles need the app, a GitHub account and Minecraft Java Edition.

### 1. Install the app

- **Download** the latest build for your platform from
  [Releases](https://github.com/siddharthsaini/syncraft/releases):
  `Syncraft-<version>-macos-<arch>.dmg`,
  `Syncraft-<version>-windows-x64.zip` (contains `Syncraft.exe`), or
  `Syncraft-<version>-linux-x86_64.tar.gz`.
- **macOS:** open the `.dmg` and drag Syncraft to Applications. The build is ad-hoc signed, so the
  first launch needs **right-click → Open**.
- **Windows:** unzip the archive and run `Syncraft.exe`.
- **Linux:** extract the tarball and run `syncraft-app`.
- **Git** must be installed and on `PATH`. Syncraft checks at startup and offers an install link if
  it is missing.
- **Minecraft Java Edition** is required on every player's computer. Syncraft installs the server
  and Java runtime, not the game.

> [!TIP]
> Building from source instead? See [Development](#development).

### 2. Connect GitHub

1. Launch Syncraft and click **Continue with GitHub**.
2. Your browser opens `github.com/login/device`. Enter the code Syncraft shows and approve the
   request.
3. Make sure the **Syncraft GitHub App** is installed on the account that will own your worlds. Open
   the account menu (your avatar at the top right) → **Manage installation**. If Syncraft is listed,
   choose **All repositories** — or add each `syncraft-*` repository you want to use. If it is not
   listed, install it from the
   [Syncraft GitHub App page](https://github.com/apps/syncraft-app/installations/new) first.
4. Return to Syncraft. It picks up the sign-in automatically; if the browser took a while, press
   **I approved**.

GitHub is Syncraft's only account. Your Minecraft account signs in separately when you play, and
Syncraft never asks for a Minecraft password.

> [!IMPORTANT]
> The app installation is separate from the browser sign-in. If creating or opening a world says the
> app cannot see the repository, open **Manage installation** and add the repository (or switch the
> installation to **All repositories**), then try again.

### 3. Create your first world

1. Click **New world**.
2. Choose **Create new world**, then pick a name, a Minecraft version, an optional world seed and
   how much RAM the server may use. Leave the seed empty for a random world.
3. Syncraft downloads the official server and a matching Java runtime, creates the private GitHub
   repository, and commits the world settings.
4. Already have a world? Choose **Add existing** → **Link GitHub repository** to adopt a repository
   you own, or **Select a folder** to publish a local save. The original folder is never moved or
   changed.

### 4. Host a world

1. Open the world and go to the **Play** tab.
2. Click **Start hosting**. Syncraft syncs the world, pushes the host lock, starts the Minecraft
   server and opens the peer-to-peer bridge.
3. On the first start, Syncraft accepts the Minecraft EULA for this world and shares that acceptance
   through the repository, so guests never see the prompt. Read it with **Read EULA**.
4. Play from the host machine by connecting Minecraft to the address Syncraft shows
   (`localhost:25565` by default).
5. Click **Stop hosting** when you are done. Syncraft stops the server, saves the world, commits the
   save and releases the lock by pushing to GitHub.

> [!NOTE]
> Closing the window keeps the server hosting in the menu bar; it does not stop anything. To stop
> hosting and leave, choose **Quit Syncraft** (⌘Q on macOS, Ctrl+Q elsewhere, or Quit from the menu
> bar). With the window open Syncraft asks first when a server is running; from the menu bar it saves
> and pushes the world and waits up to 90 seconds before leaving.

### 5. Invite a friend

1. Open the world → **Members** tab → **Invite a friend**.
2. Enter your friend's GitHub username and click **Send invite**. Syncraft adds them as a
   collaborator and records them in the world.
3. Send them the GitHub invitation. If Syncraft also shows an invite link, send that too — it covers
   private invitations that GitHub does not reveal in the Requests tab yet.
4. After the guest accepts and links their device, stop and start hosting once so the bridge picks
   them up.

> [!NOTE]
> Membership changes are locked while a world is hosted: the bridge's allowed list is fixed for the
> session.

### 6. Join a friend's world (guest / hostee)

1. Accept the GitHub invitation from your browser or email.
2. Open Syncraft → **Requests**. The world appears there; if it does not, paste the
   `syncraft:invite/...` link and click **Add request**.
3. Accept the request, open the world and go to **Play**.
4. When the host is live, click **Join world**. Syncraft starts a local bridge and shows the address
   to use.
5. In Minecraft, open **Multiplayer → Direct Connection**, enter `localhost:<port>` and join. The
   host must stay online for the session.

## Screenshots

<p align="center">
  <img src="docs/screens/home.png" width="49%" alt="Worlds home" />
  <img src="docs/screens/world-play.png" width="49%" alt="World · Play" />
</p>
<p align="center">
  <img src="docs/screens/new-world.png" width="49%" alt="New world" />
  <img src="docs/screens/settings.png" width="49%" alt="Settings" />
</p>

Every screen is rendered deterministically headlessly with `scripts/render-screens.sh`; the
experimental Rune frontend has its own render script.

## How it works

```text
Minecraft client ──► Syncraft (guest) ══ iroh QUIC ══► Syncraft (host) ──► vanilla server
                             │                                  │            127.0.0.1
                             └──────── private GitHub repo ─────┘
                               save · syncraft.toml · host.lock.json
```

1. **Create** — pick a name, Minecraft version, an optional seed and RAM. Syncraft downloads the
   server jar and JRE, creates the private repo, and commits `syncraft.toml`, `server.properties`
   (including `level-seed` when you chose one), `.gitattributes` and `.gitignore`. Saves, server
   folders and existing GitHub repositories can be added instead.
2. **Invite** — enter the friend's GitHub username. Syncraft adds them as a collaborator and writes
   the member entry; the invite link covers the case where GitHub's invitation does not show up in
   the app.
3. **Host** — Syncraft fast-forwards the clone, writes and pushes `host.lock.json`, reloads the
   world config after the fetch, then starts the server and the iroh listener.
4. **Join** — the guest reads `syncraft.toml` and `host.lock.json` through the Contents API, starts a
   local listener, and points Minecraft at `localhost:<port>`. The host accepts member identities
   only.
5. **Stop** — the server stops gracefully, the world is flushed, one commit carries the save and the
   lock removal, and the push is retried rather than forced.

Deleting a local copy stops hosting first and refuses while the clone is dirty or has unpushed
commits, so a failed release cannot lose the only copy of a save. Renaming a world updates
`syncraft.toml` and the GitHub repository name together.

## Requirements

- **Syncraft itself:** a released build for macOS, Windows or Linux. Building from source needs
  **Rust 1.91+** stable (CI builds with 1.100.0) and **Git** on `PATH`.
- **Every player:** a **GitHub account**, the Syncraft app and **Minecraft Java Edition**.
- **Linux** system packages: `libxkbcommon-dev`, `libxkbcommon-x11-dev`, `libwayland-dev`,
  `libfontconfig1-dev`, `libx11-dev`, `libx11-xcb-dev`, `libxcursor-dev`, `libxi-dev`,
  `libxrandr-dev`, `libxinerama-dev`, `libvulkan1`, `libvulkan-dev`, `mesa-vulkan-drivers`,
  `libasound2-dev`, `pkg-config`. The menu bar icon uses StatusNotifierItem over D-Bus; GNOME needs
  the AppIndicator extension (KDE, Xfce and most status bars support it out of the box). Without a
  tray host, closing the window falls back to the old quit flow.
- **macOS** and **Windows** need nothing beyond Syncraft, Git and Minecraft. macOS builds use
  precompiled shaders (`runtime_shaders`), so Xcode's Metal compiler is not required.

Data lives in the platform data directory (`~/Library/Application Support/syncraft` on macOS,
`$XDG_DATA_HOME/syncraft` on Linux, `%APPDATA%\syncraft` on Windows).

## Development

```sh
git clone https://github.com/siddharthsaini/syncraft
cd syncraft

# enable the tracked pre-commit secret scan (installs gitleaks into .git/hooks-bin if absent)
scripts/install-git-hooks.sh

# run a release build
cargo run -p syncraft-app --release

# or a debug build for development
cargo run -p syncraft-app
```

Point the data directory somewhere else for a portable or throwaway run:

```sh
SYNCRAFT_DATA_DIR=/tmp/syncraft-data cargo run -p syncraft-app
```

### Use your own GitHub App

Released builds already embed a public GitHub App Client ID, so end users have nothing to configure.
Replace it only if you distribute your own build.

<details>
<summary>Register a GitHub App and swap in your Client ID</summary>

1. GitHub → **Settings → Developer settings → GitHub Apps → New GitHub App**.
2. Under *Identifying and authorizing users*, enable **Device Flow**.
3. Under *Repository permissions*, grant:

| Permission | Access | Why |
|---|---|---|
| Contents | Read and write | Clone/push worlds; read/write `syncraft.toml`, `host.lock.json` |
| Metadata | Read | Mandatory for all GitHub Apps |
| Administration | Read and write | Add/remove collaborators and list invitations |
| Repository creation | Write | Create `syncraft-<slug>` private repos |
| Installation repositories | Write | Optional: attach new repos to a "selected repositories" installation |

No webhook subscriptions are needed. Install the app on the account that owns the worlds and pick
**All repositories** for the simplest setup.

4. Set the public Client ID through `SYNCRAFT_GITHUB_CLIENT_ID`, `config/app.toml`, or
   `config::BUNDLED_GITHUB_CLIENT_ID` when building a release. A Client ID is public configuration;
   **never embed a client secret** — Syncraft does not ship one.
5. Private repository invitations are invisible to a GitHub App user token before acceptance. To list
   them automatically, register a classic OAuth app with Device Flow and the narrow `repo:invite`
   scope, then set `SYNCRAFT_INVITE_CLIENT_ID`. Without it, private requests still work through the
   invite link and the browser fallback.

</details>

> [!IMPORTANT]
> Syncraft only creates or modifies repositories named `syncraft-*` that contain a `syncraft.toml`
> marker. The single exception is the user-initiated **Add existing → Link GitHub repository**, which
> adopts a repo you own in place, or copies a public repo owned by someone else into a new private
> world. Private repositories owned by other people are refused.

## Configuration

| Variable | Used by | Purpose |
|---|---|---|
| `SYNCRAFT_DATA_DIR` | app, core | Override the data directory (portable runs, tests) |
| `SYNCRAFT_GITHUB_CLIENT_ID` | core | Replace the embedded GitHub App Client ID |
| `SYNCRAFT_INVITE_CLIENT_ID` | core | Classic OAuth app Client ID for private invitations |
| `SYNCRAFT_APP_CONFIG` | core | Path to a config TOML instead of `config/app.toml` |
| `SYNCRAFT_CODESIGN_IDENTITY` | `package-macos.sh` | Developer ID identity for the `.app` |
| `SYNCRAFT_NOTARY_PROFILE` | `package-macos.sh` | `notarytool` keychain profile; requires a Developer ID |

The development override lives in `config/app.example.toml`; copy it to `config/app.toml`.

## Project structure

```text
syncraft/
  crates/syncraft-core/   # all logic; no UI dependency
    src/mojang.rs jre.rs update/ server/ github/ sync/ net/ members.rs
    examples/             # run_server, bridge_latency, join_latency
    tests/                # E2E: members, rename, world version, new-world seed,
                          # Java archive extraction, add-existing, local-changes,
                          # server-properties, session vault
  crates/syncraft-app/    # primary GPUI Fast client
    src/main.rs menubar.rs frame.rs chrome.rs quit.rs state.rs ui.rs version_picker.rs input.rs theme.rs
  crates/syncraft-rune/   # experimental Rune frontend, separate workspace
  docs/FINDINGS.md        # verified API facts, deviations, acceptance evidence
  docs/screens/           # deterministic headless renders
  config/app.example.toml
  scripts/                # packaging, headless renders, keychain verification
  .github/workflows/      # ci.yml, release.yml
  NOTICE                  # prior MIT contributions
```

## Testing

The default suite needs no network and no OS keychain; tests inject in-memory session stores, so they
never prompt for keychain access:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

The session-vault, member-removal, new-world seed, world-version and Java-archive E2E tests write
repeatable artifacts under `target/test-artifacts/`. Run the E2E set with:

```sh
cargo test -p syncraft-core --test session_vault -- --nocapture   # session-vault.json
cargo test -p syncraft-core --test members -- --nocapture         # member-removal*.json
cargo test -p syncraft-core --test rename_world -- --nocapture
cargo test -p syncraft-core --test world_version -- --nocapture
cargo test -p syncraft-core --test new_world_seed -- --nocapture
cargo test -p syncraft-core --test jre_archive -- --nocapture
cargo test -p syncraft-core --test add_existing -- --nocapture
cargo test -p syncraft-core --test local_changes -- --nocapture
cargo test -p syncraft-core --test server_properties -- --nocapture
cargo test -p syncraft-core --test self_update -- --nocapture     # self-update-*.json
```

The self-update suite drives the real `Core` against a wiremock manifest/asset server with a fake
installation and a recording relauncher. It covers optional and forced updates, tampered manifests
and assets, downgrades, replayed manifests, missing platform entries, hostile redirects, tar-slip
archives, read-only installs, refusing while hosting, interrupted swaps and relaunch failures, and
writes `target/test-artifacts/self-update-*.json` with the decisions and install hashes.

The Java-archive test can also run against the real Adoptium archive (145 relative symlinks in
Temurin 21.0.13); only extraction is checked because the archive is for the host's platform:

```sh
SYNCRAFT_TEMURIN_ARCHIVE=/path/to/OpenJDK21U-jre_x64_linux_hotspot_*.tar.gz \
  cargo test -p syncraft-core --test jre_archive -- --ignored --nocapture
```

Other checks:

```sh
# full-history secret scan with the tracked gitleaks ruleset (same command as CI)
scripts/secret-scan.sh

# end-to-end proof that the pre-commit hook blocks a staged credential
scripts/verify-secret-guard.sh

# keychain backend per OS and the resolved store crate
scripts/verify-keychain-targets.sh

# downloads the real 1.21.4 server jar + Temurin JRE (~100 MB) and runs java -version
cargo test -p syncraft-core --test network -- --ignored --nocapture

# headless UI renders (regenerates docs/screens/)
scripts/render-screens.sh

# real vanilla server smoke test: starts the server, then sends stop
cargo run -p syncraft-core --example run_server -- 1.21.4 --accept-eula

# measure the production bridge over the public iroh relay
cargo run -p syncraft-core --example bridge_latency --release
cargo run -p syncraft-core --example join_latency --release
```

Local Git/lock tests use bare repositories, and iroh tests use two in-process endpoints with explicit
direct addresses, so neither needs a GitHub account, relay or DNS. CI runs fmt, clippy, tests and a
release build on Ubuntu, macOS and Windows, renders headless screens on Linux, uploads the
release binaries as artifacts, and runs a full-history `gitleaks` secret scan.

## Releases

Releases are **manual only**; nothing is published on push or tag.

1. Open **Actions → Release → Run workflow**.
2. Enter the tag for the version in `Cargo.toml`, for example `v1.0.0`.
3. Run it — Linux, macOS and Windows build in parallel, then a GitHub Release is published with:

   - `Syncraft-v1.0.0-macos-<arch>.dmg` and `Syncraft-v1.0.0-macos-<arch>.app.tar.gz` (the
     bundle the in-app updater swaps in)
   - `Syncraft-v1.0.0-windows-x64.zip` and a raw `Syncraft.exe` (the updater's Windows asset)
   - `Syncraft-v1.0.0-linux-x86_64.tar.gz` (contains the bare `syncraft-app` the updater replaces)
   - `latest.json` and `latest.json.sig` — the signed update manifest read by installed copies

   The workflow refuses a tag that does not equal the workspace version in `Cargo.toml` (otherwise
   every install would be offered the same update forever), validates
   `min_supported_version <= version`, hashes every platform asset, and signs the manifest with
   `SYNCRAFT_UPDATE_SIGNING_KEY` (or the `_BACKUP` key).
4. Optional workflow inputs control how the release is offered:
   - `mandatory` — force every older install to update;
   - `min_supported_version` — force installs older than this (empty = none);
   - `notes` — short markdown for the in-app banner.

To build the macOS app bundle locally:

```sh
./scripts/package-macos.sh v1.0.0
```

The macOS artifact targets Apple Silicon (`macos-arm64`); an Intel Mac needs its own x86_64 build
(change the runner in `release.yml` to `macos-15-intel`).

> [!WARNING]
> Release builds are ad-hoc signed, not Developer ID signed or notarized, so macOS Gatekeeper asks
> for **right-click → Open** on first launch. Set `SYNCRAFT_CODESIGN_IDENTITY` and
> `SYNCRAFT_NOTARY_PROFILE` on a machine with a Developer ID to sign and notarize locally.

## Updates

Syncraft updates itself from GitHub Releases. About ten seconds after launch (and every six hours
while it runs) it first cross-checks the installed version against the latest published release tag
on GitHub (`releases/latest`); if they match, Syncraft reports that it is already on the latest
release without downloading a manifest. When a newer release exists, it fetches two small files:

```text
https://github.com/siddharthsaini/syncraft/releases/latest/download/latest.json
https://github.com/siddharthsaini/syncraft/releases/latest/download/latest.json.sig
```

`releases/latest` skips drafts and pre-releases, so a beta never reaches a stable user. The
signature is verified over the exact manifest bytes **before** the JSON is parsed, against two
ed25519 public keys compiled into the app (primary + backup; either may sign). The release's private
key exists only in the `SYNCRAFT_UPDATE_SIGNING_KEY` Actions secret.

- **Optional** (the default): a banner offers **Update now**, **Later** and **Skip this version**.
  The update downloads while hosting continues, then the normal quit confirmation stops the server
  gracefully and Syncraft restarts in the new version.
- **Forced** (`mandatory: true`, or the installed version is below `min_supported_version`): a
  modal blocks the app until it is applied. Only **Update now** and **Quit** are offered, and a
  hosted world is still saved and stopped only after the user confirms.
- **Informational**: a newer release with no build for this platform, or a package-managed /
  read-only installation (MSI, deb, `/usr`, `/snap`, Nix), shows **Open release page** instead of
  replacing itself.
- Settings → **Updates** has the automatic-check switch and **Check now**. Turning it off makes no
  update requests. Offline or failed checks fail open: no banner, no error dialog.

What is verified before anything runs: the ed25519 signature, schema 1, a semver version greater
than the installed one, a `published_at` not older than the last accepted manifest (replay
protection), the platform URL (HTTPS and a GitHub host, at most five checked redirects), the asset
SHA-256 and size, and the archive entry paths (the same extractor used for Java runtimes). The new
build is staged on the same filesystem, swapped atomically, and the old copy is kept as `.old`
until the next successful start. The relaunched process waits for the old PID before touching the
data directory.

The only new network traffic is those requests (`releases/latest` tag check, then manifest,
signature, and asset when a newer version is available); they carry no
token, device id or world data, though GitHub and its CDN necessarily receive the caller's IP
address and `User-Agent: siddharthsaini/syncraft`. Key custody, forced releases, pulling a bad
release and the per-OS apply details are in [`docs/UPDATES.md`](docs/UPDATES.md).

## Security and privacy

- The Minecraft server binds to `127.0.0.1`; the only remote path is the authenticated iroh bridge.
- Minecraft's whitelist is intentionally off. Access is the invited GitHub account's device identity,
  not a username list.
- Tokens stay in one OS keychain item (`syncraft/session`); a normal launch is a single read, and the
  fallback is a `0600` file with a visible warning.
- Tokens never appear in logs, remote URLs, `.git/config`, command lines or error messages. Git
  authentication is an ephemeral `http.extraheader` for a single command.
- No telemetry, no hosted backend, no webview and no client secret in the binary. The only update
  traffic is unauthenticated GET requests to GitHub for the `releases/latest` tag check, and
  (when a newer release exists) `latest.json`, its signature, and the release asset (revealing only
  the caller's IP address and `User-Agent: siddharthsaini/syncraft`); nothing about the device or its
  worlds is sent.
- Secret scanning and push protection are enabled on the GitHub repository. The tracked
  `.githooks/pre-commit` hook blocks staged credentials, CI scans every commit with `gitleaks`, and
  `scripts/secret-scan.sh` reproduces that full-history scan locally.

## Status

Version **1.2.1** builds on 1.2.0's signed in-app self-updates and `releases/latest` version
checking (and 1.1.0's background menu bar service and milestones M0–M8) with a repository-linked
sidebar GitHub button. The core
is exercised end to end against local bare repositories, a headless scene suite and wiremock
contract tests for the GitHub API. Live browser authorization, real collaborator invitations and
the full two-machine host/join run still need a manual pass; [`docs/FINDINGS.md`](docs/FINDINGS.md)
lists exactly what is unverified. Signed in-app updates are implemented and covered by the
`self_update` E2E suite; a real cross-OS release update still needs the manual checklist in
`docs/FINDINGS.md`.

Out of scope for v1: Bedrock, Paper/Fabric/Forge, mods, installers, a hosted backend,
JRE sandboxing, telemetry, history squashing, heartbeat stale-lock detection, mid-session snapshots
and bundled Git.

Syncraft is free software under the **GNU GPL v3** (`GPL-3.0-only`). Earlier MIT-licensed
contributions are recorded in [`NOTICE`](NOTICE).

## Docs

- [`docs/FINDINGS.md`](docs/FINDINGS.md) — verified API behavior, deviations, blockers and the update checklist
- [`docs/UPDATES.md`](docs/UPDATES.md) — signed update design, failure modes, release key custody and runbook
- [`docs/UI-REFERENCE.md`](docs/UI-REFERENCE.md) — glass UI inspiration and implementation notes
- [`docs/SKILLS.md`](docs/SKILLS.md) — project-scoped agent skills
- [`docs/RELEASE-1.2.1.md`](docs/RELEASE-1.2.1.md) — patch release notes (sidebar GitHub link)
- [`docs/RELEASE-1.2.0.md`](docs/RELEASE-1.2.0.md) — signed self-updates and release version check notes
- [`docs/RELEASE-1.1.0.md`](docs/RELEASE-1.1.0.md) — the menu bar service release notes
- [`crates/syncraft-rune/README.md`](crates/syncraft-rune/README.md) — the experimental Rune frontend
