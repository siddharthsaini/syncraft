<p align="center">
  <img src="crates/syncraft-app/logo/icon-dark/macos/AppIcon256.png" width="196" alt="Syncraft logo" />
</p>

<h1 align="center">Syncraft</h1>

<p align="center"><b>Play Minecraft Java worlds with friends — no port forwarding, no terminal.</b></p>

<p align="center">
  <a href="https://github.com/siddharthsaini/syncraft/actions/workflows/release.yml"><img src="https://github.com/siddharthsaini/syncraft/actions/workflows/release.yml/badge.svg" alt="Release builds" /></a>
  <a href="https://github.com/siddharthsaini/syncraft/actions/workflows/ci.yml"><img src="https://github.com/siddharthsaini/syncraft/actions/workflows/ci.yml/badge.svg" alt="CI: fmt, clippy, tests" /></a>
  <a href="https://github.com/siddharthsaini/syncraft/releases"><img src="https://img.shields.io/github/v/release/siddharthsaini/syncraft?color=7c3aed&amp;label=release" alt="Latest release" /></a>
  <img src="https://img.shields.io/badge/rust-2024_stable-orange.svg?logo=rust" alt="Rust 2024" />
  <img src="https://img.shields.io/badge/UI-GPUI_Fast-blue.svg" alt="GPUI Fast UI" />
  <img src="https://img.shields.io/github/license/siddharthsaini/syncraft?color=informational" alt="GPL-3.0 license" />
  <img src="https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux-lightgrey" alt="Windows, macOS and Linux" />
</p>

<p align="center">
  <a href="#features">Features</a> ·
  <a href="#screenshots">Screenshots</a> ·
  <a href="#how-it-works">How it works</a> ·
  <a href="#getting-started">Getting started</a> ·
  <a href="#testing">Testing</a> ·
  <a href="#docs">Docs</a>
</p>

Syncraft is a native desktop app that turns a private GitHub repository into a shared Minecraft Java
world. It downloads the official vanilla server and a matching Temurin JRE, keeps the save in Git
with a push-based host lock, and connects players through [iroh](https://iroh.computer) peer-to-peer
QUIC. The Minecraft server binds only to `127.0.0.1`; nobody exposes a public port.

Built in Rust with [GPUI Fast](https://crates.io/crates/gpui-fast) for macOS, Windows and Linux —
no Electron, no webview, no telemetry.

![Syncraft home screen](docs/screens/default-home.png)

> [!NOTE]
> Worlds are stored on GitHub, so players need a GitHub account. Released builds embed the public
> GitHub App Client ID: the first sign-in is just **Continue with GitHub** in the browser.

## Features

- **Worlds as private repositories** — each world is a private `syncraft-<slug>` repo holding
  `syncraft.toml`, the save under `world/`, and `host.lock.json` while someone hosts. Joining reads
  metadata through the GitHub Contents API, so guests never clone the world.
- **A lock you cannot race** — hosting is a successful push of `host.lock.json`, so two players
  cannot host the same world at once. Stale locks show their holder and age and can be taken over
  after 12 hours with an explicit confirmation.
- **Git sync without surprises** — fast-forward and rebase pushes by default, explicit **Force
  push** only as a recovery action (with a rescue tag), line-ending protection, 50 MB warnings and a
  100 MB hard block. A rejected push is never forced; local work is kept for a retry.
- **Official Minecraft runtime** — Mojang version picker (releases, optional snapshots) with an
  offline manifest cache; server jar verified by SHA-1 and the Temurin JRE by SHA-256, extracted
  safely and installed atomically.
- **Server supervision** — shared EULA acceptance, enforced localhost/online-mode properties, live
  console, graceful stop, crash classification and Windows process-tree kill.
- **Multiplayer without ports** — members-only iroh ALPN gate, host-side TCP forwarding, a localhost
  listener for the guest's client, and reconnect after a host restart. No Minecraft whitelist: the
  invited GitHub account's device identity is the access control.
- **Invites by GitHub username** — add a push collaborator, write the member entry, and share a
  `syncraft:invite/...` link when GitHub's own invitation does not surface in the app.
- **One keychain item** — both sessions live in a single OS keychain item, with a `0600` file
  fallback and a visible warning if no keychain is available.

## Screenshots

<p align="center">
  <img src="docs/screens/default-home.png" width="49%" alt="Worlds home" />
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

1. **Create** — pick a name, Minecraft version and RAM. Syncraft downloads the server jar and JRE,
   creates the private repo, and commits `syncraft.toml`, `.gitattributes` and `.gitignore`. Saves,
   server folders and existing GitHub repositories can be added instead.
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
commits, so a failed release cannot lose the only copy of a save.

## Requirements

- **Rust 1.100+** stable (CI pins 1.100.0) and **Git** on `PATH`; Syncraft checks for Git at startup
  and offers an install link when it is missing.
- A **GitHub account** to store and invite worlds.
- **Linux** system packages: `libxkbcommon-dev`, `libxkbcommon-x11-dev`, `libwayland-dev`,
  `libfontconfig1-dev`, `libx11-dev`, `libx11-xcb-dev`, `libxcursor-dev`, `libxi-dev`,
  `libxrandr-dev`, `libxinerama-dev`, `libvulkan1`, `libvulkan-dev`, `mesa-vulkan-drivers`,
  `libasound2-dev`, `pkg-config`.
- **macOS** and **Windows** need nothing beyond Rust and Git. macOS builds use precompiled shaders
  (`runtime_shaders`), so Xcode's Metal compiler is not required.

## Getting started

```sh
git clone https://github.com/siddharthsaini/syncraft
cd syncraft

# run a release build
cargo run -p syncraft-app --release

# or a debug build for development
cargo run -p syncraft-app
```

Data lives in the platform data directory (`~/Library/Application Support/syncraft` on macOS,
`$XDG_DATA_HOME/syncraft` on Linux, `%APPDATA%\syncraft` on Windows). Point it somewhere else for a
portable or throwaway run:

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
    src/mojang.rs jre.rs server/ github/ sync/ net/ members.rs
    examples/run_server.rs
    tests/                # E2E: members, rename, add-existing, local-changes, session vault
  crates/syncraft-app/    # primary GPUI Fast client: main.rs, state.rs, ui.rs, input.rs, theme.rs
  crates/syncraft-rune/   # experimental Rune frontend, separate workspace
  docs/FINDINGS.md        # verified API facts, deviations, acceptance evidence
  docs/screens/           # deterministic headless renders
  config/app.example.toml
  scripts/                # packaging, headless renders, keychain verification
  .github/workflows/      # ci.yml, release.yml
```

## Testing

The default suite needs no network and no OS keychain; tests inject in-memory session stores, so they
never prompt for keychain access:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

The session-storage E2E writes a repeatable operation-count artifact to
`target/test-artifacts/session-vault.json`:

```sh
cargo test -p syncraft-core --test session_vault -- --nocapture
```

Other checks:

```sh
# keychain backend per OS and the resolved store crate
scripts/verify-keychain-targets.sh

# downloads the real 1.21.4 server jar + Temurin JRE (~100 MB) and runs java -version
cargo test -p syncraft-core --test network -- --ignored --nocapture

# headless UI renders (regenerates docs/screens/)
scripts/render-screens.sh

# real vanilla server smoke test: starts the server, then sends stop
cargo run -p syncraft-core --example run_server -- 1.21.4 --accept-eula
```

Local Git/lock tests use bare repositories, and iroh tests use two in-process endpoints with explicit
direct addresses, so neither needs a GitHub account, relay or DNS. CI runs fmt, clippy, tests and a
release build on Ubuntu, macOS and Windows, renders one headless screen on Linux, and uploads the
release binaries as artifacts.

## Releases

Releases are **manual only**; nothing is published on push or tag.

1. Open **Actions → Release → Run workflow**.
2. Enter a tag such as `v0.1.0`.
3. Run it — Linux, macOS and Windows build in parallel, then a GitHub Release is published with:

   - `Syncraft-<version>-macos-<arch>.dmg`
   - `Syncraft-<version>-windows-x64.zip` and a raw `Syncraft.exe`
   - `Syncraft-<version>-linux-x86_64.tar.gz`

To build the macOS app bundle locally:

```sh
./scripts/package-macos.sh v0.1.0
```

The macOS artifact targets Apple Silicon (`macos-arm64`); Intel Macs run it through Rosetta 2.

> [!WARNING]
> Release builds are ad-hoc signed, not Developer ID signed or notarized, so macOS Gatekeeper asks
> for **right-click → Open** on first launch. Set `SYNCRAFT_CODESIGN_IDENTITY` and
> `SYNCRAFT_NOTARY_PROFILE` on a machine with a Developer ID to sign and notarize locally.

## Security and privacy

- The Minecraft server binds to `127.0.0.1`; the only remote path is the authenticated iroh bridge.
- Minecraft's whitelist is intentionally off. Access is the invited GitHub account's device identity,
  not a username list.
- Tokens stay in one OS keychain item (`syncraft/session`); a normal launch is a single read, and the
  fallback is a `0600` file with a visible warning.
- Tokens never appear in logs, remote URLs, `.git/config`, command lines or error messages. Git
  authentication is an ephemeral `http.extraheader` for a single command.
- No telemetry, no hosted backend, no webview and no client secret in the binary.

## Status

Version 0.1.0 covers milestones M0–M8. The core is exercised end to end against local bare
repositories, a headless scene suite and wiremock contract tests for the GitHub API. Live browser
authorization, real collaborator invitations and the full two-machine host/join run still need a
manual pass; [`docs/FINDINGS.md`](docs/FINDINGS.md) lists exactly what is unverified.

Out of scope for v1: Bedrock, Paper/Fabric/Forge, mods, installers, auto-update, a hosted backend,
JRE sandboxing, telemetry, history squashing, heartbeat stale-lock detection, mid-session snapshots
and bundled Git.

## Docs

- [`docs/FINDINGS.md`](docs/FINDINGS.md) — verified API behavior, deviations and blockers
- [`docs/UI-REFERENCE.md`](docs/UI-REFERENCE.md) — the Horizon Glass design reference
- [`docs/SKILLS.md`](docs/SKILLS.md) — project-scoped agent skills
- [`crates/syncraft-rune/README.md`](crates/syncraft-rune/README.md) — the experimental Rune frontend
