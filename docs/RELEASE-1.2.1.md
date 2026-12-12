# Release 1.2.1 — sidebar GitHub link fix

Release date: 2026-12-12

Syncraft 1.2.1 is a patch release (`SC-3`, commit `df2bb94`) that points the sidebar footer's
**GitHub** link at the Syncraft repository and bumps the workspace version to `1.2.1`.

---

## Changes

- **Sidebar GitHub link (`crates/syncraft-app/src/frame.rs`)**
  - Previously, the `side-github` footer link was only rendered when signed in and opened the
    signed-in user's personal profile (`https://github.com/<login>`).
  - It now always renders in the sidebar footer (signed in or signed out) and opens the Syncraft
    repository (`https://github.com/siddharthsaini/syncraft`).
- **Version bump (`Cargo.toml`, `Cargo.lock`)**
  - Bumped `[workspace.package].version` from `1.2.0` to `1.2.1` (used by `CARGO_PKG_VERSION` in
    the sidebar footer, Settings → Updates, and the release workflow tag check).

---

## Files touched

- `Cargo.toml` — workspace version `1.2.1`.
- `Cargo.lock` — workspace package versions `1.2.1`.
- `crates/syncraft-app/src/frame.rs` — `SyncraftApp::glass_sidebar` `side-github` link.
- `docs/RELEASE-1.2.1.md` — this writeup.
