//! End-to-end coverage for the signed self-update pipeline.
//!
//! # Failure modes this test exists to catch (written before the implementation)
//!
//! - a tampered manifest is parsed before its signature is checked, or accepted;
//! - a valid signature over a replayed, older manifest is accepted;
//! - a downgrade (or the same version) is offered as an update;
//! - `mandatory` is ignored, or an optional update is treated as forced;
//! - a release with no asset for this platform is reported as forced;
//! - a skipped optional version is still offered, or skipping disables a forced update;
//! - an asset with the wrong SHA-256, the wrong size or a truncated body is staged;
//! - a hostile redirect host or a plain-HTTP URL is followed;
//! - a tar.gz with a `..` entry escapes the staging folder;
//! - a read-only install directory is half-written;
//! - applying while a world is still hosted swaps the binary;
//! - a crash between "old renamed" and "new in place" leaves no runnable install;
//! - a failed relaunch leaves the new (unstarted) build installed;
//! - the relaunched process is not told which PID to wait for;
//! - a disabled auto-check still makes a request;
//! - concurrent download/apply/skip calls corrupt staging or double-relaunch;
//! - skipping or receiving a beta/downgrade leaves a stale manifest that 304 turns back into Available;
//! - cancelling check/download leaves UpdateState wedged forever;
//! - a chunked/unbounded stream overflows disk past asset.size or MAX_ASSET_BYTES;
//! - a decompression bomb / excess-entry tar.gz fills disk during extraction;
//! - rollback deletes target before restoring .old, bricking the install if .old rename fails;
//! - deleted Linux executables or symlinked macOS .app bundles are misclassified by install detection;
//! - offline cached_forced is lost across Core::load restart;
//! - matching installed and GitHub latest release versions fail with 404 when `latest.json` is absent;
//! - an ahead local build offers a downgrade or hits `latest.json`;
//! - a repository with no published releases fails instead of reporting up to date;
//! - a hostile redirect, login redirect, 200 HTML page, or 404/500 on `releases/latest` claims up to date;
//! - a non-semver release tag skips `latest.json` instead of falling back to the signed manifest;
//! - a stale cached/staged update survives when the installed version already matches `releases/latest`;
//! - skipping a newer release falsely reports "already on the latest release" on recheck or restart;
//! - skipping a release without a platform asset resurfaces as Available on recheck or leaves `install_kind` as `Unsupported`;
//! - `UpdateView.skipped` stays populated after a newer or forced manifest arrives;
//! - an oversize HTTP error body on `releases/latest` (e.g. a large HTML 404/403) masks the status code or allocates unboundedly;
//! - `+build` metadata skews `min_supported_version` SemVer precedence checks.
//!
//! The tests drive the real `Core` facade against a wiremock manifest/asset server, a fake
//! installation in a temp directory and a recording `Relauncher`; no real network is used.
//! Every case writes `target/test-artifacts/self-update-<case>.json` with the inputs, the
//! decisions, and the install hashes before and after.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use ed25519_dalek::{Signer, SigningKey};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use syncraft_core::github::auth::NoopTokenStore;
use syncraft_core::http::HttpClient;
use syncraft_core::update::manifest::PlatformAsset;
use syncraft_core::update::verify::{
    PRODUCTION_PUBLIC_KEYS, encode_signature, parse_public_keys, public_key_hex, verify_manifest,
};
use syncraft_core::update::{
    InstallKind, InstallTarget, RelaunchPlan, Relauncher, UpdateState, UpdateView, parse_wait_pid,
    wait_for_process_exit,
};
use syncraft_core::{Core, CoreOptions, Error, ErrorKind};
use tempfile::TempDir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[cfg(unix)]
use async_trait::async_trait;
#[cfg(unix)]
use sha1::Sha1;
#[cfg(unix)]
use syncraft_core::config::{DeviceConfig, WorldPrefs};
#[cfg(unix)]
use syncraft_core::github::auth::{GithubUser, TokenStore};
#[cfg(unix)]
use syncraft_core::models::{WorldConfig, WorldIndex, WorldRecord};
#[cfg(unix)]
use syncraft_core::sync::git::{SystemGit, WorldGit};

const CURRENT: &str = "1.0.0";

/// A fixed test signing key. Production keys are embedded in `verify.rs`; this one exists only
/// inside the tests and is passed through `CoreOptions::update_public_keys`.
fn test_signer() -> SigningKey {
    let mut seed = [0u8; 32];
    for (index, byte) in seed.iter_mut().enumerate() {
        *byte = (index as u8).wrapping_mul(7).wrapping_add(3);
    }
    SigningKey::from_bytes(&seed)
}

fn sha256(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn sha256_file(path: &Path) -> String {
    sha256(&std::fs::read(path).unwrap_or_default())
}

// ---------------------------------------------------------------------------------------------
// Host-specific fake installation and release asset
// ---------------------------------------------------------------------------------------------

struct Fixture {
    /// The file whose contents must become the new version.
    exe: PathBuf,
    target: InstallTarget,
    /// Bytes of the "new" executable inside the release asset.
    new_exe: Vec<u8>,
}

#[cfg(target_os = "macos")]
fn install_fixture(root: &Path) -> Fixture {
    let bundle = root.join("app/Syncraft.app");
    let macos = bundle.join("Contents/MacOS");
    std::fs::create_dir_all(&macos).unwrap();
    std::fs::write(
        bundle.join("Contents/Info.plist"),
        "<?xml version=\"1.0\"?><plist><dict>\
         <key>CFBundleIdentifier</key><string>app.syncraft.desktop</string>\
         <key>CFBundleExecutable</key><string>Syncraft</string></dict></plist>",
    )
    .unwrap();
    let exe = macos.join("Syncraft");
    std::fs::write(&exe, b"old-install").unwrap();
    Fixture {
        target: InstallTarget {
            kind: InstallKind::MacApp,
            exe: exe.clone(),
            bundle: Some(bundle),
        },
        exe,
        new_exe: b"new-macos-bundle".to_vec(),
    }
}

#[cfg(target_os = "linux")]
fn install_fixture(root: &Path) -> Fixture {
    let dir = root.join("app");
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("syncraft-app");
    std::fs::write(&exe, b"old-install").unwrap();
    Fixture {
        target: InstallTarget::portable(exe.clone()),
        exe,
        new_exe: b"new-linux-binary".to_vec(),
    }
}

#[cfg(target_os = "windows")]
fn install_fixture(root: &Path) -> Fixture {
    let dir = root.join("app");
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("Syncraft.exe");
    std::fs::write(&exe, b"old-install").unwrap();
    Fixture {
        target: InstallTarget::portable(exe.clone()),
        exe,
        new_exe: b"new-windows-binary".to_vec(),
    }
}

struct Asset {
    bytes: Vec<u8>,
    format: &'static str,
    entry: Option<&'static str>,
}

#[cfg(unix)]
fn tar_entry(
    builder: &mut tar::Builder<flate2::write::GzEncoder<std::fs::File>>,
    name: &str,
    body: &[u8],
    mode: u32,
) {
    let mut header = tar::Header::new_gnu();
    header.set_path(name).unwrap();
    header.set_size(body.len() as u64);
    header.set_mode(mode);
    header.set_cksum();
    builder.append(&header, body).unwrap();
}

#[cfg(target_os = "macos")]
fn release_asset(exe: &[u8]) -> Asset {
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("app.tar.gz");
    let file = std::fs::File::create(&archive).unwrap();
    let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
    let mut builder = tar::Builder::new(encoder);
    tar_entry(
        &mut builder,
        "Syncraft.app/Contents/Info.plist",
        b"<?xml version=\"1.0\"?><plist><dict><key>CFBundleIdentifier</key>\
          <string>app.syncraft.desktop</string><key>CFBundleExecutable</key>\
          <string>Syncraft</string></dict></plist>",
        0o644,
    );
    tar_entry(
        &mut builder,
        "Syncraft.app/Contents/MacOS/Syncraft",
        exe,
        0o755,
    );
    builder.finish().unwrap();
    drop(builder);
    Asset {
        bytes: std::fs::read(&archive).unwrap(),
        format: "app.tar.gz",
        entry: None,
    }
}

#[cfg(target_os = "linux")]
fn release_asset(exe: &[u8]) -> Asset {
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("linux.tar.gz");
    let file = std::fs::File::create(&archive).unwrap();
    let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
    let mut builder = tar::Builder::new(encoder);
    tar_entry(&mut builder, "syncraft-app", exe, 0o755);
    builder.finish().unwrap();
    drop(builder);
    Asset {
        bytes: std::fs::read(&archive).unwrap(),
        format: "tar.gz",
        entry: Some("syncraft-app"),
    }
}

#[cfg(target_os = "windows")]
fn release_asset(exe: &[u8]) -> Asset {
    Asset {
        bytes: exe.to_vec(),
        format: "exe",
        entry: None,
    }
}

// ---------------------------------------------------------------------------------------------
// Signed manifest helpers
// ---------------------------------------------------------------------------------------------

fn manifest(
    version: &str,
    published_at: &str,
    mandatory: bool,
    min_supported: Option<&str>,
    asset: Option<&PlatformAsset>,
) -> syncraft_core::update::Manifest {
    let mut platforms = std::collections::BTreeMap::new();
    if let Some(asset) = asset {
        platforms.insert(
            syncraft_core::update::Manifest::platform_key().to_string(),
            asset.clone(),
        );
    }
    syncraft_core::update::Manifest {
        schema: 1,
        channel: "stable".into(),
        version: version.into(),
        published_at: published_at.into(),
        mandatory,
        min_supported_version: min_supported.map(str::to_string),
        notes: "Test release notes.".into(),
        notes_url: Some("https://github.com/siddharthsaini/syncraft/releases/tag/v1.1.0".into()),
        platforms,
    }
}

async fn serve_signed(server: &MockServer, manifest: &syncraft_core::update::Manifest) {
    let bytes = serde_json::to_vec(manifest).unwrap();
    let signature = test_signer().sign(&bytes);
    Mock::given(method("GET"))
        .and(path("/latest.json"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(bytes))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/latest.json.sig"))
        .respond_with(ResponseTemplate::new(200).set_body_string(encode_signature(&signature)))
        .mount(server)
        .await;
}

async fn serve_asset(server: &MockServer, asset: &Asset) {
    Mock::given(method("GET"))
        .and(path("/asset"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(asset.bytes.clone()))
        .mount(server)
        .await;
}

fn platform_asset(harness: &Harness, asset: &Asset) -> PlatformAsset {
    PlatformAsset {
        url: harness.asset_url(),
        sha256: sha256(&asset.bytes),
        size: asset.bytes.len() as u64,
        format: asset.format.to_string(),
        entry: asset.entry.map(str::to_string),
    }
}

// ---------------------------------------------------------------------------------------------
// Harness
// ---------------------------------------------------------------------------------------------

struct RecordingRelauncher {
    plans: Mutex<Vec<RelaunchPlan>>,
}

impl RecordingRelauncher {
    fn new() -> Self {
        Self {
            plans: Mutex::new(Vec::new()),
        }
    }

    fn plans(&self) -> Vec<RelaunchPlan> {
        self.plans.lock().unwrap().clone()
    }
}

impl Relauncher for RecordingRelauncher {
    fn relaunch(&self, plan: &RelaunchPlan) -> syncraft_core::Result<()> {
        self.plans.lock().unwrap().push(plan.clone());
        Ok(())
    }
}

struct FailingRelauncher;

impl Relauncher for FailingRelauncher {
    fn relaunch(&self, _plan: &RelaunchPlan) -> syncraft_core::Result<()> {
        Err(Error::storage("test relaunch failure"))
    }
}

struct Harness {
    _root: TempDir,
    data_dir: PathBuf,
    fixture: Fixture,
    server: MockServer,
    relauncher: Arc<RecordingRelauncher>,
    manifest_url: String,
    latest_release_url: String,
    base_url: String,
    public_key: String,
}

impl Harness {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let fixture = install_fixture(root.path());
        let data_dir = root.path().join("data");
        let server = MockServer::start().await;
        let port = server.uri().rsplit(':').next().unwrap().to_string();
        // The manifest host is `localhost` (allowed by the test transport) while the redirect
        // test points at `127.0.0.1`, a different host on the same server.
        let manifest_url = format!("http://localhost:{port}/latest.json");
        let latest_release_url = format!("http://localhost:{port}/releases/latest");
        let base_url = format!("http://localhost:{port}");
        let public_key = public_key_hex(&test_signer());
        Self {
            _root: root,
            data_dir,
            fixture,
            server,
            relauncher: Arc::new(RecordingRelauncher::new()),
            manifest_url,
            latest_release_url,
            base_url,
            public_key,
        }
    }

    fn options(&self) -> CoreOptions {
        CoreOptions {
            data_dir: Some(self.data_dir.clone()),
            token_store: Some(Arc::new(NoopTokenStore)),
            invite_token_store: Some(Arc::new(NoopTokenStore)),
            allow_browser_open: false,
            update_manifest_url: Some(self.manifest_url.clone()),
            update_public_keys: Some(vec![self.public_key.clone()]),
            update_current_version: Some(CURRENT.to_string()),
            update_install: Some(self.fixture.target.clone()),
            relauncher: Some(self.relauncher.clone() as Arc<dyn Relauncher>),
            skip_update_checks: false,
            ..CoreOptions::default()
        }
    }

    fn options_with_latest_release(&self, current_version: &str) -> CoreOptions {
        CoreOptions {
            update_latest_release_url: Some(self.latest_release_url.clone()),
            update_current_version: Some(current_version.to_string()),
            ..self.options()
        }
    }

    async fn core(&self) -> Core {
        Core::load(self.options()).await.unwrap()
    }

    async fn core_with_latest_release(&self, current_version: &str) -> Core {
        Core::load(self.options_with_latest_release(current_version))
            .await
            .unwrap()
    }

    fn asset_url(&self) -> String {
        format!("{}/asset", self.base_url)
    }

    fn installed(&self) -> Vec<u8> {
        std::fs::read(&self.fixture.exe).unwrap()
    }

    fn old_copy(&self) -> PathBuf {
        self.fixture.target.old_path()
    }

    fn read_old(&self) -> Vec<u8> {
        #[cfg(target_os = "macos")]
        {
            std::fs::read(self.old_copy().join("Contents/MacOS/Syncraft")).unwrap()
        }
        #[cfg(not(target_os = "macos"))]
        {
            std::fs::read(self.old_copy()).unwrap()
        }
    }
}

async fn asset_for(harness: &Harness) -> Asset {
    let asset = release_asset(&harness.fixture.new_exe);
    serve_asset(&harness.server, &asset).await;
    asset
}

fn write_artifact(case: &str, value: Value) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-artifacts");
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let _ = std::fs::write(
        dir.join(format!("self-update-{case}.json")),
        serde_json::to_vec_pretty(&value).unwrap_or_default(),
    );
}

fn view_artifact(view: &UpdateView) -> Value {
    json!({
        "state": format!("{:?}", view.state),
        "current": view.current,
        "available": view.available,
        "skipped": view.skipped,
        "forced": view.forced,
        "install_kind": format!("{:?}", view.install_kind),
        "can_self_update": view.can_self_update(),
        "error": view.error,
    })
}

// ---------------------------------------------------------------------------------------------
// Cases
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn optional_update_is_staged_swapped_and_relaunched_waiting_for_us() {
    let harness = Harness::new().await;
    let asset = asset_for(&harness).await;
    let platform = platform_asset(&harness, &asset);
    serve_signed(
        &harness.server,
        &manifest(
            "1.1.0",
            "2026-01-01T00:00:00Z",
            false,
            Some("0.9.0"),
            Some(&platform),
        ),
    )
    .await;
    let before = sha256_file(&harness.fixture.exe);
    let core = harness.core().await;

    let checked = core.check_for_update().await.unwrap();
    assert_eq!(checked.state, UpdateState::Available);
    assert_eq!(checked.available.as_deref(), Some("1.1.0"));
    assert!(!checked.forced, "mandatory=false and current >= min");
    assert!(checked.can_self_update());

    let staged = core.download_update().await.unwrap();
    assert_eq!(staged.state, UpdateState::Staged);

    core.apply_staged_update().await.unwrap();
    let after = sha256_file(&harness.fixture.exe);
    assert_eq!(harness.installed(), harness.fixture.new_exe);
    assert_eq!(harness.read_old(), b"old-install");
    assert!(
        harness.old_copy().exists(),
        "the old copy is kept until the new start"
    );

    let plans = harness.relauncher.plans();
    assert_eq!(plans.len(), 1);
    assert_eq!(plans[0].exe, harness.fixture.exe);
    assert_eq!(plans[0].wait_pid, std::process::id());
    #[cfg(target_os = "macos")]
    assert!(plans[0].bundle.is_some());

    // A second Core over the same install simulates the relaunched process finishing startup:
    // only then may the previous copy be deleted.
    let _relaunched = harness.core().await;
    assert!(
        !harness.old_copy().exists(),
        ".old is deleted after a successful start"
    );

    write_artifact(
        "optional",
        json!({
            "case": "optional",
            "manifest": {"version": "1.1.0", "mandatory": false, "min_supported_version": "0.9.0"},
            "decision": "optional, self-updatable",
            "view": view_artifact(&checked),
            "install": {"kind": format!("{:?}", harness.fixture.target.kind)},
            "hashes": {"before": before, "after": after, "asset": platform.sha256},
            "relaunch": {
                "wait_pid_matches_test_process": plans[0].wait_pid == std::process::id(),
                "exe": plans[0].exe.display().to_string(),
            },
        }),
    );
}

#[tokio::test]
async fn optional_can_be_skipped_and_a_newer_version_is_offered_again() {
    let harness = Harness::new().await;
    let asset = asset_for(&harness).await;
    let platform = platform_asset(&harness, &asset);
    serve_signed(
        &harness.server,
        &manifest(
            "1.1.0",
            "2026-01-01T00:00:00Z",
            false,
            None,
            Some(&platform),
        ),
    )
    .await;
    let core = harness.core().await;
    core.check_for_update().await.unwrap();
    core.skip_update_version("1.1.0").await.unwrap();
    let skipped = core.update_state().await;
    assert_eq!(skipped.state, UpdateState::Idle);
    assert!(!skipped.forced);

    // The same version is filtered; a newer one is not.
    core.check_for_update().await.unwrap();
    assert_eq!(core.update_state().await.state, UpdateState::Idle);
    harness.server.reset().await;
    serve_signed(
        &harness.server,
        &manifest(
            "1.2.0",
            "2026-02-01T00:00:00Z",
            false,
            None,
            Some(&platform),
        ),
    )
    .await;
    let newer = core.check_for_update().await.unwrap();
    assert_eq!(newer.available.as_deref(), Some("1.2.0"));

    write_artifact(
        "skip",
        json!({
            "case": "skip",
            "skipped": "1.1.0",
            "after_skip": view_artifact(&skipped),
            "newer": view_artifact(&newer),
        }),
    );
}

#[tokio::test]
async fn skipping_a_staged_update_discards_it_and_the_next_release_is_staged_fresh() {
    let harness = Harness::new().await;
    let first = asset_for(&harness).await;
    let first_platform = platform_asset(&harness, &first);
    serve_signed(
        &harness.server,
        &manifest(
            "1.1.0",
            "2026-01-01T00:00:00Z",
            false,
            None,
            Some(&first_platform),
        ),
    )
    .await;
    let core = harness.core().await;
    core.check_for_update().await.unwrap();
    assert_eq!(
        core.download_update().await.unwrap().state,
        UpdateState::Staged
    );

    // "Skip this version" after staging must discard the payload, not leave it to be applied
    // under the next version's name.
    core.skip_update_version("1.1.0").await.unwrap();
    assert_eq!(core.update_state().await.state, UpdateState::Idle);
    let stage_parent = harness
        .fixture
        .target
        .replace_path()
        .parent()
        .unwrap()
        .to_path_buf();
    let leftovers: Vec<String> = std::fs::read_dir(&stage_parent)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .filter(|name| name.starts_with(".syncraft-update-"))
        .collect();
    assert!(
        leftovers.is_empty(),
        "staged folders left behind: {leftovers:?}"
    );

    harness.server.reset().await;
    let newer = release_asset(b"newer-content");
    serve_asset(&harness.server, &newer).await;
    let newer_platform = platform_asset(&harness, &newer);
    serve_signed(
        &harness.server,
        &manifest(
            "1.2.0",
            "2026-02-01T00:00:00Z",
            false,
            None,
            Some(&newer_platform),
        ),
    )
    .await;
    let view = core.check_for_update().await.unwrap();
    assert_eq!(view.available.as_deref(), Some("1.2.0"));
    core.download_update().await.unwrap();
    core.apply_staged_update().await.unwrap();
    assert_eq!(harness.installed(), b"newer-content");

    write_artifact(
        "skip-staged",
        json!({
            "case": "skip-staged",
            "skipped": "1.1.0",
            "installed_after": "1.2.0",
            "staged_folders_left": leftovers,
        }),
    );
}

#[tokio::test]
async fn mandatory_and_below_minimum_are_forced() {
    let harness = Harness::new().await;
    let asset = asset_for(&harness).await;
    let platform = platform_asset(&harness, &asset);
    let core = harness.core().await;

    serve_signed(
        &harness.server,
        &manifest("1.1.0", "2026-01-01T00:00:00Z", true, None, Some(&platform)),
    )
    .await;
    let mandatory = core.check_for_update().await.unwrap();
    assert!(mandatory.forced, "mandatory=true must force");
    assert!(mandatory.blocks_ui());

    harness.server.reset().await;
    serve_signed(
        &harness.server,
        &manifest(
            "1.2.0",
            "2026-02-01T00:00:00Z",
            false,
            Some("1.1.0"),
            Some(&platform),
        ),
    )
    .await;
    let below_minimum = core.check_for_update().await.unwrap();
    assert!(
        below_minimum.forced,
        "installed 1.0.0 < min_supported_version 1.1.0 must force"
    );

    write_artifact(
        "forced",
        json!({
            "case": "forced",
            "mandatory": view_artifact(&mandatory),
            "below_minimum": view_artifact(&below_minimum),
            "installed": CURRENT,
        }),
    );
}

#[tokio::test]
async fn a_tampered_manifest_is_never_parsed_or_offered() {
    let harness = Harness::new().await;
    let asset = asset_for(&harness).await;
    let platform = platform_asset(&harness, &asset);
    let good = manifest("1.1.0", "2026-01-01T00:00:00Z", true, None, Some(&platform));
    let bytes = serde_json::to_vec(&good).unwrap();
    // Signature over *different* bytes: the classic swap.
    let signature = test_signer().sign(b"not the manifest");
    Mock::given(method("GET"))
        .and(path("/latest.json"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(bytes))
        .mount(&harness.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/latest.json.sig"))
        .respond_with(ResponseTemplate::new(200).set_body_string(encode_signature(&signature)))
        .mount(&harness.server)
        .await;

    let core = harness.core().await;
    let result = core.check_for_update().await;
    assert!(result.is_err(), "a bad signature must fail the check");
    let view = core.update_state().await;
    assert_eq!(view.state, UpdateState::Failed);
    assert!(
        view.available.is_none(),
        "nothing is offered from an unverified manifest"
    );
    assert!(!view.forced);
    assert_eq!(harness.installed(), b"old-install");

    write_artifact(
        "bad-signature",
        json!({
            "case": "bad-signature",
            "decision": "rejected before parsing",
            "view": view_artifact(&view),
            "error": result.err().map(|error| error.message),
        }),
    );
}

#[tokio::test]
async fn a_downgrade_is_not_an_update() {
    let harness = Harness::new().await;
    let asset = asset_for(&harness).await;
    let platform = platform_asset(&harness, &asset);
    serve_signed(
        &harness.server,
        &manifest("0.9.0", "2026-01-01T00:00:00Z", true, None, Some(&platform)),
    )
    .await;
    let core = harness.core().await;
    let view = core.check_for_update().await.unwrap();
    assert_eq!(view.state, UpdateState::Idle);
    assert!(view.available.is_none());
    assert!(!view.forced, "a downgrade must never be forced");

    write_artifact(
        "downgrade",
        json!({"case": "downgrade", "offered": "0.9.0", "view": view_artifact(&view)}),
    );
}

#[tokio::test]
async fn a_replayed_older_manifest_is_rejected() {
    let harness = Harness::new().await;
    let asset = asset_for(&harness).await;
    let platform = platform_asset(&harness, &asset);
    let core = harness.core().await;

    serve_signed(
        &harness.server,
        &manifest(
            "1.1.0",
            "2026-02-01T00:00:00Z",
            false,
            None,
            Some(&platform),
        ),
    )
    .await;
    assert_eq!(
        core.check_for_update().await.unwrap().available.as_deref(),
        Some("1.1.0")
    );

    // Signed by the real key, but older than what was already accepted.
    harness.server.reset().await;
    serve_signed(
        &harness.server,
        &manifest(
            "1.3.0",
            "2026-01-01T00:00:00Z",
            false,
            None,
            Some(&platform),
        ),
    )
    .await;
    let result = core.check_for_update().await;
    assert!(result.is_err(), "an older published_at is a replay");
    let view = core.update_state().await;
    assert_eq!(view.state, UpdateState::Failed);
    assert_eq!(
        view.available.as_deref(),
        Some("1.1.0"),
        "the last good manifest is kept for replay protection"
    );
    let state: Value =
        serde_json::from_slice(&std::fs::read(harness.data_dir.join("update/state.json")).unwrap())
            .unwrap();
    assert_eq!(state["last_manifest_published_at"], "2026-02-01T00:00:00Z");

    write_artifact(
        "replay",
        json!({
            "case": "replay",
            "accepted": "1.1.0 @ 2026-02-01",
            "replayed": "1.3.0 @ 2026-01-01",
            "view": view_artifact(&view),
            "persisted": state,
        }),
    );
}

#[tokio::test]
async fn a_missing_platform_entry_is_informational_and_never_forced() {
    let harness = Harness::new().await;
    // A signed manifest for a newer version with `mandatory: true` but no asset for this build.
    serve_signed(
        &harness.server,
        &manifest("1.1.0", "2026-01-01T00:00:00Z", true, Some("1.1.0"), None),
    )
    .await;
    let core = harness.core().await;
    let view = core.check_for_update().await.unwrap();
    assert_eq!(view.state, UpdateState::Available);
    assert_eq!(view.available.as_deref(), Some("1.1.0"));
    assert!(!view.forced, "no platform asset must never be forced");
    assert_eq!(view.install_kind, InstallKind::Unsupported);
    assert!(!view.can_self_update());
    assert!(core.download_update().await.is_err());

    write_artifact(
        "missing-platform",
        json!({"case": "missing-platform", "view": view_artifact(&view)}),
    );
}

#[tokio::test]
async fn a_tampered_or_truncated_asset_is_not_staged() {
    let harness = Harness::new().await;
    let asset = asset_for(&harness).await;
    let mut platform = platform_asset(&harness, &asset);
    let before = sha256_file(&harness.fixture.exe);
    let core = harness.core().await;

    // Wrong hash: the signed manifest lies about the bytes served.
    platform.sha256 = sha256(b"something else");
    serve_signed(
        &harness.server,
        &manifest(
            "1.1.0",
            "2026-01-01T00:00:00Z",
            false,
            None,
            Some(&platform),
        ),
    )
    .await;
    core.check_for_update().await.unwrap();
    let error = core.download_update().await.unwrap_err();
    assert_eq!(
        harness.installed(),
        b"old-install",
        "the install is untouched"
    );
    assert_eq!(core.update_state().await.state, UpdateState::Available);

    // Correct hash, but the declared size is wrong: rejected after verification.
    harness.server.reset().await;
    let mut wrong_size = platform_asset(&harness, &asset);
    serve_asset(&harness.server, &asset).await;
    wrong_size.size += 17;
    serve_signed(
        &harness.server,
        &manifest(
            "1.2.0",
            "2026-02-01T00:00:00Z",
            false,
            None,
            Some(&wrong_size),
        ),
    )
    .await;
    core.check_for_update().await.unwrap();
    assert!(core.download_update().await.is_err());
    assert_eq!(harness.installed(), b"old-install");

    write_artifact(
        "bad-asset",
        json!({
            "case": "bad-asset",
            "decisions": ["hash mismatch", "size mismatch"],
            "error": error.message,
            "hashes": {"before": before, "after": sha256_file(&harness.fixture.exe)},
            "final_view": view_artifact(&core.update_state().await),
        }),
    );
}

#[tokio::test]
async fn a_hostile_redirect_is_rejected() {
    let harness = Harness::new().await;
    let asset = asset_for(&harness).await;
    let platform = platform_asset(&harness, &asset);
    let evil_url = format!("{}/evil.json", harness.server.uri());
    Mock::given(method("GET"))
        .and(path("/latest.json"))
        .respond_with(ResponseTemplate::new(302).insert_header("Location", evil_url))
        .mount(&harness.server)
        .await;
    let core = harness.core().await;
    let result = core.check_for_update().await;
    let error = result.unwrap_err();
    let message = error.message.to_lowercase();
    assert!(
        message.contains("redirect") || message.contains("forbidden") || message.contains("host"),
        "unexpected redirect error: {message}"
    );
    assert!(core.update_state().await.available.is_none());
    let _ = platform;
    write_artifact(
        "hostile-redirect",
        json!({"case": "hostile-redirect", "error": error.message}),
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_tar_slip_archive_is_rejected_before_anything_is_swapped() {
    use std::io::Write as _;
    let harness = Harness::new().await;
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("evil.tar.gz");
    let file = std::fs::File::create(&archive).unwrap();
    let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
    let mut builder = tar::Builder::new(encoder);
    // A symlink whose target escapes the staging folder. (tar-rs refuses to encode a literal
    // `..` path, so the hostile entry is a link with an escaping target, which the shared
    // extractor must reject just as firmly.)
    let mut header = tar::Header::new_gnu();
    header.set_path("escape-link").unwrap();
    header.set_entry_type(tar::EntryType::Symlink);
    header.set_link_name("../escaped").unwrap();
    header.set_size(0);
    header.set_mode(0o777);
    header.set_cksum();
    builder.append(&header, &[][..]).unwrap();
    tar_entry(&mut builder, "syncraft-app", b"new", 0o755);
    builder.finish().unwrap();
    builder.into_inner().unwrap().flush().unwrap();
    let bytes = std::fs::read(&archive).unwrap();

    let mut platform = platform_asset(&harness, &release_asset(b"unused"));
    platform.sha256 = sha256(&bytes);
    platform.size = bytes.len() as u64;
    platform.format = if cfg!(target_os = "macos") {
        "app.tar.gz".to_string()
    } else {
        "tar.gz".to_string()
    };
    platform.entry = if cfg!(target_os = "macos") {
        None
    } else {
        Some("syncraft-app".into())
    };
    Mock::given(method("GET"))
        .and(path("/asset"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(bytes))
        .mount(&harness.server)
        .await;
    serve_signed(
        &harness.server,
        &manifest(
            "1.1.0",
            "2026-01-01T00:00:00Z",
            false,
            None,
            Some(&platform),
        ),
    )
    .await;

    let core = harness.core().await;
    core.check_for_update().await.unwrap();
    let error = core.download_update().await.unwrap_err();
    assert_eq!(harness.installed(), b"old-install");
    assert!(!harness.old_copy().exists());
    write_artifact(
        "tar-slip",
        json!({"case": "tar-slip", "error": error.message, "install_untouched": true}),
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_read_only_install_folder_is_refused() {
    use std::os::unix::fs::PermissionsExt;
    let harness = Harness::new().await;
    let asset = asset_for(&harness).await;
    let platform = platform_asset(&harness, &asset);
    serve_signed(
        &harness.server,
        &manifest(
            "1.1.0",
            "2026-01-01T00:00:00Z",
            false,
            None,
            Some(&platform),
        ),
    )
    .await;
    let core = harness.core().await;
    core.check_for_update().await.unwrap();

    let parent = harness
        .fixture
        .target
        .replace_path()
        .parent()
        .unwrap()
        .to_path_buf();
    let mut permissions = std::fs::metadata(&parent).unwrap().permissions();
    permissions.set_mode(0o555);
    std::fs::set_permissions(&parent, permissions).unwrap();
    let result = core.download_update().await;
    // Restore before assertions so the temp dir can be cleaned up.
    let mut permissions = std::fs::metadata(&parent).unwrap().permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(&parent, permissions).unwrap();

    assert!(
        result.is_err(),
        "a read-only install folder cannot be staged into"
    );
    assert_eq!(harness.installed(), b"old-install");
    write_artifact(
        "read-only",
        json!({"case": "read-only", "error": result.err().map(|error| error.message)}),
    );
}

#[cfg(unix)]
struct SeededTokenStore {
    payload: String,
    user: GithubUser,
}

#[cfg(unix)]
#[async_trait]
impl TokenStore for SeededTokenStore {
    async fn load(&self) -> syncraft_core::Result<Option<(String, GithubUser)>> {
        Ok(Some((self.payload.clone(), self.user.clone())))
    }

    async fn save(&self, _payload: &str) -> syncraft_core::Result<bool> {
        Ok(false)
    }

    async fn clear(&self) -> syncraft_core::Result<()> {
        Ok(())
    }
}

#[cfg(unix)]
fn git_run(cwd: &Path, args: &[&str]) {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("git should run for self_update hosted test");
    assert!(
        output.status.success(),
        "git {args:?} failed in {}:\n{}",
        cwd.display(),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[tokio::test]
async fn applying_is_refused_while_a_world_is_hosted() {
    #[cfg(not(unix))]
    {
        let hosted = vec!["syncraft-friends".to_string()];
        let error = syncraft_core::update::refuse_if_hosted(&hosted).unwrap_err();
        assert!(error.message.contains("still hosting"));
        assert!(syncraft_core::update::refuse_if_hosted(&[]).is_ok());
        write_artifact(
            "refuse-hosted",
            json!({
                "case": "refuse-hosted",
                "hosted": hosted,
                "refused": true,
                "error": error.message,
            }),
        );
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let harness = Harness::new().await;
        let asset = asset_for(&harness).await;
        let platform = platform_asset(&harness, &asset);
        serve_signed(
            &harness.server,
            &manifest(
                "1.1.0",
                "2026-01-01T00:00:00Z",
                false,
                None,
                Some(&platform),
            ),
        )
        .await;

        let root = harness._root.path();
        let remote = root.join("remote.git");
        git_run(
            root,
            &[
                "init",
                "--bare",
                "--initial-branch=main",
                remote.to_str().unwrap(),
            ],
        );
        let seed = root.join("seed");
        git_run(
            root,
            &["init", "--initial-branch=main", seed.to_str().unwrap()],
        );
        git_run(&seed, &["config", "user.name", "Test"]);
        git_run(&seed, &["config", "user.email", "test@example.com"]);
        std::fs::write(
            seed.join("syncraft.toml"),
            WorldConfig::new_owned("Friends", "1.21.4", "alice")
                .to_toml()
                .unwrap(),
        )
        .unwrap();
        std::fs::write(seed.join("server.properties"), "motd=hosted-test\n").unwrap();
        git_run(&seed, &["add", "-A"]);
        git_run(&seed, &["commit", "-m", "seed"]);
        git_run(
            &seed,
            &["remote", "add", "origin", remote.to_str().unwrap()],
        );
        git_run(&seed, &["push", "-u", "origin", "main"]);

        let world_dir = harness.data_dir.join("worlds/syncraft-friends");
        WorldGit::clone(
            Arc::new(SystemGit),
            remote.to_str().unwrap(),
            &world_dir,
            None,
        )
        .await
        .unwrap();

        let paths = syncraft_core::paths::DataPaths::at(&harness.data_dir);
        paths.ensure().unwrap();
        let mut index = WorldIndex::default();
        index.worlds.push(WorldRecord {
            repo_name: "syncraft-friends".into(),
            repo_full_name: "alice/syncraft-friends".into(),
            owner: "alice".into(),
            name: "Friends".into(),
            minecraft_version: "1.21.4".into(),
            added_at: chrono::Utc::now(),
        });
        index.save(&paths.index_file()).unwrap();

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let mut cfg = DeviceConfig::default();
        cfg.worlds.insert(
            "syncraft-friends".into(),
            WorldPrefs {
                server_port: port,
                ..WorldPrefs::default()
            },
        );
        cfg.save(&paths).unwrap();

        // Pre-seed cached jar and fake Java runtime so start_hosting runs offline.
        let fake_jar = b"fake-server-jar";
        std::fs::write(paths.jar("1.21.4"), fake_jar).unwrap();
        let jar_sha1 = hex::encode(Sha1::digest(fake_jar));
        let jre_root = paths.jre(21);
        std::fs::create_dir_all(jre_root.join("bin")).unwrap();
        let fake_java = jre_root.join("bin/java");
        std::fs::write(
            &fake_java,
            "#!/bin/sh\necho 'Done (0.1s)! For help, type help'\nwhile IFS= read -r line; do\n  if [ \"$line\" = stop ]; then exit 0; fi\ndone\n",
        )
        .unwrap();
        let mut perms = std::fs::metadata(&fake_java).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&fake_java, perms).unwrap();
        std::fs::write(
            jre_root.join("syncraft-jre.json"),
            r#"{"major":21,"java_relative":"bin/java","version_line":"openjdk version \"21\"","archive":"fake.tar.gz"}"#,
        )
        .unwrap();

        let mojang_manifest_url = format!("{}/mojang-manifest.json", harness.base_url);
        let mojang_version_url = format!("{}/mojang-1.21.4.json", harness.base_url);
        Mock::given(method("GET"))
            .and(path("/mojang-manifest.json"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "latest": {"release": "1.21.4", "snapshot": "1.21.4"},
                "versions": [{
                    "id": "1.21.4",
                    "type": "release",
                    "url": mojang_version_url,
                }]
            })))
            .mount(&harness.server)
            .await;
        Mock::given(method("GET"))
            .and(path("/mojang-1.21.4.json"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "1.21.4",
                "javaVersion": {"majorVersion": 21, "component": "java-runtime-delta"},
                "downloads": {
                    "server": {
                        "sha1": jar_sha1,
                        "size": fake_jar.len(),
                        "url": format!("{}/server.jar", harness.base_url),
                    }
                }
            })))
            .mount(&harness.server)
            .await;
        Mock::given(method("GET"))
            .and(path("/user"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({"login": "alice", "id": 1})),
            )
            .mount(&harness.server)
            .await;
        Mock::given(method("GET"))
            .and(path("/repos/alice/syncraft-friends"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": 1,
                "name": "syncraft-friends",
                "full_name": "alice/syncraft-friends",
                "private": true,
                "default_branch": "main",
                "owner": {"login": "alice", "id": 1},
                "permissions": {"pull": true, "push": true, "admin": true}
            })))
            .mount(&harness.server)
            .await;

        let user = GithubUser {
            login: "alice".into(),
            id: 1,
            name: None,
            avatar_url: None,
            html_url: None,
        };
        let payload = json!({
            "token": {
                "access_token": "test-token",
                "refresh_token": null,
                "expires_at": null,
                "token_type": "bearer"
            },
            "user": user
        })
        .to_string();

        let mut options = harness.options();
        options.api_base = Some(harness.server.uri());
        options.mojang_manifest_url = Some(mojang_manifest_url);
        options.token_store = Some(Arc::new(SeededTokenStore { payload, user }));
        let core = Core::load(options).await.unwrap();

        core.start_hosting("syncraft-friends").await.unwrap();
        core.check_for_update().await.unwrap();
        assert_eq!(
            core.download_update().await.unwrap().state,
            UpdateState::Staged
        );

        let error = core.apply_staged_update().await.unwrap_err();
        assert!(error.message.contains("still hosting"), "{error:?}");
        assert_eq!(harness.installed(), b"old-install");
        assert!(harness.relauncher.plans().is_empty());

        core.shutdown().await;
        core.apply_staged_update().await.unwrap();
        assert_eq!(harness.installed(), harness.fixture.new_exe);
        assert_eq!(harness.relauncher.plans().len(), 1);

        write_artifact(
            "refuse-hosted",
            json!({
                "case": "refuse-hosted",
                "hosted": ["syncraft-friends"],
                "refused": true,
                "error": error.message,
                "applied_after_shutdown": true,
            }),
        );
    }
}

#[tokio::test]
async fn a_failed_relaunch_rolls_the_swap_back() {
    let harness = Harness::new().await;
    let asset = asset_for(&harness).await;
    let platform = platform_asset(&harness, &asset);
    serve_signed(
        &harness.server,
        &manifest(
            "1.1.0",
            "2026-01-01T00:00:00Z",
            false,
            None,
            Some(&platform),
        ),
    )
    .await;
    let mut options = harness.options();
    options.relauncher = Some(Arc::new(FailingRelauncher));
    let core = Core::load(options).await.unwrap();
    core.check_for_update().await.unwrap();
    core.download_update().await.unwrap();

    let error = core.apply_staged_update().await.unwrap_err();
    assert_eq!(
        harness.installed(),
        b"old-install",
        "the previous build is restored when the relaunch fails"
    );
    assert!(!harness.old_copy().exists());
    assert_eq!(core.update_state().await.state, UpdateState::Available);

    write_artifact(
        "failed-relaunch",
        json!({"case": "failed-relaunch", "error": error.message, "rolled_back": true}),
    );
}

#[tokio::test]
async fn an_interrupted_swap_is_recovered_on_the_next_start() {
    let harness = Harness::new().await;
    // Simulate a crash after "old renamed" but before "new in place".
    let target = harness.fixture.target.replace_path().to_path_buf();
    let old = harness.old_copy();
    std::fs::rename(&target, &old).unwrap();
    assert!(!target.exists());
    let update_dir = harness.data_dir.join("update");
    std::fs::create_dir_all(&update_dir).unwrap();
    let journal = json!({
        "target": target.display().to_string(),
        "old": old.display().to_string(),
        "payload": harness.data_dir.join("update/staging/new").display().to_string(),
        "version": "1.1.0",
    });
    std::fs::write(
        update_dir.join("swap.json"),
        serde_json::to_vec_pretty(&journal).unwrap(),
    )
    .unwrap();

    // Startup restores the previous build before anything else uses the install.
    let _core = harness.core().await;
    assert!(target.exists());
    assert_eq!(harness.installed(), b"old-install");
    assert!(!old.exists());
    assert!(!update_dir.join("swap.json").exists());

    write_artifact(
        "crash-recovery",
        json!({
            "case": "crash-recovery",
            "crash_point": "after old -> .old, before new -> target",
            "restored": true,
            "journal_removed": true,
        }),
    );
}

#[test]
fn either_key_can_sign_the_manifest_and_the_embedded_pair_parses() {
    let backup = SigningKey::from_bytes(&[0x42u8; 32]);
    let keys =
        parse_public_keys(&[public_key_hex(&test_signer()), public_key_hex(&backup)]).unwrap();
    assert_eq!(keys.len(), 2);
    let bytes = b"a manifest";
    let signature = backup.sign(bytes);
    verify_manifest(&keys, bytes, encode_signature(&signature).as_bytes()).unwrap();
    assert!(
        verify_manifest(
            &keys,
            b"different bytes",
            encode_signature(&signature).as_bytes()
        )
        .is_err()
    );

    let embedded: Vec<String> = PRODUCTION_PUBLIC_KEYS
        .iter()
        .map(|key| (*key).to_string())
        .collect();
    assert_eq!(parse_public_keys(&embedded).unwrap().len(), 2);

    write_artifact(
        "trust-keys",
        json!({
            "case": "trust-keys",
            "primary_or_backup_accepted": true,
            "embedded_keys_parse": true,
        }),
    );
}

#[test]
fn the_production_transport_is_https_only_and_host_limited() {
    let http = HttpClient::for_updates().unwrap();
    assert!(http.allows_update_url("https://github.com/siddharthsaini/syncraft/releases"));
    assert!(http.allows_update_url(
        "https://objects.githubusercontent.com/github-production-release-asset/x"
    ));
    assert!(!http.allows_update_url("http://github.com/siddharthsaini/syncraft"));
    assert!(!http.allows_update_url("https://example.com/latest.json"));
    assert!(!http.allows_update_url("https://github.com.evil.example/latest.json"));

    // A signed manifest that points an asset at plain HTTP is rejected by the same rule the
    // client applies before downloading.
    let insecure = manifest(
        "1.1.0",
        "2026-01-01T00:00:00Z",
        false,
        None,
        Some(&PlatformAsset {
            url: "http://example.com/asset".into(),
            sha256: "0".repeat(64),
            size: 1,
            format: "exe".into(),
            entry: None,
        }),
    );
    let bytes = serde_json::to_vec(&insecure).unwrap();
    assert!(syncraft_core::update::Manifest::parse(&bytes).is_err());

    write_artifact(
        "transport",
        json!({
            "case": "transport",
            "https_github": true,
            "plain_http_rejected": true,
            "foreign_host_rejected": true,
            "http_asset_rejected": true,
        }),
    );
}

#[tokio::test]
async fn the_relaunch_wait_pid_is_validated_and_self_wait_is_a_no_op() {
    assert_eq!(parse_wait_pid(Some("4242")), Some(4242));
    assert_eq!(parse_wait_pid(Some("  7 ")), Some(7));
    assert_eq!(parse_wait_pid(Some("not-a-pid")), None);
    assert_eq!(parse_wait_pid(Some("0")), None);
    assert_eq!(parse_wait_pid(None), None);
    // Waiting for our own pid must return immediately instead of blocking for the timeout.
    tokio::time::timeout(
        std::time::Duration::from_secs(1),
        wait_for_process_exit(std::process::id(), std::time::Duration::from_secs(30)),
    )
    .await
    .expect("a self-wait is ignored");

    write_artifact(
        "wait-pid",
        json!({"case": "wait-pid", "parsed": 4242, "garbage_ignored": true}),
    );
}

#[tokio::test]
async fn a_beta_channel_manifest_is_ignored_for_stable_users() {
    let harness = Harness::new().await;
    let asset = asset_for(&harness).await;
    let platform = platform_asset(&harness, &asset);
    let mut beta = manifest("1.1.0", "2026-01-01T00:00:00Z", true, None, Some(&platform));
    beta.channel = "beta".into();
    serve_signed(&harness.server, &beta).await;
    let core = harness.core().await;
    let view = core.check_for_update().await.unwrap();
    assert_eq!(view.state, UpdateState::Idle);
    assert!(view.available.is_none());
    assert!(
        !view.forced,
        "even a mandatory beta must not reach stable users"
    );

    write_artifact(
        "beta-channel",
        json!({"case": "beta-channel", "channel": "beta", "view": view_artifact(&view)}),
    );
}

#[tokio::test]
async fn an_oversize_asset_is_rejected_by_the_manifest() {
    let harness = Harness::new().await;
    let asset = asset_for(&harness).await;
    let mut platform = platform_asset(&harness, &asset);
    platform.size = syncraft_core::update::manifest::MAX_ASSET_BYTES + 1;
    serve_signed(
        &harness.server,
        &manifest(
            "1.1.0",
            "2026-01-01T00:00:00Z",
            false,
            None,
            Some(&platform),
        ),
    )
    .await;
    let core = harness.core().await;
    let result = core.check_for_update().await;
    assert!(result.is_err());
    assert_eq!(core.update_state().await.state, UpdateState::Failed);

    write_artifact(
        "oversize",
        json!({
            "case": "oversize",
            "declared_size": platform.size,
            "rejected": true,
        }),
    );
}

#[tokio::test]
async fn auto_check_disabled_makes_no_request() {
    let harness = Harness::new().await;
    let mut options = harness.options();
    options.skip_update_checks = true;
    let core = Core::load(options).await.unwrap();
    let view = core.check_for_update().await.unwrap();
    assert_eq!(view.state, UpdateState::Idle);
    assert!(view.available.is_none());
    assert!(
        harness
            .server
            .received_requests()
            .await
            .unwrap_or_default()
            .is_empty(),
        "a disabled auto-check must not touch the network"
    );
    write_artifact(
        "auto-check-off",
        json!({"case": "auto-check-off", "requests": 0, "view": view_artifact(&view)}),
    );
}

#[tokio::test]
async fn the_etag_makes_a_second_check_cheap_and_keeps_the_offer() {
    let harness = Harness::new().await;
    let asset = asset_for(&harness).await;
    let platform = platform_asset(&harness, &asset);
    let manifest = manifest(
        "1.1.0",
        "2026-01-01T00:00:00Z",
        false,
        None,
        Some(&platform),
    );
    let bytes = serde_json::to_vec(&manifest).unwrap();
    let signature = test_signer().sign(&bytes);
    Mock::given(method("GET"))
        .and(path("/latest.json"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_bytes(bytes.clone())
                .insert_header("ETag", "\"v1\""),
        )
        .mount(&harness.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/latest.json.sig"))
        .respond_with(ResponseTemplate::new(200).set_body_string(encode_signature(&signature)))
        .mount(&harness.server)
        .await;
    let core = harness.core().await;
    core.check_for_update().await.unwrap();
    assert_eq!(core.update_state().await.state, UpdateState::Available);

    // The second check sends If-None-Match and the server answers 304.
    harness.server.reset().await;
    Mock::given(method("GET"))
        .and(path("/latest.json"))
        .and(wiremock::matchers::header("if-none-match", "\"v1\""))
        .respond_with(ResponseTemplate::new(304))
        .mount(&harness.server)
        .await;
    let view = core.check_for_update().await.unwrap();
    assert_eq!(
        view.state,
        UpdateState::Available,
        "the cached offer survives a 304"
    );
    assert_eq!(view.available.as_deref(), Some("1.1.0"));

    write_artifact(
        "etag",
        json!({"case": "etag", "second_check": "304", "view": view_artifact(&view)}),
    );
}

#[tokio::test]
async fn concurrent_download_update_rejects_second_without_corrupting_staging() {
    let harness = Harness::new().await;
    let asset = release_asset(&harness.fixture.new_exe);
    Mock::given(method("GET"))
        .and(path("/asset"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_bytes(asset.bytes.clone())
                .set_delay(std::time::Duration::from_millis(250)),
        )
        .mount(&harness.server)
        .await;
    let platform = platform_asset(&harness, &asset);
    serve_signed(
        &harness.server,
        &manifest(
            "1.1.0",
            "2026-01-01T00:00:00Z",
            false,
            None,
            Some(&platform),
        ),
    )
    .await;

    let core = harness.core().await;
    core.check_for_update().await.unwrap();
    let (first, second) = tokio::join!(core.download_update(), core.download_update());
    let (ok_count, err) = match (first, second) {
        (Ok(_), Err(err)) | (Err(err), Ok(_)) => (1, err),
        (Ok(_), Ok(_)) => panic!("a second concurrent download must be rejected, not race staging"),
        (Err(a), Err(b)) => panic!("one download should have succeeded: {a:?} / {b:?}"),
    };
    assert_eq!(ok_count, 1);
    assert_eq!(err.kind, ErrorKind::NotReady);
    assert_eq!(core.update_state().await.state, UpdateState::Staged);
    core.apply_staged_update().await.unwrap();
    assert_eq!(harness.installed(), harness.fixture.new_exe);

    write_artifact(
        "concurrent-download",
        json!({"case": "concurrent-download", "rejected_second": err.message, "staged_applied": true}),
    );
}

#[tokio::test]
async fn skip_and_beta_do_not_turn_into_available_on_304() {
    let harness = Harness::new().await;
    let asset = asset_for(&harness).await;
    let platform = platform_asset(&harness, &asset);
    let m1 = manifest(
        "1.1.0",
        "2026-01-01T00:00:00Z",
        false,
        None,
        Some(&platform),
    );
    let bytes1 = serde_json::to_vec(&m1).unwrap();
    let sig1 = test_signer().sign(&bytes1);

    Mock::given(method("GET"))
        .and(path("/latest.json"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_bytes(bytes1)
                .insert_header("ETag", "\"v1\""),
        )
        .mount(&harness.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/latest.json.sig"))
        .respond_with(ResponseTemplate::new(200).set_body_string(encode_signature(&sig1)))
        .mount(&harness.server)
        .await;

    let core = harness.core().await;
    core.check_for_update().await.unwrap();
    core.skip_update_version("1.1.0").await.unwrap();

    harness.server.reset().await;
    Mock::given(method("GET"))
        .and(path("/latest.json"))
        .respond_with(ResponseTemplate::new(304))
        .mount(&harness.server)
        .await;
    let after_skip_304 = core.check_for_update().await.unwrap();
    assert_eq!(after_skip_304.state, UpdateState::Idle);
    assert!(after_skip_304.available.is_none());
    assert!(core.download_update().await.is_err());

    // Now offer 1.2.0, then receive a beta 1.3.0 manifest; 304 afterwards must stay Idle.
    harness.server.reset().await;
    serve_signed(
        &harness.server,
        &manifest(
            "1.2.0",
            "2026-02-01T00:00:00Z",
            false,
            None,
            Some(&platform),
        ),
    )
    .await;
    assert_eq!(
        core.check_for_update().await.unwrap().state,
        UpdateState::Available
    );

    harness.server.reset().await;
    let mut beta = manifest(
        "1.3.0",
        "2026-03-01T00:00:00Z",
        false,
        None,
        Some(&platform),
    );
    beta.channel = "beta".into();
    serve_signed(&harness.server, &beta).await;
    assert_eq!(
        core.check_for_update().await.unwrap().state,
        UpdateState::Idle
    );

    harness.server.reset().await;
    Mock::given(method("GET"))
        .and(path("/latest.json"))
        .respond_with(ResponseTemplate::new(304))
        .mount(&harness.server)
        .await;
    let after_beta_304 = core.check_for_update().await.unwrap();
    assert_eq!(after_beta_304.state, UpdateState::Idle);
    assert!(after_beta_304.available.is_none());

    write_artifact(
        "skip-and-beta-304",
        json!({"case": "skip-and-beta-304", "after_skip": view_artifact(&after_skip_304), "after_beta": view_artifact(&after_beta_304)}),
    );
}

#[tokio::test]
async fn cancelled_check_and_download_do_not_wedge_update_state() {
    let harness = Harness::new().await;
    let asset = release_asset(&harness.fixture.new_exe);
    let platform = platform_asset(&harness, &asset);
    let m = manifest(
        "1.1.0",
        "2026-01-01T00:00:00Z",
        false,
        None,
        Some(&platform),
    );
    let bytes = serde_json::to_vec(&m).unwrap();
    let _sig = test_signer().sign(&bytes);

    Mock::given(method("GET"))
        .and(path("/latest.json"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_bytes(bytes.clone())
                .set_delay(std::time::Duration::from_secs(2)),
        )
        .mount(&harness.server)
        .await;
    let core = harness.core().await;

    let _ = tokio::time::timeout(
        std::time::Duration::from_millis(50),
        core.check_for_update(),
    )
    .await;
    assert_ne!(
        core.update_state().await.state,
        UpdateState::Checking,
        "dropped check future must not wedge state in Checking"
    );

    harness.server.reset().await;
    serve_signed(&harness.server, &m).await;
    assert_eq!(
        core.check_for_update().await.unwrap().state,
        UpdateState::Available
    );

    Mock::given(method("GET"))
        .and(path("/asset"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_bytes(asset.bytes.clone())
                .set_delay(std::time::Duration::from_secs(2)),
        )
        .mount(&harness.server)
        .await;
    let _ =
        tokio::time::timeout(std::time::Duration::from_millis(50), core.download_update()).await;
    assert_ne!(
        core.update_state().await.state,
        UpdateState::Downloading,
        "dropped download future must not wedge state in Downloading"
    );

    harness.server.reset().await;
    serve_asset(&harness.server, &asset).await;
    assert_eq!(
        core.download_update().await.unwrap().state,
        UpdateState::Staged
    );

    write_artifact(
        "cancel-unguarded",
        json!({"case": "cancel-unguarded", "recovered": true}),
    );
}

#[tokio::test]
async fn chunked_oversize_stream_is_aborted_mid_stream() {
    use tokio::io::AsyncWriteExt as _;

    let harness = Harness::new().await;
    // Spin up a raw chunked HTTP server that omits Content-Length and tries to stream 512 KiB
    // for an asset whose manifest declares 1024 bytes.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server_task = tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 1024];
                let _ = tokio::io::AsyncReadExt::read(&mut sock, &mut buf).await;
                let _ = sock
                    .write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n")
                    .await;
                let chunk = vec![b'A'; 16 * 1024];
                let header = format!("{:x}\r\n", chunk.len());
                for _ in 0..32 {
                    if sock.write_all(header.as_bytes()).await.is_err()
                        || sock.write_all(&chunk).await.is_err()
                        || sock.write_all(b"\r\n").await.is_err()
                    {
                        break;
                    }
                }
                let _ = sock.write_all(b"0\r\n\r\n").await;
            });
        }
    });

    let small = vec![b'A'; 1024];
    let platform = PlatformAsset {
        url: format!("http://localhost:{}/asset", addr.port()),
        sha256: sha256(&small),
        size: 1024,
        format: if cfg!(target_os = "macos") {
            "app.tar.gz".into()
        } else if cfg!(target_os = "linux") {
            "tar.gz".into()
        } else {
            "exe".into()
        },
        entry: cfg!(target_os = "linux").then(|| "syncraft-app".into()),
    };
    serve_signed(
        &harness.server,
        &manifest(
            "1.1.0",
            "2026-01-01T00:00:00Z",
            false,
            None,
            Some(&platform),
        ),
    )
    .await;
    let core = harness.core().await;
    core.check_for_update().await.unwrap();
    let error = core.download_update().await.unwrap_err();
    server_task.abort();
    assert!(
        error.message.to_lowercase().contains("large")
            || error.message.to_lowercase().contains("size")
            || error.message.to_lowercase().contains("exceed"),
        "expected size-limit abort, got: {error:?}"
    );
    let dl_entries: Vec<_> = std::fs::read_dir(harness.data_dir.join("update/downloads"))
        .unwrap()
        .flatten()
        .collect();
    assert!(
        dl_entries.is_empty(),
        "aborted stream must leave no leftover download files: {dl_entries:?}"
    );

    write_artifact(
        "chunked-oversize",
        json!({"case": "chunked-oversize", "error": error.message}),
    );
}

#[cfg(unix)]
#[test]
fn tar_bomb_excess_entries_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("many.tar.gz");
    {
        let file = std::fs::File::create(&archive).unwrap();
        let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
        let mut builder = tar::Builder::new(encoder);
        for idx in 0..20_005 {
            tar_entry(&mut builder, &format!("f/{idx}"), b"", 0o644);
        }
        builder.finish().unwrap();
    }
    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    let err = syncraft_core::jre::extract_tar_gz(&archive, &out).unwrap_err();
    assert!(
        err.message.to_lowercase().contains("entries")
            || err.message.to_lowercase().contains("large"),
        "unexpected tar entry cap error: {err:?}"
    );
    write_artifact(
        "tar-bomb-entries",
        json!({"case": "tar-bomb-entries", "error": err.message}),
    );
}

#[test]
fn rollback_restores_old_and_cleans_up_failed_copy() {
    let dir = tempfile::tempdir().unwrap();
    let fixture = install_fixture(dir.path());
    let target = fixture.target.replace_path().to_path_buf();
    let old = fixture.target.old_path();

    // Move old build to .old and place a new build at target.
    std::fs::rename(&target, &old).unwrap();
    #[cfg(target_os = "macos")]
    {
        std::fs::create_dir_all(target.join("Contents/MacOS")).unwrap();
        std::fs::write(target.join("Contents/MacOS/Syncraft"), b"new-broken").unwrap();
    }
    #[cfg(not(target_os = "macos"))]
    {
        std::fs::write(&target, b"new-broken").unwrap();
    }

    let staged = syncraft_core::update::apply::Staged {
        version: "1.1.0".into(),
        kind: fixture.target.kind,
        payload: dir.path().join("unused"),
        target: fixture.target.clone(),
    };
    syncraft_core::update::apply::rollback(&staged);

    assert_eq!(std::fs::read(&fixture.exe).unwrap(), b"old-install");
    assert!(!old.exists());
    let failed = target.with_file_name(format!(
        "{}.failed",
        target.file_name().unwrap().to_string_lossy()
    ));
    assert!(!failed.exists(), ".failed temp copy must be cleaned up");

    write_artifact("rollback", json!({"case": "rollback", "restored": true}));
}

#[test]
fn install_detection_rejects_deleted_and_resolves_macos_symlinks() {
    let deleted = syncraft_core::update::install::detect_from(
        PathBuf::from("/tmp/syncraft-app (deleted)"),
        None,
    );
    assert_eq!(deleted.kind, InstallKind::Unsupported);
    assert!(!deleted.kind.self_updatable());

    #[cfg(target_os = "macos")]
    {
        let dir = tempfile::tempdir().unwrap();
        let fixture = install_fixture(dir.path());
        let bin = dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let symlink = bin.join("syncraft");
        std::os::unix::fs::symlink(&fixture.exe, &symlink).unwrap();
        let detected = syncraft_core::update::install::detect_from(symlink, None);
        assert_eq!(detected.kind, InstallKind::MacApp);
        assert!(detected.bundle.is_some());
    }

    write_artifact(
        "install-detect-edge",
        json!({"case": "install-detect-edge", "deleted_kind": format!("{:?}", deleted.kind)}),
    );
}

#[tokio::test]
async fn offline_cached_forced_update_persists_across_core_restart() {
    let harness = Harness::new().await;
    let asset = asset_for(&harness).await;
    let platform = platform_asset(&harness, &asset);
    serve_signed(
        &harness.server,
        &manifest(
            "1.2.0",
            "2026-02-01T00:00:00Z",
            true,
            Some("1.0.0"),
            Some(&platform),
        ),
    )
    .await;

    let core1 = harness.core().await;
    let checked = core1.check_for_update().await.unwrap();
    assert!(checked.forced);
    drop(core1);

    // Simulate offline restart with a new Core over the same data_dir.
    let core2 = harness.core().await;
    let restored = core2.update_state().await;
    assert!(restored.forced, "cached_forced must survive Core::load");
    assert!(restored.blocks_ui());
    assert_eq!(restored.available.as_deref(), Some("1.2.0"));

    write_artifact(
        "offline-forced-persist",
        json!({"case": "offline-forced-persist", "view": view_artifact(&restored)}),
    );
}

#[tokio::test]
async fn wait_for_process_exit_returns_when_child_exits() {
    #[cfg(unix)]
    let mut child = std::process::Command::new("sh")
        .args(["-c", "sleep 0.25"])
        .spawn()
        .unwrap();
    #[cfg(windows)]
    let mut child = std::process::Command::new("cmd")
        .args(["/C", "ping -n 2 127.0.0.1 >nul"])
        .spawn()
        .unwrap();

    let pid = child.id();
    let waiter = tokio::spawn(async move {
        let _ = child.wait();
    });
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        wait_for_process_exit(pid, std::time::Duration::from_secs(10)),
    )
    .await
    .expect("wait_for_process_exit must detect child exit well before timeout");
    let _ = waiter.await;

    write_artifact(
        "wait-pid-exit",
        json!({"case": "wait-pid-exit", "pid": pid, "returned_before_timeout": true}),
    );
}

#[test]
fn manifest_rejects_malformed_or_credentialed_notes_url() {
    for bad in [
        "https://user:pass@github.com/siddharthsaini/syncraft/releases/tag/v1.1.0",
        "https://",
        "http://github.com/siddharthsaini/syncraft/releases/tag/v1.1.0",
    ] {
        let mut m = manifest("1.1.0", "2026-01-01T00:00:00Z", false, None, None);
        m.notes_url = Some(bad.into());
        let bytes = serde_json::to_vec(&m).unwrap();
        assert!(
            syncraft_core::update::Manifest::parse(&bytes).is_err(),
            "notes_url {bad:?} must be rejected"
        );
    }

    write_artifact(
        "notes-url-validation",
        json!({"case": "notes-url-validation", "rejected_invalid": true}),
    );
}

async fn serve_latest_release_redirect(server: &MockServer, location: &str) {
    Mock::given(method("GET"))
        .and(path("/releases/latest"))
        .respond_with(ResponseTemplate::new(302).insert_header("Location", location))
        .mount(server)
        .await;
}

#[tokio::test]
async fn matching_github_release_version_reports_up_to_date_even_without_manifest() {
    for tag in ["v1.1.0", "V1.1.0", "1.1.0", "v1.1.0%2Bbuild.1"] {
        let harness = Harness::new().await;
        serve_latest_release_redirect(
            &harness.server,
            &format!("{}/releases/tag/{tag}", harness.base_url),
        )
        .await;
        Mock::given(method("GET"))
            .and(path("/latest.json"))
            .respond_with(ResponseTemplate::new(404))
            .expect(0)
            .mount(&harness.server)
            .await;

        let core = harness.core_with_latest_release("1.1.0").await;
        let view = core.check_for_update().await.unwrap();
        assert_eq!(view.state, UpdateState::Idle, "tag {tag} must match 1.1.0");
        assert!(view.available.is_none());
        assert!(!view.forced);
        assert!(view.skipped.is_none());
        assert!(view.error.is_none());
        assert!(view.last_checked.is_some());
    }

    write_artifact(
        "release-version-match",
        json!({
            "case": "release-version-match",
            "installed": "1.1.0",
            "tags_checked": ["v1.1.0", "V1.1.0", "1.1.0", "v1.1.0%2Bbuild.1"],
            "manifest_requests": 0,
            "state": "Idle",
        }),
    );
}

#[tokio::test]
async fn ahead_installed_version_does_not_offer_downgrade_or_fetch_manifest() {
    let harness = Harness::new().await;
    serve_latest_release_redirect(
        &harness.server,
        &format!("{}/releases/tag/v1.1.0", harness.base_url),
    )
    .await;
    Mock::given(method("GET"))
        .and(path("/latest.json"))
        .respond_with(ResponseTemplate::new(404))
        .expect(0)
        .mount(&harness.server)
        .await;

    let core = harness.core_with_latest_release("1.2.0").await;
    let view = core.check_for_update().await.unwrap();
    assert_eq!(view.state, UpdateState::Idle);
    assert!(view.available.is_none());
    assert!(view.error.is_none());
    assert!(view.last_checked.is_some());

    write_artifact(
        "release-version-ahead",
        json!({
            "case": "release-version-ahead",
            "installed": "1.2.0",
            "github_latest": "v1.1.0",
            "manifest_requests": 0,
            "view": view_artifact(&view),
        }),
    );
}

#[tokio::test]
async fn newer_github_release_version_proceeds_to_signed_manifest_and_updates() {
    let harness = Harness::new().await;
    let asset = asset_for(&harness).await;
    let platform = platform_asset(&harness, &asset);
    serve_latest_release_redirect(
        &harness.server,
        &format!("{}/releases/tag/v1.2.0", harness.base_url),
    )
    .await;
    serve_signed(
        &harness.server,
        &manifest(
            "1.2.0",
            "2026-02-01T00:00:00Z",
            false,
            Some("1.0.0"),
            Some(&platform),
        ),
    )
    .await;

    let core = harness.core_with_latest_release("1.1.0").await;
    let available = core.check_for_update().await.unwrap();
    assert_eq!(available.state, UpdateState::Available);
    assert_eq!(available.available.as_deref(), Some("1.2.0"));

    let staged = core.download_update().await.unwrap();
    assert_eq!(staged.state, UpdateState::Staged);
    core.apply_staged_update().await.unwrap();
    assert_eq!(harness.installed(), harness.fixture.new_exe);

    write_artifact(
        "release-version-newer",
        json!({
            "case": "release-version-newer",
            "installed": "1.1.0",
            "github_latest": "v1.2.0",
            "applied": true,
            "view": view_artifact(&available),
        }),
    );
}

#[tokio::test]
async fn no_published_github_releases_reports_up_to_date_without_manifest_request() {
    let harness = Harness::new().await;
    serve_latest_release_redirect(&harness.server, &format!("{}/releases", harness.base_url)).await;
    Mock::given(method("GET"))
        .and(path("/latest.json"))
        .respond_with(ResponseTemplate::new(404))
        .expect(0)
        .mount(&harness.server)
        .await;

    let core = harness.core_with_latest_release("1.1.0").await;
    let view = core.check_for_update().await.unwrap();
    assert_eq!(view.state, UpdateState::Idle);
    assert!(view.available.is_none());
    assert!(view.error.is_none());
    assert!(view.last_checked.is_some());

    write_artifact(
        "release-none",
        json!({
            "case": "release-none",
            "view": view_artifact(&view),
        }),
    );
}

#[tokio::test]
async fn hostile_or_unexpected_release_responses_fail_safely() {
    // 1. Hostile redirect to disallowed host (`127.0.0.1` vs `localhost`).
    let h1 = Harness::new().await;
    let p1 = h1.server.address().port();
    serve_latest_release_redirect(
        &h1.server,
        &format!("http://127.0.0.1:{p1}/releases/tag/v1.1.0"),
    )
    .await;
    let c1 = h1.core_with_latest_release("1.1.0").await;
    assert!(c1.check_for_update().await.is_err());
    assert_eq!(c1.update_state().await.state, UpdateState::Failed);

    // 2. Unexpected redirect to `/login`.
    let h2 = Harness::new().await;
    serve_latest_release_redirect(&h2.server, &format!("{}/login", h2.base_url)).await;
    let c2 = h2.core_with_latest_release("1.1.0").await;
    assert!(c2.check_for_update().await.is_err());
    assert_eq!(c2.update_state().await.state, UpdateState::Failed);

    // 3. Direct 200 OK HTML instead of release tag redirect.
    let h3 = Harness::new().await;
    Mock::given(method("GET"))
        .and(path("/releases/latest"))
        .respond_with(ResponseTemplate::new(200).set_body_string("<html>ok</html>"))
        .mount(&h3.server)
        .await;
    let c3 = h3.core_with_latest_release("1.1.0").await;
    assert!(c3.check_for_update().await.is_err());
    assert_eq!(c3.update_state().await.state, UpdateState::Failed);

    // 4. HTTP 404 and 500 on `/releases/latest`, including large HTML error pages.
    let large_html = format!("<html><body>{}</body></html>", "x".repeat(64 * 1024));
    for status in [404u16, 500u16] {
        let h = Harness::new().await;
        Mock::given(method("GET"))
            .and(path("/releases/latest"))
            .respond_with(ResponseTemplate::new(status).set_body_string(large_html.clone()))
            .mount(&h.server)
            .await;
        let c = h.core_with_latest_release("1.1.0").await;
        let err = c.check_for_update().await.unwrap_err();
        assert_eq!(err.status, Some(status));
        assert_eq!(c.update_state().await.state, UpdateState::Failed);
    }

    // 5. Large single-line 403 body is bounded without hiding the HTTP status.
    let h5 = Harness::new().await;
    Mock::given(method("GET"))
        .and(path("/releases/latest"))
        .respond_with(ResponseTemplate::new(403).set_body_string(large_html))
        .mount(&h5.server)
        .await;
    let c5 = h5.core_with_latest_release("1.1.0").await;
    let err403 = c5.check_for_update().await.unwrap_err();
    assert_eq!(err403.status, Some(403));
    assert!(
        err403.message.len() <= 300,
        "403 error message must stay bounded, got {} bytes",
        err403.message.len()
    );
    assert_eq!(c5.update_state().await.state, UpdateState::Failed);

    write_artifact(
        "release-errors",
        json!({
            "case": "release-errors",
            "hostile_redirect_failed": true,
            "login_redirect_failed": true,
            "html_200_failed": true,
            "status_404_500_failed": true,
            "oversize_403_status": err403.status,
            "oversize_403_message_len": err403.message.len(),
        }),
    );
}

#[tokio::test]
async fn non_semver_github_release_tag_falls_back_to_signed_manifest() {
    let harness = Harness::new().await;
    let asset = asset_for(&harness).await;
    let platform = platform_asset(&harness, &asset);
    serve_latest_release_redirect(
        &harness.server,
        &format!("{}/releases/tag/nightly", harness.base_url),
    )
    .await;
    serve_signed(
        &harness.server,
        &manifest(
            "1.2.0",
            "2026-02-01T00:00:00Z",
            false,
            None,
            Some(&platform),
        ),
    )
    .await;

    let core = harness.core_with_latest_release("1.1.0").await;
    let view = core.check_for_update().await.unwrap();
    assert_eq!(view.state, UpdateState::Available);
    assert_eq!(view.available.as_deref(), Some("1.2.0"));

    write_artifact(
        "release-non-semver",
        json!({
            "case": "release-non-semver",
            "tag": "nightly",
            "view": view_artifact(&view),
        }),
    );
}

#[tokio::test]
async fn matching_github_release_clears_stale_offer_forced_cache_and_staged_build() {
    let harness = Harness::new().await;
    let asset = asset_for(&harness).await;
    let platform = platform_asset(&harness, &asset);
    serve_latest_release_redirect(
        &harness.server,
        &format!("{}/releases/tag/v1.2.0", harness.base_url),
    )
    .await;
    serve_signed(
        &harness.server,
        &manifest(
            "1.2.0",
            "2026-02-01T00:00:00Z",
            true,
            Some("1.0.0"),
            Some(&platform),
        ),
    )
    .await;

    let core = harness.core_with_latest_release("1.1.0").await;
    let checked = core.check_for_update().await.unwrap();
    assert!(checked.forced);
    let staged = core.download_update().await.unwrap();
    assert_eq!(staged.state, UpdateState::Staged);

    // Pull v1.2.0 back to v1.1.0 on GitHub and confirm stale staged/forced state clears.
    harness.server.reset().await;
    serve_latest_release_redirect(
        &harness.server,
        &format!("{}/releases/tag/v1.1.0", harness.base_url),
    )
    .await;
    let cleared = core.check_for_update().await.unwrap();
    assert_eq!(cleared.state, UpdateState::Idle);
    assert!(cleared.available.is_none());
    assert!(!cleared.forced);
    assert!(cleared.error.is_none());
    let state_json: Value =
        serde_json::from_slice(&std::fs::read(harness.data_dir.join("update/state.json")).unwrap())
            .unwrap();
    assert_eq!(
        state_json["last_manifest_published_at"],
        json!("2026-02-01T00:00:00Z")
    );
    assert_eq!(state_json["cached_forced"], json!(false));
    assert!(state_json["cached_version"].is_null());
    assert!(state_json["min_supported_version"].is_null());
    drop(core);

    // A restart still at 1.1.0 must not revive the cleared forced modal offline.
    let reloaded = harness.core_with_latest_release("1.1.0").await;
    let restored = reloaded.update_state().await;
    assert!(!restored.forced);
    assert!(restored.available.is_none());

    write_artifact(
        "release-clears-stale",
        json!({
            "case": "release-clears-stale",
            "cleared": view_artifact(&cleared),
            "reloaded": view_artifact(&restored),
            "last_manifest_published_at": state_json["last_manifest_published_at"],
            "min_supported_version": state_json["min_supported_version"],
        }),
    );
}

#[tokio::test]
async fn skipped_newer_release_keeps_skipped_marker_across_recheck_and_restart() {
    let harness = Harness::new().await;
    let asset = asset_for(&harness).await;
    let platform = platform_asset(&harness, &asset);
    serve_latest_release_redirect(
        &harness.server,
        &format!("{}/releases/tag/v1.2.0", harness.base_url),
    )
    .await;
    let m = manifest(
        "1.2.0",
        "2026-02-01T00:00:00Z",
        false,
        None,
        Some(&platform),
    );
    let bytes = serde_json::to_vec(&m).unwrap();
    let sig = test_signer().sign(&bytes);
    Mock::given(method("GET"))
        .and(path("/latest.json"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_bytes(bytes)
                .insert_header("ETag", "\"v120\""),
        )
        .mount(&harness.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/latest.json.sig"))
        .respond_with(ResponseTemplate::new(200).set_body_string(encode_signature(&sig)))
        .mount(&harness.server)
        .await;

    let core = harness.core_with_latest_release("1.1.0").await;
    core.check_for_update().await.unwrap();
    core.skip_update_version("1.2.0").await.unwrap();

    let after_skip = core.update_state().await;
    assert_eq!(after_skip.state, UpdateState::Idle);
    assert_eq!(after_skip.skipped.as_deref(), Some("1.2.0"));

    // Recheck with 304 preserves the skipped marker.
    harness.server.reset().await;
    serve_latest_release_redirect(
        &harness.server,
        &format!("{}/releases/tag/v1.2.0", harness.base_url),
    )
    .await;
    Mock::given(method("GET"))
        .and(path("/latest.json"))
        .respond_with(ResponseTemplate::new(304))
        .mount(&harness.server)
        .await;
    let rechecked = core.check_for_update().await.unwrap();
    assert_eq!(rechecked.state, UpdateState::Idle);
    assert_eq!(rechecked.skipped.as_deref(), Some("1.2.0"));
    drop(core);

    let reloaded = harness.core_with_latest_release("1.1.0").await;
    let restored = reloaded.update_state().await;
    assert_eq!(restored.skipped.as_deref(), Some("1.2.0"));

    write_artifact(
        "release-skipped-marker",
        json!({
            "case": "release-skipped-marker",
            "rechecked_skipped": rechecked.skipped,
            "restored_skipped": restored.skipped,
        }),
    );
}

#[tokio::test]
async fn skipping_release_without_platform_asset_persists_and_clears_when_superseded() {
    let harness = Harness::new().await;
    serve_latest_release_redirect(
        &harness.server,
        &format!("{}/releases/tag/v1.2.0", harness.base_url),
    )
    .await;
    serve_signed(
        &harness.server,
        &manifest("1.2.0", "2026-02-01T00:00:00Z", false, None, None),
    )
    .await;

    let core = harness.core_with_latest_release("1.1.0").await;
    let initial = core.check_for_update().await.unwrap();
    assert_eq!(initial.state, UpdateState::Available);
    assert_eq!(initial.install_kind, InstallKind::Unsupported);
    assert!(initial.skipped.is_none());

    core.skip_update_version("1.2.0").await.unwrap();
    let after_skip = core.update_state().await;
    assert_eq!(after_skip.state, UpdateState::Idle);
    assert_eq!(after_skip.skipped.as_deref(), Some("1.2.0"));
    assert_ne!(after_skip.install_kind, InstallKind::Unsupported);

    // Rechecking with a fresh 200 manifest that lacks a platform asset must keep it skipped.
    let rechecked = core.check_for_update().await.unwrap();
    assert_eq!(rechecked.state, UpdateState::Idle);
    assert!(rechecked.available.is_none());
    assert_eq!(rechecked.skipped.as_deref(), Some("1.2.0"));
    assert_eq!(rechecked.install_kind, after_skip.install_kind);

    // A newer release without an asset clears the stale `skipped` marker.
    harness.server.reset().await;
    serve_latest_release_redirect(
        &harness.server,
        &format!("{}/releases/tag/v1.3.0", harness.base_url),
    )
    .await;
    serve_signed(
        &harness.server,
        &manifest("1.3.0", "2026-03-01T00:00:00Z", false, None, None),
    )
    .await;
    let newer_no_asset = core.check_for_update().await.unwrap();
    assert_eq!(newer_no_asset.state, UpdateState::Available);
    assert_eq!(newer_no_asset.available.as_deref(), Some("1.3.0"));
    assert!(newer_no_asset.skipped.is_none());
    assert_eq!(newer_no_asset.install_kind, InstallKind::Unsupported);

    // Skip 1.3.0, then supersede it with a mandatory 1.3.0 carrying a platform asset.
    core.skip_update_version("1.3.0").await.unwrap();
    assert_eq!(core.update_state().await.skipped.as_deref(), Some("1.3.0"));
    harness.server.reset().await;
    let asset = asset_for(&harness).await;
    let platform = platform_asset(&harness, &asset);
    serve_latest_release_redirect(
        &harness.server,
        &format!("{}/releases/tag/v1.3.0", harness.base_url),
    )
    .await;
    serve_signed(
        &harness.server,
        &manifest("1.3.0", "2026-04-01T00:00:00Z", true, None, Some(&platform)),
    )
    .await;
    let forced = core.check_for_update().await.unwrap();
    assert!(forced.forced);
    assert_eq!(forced.available.as_deref(), Some("1.3.0"));
    assert!(forced.skipped.is_none());
    assert_eq!(forced.install_kind, after_skip.install_kind);

    write_artifact(
        "skip-missing-asset-and-clear",
        json!({
            "case": "skip-missing-asset-and-clear",
            "after_skip": view_artifact(&after_skip),
            "rechecked": view_artifact(&rechecked),
            "newer_no_asset": view_artifact(&newer_no_asset),
            "forced": view_artifact(&forced),
        }),
    );
}

#[tokio::test]
async fn semver_build_metadata_does_not_skew_min_supported_checks() {
    let harness = Harness::new().await;
    let asset = asset_for(&harness).await;
    let platform = platform_asset(&harness, &asset);
    // `minimum` with `+build.1` has equal precedence to `1.1.0`, so neither Manifest::parse nor
    // `current < minimum` (with current `1.1.0`) may treat `+build.1` as greater.
    let m = manifest(
        "1.1.0",
        "2026-02-01T00:00:00Z",
        false,
        Some("1.1.0+build.1"),
        Some(&platform),
    );
    let parsed_bytes = serde_json::to_vec(&m).unwrap();
    syncraft_core::update::Manifest::parse_with(&parsed_bytes, true).unwrap();

    let m_offer = manifest(
        "1.2.0",
        "2026-02-01T00:00:00Z",
        false,
        Some("1.1.0+build.1"),
        Some(&platform),
    );
    serve_latest_release_redirect(
        &harness.server,
        &format!("{}/releases/tag/v1.2.0", harness.base_url),
    )
    .await;
    serve_signed(&harness.server, &m_offer).await;

    let core = harness.core_with_latest_release("1.1.0").await;
    let view = core.check_for_update().await.unwrap();
    assert_eq!(view.state, UpdateState::Available);
    assert!(!view.forced);

    write_artifact(
        "semver-build-metadata",
        json!({
            "case": "semver-build-metadata",
            "view": view_artifact(&view),
        }),
    );
}
