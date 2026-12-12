# Signed self-updates: design, failure modes and release runbook

Syncraft updates itself without a hosted backend, without a Developer ID and without an
Authenticode certificate. Every release attaches two files:

- `latest.json` — the manifest (schema 1), and
- `latest.json.sig` — a detached ed25519 signature over the **exact bytes** of `latest.json`.

Installed copies first cross-check the installed version against GitHub's latest release tag by
requesting `https://github.com/siddharthsaini/syncraft/releases/latest` (reading its redirect
`Location` without downloading HTML). `releases/latest` skips drafts and pre-releases, so a
pre-release never reaches a stable user. If the latest release version matches or is older than
the installed copy, the app is already on the latest release and does not request
`latest.json`. When a newer release exists (or the tag is not semver), Syncraft fetches
`https://github.com/siddharthsaini/syncraft/releases/latest/download/latest.json` (and `.sig`).
The signature is checked **before** the JSON is parsed, and the version, timestamps, asset
hash and size are checked before anything is extracted or swapped.

Trust comes from two ed25519 public keys compiled into the binary (primary + backup). A
signature from either key is accepted. The private keys exist only as the GitHub Actions
secrets `SYNCRAFT_UPDATE_SIGNING_KEY` and `SYNCRAFT_UPDATE_SIGNING_KEY_BACKUP` (the backup is
used when the primary is unavailable; the client does not care which one signed).

## What an update may and may not do

| Situation | Behaviour |
|---|---|
| Newer version, `mandatory: false`, installed ≥ `min_supported_version` | **Optional**: a dismissible banner. Update now / Later / Skip this version. |
| `mandatory: true` **or** installed < `min_supported_version` | **Forced**: a modal blocks the UI. Only Update now and Quit. |
| Newer version, no entry for this platform | Informational only: "Open release page". **Never forced.** |
| Install kind is Portable / mac app / AppImage (and writable) | In-app download, verify, swap, relaunch. |
| Install kind is package-managed / read-only / unsupported | Informational only: "Open release page" (the hook for future MSI/deb). |
| Hosted world running | The update is downloaded and staged while hosting continues. The graceful stop (the normal quit pipeline) runs only after the user confirms. |
| `skip_update_version` was called for an optional update | That version is ignored until a newer one appears. Never affects a forced update. |

### Verified on the client

- The signature is verified against `latest.json` bytes before `serde_json` sees them.
- `schema` must be 1.
- `version` must parse as semver and be greater than the installed version.
- `published_at` must not be older than the last accepted manifest (replay protection).
- `min_supported_version` must parse and be ≤ `version` (a manifest that says otherwise is
  malformed).
- The asset URL must be HTTPS and one of `github.com`, `objects.githubusercontent.com`,
  `release-assets.githubusercontent.com`; redirects are capped at 5 and every hop is re-checked.
- The downloaded bytes must match the manifest's `sha256` (verified before the file is moved
  into place) and its `size` when present; the declared and streamed sizes are capped.
- The archive is extracted with the Java-runtime extractor (`jre.rs`), which refuses absolute
  paths, `..` escapes, writes through symlinks and symlinks that leave the destination.

## Every way this can fail (and what handles it)

This table was written **before** the implementation, as required by `AGENTS.md`.

| Failure | Detection / handling |
|---|---|
| Bad signature (tampered manifest, wrong key) | `verify::verify_manifest` rejects before parsing; state `Failed`, install untouched. |
| Replayed older manifest | `published_at` earlier than `update/state.json`'s last accepted value is rejected. |
| Downgrade (signed but older version) | `version <= installed` is rejected; no banner, no forced state. |
| Missing `.sig`, truncated `.sig`, hex/base64 garbage | Treated as a bad signature, not as "no update". |
| Hash mismatch on the asset | `Checksum::Sha256` fails inside `HttpClient::download` before the file is moved; state returns to `Available` with an error. |
| Truncated download | Response ends early → SHA-256 mismatch; size check also runs before staging. |
| Oversize download | Declared size is capped before the request; streamed bytes and file size are checked against the declared size and the cap. |
| Non-HTTPS manifest or asset URL | `HttpClient::for_updates` is HTTPS-only, and URLs are validated before use. |
| Hostile redirect (to an attacker host) | Custom redirect policy allows only the three GitHub hosts and at most 5 hops; the request fails. |
| Zip-slip / `..` archive entry | Reuses `jre::extract_tar_gz`/`extract_zip`, which refuse escaping entries. |
| Symlink escape in the archive | The extractor refuses links that leave the destination and writes through links. |
| Wrong entry inside the archive (no `syncraft-app`/`.app`) | Staging fails before anything is swapped. |
| Read-only install dir | Install detection reports `ReadOnly`; download/apply return an actionable error instead of half-writing. |
| Crash between "old renamed" and "new in place" | A journal (`update/swap.json`) is written before the swap; `update::recover_interrupted_swap` restores `.old` at the next startup. |
| Crash after swap, before relaunch | The new binary is in place and starts normally; `.old` remains until the next successful `Core::load`. |
| Relaunch races the dying process | The child gets `SYNCRAFT_UPDATE_WAIT_PID`; `main` waits up to ~30 s for that PID before `Core::load` (not for headless `--scene`). |
| New process starts against a half-written data dir | The wait happens before `Core::load`, which loads config and re-saves `index.json`; nothing else touches the data dir before it. |
| Forced flag ignored | `UpdateView.forced` drives the modal globally (including the Login screen and the tray); the quitting path is only offered after confirm. |
| Optional treated as forced | `forced` is computed once from `mandatory`/`min_supported_version`; optional updates never open the modal. |
| Missing platform entry treated as forced | Explicitly excluded: missing asset ⇒ informational, `forced = false`. |
| Hosted world killed by a forced update | The apply path calls the normal `shutdown()` only after the user confirms, and `apply_staged_update` refuses while `hosted_worlds()` is non-empty. |
| Server will not stop | `shutdown()` times out in the quit pipeline; the app stays running with the error rather than launching a second copy beside an orphaned Java server. |
| Relaunch target missing after swap | Relauncher failure rolls the swap back and returns the error; the current process keeps running. |
| Tag ≠ Cargo version | Release workflow validation fails before building, so installs never see the same version forever. |
| Same version re-released or missing `latest.json` on current release | Client cross-checks `releases/latest` tag against installed version first (`latest <= installed` ⇒ up to date without fetching `latest.json`); `accept` also rejects `version <= installed`; the release workflow refuses tag ≠ workspace version. |
| Prerelease leaking to stable | `releases/latest` skips prereleases and drafts; `channel` must be `stable` for any action. |
| Offline check | Fails open: no banner, state `Failed`, last good manifest retained. A cached below-minimum state keeps the forced modal (Retry / Open release page / Quit). |
| Auto-check disabled | `DeviceConfig.auto_update_check` is read on every 6 h tick (default true). |
| Manifest clock skew | `published_at` only guards replay; a future timestamp is accepted (an attacker cannot sign one). |

## Install kinds

| Kind | Self-updatable | How it is detected |
|---|---|---|
| `Portable` | yes | The executable's folder is writable and not a system location. |
| `MacApp` | yes | `current_exe()` is `Syncraft.app/Contents/MacOS/Syncraft` with bundle id `app.syncraft.desktop`. |
| `AppImage` | yes | `$APPIMAGE` is set; the AppImage file is the swap target. |
| `PackageManaged` | no | `/usr/`, `/opt/`, `/snap`, `/nix/store`, `$SNAP`, Flatpak. |
| `ReadOnly` | no | The executable's folder is not writable. |
| `Unsupported` | no | Anything else, including a macOS bundle with an unknown id or a missing platform asset. |

## Release keys

**One-time setup (repository owner).**

1. Generate two key pairs with the example:

   ```sh
   cargo run -p syncraft-core --example update_keygen
   ```

   It prints, for each of the two keys, the 32-byte public key (hex) and the 32-byte secret
   seed (hex), plus Rust snippets.

2. Put the **secret seeds** in GitHub → Settings → Secrets and variables → Actions:
   - `SYNCRAFT_UPDATE_SIGNING_KEY` — primary seed
   - `SYNCRAFT_UPDATE_SIGNING_KEY_BACKUP` — backup seed
3. Put the **public keys** in `crates/syncraft-core/src/update/verify.rs`
   (`PRODUCTION_PUBLIC_KEYS`). Both keys are compiled in; either signature is accepted.
4. Keep an offline copy of both seeds (password manager / hardware token). Losing them means
   shipping a release signed by a new key that old installs do not trust: the only recovery is
   a manual download.

The repository ships development keys generated when the updater was added; their public
halves are embedded and their secret seeds are **not** in the repository. Replace them for a
fork (see the example output). The client trusts whatever is in `PRODUCTION_PUBLIC_KEYS`, so a
fork's releases must embed that fork's own public keys.

## Shipping a release

1. Bump `version` in the root `Cargo.toml` (`[workspace.package]`). The release workflow
   refuses a tag that does not equal this version.
2. Run **Actions → Release → Run workflow**:
   - `version`: the tag, e.g. `v1.2.0` (must equal `v` + workspace version)
   - `prerelease`: usually false
   - `mandatory`: true to force every older install
   - `min_supported_version`: e.g. `1.1.0` to force installs older than that (empty = none)
   - `notes`: short markdown for the update banner (empty = a one-line default)
3. The publish job validates the tag and the inputs, builds `latest.json` from `dist/`,
   signs it, and uploads it with the binaries to the GitHub Release.
4. Verify a release before announcing it:

   ```sh
   curl -fsSL https://github.com/siddharthsaini/syncraft/releases/latest/download/latest.json
   curl -fsSL https://github.com/siddharthsaini/syncraft/releases/latest/download/latest.json.sig
   # optionally compare with the local build:
   cargo run -p syncraft-core --example make_update_manifest -- --help
   ```

### Forced release

Set `mandatory: true` (or raise `min_supported_version` above the oldest supported build).
Forced users see a modal on next check (or at startup if a cached manifest says they are below
the minimum). They cannot dismiss it, but choosing Quit is always allowed. Hosting is stopped
gracefully only after they press **Update now** and confirm.

### Pulling a bad release

1. Delete the GitHub Release (and the tag if it must never be re-used). `releases/latest` then
   points at the previous release, so clients that never saw the bad release see only the previous
   one.
2. Any client that already fetched the deleted release recorded its newer `published_at` for replay
   protection and will reject the older manifest (`Failed`) until a newer release `vX.Y.Z+1` with
   a newer `published_at` is published — ship `vX.Y.Z+1` as soon as possible.
3. If the signing key was compromised: rotate both keys in a release signed by the still-trusted
   backup key (the client accepts either), then rotate the backup in the next release. There is
   no remote key revocation — an installed build trusts the keys it was built with.

## Per-OS apply

| OS | Asset | Swap | Relaunch |
|---|---|---|---|
| Windows | raw `Syncraft.exe` | rename running exe to `Syncraft.exe.old`, move the new exe in | spawn the new exe with `SYNCRAFT_UPDATE_WAIT_PID` |
| macOS | `Syncraft-<v>-macos-<arch>.app.tar.gz` (contains `Syncraft.app`) | extract beside the bundle, rename old to `Syncraft.app.old`, move new in, strip `com.apple.quarantine` | detached `open -n` with the environment (including `SYNCRAFT_UPDATE_WAIT_PID`) |
| Linux | `Syncraft-<v>-linux-x86_64.tar.gz` (contains bare `syncraft-app`) | extract beside `current_exe()` (or beside `$APPIMAGE`), `chmod 0755`, atomic rename | spawn with `SYNCRAFT_UPDATE_WAIT_PID` |

`.old` is deleted only after the next `Core::load` succeeds, so a crash always leaves a
runnable copy.

## Network traffic

The only new requests are:

1. `GET https://github.com/siddharthsaini/syncraft/releases/latest` (redirect `Location` check only; no HTML body)
2. `GET https://github.com/siddharthsaini/syncraft/releases/latest/download/latest.json` (only when a newer release exists)
3. `GET .../latest.json.sig`
4. `GET` the release asset URL (GitHub redirects to
   `objects.githubusercontent.com` / `release-assets.githubusercontent.com`)

They carry no token, no device id and no world data, though like any HTTPS request they reveal the
user's IP address and the `User-Agent: siddharthsaini/syncraft` header to GitHub and its release
CDN. Checks run ~10 s after launch and every 6 h while the app is running, and can be turned off in
Settings → Updates. There is no telemetry and no hosted backend.
