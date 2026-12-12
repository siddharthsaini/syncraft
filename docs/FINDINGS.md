# Syncraft findings and deviations

This is the verification log required by the build plan. Dates are 2026-12-06. Facts marked
**verified** were checked against current official documentation or exercised by code in this
repository. Facts marked **unverified live** could not be exercised without a human-registered
GitHub App and two GitHub accounts; the implementation includes the documented fallback.

## Pinned versions and environment

| Thing | Pin / observation |
|---|---|
| Rust | 1.100.0 stable (CI pin; no local rustup override) |
| GPUI Fast | crates.io `gpui-fast` / `gpui-fast-platform` 0.1.20 (pinned) |
| Rune (experimental) | `github.com/anomalyco/rune` rev `b07a38725d17af9ca1fb7851429f1864c97af91d` |
| Rune patches | In `crates/syncraft-rune/Cargo.toml` only; the primary GPUI workspace has no Rune patches |
| iroh | 1.6.0 |
| keyring | 4.2.0 |
| GitHub API version header | `2026-03-10` |
| GitHub App Client ID | `Iv23li5LAvR6NvPq92G3` (public, embedded) |
| Minecraft | Mojang `version_manifest_v2.json`; tested with 1.21.4 |
| Java | Eclipse Temurin, resolved from Adoptium API v3; tested with Temurin 21.0.13.1 |

Rune's README is correct that patches are not inherited from a git dependency. The nine entries are
kept in the experimental crate's own workspace, isolated from GPUI. `cargo check` for that workspace
passes with the pin. The primary GPUI workspace has no Rune patches.

## GitHub App spike (plan §2)

Sources: [GitHub App user access tokens](https://docs.github.com/en/apps/creating-github-apps/authenticating-with-a-github-app/generating-a-user-access-token-for-a-github-app),
[GitHub App permissions](https://docs.github.com/en/rest/authentication/permissions-required-for-github-apps),
[device flow](https://docs.github.com/en/apps/creating-github-apps/authenticating-with-a-github-app/generating-a-user-access-token-for-a-github-app),
[repository creation changelog, 2026-10-13](https://github.blog/changelog/2026-10-13-github-app-improvements-for-least-privilege-and-management/),
[collaborators](https://docs.github.com/en/rest/collaborators/collaborators),
[repository invitations](https://docs.github.com/en/rest/collaborators/invitations).

### 1. Can a GitHub App user token create a repo in the user's personal account, and does it automatically get access?

**Expected yes, with a workaround for an installation edge case.** `POST /user/repos` accepts a
GitHub App user access token. The minimal permission is `repository_creation:write` (available since
2026-10-13); it does **not** replace `administration:write` for collaborator management. GitHub
documents that a repository the app creates is automatically added to the app's installation.

A community report (GitHub discussion #210736) says an app installed with **Only select
repositories** can fail to see a repo it just created with `repository_creation:write`. The public
API has a documented mitigation: `PUT
/user/installations/{installation_id}/repositories/{repository_id}`, gated by the
`installation_repositories:write` (GitHub App installation repository access) permission. Syncraft
implements `GithubApi::ensure_repo_access`: after creation it verifies
`GET /repos/{owner}/{repo}`, and if that 404s it enumerates the user's installations and attaches
the new repo before failing with an actionable message.

**Live status: repository access is unverified** — the embedded public Client ID is accepted by
GitHub's device-code endpoint, but no GitHub account was authorized to exercise creation. The
request path and actionable failure are covered by a wiremock test; the fallback also needs the
GitHub App permission “GitHub App installation repository access”
(`installation_repositories:write`), which the README setup lists as optional.

### 2. Can an invited friend's user token push to the owner's repo without installing the app themselves?

**Yes, provided the app is installed on the owner's account and the friend has accepted the
invitation.** A user access token can only reach the intersection of (a) what the user can access and
(b) what the app installation can access. The friend authorizes the app with device flow; they do
not need to install it. The owner's installation must include the world repository (Syncraft-created
repos are documented as automatically included; see the fallback above). Removal of the collaborator
also cancels outstanding invitations, per GitHub's docs.

**Live status: unverified** — this needs a real owner installation and a second GitHub account.
The implementation uses the friend's own `ghu_` token for all API and Git operations, so commits are
attributed to the friend, not to the app bot.

### 3. Can a friend accept a repo invitation through the API with an app token?

**Unverified and likely not supported.** `PATCH /user/repository_invitations/{id}` is documented as
accepting user access tokens only, never installation tokens. Before the invite is accepted the
token's user/app permission intersection may be empty, so the call can return 403/404. Syncraft
calls the endpoint first; on 401/403/404 it opens
`https://github.com/<owner>/<repo>/invitations` in the browser and shows an **I accepted** button
that retries the import through the Contents API. No broad-scope token is used as a fallback.

### 4. Does installation require selecting at least one repo?

**Yes in the setup UI when repository permissions are requested**; "All repositories" is also
available. The app can be installed on any account. Syncraft's first-run instructions ask the owner
to install with **All repositories** (recommended) or explicitly include every Syncraft repo.
Installation is per account, not per app user. If the owner creates a repo with "Only select
repositories", `ensure_repo_access` attempts to add it; if GitHub refuses, the UI tells the owner to
open the installation and add it.

### Login UX and the Client ID

GitHub OAuth is impossible without a registered app and its public Client ID, even though the
login uses a browser and device flow. The correct desktop design is to embed that public ID in the
release build, not ask each player to configure it. Syncraft now resolves a Client ID as:
runtime `SYNCRAFT_GITHUB_CLIENT_ID` (development override) → build-time
`SYNCRAFT_BUNDLED_GITHUB_CLIENT_ID` → local `config/app.toml`. The **Continue with GitHub** button
starts device flow, opens the browser automatically, copies the user code, and waits. A Client ID is
public; a client secret is never embedded.

The public Client ID `Iv23li5LAvR6NvPq92G3` is now embedded in the source. A live request to
`POST https://github.com/login/device/code` with it returned a valid `user_code` and
`verification_uri`, proving that Device Flow is enabled for the app. Completing the flow still needs
a human to enter that code in the browser; automated tests cannot authorize a GitHub account.

### Other GitHub discrepancies found

- **Token expiry can only be disabled at registration time.** The "Expire user authorization tokens"
  checkbox is one-way to opt in after creation. Starting **2027-01-05** newly registered GitHub Apps
  cannot disable expiry. Syncraft therefore stores both access and refresh tokens. Device-flow
  refresh does **not** require the client secret ("Required unless the user access token was
  generated using the device flow"), which is the only viable desktop design.
- **`repository_creation:write` is real** (shipped 2026-10-13) but collaborator add/remove and
  invitation listing still require `administration:read/write`. Both permissions are required for
  Syncraft's feature set, which still matches the plan's permission list.
- **No permission can enforce "only repos Syncraft created".** It is an application invariant.
  Every operation is preceded by the `syncraft-` name check plus `syncraft.toml` marker; join and
  invite flows refuse non-Syncraft repos.
- **`auto_init` must be true** for a new empty repo to have a default branch before using the
  Contents API. Syncraft creates with `auto_init: true` and writes only `syncraft.toml`,
  `.gitattributes` and `.gitignore`; it does not overwrite GitHub's generated README.
- **Invitation listing** is `GET /user/repository_invitations`; accepting is
  `PATCH /user/repository_invitations/{id}`; declining is `DELETE /user/repository_invitations/{id}`.
- **Private invitations are invisible to a GitHub App user token before acceptance.** Live evidence
  (2026-12-07, account `sidxharth`): the app token listed an invitation to the **public**
  `esp32-smart-air-purifier` repo but not the active invitation to the **private**
  `siddharthsaini/syncraft-test-server`, while GitHub's web page showed it. This is the user-access
  side of the user/app intersection, not an app permission: granting every app permission does not
  fix it. The documented remedy is a classic OAuth token with `repo:invite` (a plain user token),
  used only for the invitation endpoints. Syncraft implements this as an optional second device
  flow (`SYNCRAFT_INVITE_CLIENT_ID` / `[github] invite_client_id`), stored in the `invite` slot of
  the single `syncraft/session` keychain item so the OS authorizes one item instead of two. Without
  it, private pending requests are handled by the `syncraft:invite` link or the browser accept
  fallback.
- **Authorization is not installation.** A friend authorizing the app does not install it on their
  own account, and does not grant access to other repos.

### GitHub setup that the human must do

1. Register a GitHub App. Enable **Device Flow** under *Identifying and authorizing users*.
2. Repository permissions: **Contents: read and write**, **Metadata: read**, **Administration: read
   and write**, **Repository creation: write**.
3. No webhook. Installable on any account.
4. Prefer disabling **Expire user authorization tokens** if the registration UI allows it; otherwise
   Syncraft refreshes automatically.
5. No runtime Client ID setup is needed: `Iv23li5LAvR6NvPq92G3` is embedded in
   `config::BUNDLED_GITHUB_CLIENT_ID`. To use a different app, replace that constant (or set
   `SYNCRAFT_GITHUB_CLIENT_ID` for development). Never add a client secret; Syncraft never reads one.
6. Optional: register a **classic OAuth app** with Device Flow and the `repo:invite` scope, and set
   `SYNCRAFT_INVITE_CLIENT_ID` or `[github] invite_client_id` in `config/app.toml`. Disable
   expiring tokens (refresh would need the client secret). This token is used only for
   `GET/PATCH/DELETE /user/repository_invitations*`; it is what makes private pending invitations
   visible before acceptance. Never embed its client secret.

## Mojang and Java (plan §4.1)

- Verified manifest endpoint: `https://piston-meta.mojang.com/mc/game/version_manifest_v2.json`.
  Releases are filtered by `type == "release"`; snapshots are opt-in. The manifest and per-version
  JSON are cached and used offline.
- Version JSON fields used: `downloads.server.url`, `downloads.server.sha1`, `downloads.server.size`,
  `javaVersion.majorVersion`. Missing `javaVersion` maps to Java 8.
- Verified Adoptium endpoint:
  `https://api.adoptium.net/v3/assets/latest/{feature}/hotspot?architecture={arch}&image_type=jre&os={os}&vendor=eclipse`.
  Response has `binary.package.link`, `.checksum` (SHA-256), `.name`, `.size`. Windows package is a
  zip; Linux/macOS are `.tar.gz`.
- Temurin does **not** publish Java 8 JRE for macOS ARM64. The resolver tries the requested major
  first, then maps to the nearest available candidate (8, 11, 17, 21, 25), preferring a newer major:
  16→17, 19→21, and macOS ARM64 Java 8→11. This is recorded here because it is a real deviation from
  "download Java 8".
- Archive extraction rejects absolute paths, `..`, all tar symbolic links (Temurin archives do not
  need them), and device/FIFO entries. Downloads go to a staging directory and are atomically
  renamed. SHA-256 is verified before extraction; the server jar uses SHA-1.
- A previously installed JRE is reused before any Adoptium request, so a cached world can start
  offline.
- Verified by `cargo test -p syncraft-core --test network -- --ignored`: downloaded 1.21.4 server jar
  and Temurin 21.0.13.1, verified checksums, and ran `java -version`. That test is network-only and
  ignored by default.

## Server supervision (plan §4.2)

- Before each start, `server.properties` is rewritten to enforce `server-ip=127.0.0.1`,
  `server-port=<port>`, `online-mode=true`, `white-list=false`, `enforce-whitelist=false`,
  preserving unrelated settings and comments. Membership is enforced by the authenticated iroh
  endpoint id at the bridge, not by Minecraft usernames.
- `eula.txt` is still listed in the generated `.gitignore`, but first host start writes it
  automatically and force-adds it to the host-lock commit. Every clone then receives the accepted
  file and does not need to accept again. The link is `https://aka.ms/MinecraftEULA`.


## Git sync and lock (plan §4.4)

- Git is behind `GitBackend`; the default implementation shells out to `git`. Authentication is
  passed as an ephemeral `http.extraheader` environment entry, never in the remote URL, `.git/config`
  or log line. The Basic-auth username is the signed-in GitHub login, not `x-access-token`; the
  latter is for installation tokens and some GitHub versions reject it for `ghu_` user tokens.
  Before cloning, Syncraft verifies the App can see the repo and that `permissions.push` is true,
  producing an install/Contents-permission message instead of a misleading re-login prompt.
- Every clone sets `core.autocrlf=false`; repos carry `.gitattributes` with `* binary`. The CRLF
  test confirms bytes survive a clone.
- Lock acquisition: clean worktree → fetch → `--ff-only` → check existing lock → write lock →
  commit only the lock → push. Push success is acquisition. On a rejected push, local state is reset
  to the pre-attempt HEAD, fetched again and reported as a lost race.
- Release: stop server → remove lock → `git add -A` → one commit → push. On a non-fast-forward push,
  the commit is kept locally and the error tells the user to retry. Force push is never automatic;
  it exists only as an explicit Settings → Local changes → Advanced recovery action, which saves a
  rescue tag of the GitHub head first and uses `--force-with-lease`.
- Member metadata writes (`syncraft.toml`) are refused while a remote `host.lock.json` exists.
  Otherwise a friend accepting a request during a session would advance the remote branch and make
  the host's final save push unrecoverable. The UI action tells the user to stop hosting
  first. This is a deliberate v1 serialization rule.
- Deleting a local copy first stops hosting when needed, then refuses if the clone is dirty or has
  unpushed commits. Settings → Local changes can rebase/push that work, discard it, or force push
  after saving a rescue tag, then deletion is allowed. It cannot discard the only copy of a failed
  release without the explicit discard or force-push action.
- Member edits during hosting are blocked; the iroh allowed-id set is therefore consistent for the
  session. Changing membership requires stopping and starting the host.
- Removing a member drops the world from the removed member's app automatically. The remote refresh
  reconciles `/user/repos` in both directions: a missing repository is confirmed with a direct read
  and only a 404 removes the listing, while a readable `syncraft.toml` that no longer names the
  signed-in account removes it even if repository access lagged. The member's local copy is kept,
  and `worlds.json` remembers the repository so a restart cannot resurrect the card; a fresh invite
  clears that marker. E2E: `tests/members.rs` writes
  `target/test-artifacts/member-removal.json` and `member-removal-membership.json`.
- Invitations are GitHub-gated: the owner enters a GitHub username, which creates a push
  collaborator invitation and a member entry with an empty iroh id. The invitee's Requests tab polls
  the authenticated user's GitHub invitations every 8 s, shows a notice for new requests, and tries
  the GitHub user-invitation accept endpoint. If GitHub refuses that token path, the tab offers the
  single browser approval instead of auto-opening it.
- Because a GitHub App user token may not see an invitation for a repo the invitee cannot access yet,
  the owner's app also mints a `syncraft:invite/...` ticket (base64url JSON with the invite
  endpoint's id and a random token). The friend pastes it under Requests; their app dials the host
  over iroh (ALPN `syncraft/invite/1`), gets `{repo, world, inviter, html_url}`, and shows a
  **Review on GitHub** card. The link is advisory: GitHub acceptance plus `syncraft.toml` membership
  stays the grant. The invite endpoint uses a separate `invite.key` (so it can coexist with the
  hosting endpoint), persists outstanding tickets for 7 days, and the popup opens the invitation's
  `html_url`. After acceptance, the app probes `verify_syncraft_repo` every 10 s for up to 10
  minutes, imports, and opens the world. This is the working fallback for the spike's item 3; the
  GitHub-listing path is still attempted first and remains the zero-extra-step flow when it works.
- Stale locks are reported with holder and age; force takeover is exposed only after the configured
  threshold (default 12 h) and documents that the stale host's unpushed progress can be lost.
- Files larger than 100 MB block the push; files above 50 MB produce a warning. Local bare-repo
  tests cover the normal cycle, a second host losing cleanly, stale takeover, rejected push state,
  CRLF and the size guard.

## iroh 1.6.0 (plan §4.6)

Verified against the actual crate source and by running in-process tests:

- `SecretKey::generate()`, `.to_bytes() -> [u8;32]`, `SecretKey::from_bytes(&[u8;32])`, `.public()`
  and `.id()` are the identity APIs. iroh has no key persistence; Syncraft writes the 32 bytes to
  `<data>/iroh.key` with `0600` permissions.
- `Endpoint::builder(presets::N0).secret_key(sk).alpns(vec![b"syncraft/mc/1".to_vec()]).bind()` is the
  production endpoint. `presets::Minimal` plus explicit direct addresses is used by tests; it needs no
  relay or DNS.
- `endpoint.accept().await` yields `Incoming`; `incoming.accept()?.await` completes the handshake, and
  `conn.remote_id()` is the authenticated endpoint id. Non-members are closed immediately.
- Bi-streams are lazy: `open_bi()` alone does not wake `accept_bi()`; the client must send bytes.
  Syncraft bridges with two tasks and correctly maps QUIC FIN to a TCP write shutdown and TCP EOF to
  `finish()`. Connections are kept alive until both directions finish.
- `endpoint.connect(id, alpn)` works only if address lookup can resolve the id. Production uses the
  id stored in `host.lock.json` and relies on n0's default DNS/relay publication; this is the main
  network risk for offline or very new endpoints. Tests use a direct `EndpointAddr` so they need no
  external network.
- Tests in `net::bridge_tests` cover: end-to-end TCP echo through two endpoints, a non-member id
  being rejected with no echo, and reconnect after the host restarts.

## GPUI Fast UI (primary) and Rune (experimental)

- The primary client is `crates/syncraft-app`, built on **GPUI Fast** 0.1.20 (`gpui-fast` and
  `gpui-fast-platform`). The primary implementation reference is `longbridge/gpui-fast`.
  The visual language is inspired by Horizon Offline Launcher's **Glass** look: a 248 px glass sidebar, a top bar
  of glass page tabs and the account chip, frosted plates, Geist and Bricolage Grotesque, one accent
  and the design's 150/200 ms eased motion. The design's pixel-sunset scene is deliberately
  not drawn; the frosted look (translucent panels over a see-through, natively blurred window) is
  the default. Settings → Appearance has a **Frosted glass** switch plus **Frost**,
  **Transparency** and **Blur** sliders; turning it off returns to the flat page. See
  `docs/UI-REFERENCE.md`.
- macOS builds enable GPUI Fast's `runtime_shaders` feature. This compiles the Metal shaders at
  runtime through the Metal framework, so a development machine with only Command Line Tools (no
  `metal` compiler from Xcode) can still build and run the app.
- The app state lives in `syncraft-app/src/state.rs`; every operation still goes through
  `syncraft-core`. A Tokio runtime owns core futures and an unbounded Tokio mailbox wakes the GPUI
  entity when a result or core event arrives. Core events (console lines, lock changes, server state,
  invitations, auth) update the same entity, so there is no UI-owned business logic and no idle
  polling redraw.
- `crates/syncraft-rune` is the previous Rune client, moved to its own workspace with its own
  Rune-specific `[patch.crates-io]` table. It is kept buildable as an experiment and rendered with
  `scripts/render-rune-screens.sh`; it is not the default client and is not in the root workspace.
- The supplied `logo/logo-main.png` mark is embedded through a GPUI `AssetSource` for the sign-in
  plate, and the squircle app icons stay in `crates/syncraft-app/logo/` for packaging; the window
  icon uses the dark app icon. The glass Hugeicons set is embedded from
  `crates/syncraft-app/icons/glass/`.
- The GPUI shell is the design's: a sidebar plate with the worlds and requests, a top bar with
  the pages in a glass tab strip, the account chip and the Settings icon, and an account dropdown
  carrying GitHub profile/settings/installation and sign-out. All pages share one scroll viewport;
  long copy wraps and identifiers truncate instead of overflowing. The macOS window uses the native
  titlebar, so the traffic lights never cross app content.
- GPUI Fast only exposes an on/off native backdrop blur. To make the Blur slider continuous, the
  app sets the private `filters.gaussianBlur.inputRadius` on the `CABackdropLayer` inside GPUI's
  `NSVisualEffectView` (30 pt stock radius, the slider maps 0–100 to 0–60 pt). This is the only
  `unsafe` code in the app, isolated in `window_blur.rs`; the layer is built lazily, so applying
  retries for a bounded number of frames. If a future macOS removes that key the backdrop keeps
  the system radius instead of crashing.
- Appearance is the design's glass look in `system`/`light`/`dark` mode with five accents. The
  old `theme_preset` and `font` config keys are still read for older installs but no longer change
  the look. Themes switch immediately; light mode uses the design's washed page and AA-readable
  ink. Bundled Geist and Bricolage Grotesque load from the app bundle so typography is identical on
  every platform.
- The world editor exposes `server.properties` gameplay controls (mode, difficulty, rules, player
  and distance limits). Saving commits only those supported keys, preserves unrelated existing
  properties (for example `accepts-transfers`), and pushes the change to GitHub when the world is
  unlocked. The owner can delete the private GitHub repository and local copy. Every mutation is
  routed through `syncraft-core` and guarded by loading feedback.
- Settings → **Server → Name** renames a world and its GitHub repository. The new display name is
  written to `syncraft.toml` (a local clone commits and pushes it; join mode uses the Contents API),
  and the repository is renamed to `syncraft-<slug>` through the API. A local clone's folder, remote
  URL, preferences key, join cache, recent status/console/bridge entries and world-index id move
  with it. Renaming is blocked while hosting, while a host lock exists, or while the local clone has
  unsynced work. Other devices show the new name from `syncraft.toml` even when their `worlds.json`
  still has the old one. Covered by `crates/syncraft-core/tests/rename_world.rs` (six cases).
- **Add existing** on the New world page has two paths. **Link GitHub repository** first checks
  ownership. A repository **owned by the signed-in user** is adopted in place: it is cloned into
  `worlds/syncraft-<slug>`, made private, renamed to `syncraft-<slug>` when the world name differs,
  and synced; no second repository is created. A **public** repository owned by someone else is
  cloned to a staging folder; its world directories and small server configuration files are copied
  into a new private `syncraft-<slug>` repository, while jars, launchers, tunnels, crash logs, logs
  and other runtime baggage are skipped. The public source is never renamed or modified. A
  **private** repository owned by someone else is refused. Adoption refuses a repository with a
  host lock. All paths update `syncraft.toml` (display name, Minecraft version, member entry), write
  canonical `.gitattributes`/`.gitignore`, preserve an existing `server.properties`, then commit and
  push.
  **Select a folder** accepts a save folder (`level.dat`), a server folder (with `world/` and
  `server.properties`), or a `saves` directory that contains exactly one world; it copies the
  folder into `worlds/syncraft-<slug>` (save contents under `world/`), skipping `.git`, host locks,
  logs, caches, jars, `session.lock` and `usercache.json`, then creates the private repository and
  pushes. Both paths download the matching runtime first unless `skip_runtime_download` is set.
  Covered by `crates/syncraft-core/tests/add_existing.rs` (fourteen cases against local bare remotes
  and wiremock) and the `new-world`, `new-world-link` and `new-world-folder` headless screens.

- Screens are deterministic demo scenes rendered headlessly through GPUI Fast's
  `HeadlessAppContext` + Metal headless renderer at 1x: login, login-code, offline, home, home-light,
  account-menu, new world, new-world-link, new-world-folder, world
  Play/Console/Performance/Members/Settings, requests, global settings, error and the busy toast. The
  renderer's half-height tile seam is smoothed only in the captured PNG. Reproduce with
  `scripts/render-screens.sh`.
- The Rune client still has its own snapshots under `docs/rune-screens/` when the experimental script
  is run. The primary screenshots in `docs/screens/` are GPUI.
- The app stores its data via `directories` under `<data>/syncraft`; `SYNCRAFT_DATA_DIR` overrides
  the location for portable/test use. App tracing goes to both stderr and
  `<data>/logs/syncraft.log`; server output goes to `<data>/logs/<world>.log`. Neither path logs
  tokens or telemetry.

## Unverified live / blockers

- **No GitHub account authorization was available.** The public Client ID is embedded and the
  device-code endpoint accepts it, but completing the browser authorization, token persistence in
  the OS keychain, real collaborator invitations, and real invite acceptance still need a human.
  The button/browser flow, token store and API paths are implemented and contract-tested. The
  repository-creation path is exercised end-to-end against wiremock (including `auto_init: true` and
  no README overwrite); the rest is covered by contract tests and the documented fallbacks.
- **No second machine was available** for the full manual two-instance test (create → host → join
  through iroh → stop → push → second host). The in-process iroh tests and local bare-repo tests
  cover the components, but the end-to-end two-user GitHub + iroh flow still needs a human spike.
- **CI runner history.** The first manual Release dispatch (`master`, run 47874941810, 2026-12-07)
  had `Build macos` cancelled with zero executed steps after 42m36s: 27m34s queued on
  `macos-latest`, then a 15m02s acquisition window ending in `The job was not acquired by Runner of
  type hosted even after multiple attempts` and GitHub's macOS arm64 capacity note. Linux (21m24s)
  and Windows (6m4s) succeeded in the same run, so it was hosted macOS arm64 capacity — not billing,
  not the workflow, not the build. `macos-latest` now resolves to the macOS 26 arm64 image; both
  workflows pin `macos-15` (macOS 15.8.2, M2 Pro, arm64), which a one-step probe run acquired in 3s.
  The build itself already passes in CI: the 2026-12-06 CI run on `main` completed all 14 macOS steps
  in 6m55s. Local verification on macOS: fmt, clippy, tests, headless render, real server launch, the
  ignored network test, and `cargo build -p syncraft-app --release`.
- The app was release-built locally on macOS (`cargo build -p syncraft-app --release`, arm64).
  `scripts/package-macos.sh` assembles and ad-hoc-signs a `Syncraft.app` and DMG;
  `.github/workflows/release.yml` is manual-only and attaches DMG/ZIP/tar.gz assets to a GitHub
  Release. Locally the bundle half of the script verifies (`plutil -lint`, `codesign --verify
  --deep --strict`, arm64 Mach-O, icon present), but the DMG half cannot run in the agent sandbox:
  `hdiutil create` dies in `newfs_apfs: /dev/rdiskNs1: Operation not permitted`, so
  `hdiutil`/notarization are only exercised on a real macOS runner. The release is ad-hoc signed,
  not Developer ID signed or notarized; Gatekeeper needs right-click → Open on first launch.

## Security invariants

- No tokens or client secrets are logged. `SecretString`, `GitAuth` and `AuthManager` have redacted
  `Debug` implementations; Git failure text is scrubbed of `ghu_`, `ghs_`, `ghp_` and
  `github_pat_` prefixes. Device-flow refresh is single-flight because refresh tokens rotate and
  are single-use.
- Sensitive files (`secrets.json`, `iroh.key`) are created with mode `0600` from the first write on
  Unix, not chmodded after a window-readable rename.
- Git authentication is ephemeral environment configuration, not a URL or `.git/config` value.
- Only repos named `syncraft-*` that contain `syncraft.toml` are created or mutated by automatic
  discovery/join/invitation flows; invitations to other repos are refused. The one explicit
  exception is **Add existing → Link GitHub repository**: a repository owned by the signed-in user
  is adopted in place and made private; a public source owned by someone else is read-only and is
  copied into a new private repo; a private repository owned by someone else is refused. The action
  is user-initiated and the UI says what it changes.
- `server-ip=127.0.0.1` and `online-mode=true` force all remote play through the iroh bridge.
- `eula.txt` is force-added on first host start; logs, caches and jars are gitignored.
- Both sessions live in one `syncraft/session` keychain item, so a fresh install authorizes at
  most one item. If no keychain is available, the same envelope is written to `secrets.json` with
  `0600` permissions and a visible warning.
- The pre-v2 items (`syncraft/github`, `syncraft/github-invites`) and the pre-envelope fallback
  files are read and merged once during the first launch after upgrading, which is the only time
  the old items can prompt.

## Signed self-updates (2026-12-12)

The updater is in `crates/syncraft-core/src/update/` (`manifest`, `verify`, `fetch`, `install`,
`state`, and per-OS `apply/{windows,macos,linux}.rs`). The `Core` facade only delegates; the UI
reads a `UpdateView` snapshot. The full failure table lives in
[`docs/UPDATES.md`](UPDATES.md#every-way-this-can-fail-and-what-handles-it) and was written before
the implementation.

**Verified locally (macOS 15 arm64, Rust 1.100.0):**

- `cargo test -p syncraft-core --test self_update`: 42 cases against wiremock plus a fake
  installation and a recording relauncher. Optional and forced decisions, skip (including a
  staged payload being discarded before the next release, and skipped releases without a platform
  asset), tampered signature, downgrade, replayed manifest, beta channel ignored, missing platform
  asset, oversize/tampered/truncated asset, hostile redirect host, production transport HTTPS/host
  policy, tar-slip/symlink-escape archive, read-only install folder, refuse while hosted, failed
  relaunch rollback, interrupted-swap recovery on the next `Core::load`, ETag 304, wait-pid parsing,
  disabled auto-check (zero requests), two-key trust root (primary or backup signature),
  `releases/latest` tag cross-check (matching/ahead/no-releases skipping `latest.json`, non-semver
  fallback, clearing stale forced/staged state while keeping replay protection, bounded error-body
  reads, and SemVer `+build` precedence). Every case writes `target/test-artifacts/self-update-*.json`
  with the decision and the install hashes before/after.
- `make_update_manifest` round trip: a dry-run `dist/` produced `latest.json` + base64
  `latest.json.sig`; the generator verifies its own signature against the public half before
  writing, and the client verifies the same bytes.
- The app renders the four update scenes headlessly (`update-optional`, `update-forced`,
  `update-downloading`, `update-failed`), covers the Settings update feedback and `busy`-preservation
  paths, and runs the menu-tree tests for optional and forced tray entries (13 `syncraft-app` tests).
- Key generation (`update_keygen`) and the two-key trust root: a signature from either key
  verifies; a signature over different bytes does not.

**Verified in CI only (not on this machine):** the Windows raw-`.exe` rename and the Linux
`tar.gz` staging paths compile and run their host fixtures in the three-OS matrix, but only the
macOS `MacApp` path was executed locally. The release workflow's tag/version and
`min_supported_version` validation is bash, exercised by inspection and a local dry run of the
generator, not by a published GitHub Release.

**Unverified live / needs a human pass:**

- **Live `releases/latest` check against a release without `latest.json` (such as `v1.1.0`).**
  Confirm an installed `v1.1.0` build requests `https://github.com/siddharthsaini/syncraft/releases/latest`,
  follows the 302 to `/releases/tag/v1.1.0` without fetching HTML or `latest.json`, and reports
  `"Already on the latest release."` on launch and **Check now**.
- **No signed release has been published from this environment.** A fork dry-run release must
  confirm that `releases/latest/download/latest.json` resolves and that an older installed build
  updates on macOS, Windows and Linux. The repository's embedded public keys were generated while
  adding the updater; their secret seeds are **not** in the repository (see
  `docs/UPDATES.md#release-keys`). Provision the Actions secrets, or regenerate and replace the
  embedded public keys for a fork, before shipping an update-capable release.
- **macOS keychain re-prompt after an ad-hoc-signed update.** Package-macos.sh already warns that
  ad-hoc signing can force the login-keychain prompt when a new build first reads
  `syncraft/session`. The updater preserves the existing bundle (and its signature) but the new
  binary is a new identity to the keychain; expect one "Always Allow" prompt after an update. A
  Developer ID makes it stable.
- **Gatekeeper and SmartScreen on a swapped binary.** The manifest signature is the trust root, so
  a swapped build still carries the ad-hoc signature produced by the release job. Confirm a
  downloaded-and-swapped macOS bundle launches without a fresh quarantine prompt (the updater
  strips `com.apple.quarantine` best-effort) and that Windows SmartScreen does not block the new
  `Syncraft.exe` on first launch.
- **Windows rename of a running executable.** The swap renames the running `Syncraft.exe` to
  `Syncraft.exe.old` and moves the new binary in. Exercise this from a real installed copy with a
  running server, then confirm `.old` disappears after the next successful start.
- **Linux read-only and AppImage installs.** Confirm a `/usr` or `/snap` install is detected as
  package-managed and only offers **Open release page**, and that an `$APPIMAGE` install replaces
  the AppImage file and relaunches. The bare-binary-over-AppImage behaviour is a best-effort hook,
  not a full AppImage delta/installer (out of scope).
- **Relaunch race.** `SYNCRAFT_UPDATE_WAIT_PID` + the ~30 s wait before `Core::load` is exercised
  by unit-level assertions (the plan carries the pid); a real relaunch on each OS should confirm
  the new process starts after the old one exits and that `SYNCRAFT_DATA_DIR` survives.
- **macOS `open -n --env`.** The local `man open` documents `--env` and environment inheritance,
  and the relauncher falls back to starting the binary directly if `open` fails. Confirm Dock
  activation and the menu bar icon after a real update.

### Manual update checklist

1. Publish a fork release with a workspace-version tag and the signing secret; verify
   `latest.json` and `latest.json.sig` download and that the signature verifies with the embedded
   key.
2. Install the previous version, let it check (or press Settings → Updates → Check now) and take
   the optional path: Update now, confirm the restart, and check the version in the sidebar footer.
3. Publish a `mandatory: true` (or below-minimum) release and confirm the forced modal blocks the
   UI, appears on the Login screen and from a tray-only launch, and only stops a hosted server
   after **Update now** + confirmation.
4. Repeat on Windows and Linux, including a running server during the update, a read-only install
   (only **Open release page**), and an AppImage.
5. Confirm the keychain prompt on macOS after the swapped build starts, Gatekeeper/SmartScreen
   behaviour, and that `Syncraft.exe.old` / `Syncraft.app.old` are removed after the next start.
