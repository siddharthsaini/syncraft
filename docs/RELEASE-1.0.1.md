# Release 1.0.1 writeup

Release date: 2026-12-10

Syncraft 1.0.1 fixes four reported problems and packages the Minecraft version controls into one
shared component. The changes touch the core facade, the Java runtime installer, the GPUI app's
state/UI, the Linux window chrome, docs, and the E2E test suite.

All work is verified by the full workspace suite:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Release verification: **125 tests passed, 4 ignored** (the ignored ones need the network or a real
Temurin archive), with formatting and clippy clean.

---

## 1. Seed while creating a world from scratch

### Problem

The New World form had no seed field, and a freshly created world had no `level-seed` in its
`server.properties`. The Minecraft server therefore always generated a random world.

### Changes

- `crates/syncraft-core/src/models.rs`
  - `NewWorldSettings` gained `seed: String`.
  - `server_properties()` writes `level-seed=<seed>` when the trimmed seed is non-empty.
  - `validate_seed()` rejects seeds over 64 characters, `=`, newlines, and control characters —
    values that would corrupt `server.properties` or smuggle extra properties.
  - `NewWorldSettings::validate()` wraps the seed rules.
- `crates/syncraft-core/src/facade.rs`
  - `create_world_with_settings` and `create_world_repository_with_settings` normalize (trim) and
    validate the seed.
  - The same validation is applied to the add-existing entry points so an invalid seed can never be
    written by any caller.
  - `skip_runtime_download` now also skips the eager runtime download when *creating* a world, not
    just when adding one. This is the test/offline seam used by the new E2E test; hosting still
    ensures the runtime before it starts.
- `crates/syncraft-app/src/state.rs`
  - New `new_seed` text input. `create_world` trims it, validates it, and puts it into
    `NewWorldSettings` before calling the core.
  - The seed is cleared after a successful creation.
  - The seed is explicitly cleared for “Add existing” flows, because an imported world already has
    a save and a seed would be misleading.
- `crates/syncraft-app/src/ui.rs`
  - New **World seed** row in the Create card with the note “Optional. A number or words; the same
    seed generates the same terrain. Leave empty for a random world.”

### Behaviour

- Empty seed → random world.
- Text and numeric seeds are accepted; modern Minecraft hashes text seeds.
- A created repo commits `server.properties` containing `level-seed=...` exactly once.
- Imports and existing worlds are unaffected.

### Tests

`crates/syncraft-core/tests/new_world_seed.rs`

- `creates_a_world_with_the_chosen_seed` — mocked GitHub API, `skip_runtime_download: true`, decodes
  the committed `server.properties` and asserts exactly one `level-seed=Glowstone 42`.
- `rejects_a_seed_that_would_break_server_properties` — `bad=value`, a newline, and a control
  character are all refused before any GitHub request is made.

Artifact: `target/test-artifacts/new-world-seed.json`.

---

## 2. Manually changing an existing world's server version

### Problem

A world's Minecraft (server) version lived only in `syncraft.toml` and was chosen once at creation.
There was no way to move an existing world from e.g. 26.3 to 26.4 from the UI.

### Changes

- `crates/syncraft-core/src/models.rs`
  - `validate_minecraft_version()` accepts every real Mojang ID shape, including
    `1.14 Pre-Release 1` and `3D Shareware v1.34` (spaces are real), `26.4-rc-2`, `_`, `+`, `.`, `-`.
  - It rejects path separators, Windows-reserved characters, control characters, empty values, and
    values over 64 characters. Versions are also used as file names (`<version>.jar`), so this is
    both data validation and path-traversal protection.
  - `WorldConfig::validate()` now runs this check, so a malformed remote `syncraft.toml` is refused
    with a clear message instead of producing a bad jar path later.
- `crates/syncraft-core/src/facade.rs`
  - New `Core::change_world_version(world, version) -> VersionChangeResult`:
    - any world member may change it — the owner or an invited host — because every member
      can host the world; a non-member is refused;
    - refuses while the world is hosted on this device;
    - validates the version against Mojang's manifest and verifies a vanilla server download exists
      (metadata only — the jar is not downloaded at change time);
    - returns the Java major version the next host will need;
    - with a local clone: requires a clean, in-sync working tree and no host lock, edits
      `syncraft.toml`, commits `syncraft: change Minecraft version`, and pushes;
    - in join mode (no clone): checks the remote host lock and updates `syncraft.toml` through the
      Contents API with the current SHA;
    - updates the world index and join cache so the UI and other pending views see the new version
      immediately;
    - on a failed local push, keeps the local change and reports it, matching the existing rename
      behaviour.
  - `CoreOptions::mojang_manifest_url` and a public
    `MojangClient::with_manifest_url` were added as a test/offline seam. Unit tests can now exercise
    version validation without touching the network.
- `crates/syncraft-app/src/state.rs`
  - New `changing_version` flag, `Msg::VersionChanged`, and a `change_world_version` action that
    validates the format locally and calls the core.
  - On success: updates the version picker, refreshes the world, switches to the Settings tab, and
    shows either “Minecraft version changed to X. The next host downloads the matching server and
    Java N.” or a “changed locally, not published” message with a pointer to **Sync**.
  - Loaded worlds and remote polls keep the version picker in step unless the user has typed a
    different version.
- `crates/syncraft-app/src/ui.rs`
  - Member-only **Minecraft version** card in the world Settings tab, with the current version, the
    shared picker (see section 5), and a **Change version** action. The note explains that the
    version is written to `syncraft.toml`, that the next host downloads the matching server/Java,
    that an older version can damage a save, and that GitHub keeps the previous state.
- Docs: README describes the new capability; the New World and Settings flows were updated.

### Request flow

1. Any member (owner or invited host) opens the world → Settings.
2. Picks a release chip, enables snapshots to see snapshots, or types an exact version.
3. **Change version** → local format check → core validation and publish.
4. Next **Start hosting** fetches the new `syncraft.toml`, then `ensure_runtime` downloads the
   matching vanilla jar and JRE (both are cached per version).

### Tests

`crates/syncraft-core/tests/world_version.rs`

- `changes_a_cloned_world_version_and_pushes_the_config` — real local bare Git remote; verifies the
  local file, the pushed file, the index, the Java major, and that no server jar was downloaded.
- `an_unknown_version_is_refused_before_anything_is_written`.
- `changing_the_version_requires_a_clean_local_copy_and_no_host_lock` — covers both a local host
  lock and a dirty working tree.
- `an_invited_host_can_change_the_version` — a non-owner member changes the version and the
  change is pushed, proving hosts can modify it.
- `a_non_member_cannot_change_the_version`.
- `changes_a_join_mode_world_through_the_contents_api` — verifies the `sha` and decoded content sent
  to GitHub.

Artifacts: `target/test-artifacts/world-version.json` (owner) and
`target/test-artifacts/world-version-host.json` (an invited host, `actor_is_owner: false`).

---

## 3. Linux: “the Java archive contains a symbolic link which Syncraft does not accept”

### Root cause

`extract_tar_gz` rejected *every* tar symlink. Eclipse Temurin's Linux JRE archives ship duplicated
`legal/` licence files as **relative symbolic links**. The actual archive examined for this release
(`OpenJDK21U-jre_x64_linux_hotspot_21.0.13.1_2.tar.gz`, 52,190,567 bytes) contains **145 relative
symlinks**, all under `legal/`. Extraction therefore failed after the download, exactly as reported.

### Changes

`crates/syncraft-core/src/jre.rs`

- `extract_tar_gz` now accepts symlinks whose target:
  - is relative (absolute targets are rejected);
  - is non-empty;
  - resolves lexically inside the extraction root (allowing `..` only while staying under the root).
- The link is created with the archive's original relative target — **not** an absolute path — so
  the installer's final `rename(stage, final_dir)` keeps the links valid.
- `ensure_extraction_target` refuses:
  - writing a file/directory through a symlinked ancestor created by an earlier entry;
  - writing over an existing symlink at the same path;
  - duplicate entries where one is a symlink.
- `find_java` now recognises a `bin/java` that is itself a symlink to a real executable.
- Unusual tar entries (devices, FIFOs, hard links) are still skipped; Temurin uses none.
- Windows zip extraction is unchanged: it never creates symlinks.

### Verification

- Synthetic Temurin-style archive test: extracts `legal/java.xml/LICENSE -> ../java.base/LICENSE`
  and `lib/libjvm.so -> server/libjvm.so`, renames the staging folder, checks both links still
  resolve, and runs a fake `bin/java` through `JavaInstall::from_dir`.
- Escape tests: `../../../etc/passwd` and `/etc/passwd` are rejected.
- Write-through test: a link planted before a file entry under it is rejected and no file is
  written outside.
- **Real archive check**: the ignored
  `extracts_a_real_temurin_archive` test extracted the actual Adoptium Linux JRE and verified all
  145 links are relative and stay inside the runtime.
  ```sh
  SYNCRAFT_TEMURIN_ARCHIVE=/path/to/OpenJDK21U-jre_x64_linux_hotspot_*.tar.gz \
    cargo test -p syncraft-core --test jre_archive -- --ignored --nocapture
  ```

Artifacts: `target/test-artifacts/jre-archive.json` and
`target/test-artifacts/temurin-archive.json` (145 symlinks).

A previously failed install is handled automatically: `ensure_java` removes an incomplete final
directory and the stage directory, then retries; the user does not need to clear the cache by hand.

---

## 4. Linux: top-bar close button did not exit

### Root cause

The app-drawn Linux title bar’s close button dispatched the `Quit` action through
`App::dispatch_action`. That path routes to the *active* window; when Linux delivered the click
before GPUI reported keyboard focus, `active_window()` was `None` and the app fell back to
`dispatch_global_action`, which only runs global listeners in the **capture** phase. `App::on_action`
listeners only run in the **bubble** phase, so the quit request was silently dropped. The button
therefore did nothing until a second click after focus was established.

### Changes

- `crates/syncraft-app/src/chrome.rs`
  - `chrome::render(window, on_close)` now takes a close handler. The close control calls it
    directly instead of dispatching the action.
- `crates/syncraft-app/src/ui.rs`
  - Passes `cx.listener(|this, _, _, _| this.request_quit())` as the close handler.
- `crates/syncraft-app/src/quit.rs`
  - Documentation clarified: the app-drawn close button calls `request_quit` directly; the platform
    window close (⌘W, Alt+F4, traffic light, native decorations) still uses the close hook, which
    also calls `request_quit`.
- The `Quit` action remains for the macOS menu and ⌘Q.

### Regression test

`crates/syncraft-app/src/chrome.rs` contains
`the_close_button_runs_the_quit_flow_without_an_active_window`. It renders the chrome with the
preview flag on, deliberately leaves the test window inactive, simulates a click on the close
control, and asserts the handler ran.

The test was run against the old dispatch-based handler as a control: it **failed** (`0` calls),
then passed after the direct-handler change. This reproduces the Linux failure exactly.

No screenshots were rendered at any point.

---

## 5. Follow-up: the version section became one shared component

### Request

Package the “Include snapshots + version chips + exact-version field” section from the screenshot
into its own component and use it both when creating a new world and when changing an existing
world's version.

### New component

`crates/syncraft-app/src/version_picker.rs` — `VersionPicker` is a GPUI entity that owns:

- `versions: Vec<VersionEntry>` (supplied by the parent),
- `include_snapshots`,
- the selected chip / prefilled current version,
- the exact-version `TextInput`,
- a callback invoked when the snapshot switch changes.

API:

- `set_options(versions, include_snapshots)` — replaces the list/switch state; the first
  non-snapshot release becomes the default when nothing is selected yet.
- `select(version)` — set the current choice and clear the typed field.
- `clear_typed()` — keep the chip but clear an exact version.
- `value(cx)` — the value a form submits: typed text wins, otherwise the selected chip.

Render: snapshot switch, up to 12 quick-pick chips, text input (180 px) and
“Or type an exact version.” — the same layout as before, now with a single implementation.

### Integration

- `SyncraftApp` now holds `new_version: Entity<VersionPicker>` and
  `server_version: Entity<VersionPicker>` instead of the old `selected_version` /
  `version_input` / plain `server_version` text field.
- New world uses `new_version` in the Create, Link repository, and Import folder cards. It defaults
  to the newest release after the list loads and clears only the typed field when the page is
  reopened.
- World Settings uses `server_version`, prefilled with the open world’s current version, with the
  **Change version** action below the same section.
- `set_snapshots` updates both pickers immediately (hiding stale chips while loading) and reloads
  the shared release list once. The component’s snapshot callback is deferred by one app effect
  turn, because updating both pickers synchronously would re-enter the picker whose switch was just
  clicked (GPUI forbids updating an entity while it is already being updated).
- `Msg::Versions` pushes the loaded list and snapshot flag into both pickers via
  `sync_version_pickers`.
- Demo scenes now seed a representative version list (26.4 … 1.21.6) so the section also renders in
  headless/demo use.

### Tests

- `version_picker::tests::the_shared_section_owns_the_selection_and_reports_snapshots`
  - defaults to the first release,
  - accepts a programmatic current version,
  - renders in a test window,
  - a simulated click on the snapshot switch reaches the parent callback.
- `tests::demo_pages_render_with_the_shared_version_section`
  - constructs the real demo app with a temporary data directory,
  - renders both `new-world` and `world-settings`,
  - asserts the expected screens, catching layout/ID/state panics in both usages.
- `crates/syncraft-app/Cargo.toml` gained `tempfile` as a dev-dependency for the temporary data
  directory (lockfile updated).

---

## Test and artifact summary

| Area | Test file | Key coverage | Artifact |
|---|---|---|---|
| Seed | `crates/syncraft-core/tests/new_world_seed.rs` | committed `level-seed`, rejection before GitHub | `new-world-seed.json` |
| Version change | `crates/syncraft-core/tests/world_version.rs` | clone + push, join mode, unknown version, lock/dirty, host access, non-member refusal | `world-version.json`, `world-version-host.json` |
| Java links | `crates/syncraft-core/tests/jre_archive.rs` | internal links, staging rename, escape/write-through rejection, real archive (ignored) | `jre-archive.json`, `temurin-archive.json` |
| Linux close | `crates/syncraft-app/src/chrome.rs` | inactive-window click runs the quit flow | — |
| Version component | `crates/syncraft-app/src/version_picker.rs` | shared selection + snapshot callback | — |
| Both forms render | `crates/syncraft-app/src/main.rs` | demo New world and world Settings paint | — |

Artifacts are written under `target/test-artifacts/` (gitignored) by the passing E2E tests.

### Final suite breakdown

- `syncraft-app`: 3 tests passed
- `syncraft-core` unit tests: 76 passed, 1 ignored
- `add_existing`: 14 passed
- `jre_archive`: 3 passed, 1 ignored
- `local_changes`: 9 passed
- `members`: 3 passed
- `network`: 1 ignored
- `new_world_seed`: 2 passed
- `rename_world`: 6 passed
- `server_properties`: 2 passed
- `session_vault`: 1 passed
- `world_version`: 6 passed

---

## Files touched

### Core

- `crates/syncraft-core/src/models.rs` — seed, seed validation, version validation.
- `crates/syncraft-core/src/facade.rs` — seed plumbing, version change, Mojang manifest seam,
  creation-time `skip_runtime_download`.
- `crates/syncraft-core/src/mojang.rs` — public `with_manifest_url`.
- `crates/syncraft-core/src/jre.rs` — safe symlink extraction and symlink-aware Java discovery.
- `crates/syncraft-core/src/lib.rs` — export `VersionChangeResult`.
- `crates/syncraft-core/tests/add_existing.rs` — seed field in an existing settings literal.

### App

- `crates/syncraft-app/src/version_picker.rs` — new shared component.
- `crates/syncraft-app/src/state.rs` — seed/version state, messages, sync, demo versions.
- `crates/syncraft-app/src/ui.rs` — seed row, shared picker in both forms, version card.
- `crates/syncraft-app/src/chrome.rs` — direct close handler and regression test.
- `crates/syncraft-app/src/quit.rs` — documentation alignment.
- `crates/syncraft-app/src/main.rs` — module registration and render smoke test.
- `crates/syncraft-app/Cargo.toml` — `tempfile` dev-dependency.

### New tests

- `crates/syncraft-core/tests/new_world_seed.rs`
- `crates/syncraft-core/tests/world_version.rs`
- `crates/syncraft-core/tests/jre_archive.rs`

### Docs

- `README.md` — features, setup step, project structure, E2E test list, real Temurin archive recipe.
- `docs/UI-REFERENCE.md` — Linux close button behaviour.
- This writeup: `docs/RELEASE-1.0.1.md`.

---

## Notes and limitations

- **Version change is member-level.** The owner and every invited host can change it, since any
  member can host the world. Non-members are refused. This is broader than renaming, which stays
  owner-only.
- **Version changes require the network** unless the Mojang manifest/version metadata is already
  cached. The check is metadata-only; the jar/JRE download happens on the next host start.
- **Downgrades can damage a save.** Minecraft can upgrade a world automatically, but opening it in
  an older version is unsafe. The UI states this and points out that Git keeps the previous state.
- **Snapshots can break worlds.** The picker warns and the snapshot list is opt-in; the setting is
  shared by both forms.
- **Real Temurin archive extraction is an ignored test** because it needs a platform-specific
  archive downloaded by a human. The synthetic archive covers the same link shapes in CI.
- **UI verification** used the GPUI test renderer and E2E state assertions; no screenshot
  artifacts are part of this release.
