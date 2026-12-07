<p align="center">
  <img src="crates/syncraft-app/logo/icon-dark/macos/AppIcon256.png" alt="Syncraft logo" />
</p>
<h1 align="center">Syncraft</h1>
<p align="center">
  <a href="https://github.com/siddharthsaini/syncraft/actions/workflows/release.yml"><img src="https://github.com/siddharthsaini/syncraft/actions/workflows/release.yml/badge.svg" alt="Release builds" /></a>
  <a href="https://github.com/siddharthsaini/syncraft/actions/workflows/ci.yml"><img src="https://github.com/siddharthsaini/syncraft/actions/workflows/ci.yml/badge.svg" alt="CI: fmt, clippy, tests" /></a>
  <a href="https://github.com/siddharthsaini/syncraft/releases"><img src="https://img.shields.io/github/v/release/siddharthsaini/syncraft?color=7c3aed&amp;label=release" alt="Latest release" /></a>
  <img src="https://img.shields.io/badge/rust-2024_stable-orange.svg?logo=rust" alt="Rust 2024" />
  <img src="https://img.shields.io/badge/UI-GPUI_Fast-blue.svg" alt="GPUI Fast UI" />
  <img src="https://img.shields.io/github/license/siddharthsaini/syncraft?color=informational" alt="GPL-3.0 license" />
  <img src="https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux-lightgrey" alt="Windows, macOS and Linux" />
</p>
<h3 align="center"><b>Serve Minecraft Java worlds with friends, without port forwarding or a terminal.</b></h3>

Syncraft is a cross-platform Rust desktop app (GPUI Fast UI) that creates a private GitHub repository per
world, downloads the official vanilla Minecraft server and a matching Temurin JRE, takes a Git-backed
host lock, and bridges players through iroh peer-to-peer QUIC. The Minecraft server itself binds only
to `127.0.0.1`; nobody exposes a public port.

![Syncraft worlds](docs/screens/default-home.png)
![Syncraft worlds](docs/screens/world-members.png)

## What works

- Mojang version picker (releases by default, snapshots toggle), cached and offline-aware.
- Official server jar download with SHA-1 verification + Temurin JRE from Adoptium with SHA-256
  verification, safe archive extraction and atomic install.
- Vanilla server supervisor: automatic EULA acceptance shared through the world's GitHub repo,
  enforced localhost/online-mode properties, live console, graceful stop, crash classification,
  Windows process-tree kill. No Minecraft whitelist or username setup: the iroh member gate
  controls who can reach the server.
- GitHub App device-flow login with OS keychain storage (private `0600` fallback with a warning),
  expiring-token refresh without a client secret, private repo creation, collaborators, invitations,
  and Contents-API-based join mode.
- Git sync with a host lock acquired by a successful push, fast-forward/rebase pushes by default,
  explicit Force push only as an advanced recovery action, stale-lock takeover, line-ending
  protection, and 50 MB warnings / 100 MB hard blocks.
- Server properties saved from Settings are committed and pushed to GitHub. Properties Syncraft does
  not expose, such as `accepts-transfers`, are preserved.
- Settings → **Server → Name** renames the server and its GitHub repository (`syncraft-<slug>`).
  The new name is committed to `syncraft.toml`; a local clone also moves its folder, remote URL,
  preferences and index entry. Hosting, a host lock, or unsynced local changes block the rename.
- Settings → **Local changes**: **Sync (rebase + push)** commits this device's work and rebases it
  onto GitHub; **Discard changes** resets the clone to the latest GitHub copy. **Force push**
  (Advanced) overwrites GitHub after saving the current GitHub commit as a rescue tag. Work must be
  resolved before deleting a dirty local copy.
- New world creation runs inline with a spinner button and weighted progress across the runtime
  download, repository creation, file upload, and final settings. The page also offers **Add
  existing**: **Link GitHub repository** adopts a repository you own in place (making it private
  and renaming it to `syncraft-<slug>` if needed), or copies a public repository owned by someone
  else into a new private `syncraft-<slug>` world (the source is untouched); **Select a folder**
  copies a Minecraft save or server folder into Syncraft's data directory, creates a private
  repository, and publishes the copy.
- iroh bridge: members-only ALPN gate, host-side TCP forwarding, localhost client listener with port
  fallback, reconnect after host restart.
- GPUI Fast UI for login, worlds, new world, Play/Console/Performance/Members/Settings tabs, requests
  and settings. The look is inspired by **Horizon Offline Launcher's Glass design**: a 248 px glass
  sidebar, a top bar of glass page tabs and the account chip, frosted plates, Geist and Bricolage
  Grotesque, one accent, System/Light/Dark mode with five accents, and the design's 150/200 ms
  eased hovers, page arrivals, switch slides and toast. The design's pixel-sunset scene is
  deliberately not drawn. The frosted look is the default: translucent panels over a see-through,
  natively blurred window, with **Frost**, **Transparency** and **Blur** sliders in
  Settings → Appearance. Transparency is the app window's alpha (0 is opaque, 100 shows the apps
  behind it completely); Blur (0–100) sets how strongly those windows are blurred behind it, from
  sharp at 0 to twice macOS's stock backdrop radius at 100.
  The Frosted glass switch there returns to the plain flat look. The local UI reference is ignored and
  documented in
  [docs/UI-REFERENCE.md](docs/UI-REFERENCE.md). The old Rune frontend remains as an experimental
  crate with its own workspace ([README](crates/syncraft-rune/README.md)). Every GPUI screen has a
  deterministic headless snapshot; `scripts/render-screens.sh` regenerates `docs/screens/`.
- No telemetry, no webview, no Electron, no client secret in the binary.

## Requirements

- Rust 1.100+ stable (CI pins 1.100.0).
- **Git** on `PATH`. Syncraft checks at startup and offers an install link if it is missing.
- A GitHub account and a human-registered **GitHub App** (see below) to use the sync features.
- GPUI Fast system packages on Linux: `libxkbcommon-dev`, `libxkbcommon-x11-dev`,
  `libwayland-dev`, `libfontconfig1-dev`, `libx11-dev`, `libx11-xcb-dev`, `libxcursor-dev`,
  `libxi-dev`, `libxrandr-dev`, `libxinerama-dev`, `libvulkan1`, `libvulkan-dev`,
  `mesa-vulkan-drivers`, `libasound2-dev`, `pkg-config`.
  macOS and Windows need no extra system development packages beyond Rust and Git. On macOS,
  `runtime_shaders` is enabled so the app builds without Xcode's `metal` compiler.

## GitHub App setup (release builder, once)

**End users never add a Client ID.** A correctly packaged Syncraft embeds its public GitHub App
Client ID, and the **Continue with GitHub** button opens GitHub in the browser, shows a short code,
copies it, and waits for authorization. GitHub still requires one GitHub App registration for the
product — no client can create or use an OAuth app without a public Client ID. That registration is
done once by whoever builds/distributes Syncraft, not by each player.

Syncraft deliberately does **not** ship a GitHub client secret. The public Client ID
`Iv23li5LAvR6NvPq92G3` is already embedded in `config::BUNDLED_GITHUB_CLIENT_ID`, so the current
build supports sign-in without any setup. The steps below are for replacing it with your own app.

1. GitHub → **Settings → Developer settings → GitHub Apps → New GitHub App**.
2. Under *Identifying and authorizing users*, enable **Device Flow**.
3. Under *Repository permissions*, set:

   | Permission | Access | Why |
   |---|---|---|
   | Contents | Read and write | Clone/push worlds; read/write `syncraft.toml`, `host.lock.json` |
   | Metadata | Read | Mandatory for all GitHub Apps |
   | Administration | Read and write | Add/remove collaborators and list invitations |
   | Repository creation | Write | Create `syncraft-<slug>` private repos |
   | GitHub App installation repository access (`installation_repositories`) | Write | Optional fallback: attach a newly created repo to a "selected repositories" installation |

   No webhook subscriptions are needed. Installable on any account. The installation-repository
   permission is only needed for Syncraft's automatic fallback when GitHub does not add a newly
   created repo to a restrictive installation; "All repositories" avoids that case.
4. If the registration UI offers **Expire user authorization tokens**, prefer turning it off. If it
   is on (or GitHub forces it for newer apps), Syncraft refreshes automatically. Refresh through
   device flow does not need a client secret.
5. Syncraft's public Client ID is embedded in the source
   (`config::BUNDLED_GITHUB_CLIENT_ID`), so **end users only click Continue with GitHub**. There is
   nothing to configure at runtime. For local development, `SYNCRAFT_GITHUB_CLIENT_ID` or
   `config/app.toml` still overrides the bundled value. A Client ID is public, never a secret; never
   embed a client secret.
6. On first use, install the app on the account that owns the worlds. Choose **All repositories**
   for the simplest setup. Syncraft verifies access after creating a repo and, if GitHub failed to
   auto-add it, tries to attach it to the installation; otherwise it tells you to add it manually.
7. For a packaged release, also register the optional classic OAuth app below and set
   `config::BUNDLED_INVITE_CLIENT_ID`, so players only see the one-time "Turn on private invites"
   consent instead of configuring a client ID themselves.

> The app can technically see every repo in its installation. Syncraft enforces "only repos it
> created" for automatic discovery, joining and invitation operations: those require a `syncraft-`
> name **and** a `syncraft.toml` marker; invitations to other repos are refused. The one explicit
> exception is **Add existing → Link GitHub repository**. A repository owned by the signed-in
> account is adopted in place and made private (renamed to `syncraft-<slug>` if needed). A public
> repository owned by someone else is read-only source material and is copied into a new private
> repo. A private repository owned by someone else is refused. Invitations to other repos are still
> refused. No GitHub permission can express that invariant by itself.

This build includes the registered Client ID, so the browser flow is available out of the box.
There is no way to implement GitHub OAuth without a GitHub App Client ID; the URL scheme and browser
flow cannot substitute for it.

### Invitation OAuth app (optional: automatic private requests)

A GitHub App user token cannot see an invitation to a **private** repository before the invitee
accepts it — the user has no access to the repo yet, so the token's user/app intersection is empty.
That is why a private world request is invisible to the app token while GitHub's web UI shows it.

To list those requests automatically, register a second, **classic OAuth app** used only for
`GET/PATCH/DELETE /user/repository_invitations*` with the narrow `repo:invite` scope:

1. GitHub → **Settings → Developer settings → OAuth Apps → New OAuth App**.
2. Name it e.g. `Syncraft Invites`; any homepage/callback URL works (the device flow never uses the
   callback).
3. Enable **Device Flow**. If offered, deselect **Expire user access tokens** — refreshing an OAuth
   app token requires the client secret, which Syncraft never ships.
4. Put the **public Client ID** in `config/app.toml`:

   ```toml
   [github]
   invite_client_id = "Ov23li..."
   ```

   or set `SYNCRAFT_INVITE_CLIENT_ID` for development. Never put the client secret anywhere.
5. In Syncraft open **Requests** and press **Turn on private invites**; enter the shown code at
   `https://github.com/login/device`. The token is kept in the same Syncraft keychain item as the
   GitHub App token (the `invite` slot) and used only for invitations, so the OS only ever
   authorizes one Syncraft item.

The GitHub App token still handles repositories, contents, collaborators and git. Without this
optional app, private pending requests are still joinable through the browser fallback and the
`syncraft:invite` link.

## Build and run

```sh
# macOS / Linux / Windows
cargo run -p syncraft-app --release

# development
cargo run -p syncraft-app
```

Data lives in the platform data directory (`~/Library/Application Support/syncraft` on macOS,
`$XDG_DATA_HOME/syncraft` on Linux, `%APPDATA%\syncraft` on Windows). Override it for portable use:

```sh
SYNCRAFT_DATA_DIR=/tmp/syncraft-data cargo run -p syncraft-app
```

## Tests and acceptance checks

No network and no OS keychain are required for the default suite; the tests inject in-memory
session stores, so running them never prompts for keychain access:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

The session-storage E2E writes a repeatable operation-count artifact to
`target/test-artifacts/session-vault.json` (one read and no writes at startup; one write per login
or refresh; one delete at logout):

```sh
cargo test -p syncraft-core --test session_vault -- --nocapture
```

The keychain backend per OS (macOS Keychain, Linux Secret Service, Windows Credential Manager) and
the resolved store crate can be re-verified with:

```sh
scripts/verify-keychain-targets.sh
```

Network-only tests are explicitly ignored:

```sh
# downloads the real 1.21.4 server jar + Temurin JRE (~100 MB) and runs java -version
cargo test -p syncraft-core --test network -- --ignored --nocapture
```

Headless UI renders (also used for the images in this README):

```sh
scripts/render-screens.sh
```

Run the experimental Rune frontend:

```sh
cargo run --manifest-path crates/syncraft-rune/Cargo.toml
```

Real vanilla server smoke test (downloads the jar/JRE if not cached, starts the server, sends `stop`):

```sh
cargo run -p syncraft-core --example run_server -- 1.21.4 --accept-eula
```

Local Git/lock tests use bare repositories and need no GitHub account. iroh tests use two in-process
endpoints and explicit direct addresses, so they need no relay or DNS.

The CI matrix in `.github/workflows/ci.yml` runs fmt, clippy, tests and a release build on Ubuntu,
macOS and Windows, renders a headless screen on Linux, and uploads release binaries as artifacts.

## How a session works

1. **Create** — choose a name/version/RAM. Syncraft downloads the official jar and JRE, creates a
   private `syncraft-<slug>` repo, and commits `syncraft.toml`, `.gitattributes` (`* binary`), and
   `.gitignore`. A world can also be **added from an existing repository**: a repo you own is
   renamed/adopted in place and made private, while a public repo owned by someone else is copied
   into a new private `syncraft-<slug>` repo. **From a local folder**, a save folder or server folder
   is copied into Syncraft's data directory first, so the original stays untouched.
2. **Invite** — enter only the friend's **GitHub username**. Syncraft adds them as a push
   collaborator, writes their member entry, and mints a `syncraft:invite/...` link. The request
   appears in the friend's **Requests** tab automatically when GitHub exposes the invitation; if it
   does not, send them the link from the Members tab. They paste it under **Requests → Have an invite
   link**, press **Review on GitHub**, accept there, and Syncraft verifies the acceptance, imports
   the world and opens it. No Minecraft username is needed. GitHub occasionally requires the invitee
   to approve the collaborator invitation once; the link flow covers that case without making the
   friend guess what to do. The link is only a notification — acceptance on GitHub and the
   `syncraft.toml` member entry remain the actual access grant, and the link works while the host
   keeps Syncraft open (outstanding links survive a restart for 7 days).
3. **Host** — Syncraft clones on first host, fetches, fast-forwards, refuses dirty/diverged copies,
   writes `host.lock.json`, commits and pushes it. A successful push is the lock. It reloads
   `syncraft.toml` after the fetch, starts the server, and starts the iroh listener. Member/device
   edits are blocked while a lock exists so they cannot race the host's final save push.
4. **Join** — join mode reads `syncraft.toml` and `host.lock.json` through the GitHub Contents API
   (no world clone). It starts a local listener; enter `localhost:<port>` in Minecraft. The client
   dials the host's iroh id; the host accepts only member ids.
5. **Stop** — the server stops gracefully, the world is flushed, Syncraft makes one commit containing
   the world and lock removal, and pushes. A rejected push is never force-pushed; local state is kept
   for a retry.

Stale locks are shown with holder and age. After the configured threshold (12 h default), **Force
take over** is offered; the button requires a second confirmation and warns that the stale host's
unpushed progress may be lost. Syncraft never offers force while the lock is fresh.

Deleting a local copy stops hosting first and refuses if the clone is dirty or has unpushed commits,
so a failed release cannot lose the only copy of a save. Quitting the app attempts a graceful
stop/save/push before exiting.

## Releases

Releases are **manual only**. Nothing is published when you push or tag.

1. Open **Actions → Release → Run workflow**.
2. Enter a tag such as `v0.1.0`.
3. Run it.

The workflow builds on Linux, macOS and Windows and publishes a GitHub Release with:

- `Syncraft-v0.1.0-macos-<arch>.dmg` — ad-hoc-signed `.app`; on first launch use right-click → Open.
- `Syncraft-v0.1.0-windows-x64.zip` and a raw `Syncraft.exe`.
- `Syncraft-v0.1.0-linux-x86_64.tar.gz`.

Normal CI runs still upload build artifacts to the workflow run, not to Releases. To build the
macOS app bundle locally:

```sh
./scripts/package-macos.sh v0.1.0
```

## Repository layout

```
syncraft/
  crates/syncraft-core/   # all logic; no UI dependency
    src/mojang.rs jre.rs server/ github/ sync/ members.rs net/
    examples/run_server.rs
    tests/network.rs
  crates/syncraft-app/    # primary GPUI Fast client: main.rs, state.rs, ui.rs, input.rs, theme.rs
  crates/syncraft-rune/   # experimental Rune frontend, separate workspace
  docs/FINDINGS.md        # verified API facts, deviations, acceptance evidence
  docs/screens/           # deterministic headless renders
  config/app.example.toml
  .github/workflows/ci.yml
```

## Data layout

```
<data>/syncraft/
  config.toml              # device name, ports, RAM, MOTD, theme, force-takeover threshold
  cache/manifest.json      # offline Mojang manifest
  cache/versions/          # per-version JSON
  cache/jars/<version>.jar
  cache/jre/<major>/       # shared Temurin JRE
  worlds/<repo-name>/      # clone + server working directory
  logs/<world>.log         # Minecraft server output
  logs/syncraft.log        # app log (no tokens, no telemetry)
  iroh.key                 # 0600 device identity
  secrets.json             # 0600 fallback for both sessions if keychain unavailable
```

A world repo contains `.gitattributes`, `.gitignore`, `syncraft.toml`, `host.lock.json` only while
hosting, generated server settings, and `world/`. On the first host start, `eula.txt` is force-added
so every device shares the acceptance; jars, logs, caches and `session.lock` are gitignored.

## Security notes

- The Minecraft server binds to `127.0.0.1`; the only remote path is the authenticated iroh bridge.
- Minecraft's whitelist is intentionally off. A friend may use any valid Minecraft Java account;
  access is controlled by their GitHub-approved device's iroh identity, not by a username list.
- Text fields support selection, `Cmd/Ctrl+A`, copy/cut/paste and a blinking caret. Console output and
  repository paths have explicit copy actions. GPUI Fast 0.1.20 has no built-in drag-selectable
  static-text element, so full body-text selection still needs a dedicated text component.
- GitHub controls collaborator acceptance. Syncraft requests collaboration and tries in-app
  acceptance and import; if GitHub rejects the user-token path, the Requests tab shows the single
  required browser approval.
- GitHub tokens stay in one OS keychain item (`syncraft/session`); sign-in and token refresh are
  the only writes, and a normal launch is a single read. The fallback is a `0600` file with a
  visible warning.
- Tokens never appear in logs, remote URLs, `.git/config`, command lines or error messages.
- Git authentication is an ephemeral `http.extraheader` environment entry for one command.
- No telemetry, no hosted backend, no webview, no client secret. App logs contain operational
messages only and never tokens.

## Status and limitations

The implementation covers milestones M0–M8. **Live GitHub behaviour has not been exercised without a
human-registered GitHub App**; it is covered by wiremock contract tests plus documented browser
fallbacks. The full two-machine invite/host/join GitHub+iroh run still needs that human spike. See
[`docs/FINDINGS.md`](docs/FINDINGS.md) for the complete unverified-live list.

Out of scope for v1: Bedrock, Paper/Fabric/Forge, mods, installers, auto-update, hosted backend,
JRE sandboxing, telemetry, history squashing, heartbeat stale-lock detection, mid-session snapshots,
bundled Git.

## License

GPL-3.0-only.
