# Release 1.2.0 — signed self-updates and release version check

Release date: 2026-12-12

Syncraft 1.2.0 adds signed in-app self-updates (`SC-1`) and a GitHub `releases/latest` version
pre-check (`SC-2`), and drops the `(beta)` label from the app. Running copies can check for
releases, verify ed25519-signed manifests, download and SHA-256-verify platform builds while
hosting continues, swap the installed binary or `.app` bundle atomically, and relaunch cleanly.

---

## 1. Signed in-app self-updater (`SC-1`)

Syncraft verifies updates using two compiled-in ed25519 public keys (primary + backup) instead of
Developer ID or Authenticode signing. The full design, failure table, and release runbook live in
[`docs/UPDATES.md`](UPDATES.md).

### Core updater (`crates/syncraft-core/src/update/`)

- `crates/syncraft-core/src/update/mod.rs` — `UpdateService` state machine (`Idle`, `Checking`,
  `Available`, `Downloading`, `Staged`, `Applying`, `Failed`), `UpdateView` snapshot, `UpdateConfig`,
  `MANIFEST_URL`, `RELEASES_PAGE`, and `CoreEvent::UpdateChanged` emission.
- `crates/syncraft-core/src/update/verify.rs` — `PRODUCTION_PUBLIC_KEYS` (primary + backup 32-byte
  ed25519 keys), strict signature verification (`verify_manifest`) over the exact `latest.json`
  bytes before JSON parsing, and base64/hex detached signature decoding.
- `crates/syncraft-core/src/update/manifest.rs` — `Manifest` (`schema: 1`, `channel: "stable"`,
  semver `version`, RFC 3339 `published_at`, `mandatory`, `min_supported_version`, `notes`,
  `notes_url`, per-platform `PlatformAsset`), `MAX_MANIFEST_BYTES` (256 KiB), `MAX_ASSET_BYTES`
  (512 MiB), and URL/hash/size validation.
- `crates/syncraft-core/src/update/fetch.rs` — conditional ETag (`If-None-Match` / `304 Not
  Modified`) manifest fetching, signature fetching (`latest.json.sig`), and streaming downloads via
  `HttpClient::download` with SHA-256 verification and `ProgressCallback`.
- `crates/syncraft-core/src/update/install.rs` — `InstallKind` detection (`Portable`, `MacApp`,
  `AppImage`, `PackageManaged`, `ReadOnly`, `Unsupported`), `InstallTarget`, `Relauncher` /
  `ProcessRelauncher`, `RelaunchPlan`, `parse_wait_pid`, and `wait_for_process_exit`.
- `crates/syncraft-core/src/update/apply/` — same-filesystem staging and atomic swap with
  `swap.json` journal recovery and `.old` rollback on relaunch failure across:
  - `macos.rs` (`Syncraft.app` bundle extraction, `com.apple.quarantine` removal, `open -n`
    relaunch),
  - `windows.rs` (raw `Syncraft.exe` rename-aside and relaunch),
  - `linux.rs` (`tar.gz` extraction with `jre::extract_tar_gz`, `0755` permissions, `$APPIMAGE` /
    portable binary swap).
- `crates/syncraft-core/src/update/state.rs` — `UpdateStateFile` persisted in
  `<data>/update/state.json` (`skipped_version`, replay-protection `last_manifest_published_at`,
  `last_etag`, `min_supported_version`, `last_checked`, and cached forced-update details).

### Core facade, transport, and archive hardening

- `crates/syncraft-core/src/facade.rs` — `Core::update_state`, `Core::check_for_update`,
  `Core::download_update`, `Core::skip_update_version`, `Core::apply_staged_update`, startup
  crash-recovery / `.old` cleanup (`update.startup()`), and test seams on `CoreOptions`
  (`skip_update_checks`, `update_manifest_url`, `update_public_keys`, `update_current_version`,
  `update_install`, `update_relauncher`).
- `crates/syncraft-core/src/http.rs` — `HttpClient::for_updates` restricts updater traffic to
  HTTPS on `github.com`, `objects.githubusercontent.com`, and
  `release-assets.githubusercontent.com`, capping redirects at 5 and re-checking every hop.
- `crates/syncraft-core/src/jre.rs` — `extract_zip` and `extract_tar_gz` enforce
  `MAX_ARCHIVE_ENTRIES` (20,000) and `MAX_EXTRACTED_BYTES` (1 GiB).
- `crates/syncraft-core/src/config.rs` & `paths.rs` — `DeviceConfig::auto_update_check` (defaults
  to `true`) and `<data>/update/` paths (`state.json`, `downloads/`, `swap.json`).
- `crates/syncraft-core/examples/` — `update_keygen.rs` (generates primary/backup ed25519 key
  pairs) and `make_update_manifest.rs` (builds and signs `latest.json` + `latest.json.sig` from
  `dist/`).

---

## 2. Release version check and Settings feedback (`SC-2`)

### `releases/latest` tag pre-check

- `crates/syncraft-core/src/update/fetch.rs` & `http.rs` — before fetching `latest.json`,
  `UpdateService::check` asks `https://github.com/siddharthsaini/syncraft/releases/latest` via a
  no-auto-redirect client (`raw_release()`) and reads the redirect `Location` without downloading
  GitHub's HTML page (`LatestRelease::None`, `LatestRelease::Version`, `LatestRelease::UnparsedTag`).
  - If the latest published tag is `<=` the installed version (or no releases exist yet), the client
    records the check timestamp, clears any stale staged/forced state while keeping replay
    protection, and reports up to date without requesting `latest.json`.
  - Non-semver tags fall back to the signed manifest check rather than falsely reporting up to date.
- `crates/syncraft-core/src/http.rs` — caps non-success HTTP response body reads
  (`MAX_ERROR_BODY_BYTES`, 8 KiB) and error detail formatting (`MAX_ERROR_DETAIL_CHARS`, 240 chars).
- `crates/syncraft-core/src/update/mod.rs` & `facade.rs` — adds `UpdateView::skipped`,
  `clear_obsolete_skip`, and `CoreOptions::update_latest_release_url` for wiremock testing.

### Settings feedback and release cleanup

- `crates/syncraft-app/src/ui.rs` & `state.rs` — adds `update_status_text(&UpdateView)` (`Not checked
  yet.`, `Checking for updates…`, `Already on the latest release.`, `v<X> was skipped.`, `v<X> is
  available.`, or failure note) and surfaces clear notices after manual **Check now** checks;
  keeps `Msg::UpdateChecked`, `Msg::UpdateDownloaded`, `Msg::UpdateSkipped`, and
  `Msg::UpdateApplied` from prematurely clearing `busy` state.
- `crates/syncraft-app/src/frame.rs` & `Cargo.toml` — bumps the workspace version from `1.1.0` to
  `1.2.0` and removes the `(beta)` suffix from the sidebar footer (`Syncraft 1.2.0`).

---

## 3. Desktop UI, menu bar, and quit/restart integration

- `crates/syncraft-app/src/ui.rs` & `frame.rs` —
  - Optional updates render a dismissible banner (`update_banner`) with **Update now**, **Later**,
    **Skip this version**, and expandable release notes, plus a subtle footer indicator (`Update to
    <version>`).
  - Forced updates (`mandatory: true` or installed `< min_supported_version`, when a platform asset
    exists) render a blocking modal across the app (including Sign-in) offering **Update now** and
    **Quit**.
  - Settings gains an **Updates** section with the automatic-check toggle, **Check now**, and
    install kind / last-checked status.
- `crates/syncraft-app/src/quit.rs` & `state.rs` — `QuitIntent::ApplyUpdate` reuses the graceful
  shutdown confirmation and server save-and-push pipeline before `apply_staged_update` swaps and
  relaunches Syncraft; `main.rs` waits up to 30 s for `SYNCRAFT_UPDATE_WAIT_PID` before
  `Core::load` (skipped in headless `--scene` mode).
- `crates/syncraft-app/src/menubar.rs` — polls updates (`poll_updates`), adds `Update to v<version>`
  / `Update required — v<version>` to the tray menu, opens the window for forced updates, and
  supports downloading/applying updates from menu-bar-only mode.
- `scripts/render-screens.sh` & `docs/screens/` — adds four new scenes (`update-optional`,
  `update-forced`, `update-downloading`, `update-failed`) and refreshes existing screenshots.

---

## 4. Release workflow, packaging, and PR checks

- `.github/workflows/release.yml` — adds `mandatory`, `min_supported_version`, and `notes` inputs;
  validates that the tag equals `v` + `Cargo.toml` workspace version and `min_supported_version <=
  version`; builds and signs `latest.json` + `latest.json.sig` via `make_update_manifest`; resolves
  `channel` (`stable`/`beta`) and `make_latest`.
- `scripts/package-macos.sh` — additionally packages `Syncraft-<version>-macos-<arch>.app.tar.gz`
  (with `COPYFILE_DISABLE=1`) for in-app macOS updates.
- `.github/workflows/pr-check.yml`, `.github/pull_request_template.md`, `scripts/new-pr.sh` — adds
  `SC-<N>` PR/branch/commit validation and branch creation helper.

---

## 5. Verification

- `crates/syncraft-core/tests/self_update.rs` — **42** integration tests covering optional/forced
  decisions, skip + stale payload cleanup, tampered/missing signatures, downgrades, replay
  protection, beta channel filtering, missing platform assets, oversize/tampered/truncated assets,
  hostile redirects, HTTPS/host transport policy, archive slip/symlink escapes, read-only installs,
  refusal while hosting, failed relaunch rollback, `swap.json` crash recovery, ETag 304,
  `SYNCRAFT_UPDATE_WAIT_PID`, disabled auto-check, two-key trust root, and `releases/latest` tag
  cross-checking (`docs/FINDINGS.md`).
- `crates/syncraft-app` — **13** tests (9 tray menu tests including optional/forced update entries,
  close-button test, shared version picker test, demo render test covering the four `update-*`
  scenes, and `settings_update_check_feedback_and_copy`).
- `crates/syncraft-core/examples/make_update_manifest.rs` — verified locally with a dry-run
  `dist/` round trip (`docs/FINDINGS.md`).

---

## 6. Files touched

### Core & examples
- `crates/syncraft-core/src/update/` (`mod.rs`, `verify.rs`, `manifest.rs`, `fetch.rs`,
  `install.rs`, `state.rs`, `apply/{mod.rs,macos.rs,windows.rs,linux.rs}`)
- `crates/syncraft-core/src/facade.rs`, `http.rs`, `jre.rs`, `config.rs`, `events.rs`, `paths.rs`,
  `lib.rs`, `Cargo.toml`
- `crates/syncraft-core/examples/make_update_manifest.rs`, `update_keygen.rs`
- `crates/syncraft-core/tests/self_update.rs`

### App & experimental frontend
- `crates/syncraft-app/src/` (`main.rs`, `state.rs`, `ui.rs`, `frame.rs`, `menubar.rs`, `quit.rs`)
- `crates/syncraft-rune/` (`src/state.rs`, `Cargo.lock`)

### CI, scripts, metadata & docs
- `.github/workflows/release.yml`, `.github/workflows/pr-check.yml`, `.github/pull_request_template.md`
- `scripts/package-macos.sh`, `scripts/render-screens.sh`, `scripts/new-pr.sh`
- `Cargo.toml`, `Cargo.lock`, `.gitignore`
- `README.md`, `docs/UPDATES.md`, `docs/FINDINGS.md`, `docs/screens/*.png`
- `docs/RELEASE-1.2.0.md` — this writeup.

---

## 7. Notes and limitations

- **Live GitHub Release verification is pending.** As recorded in
  [`docs/FINDINGS.md`](FINDINGS.md#signed-self-updates-2026-12-12), Windows and Linux apply paths
  were exercised through host fixtures in CI rather than live OS upgrades, and a published GitHub
  Release signed with Actions secrets is required to verify end-to-end updates across macOS,
  Windows, and Linux.
- **Ad-hoc macOS builds** may trigger a one-time Keychain prompt after an update because the
  replaced binary has a new code-signing identity.
