//! The in-app updater: signed manifest, verified download, atomic swap and relaunch.
//!
//! The public surface is deliberately small. [`UpdateService`] owns the state machine and is
//! driven by thin `Core` methods; the UI only ever sees an [`UpdateView`] snapshot. All logic
//! that decides whether an update may run lives here, not in the 4.9k-line facade.

pub mod apply;
pub mod fetch;
pub mod install;
pub mod manifest;
pub mod state;
pub mod verify;

use std::sync::{Arc, Mutex};

use ed25519_dalek::VerifyingKey;
use semver::Version;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::events::CoreEvent;
use crate::http::{HttpClient, ProgressCallback};
use crate::paths::DataPaths;

pub use install::{
    InstallKind, InstallTarget, ProcessRelauncher, RelaunchPlan, Relauncher, parse_wait_pid,
    wait_for_process_exit,
};
pub use manifest::{MANIFEST_SCHEMA, Manifest, PlatformAsset};

use apply::Staged;
use fetch::{LatestRelease, ManifestFetch};
use install::InstallTarget as Target;
use manifest::{MAX_ASSET_BYTES, STABLE_CHANNEL};
use state::UpdateStateFile;

/// The stable channel's manifest. `releases/latest` skips drafts and pre-releases.
pub const MANIFEST_URL: &str =
    "https://github.com/siddharthsaini/syncraft/releases/latest/download/latest.json";
pub const RELEASES_PAGE: &str = "https://github.com/siddharthsaini/syncraft/releases/latest";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateState {
    Idle,
    Checking,
    Available,
    Downloading,
    Staged,
    Applying,
    Failed,
}

/// What the UI (and the tray) needs to know. Cheap to clone and serialise; it contains no paths
/// or tokens.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UpdateView {
    pub state: UpdateState,
    pub current: String,
    pub available: Option<String>,
    #[serde(default)]
    pub skipped: Option<String>,
    pub forced: bool,
    pub notes: Option<String>,
    pub notes_url: Option<String>,
    pub install_kind: InstallKind,
    pub last_checked: Option<String>,
    pub error: Option<String>,
}

impl UpdateView {
    /// An update exists and is worth offering (downloaded or not).
    pub fn has_update(&self) -> bool {
        self.available.is_some()
            && matches!(
                self.state,
                UpdateState::Available
                    | UpdateState::Downloading
                    | UpdateState::Staged
                    | UpdateState::Applying
            )
    }

    /// This installation can replace itself *and* the release has an asset for it.
    pub fn can_self_update(&self) -> bool {
        self.has_update() && self.install_kind.self_updatable()
    }

    /// A forced update the user has not applied yet. `state == Idle` here means "the cached
    /// manifest says this build is too old but we have not reached GitHub yet".
    pub fn blocks_ui(&self) -> bool {
        self.forced
    }

    pub fn release_url(&self) -> &str {
        self.notes_url.as_deref().unwrap_or(RELEASES_PAGE)
    }
}

/// Construction-time settings, assembled by `Core::load` from `CoreOptions`.
pub struct UpdateConfig {
    pub manifest_url: String,
    pub latest_release_url: Option<String>,
    pub current_version: String,
    /// Hex-encoded 32-byte ed25519 public keys (primary + backup).
    pub public_keys: Vec<String>,
    pub install: Target,
    pub skip_checks: bool,
}

struct Inner {
    view: UpdateView,
    manifest: Option<Manifest>,
    staged: Option<Staged>,
    etag: Option<String>,
    state: UpdateStateFile,
}

/// The updater's state machine. `inner` uses a std mutex because no lock is ever held across an
/// `.await`, which also lets drop guards restore the state synchronously if a future is cancelled.
pub struct UpdateService {
    config: UpdateConfig,
    paths: DataPaths,
    keys: Vec<VerifyingKey>,
    inner: Arc<Mutex<Inner>>,
    sender: tokio::sync::broadcast::Sender<CoreEvent>,
    relauncher: Arc<dyn Relauncher>,
}

struct StateGuard {
    inner: Arc<Mutex<Inner>>,
    sender: tokio::sync::broadcast::Sender<CoreEvent>,
    active: bool,
    fallback: UpdateState,
}

impl StateGuard {
    fn arm(
        inner: &Arc<Mutex<Inner>>,
        sender: &tokio::sync::broadcast::Sender<CoreEvent>,
        fallback: UpdateState,
    ) -> Self {
        Self {
            inner: Arc::clone(inner),
            sender: sender.clone(),
            active: true,
            fallback,
        }
    }

    fn disarm(mut self) {
        self.active = false;
    }
}

impl Drop for StateGuard {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        let view = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.view.state = if inner.staged.is_some() {
                UpdateState::Staged
            } else {
                self.fallback
            };
            inner.view.clone()
        };
        let _ = self.sender.send(CoreEvent::UpdateChanged { view });
    }
}

impl UpdateService {
    pub fn new(
        config: UpdateConfig,
        paths: DataPaths,
        sender: tokio::sync::broadcast::Sender<CoreEvent>,
        relauncher: Arc<dyn Relauncher>,
    ) -> Result<Self> {
        let keys = verify::parse_public_keys(&config.public_keys)?;
        let state = UpdateStateFile::load(&paths);
        let mut view = UpdateView {
            state: UpdateState::Idle,
            current: config.current_version.clone(),
            available: None,
            skipped: None,
            forced: false,
            notes: None,
            notes_url: None,
            install_kind: config.install.kind,
            last_checked: state.last_checked.clone(),
            error: None,
        };
        // Offline forced state: the last accepted manifest said this build is too old. The UI
        // offers Retry / Open release page / Quit until a live check arrives.
        let cached_newer = state
            .cached_version
            .as_deref()
            .and_then(|cached| Version::parse(cached.trim()).ok())
            .zip(Version::parse(config.current_version.trim()).ok())
            .filter(|(cached, current)| cached.cmp_precedence(current).is_gt())
            .map(|(cached, _)| cached);
        if state.cached_forced
            && let Some(cached) = cached_newer.as_ref()
        {
            view.available = Some(cached.to_string());
            view.forced = true;
            view.notes = state.cached_notes.clone();
            view.notes_url = state.cached_notes_url.clone();
        } else if !state.cached_forced
            && cached_newer.is_some()
            && state.skipped_version.as_deref() == state.cached_version.as_deref()
        {
            view.skipped = state.skipped_version.clone();
        }
        Ok(Self {
            config,
            paths,
            keys,
            inner: Arc::new(Mutex::new(Inner {
                view,
                manifest: None,
                staged: None,
                etag: None,
                state,
            })),
            sender,
            relauncher,
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Startup recovery: restore an interrupted swap, then remove `.old` and stale staging. Runs
    /// at the end of a successful `Core::load`, so the current build is known to start.
    pub fn startup(&self) {
        apply::finalize_install_startup(&self.paths, &self.config.install);
    }

    pub async fn view(&self) -> UpdateView {
        self.lock().view.clone()
    }

    /// Whether an automatic check is allowed at all (tests and headless scenes disable it).
    pub fn checks_enabled(&self) -> bool {
        !self.config.skip_checks
    }

    /// ETag-aware check. Emits `UpdateChanged` on every transition, including failures.
    pub async fn check(&self, http: &HttpClient) -> Result<UpdateView> {
        if self.config.skip_checks {
            return Ok(self.view().await);
        }
        let (etag, guard) = {
            let mut inner = self.lock();
            if matches!(
                inner.view.state,
                UpdateState::Checking | UpdateState::Downloading | UpdateState::Applying
            ) {
                return Err(Error::not_ready(
                    "Syncraft is already checking for or installing an update.",
                ));
            }
            let prev = inner.view.state;
            inner.view.state = UpdateState::Checking;
            inner.view.error = None;
            let etag = if inner.manifest.is_some() {
                inner.etag.clone()
            } else {
                None
            };
            (etag, StateGuard::arm(&self.inner, &self.sender, prev))
        };
        self.emit_view();

        let current = match Version::parse(self.config.current_version.trim()) {
            Ok(value) => value,
            Err(_) => {
                guard.disarm();
                return Err(self.fail(Error::config(format!(
                    "The installed version {:?} is not valid semver.",
                    self.config.current_version
                ))));
            }
        };

        if let Some(latest_release_url) = self.config.latest_release_url.as_deref() {
            match fetch::fetch_latest_release(http, latest_release_url).await {
                Err(error) => {
                    guard.disarm();
                    return Err(self.fail(error));
                }
                Ok(LatestRelease::None) => {
                    return Ok(self.mark_up_to_date(guard, &current));
                }
                Ok(LatestRelease::Version(latest)) if latest.cmp_precedence(&current).is_le() => {
                    return Ok(self.mark_up_to_date(guard, &current));
                }
                Ok(LatestRelease::Version(_)) | Ok(LatestRelease::UnparsedTag(_)) => {}
            }
        }

        let fetched =
            fetch::fetch_manifest(http, &self.config.manifest_url, &self.keys, etag.as_deref())
                .await;

        match fetched {
            Err(error) => {
                guard.disarm();
                Err(self.fail(error))
            }
            Ok(ManifestFetch::NotModified) => {
                let now = fetch::now_rfc3339();
                {
                    let mut inner = self.lock();
                    inner.view.error = None;
                    inner.view.last_checked = Some(now.clone());
                    inner.state.last_checked = Some(now);
                    let _ = inner.state.save(&self.paths);
                    inner.view.state = if inner.staged.is_some() {
                        UpdateState::Staged
                    } else if inner.manifest.is_some() {
                        UpdateState::Available
                    } else {
                        UpdateState::Idle
                    };
                }
                guard.disarm();
                Ok(self.emit_view())
            }
            Ok(ManifestFetch::Fresh { manifest, etag }) => {
                let result = self.accept(manifest, etag);
                guard.disarm();
                result
            }
        }
    }

    fn mark_up_to_date(&self, guard: StateGuard, current: &Version) -> UpdateView {
        let now = fetch::now_rfc3339();
        {
            let mut inner = self.lock();
            if let Some(staged) = inner.staged.take() {
                apply::discard(&staged);
            }
            inner.state.last_checked = Some(now.clone());
            inner.state.last_etag = None;
            inner.state.cached_forced = false;
            inner.state.cached_version = None;
            inner.state.cached_notes = None;
            inner.state.cached_notes_url = None;
            if inner
                .state
                .skipped_version
                .as_deref()
                .and_then(|v| Version::parse(v.trim()).ok())
                .is_some_and(|skipped| skipped.cmp_precedence(current).is_le())
            {
                inner.state.skipped_version = None;
            }
            clear_offer(&mut inner);
            inner.view.install_kind = self.config.install.kind;
            inner.view.last_checked = Some(now);
            let _ = inner.state.save(&self.paths);
        }
        guard.disarm();
        self.emit_view()
    }

    fn accept(&self, manifest: Manifest, etag: Option<String>) -> Result<UpdateView> {
        let now = fetch::now_rfc3339();
        let published = match manifest.published_at() {
            Ok(value) => value,
            Err(error) => return Err(self.fail(error)),
        };
        let manifest_version = match manifest.version() {
            Ok(value) => value,
            Err(error) => return Err(self.fail(error)),
        };
        let current = match Version::parse(self.config.current_version.trim()) {
            Ok(value) => value,
            Err(_) => {
                return Err(self.fail(Error::config(format!(
                    "The installed version {:?} is not valid semver.",
                    self.config.current_version
                ))));
            }
        };

        {
            let mut inner = self.lock();
            // Replay protection: a signed-but-older manifest is refused outright.
            let replayed = inner
                .state
                .last_manifest_published_at
                .as_deref()
                .and_then(|raw| chrono::DateTime::parse_from_rfc3339(raw.trim()).ok())
                .is_some_and(|last| published < last);
            if replayed {
                drop(inner);
                return Err(self.fail(Error::network(
                    "The update server offered an older manifest than the last one Syncraft accepted. Ignoring it.",
                )));
            }

            // A staged payload only ever belongs to the manifest that produced it. Reconcile it
            // before any early return (beta channel, downgrade, missing asset) so a stale staged
            // build can never be applied under another version's name.
            let manifest_version_text = manifest.version.trim().to_string();
            let staged_matches = inner
                .staged
                .as_ref()
                .is_some_and(|staged| staged.version == manifest_version_text);
            if !staged_matches && let Some(staged) = inner.staged.take() {
                apply::discard(&staged);
            }

            // Everything below is an accepted, signed manifest: remember it for replay
            // protection even if it does not result in an update.
            inner.state.last_checked = Some(now.clone());
            inner.state.last_etag = etag.clone();
            inner.etag = etag;
            inner.state.last_manifest_published_at = Some(manifest.published_at.trim().to_string());
            inner.state.cached_version = Some(manifest.version.trim().to_string());
            inner.state.cached_notes = Some(manifest.notes_or_default());
            inner.state.cached_notes_url = manifest.notes_url.clone();
            inner.view.last_checked = Some(now);
            inner.view.error = None;

            if manifest.channel.trim() != STABLE_CHANNEL {
                // A manifest from another channel is signed by us but is not meant for stable
                // users. Ignore it rather than offer a beta.
                inner.state.cached_forced = false;
                inner.state.min_supported_version = None;
                clear_offer(&mut inner);
                let _ = inner.state.save(&self.paths);
                drop(inner);
                return Ok(self.emit_view());
            }

            inner.state.min_supported_version = manifest.min_supported_version.clone();

            // Downgrade or same version: not an error, just nothing to offer.
            if manifest_version.cmp_precedence(&current).is_le() {
                inner.state.cached_forced = false;
                clear_offer(&mut inner);
                let _ = inner.state.save(&self.paths);
                drop(inner);
                return Ok(self.emit_view());
            }

            let minimum = manifest.min_supported().ok().flatten();
            let mandatory = minimum.is_some_and(|minimum| current < minimum);
            let platform_asset = manifest.platform_asset().is_some();
            let forced = platform_asset && (manifest.mandatory || mandatory);

            if !platform_asset {
                // Never forced without an asset: the user cannot apply it anyway.
                inner.state.cached_forced = false;
                inner.view.state = UpdateState::Available;
                inner.view.available = Some(manifest.version.trim().to_string());
                inner.view.forced = false;
                inner.view.install_kind = InstallKind::Unsupported;
                inner.view.notes = Some(manifest.notes_or_default());
                inner.view.notes_url = manifest.notes_url.clone();
                inner.manifest = Some(manifest);
                let _ = inner.state.save(&self.paths);
                drop(inner);
                return Ok(self.emit_view());
            }

            let skipped = inner.state.skipped_version.as_deref() == Some(manifest.version.trim());
            if skipped && !forced {
                inner.state.cached_forced = false;
                clear_offer(&mut inner);
                inner.view.skipped = Some(manifest.version.trim().to_string());
                let _ = inner.state.save(&self.paths);
                drop(inner);
                return Ok(self.emit_view());
            }

            inner.state.cached_forced = forced;
            inner.view.state = if inner.staged.is_some() {
                UpdateState::Staged
            } else {
                UpdateState::Available
            };
            inner.view.available = Some(manifest.version.trim().to_string());
            inner.view.forced = forced;
            inner.view.install_kind = self.config.install.kind;
            inner.view.notes = Some(manifest.notes_or_default());
            inner.view.notes_url = manifest.notes_url.clone();
            inner.manifest = Some(manifest);
            let _ = inner.state.save(&self.paths);
        }
        Ok(self.emit_view())
    }

    /// Download, verify and stage the update beside the install. Hosting keeps running.
    pub async fn download(
        &self,
        http: &HttpClient,
        progress: Option<ProgressCallback>,
    ) -> Result<UpdateView> {
        let install = self.config.install.clone();
        let (asset, version, guard) = {
            let mut inner = self.lock();
            if matches!(
                inner.view.state,
                UpdateState::Checking | UpdateState::Downloading | UpdateState::Applying
            ) {
                return Err(Error::not_ready(
                    "Syncraft is already checking for or installing an update.",
                ));
            }
            if inner.staged.is_some() {
                return Ok(inner.view.clone());
            }
            if !matches!(
                inner.view.state,
                UpdateState::Available | UpdateState::Failed
            ) {
                return Err(Error::not_ready(
                    "Check for an update before downloading it.",
                ));
            }
            let asset = inner
                .manifest
                .as_ref()
                .and_then(|manifest| manifest.platform_asset().cloned());
            let Some(asset) = asset else {
                let message = if inner.manifest.is_some() {
                    "This release has no download for this platform."
                } else {
                    "Check for an update before downloading it."
                };
                return Err(Error::not_ready(message)
                    .with_action("Open the release page and install the new version manually."));
            };
            if !install.kind.self_updatable() {
                return Err(Error::storage(format!(
                    "This Syncraft is {} installed, so it cannot replace itself.",
                    install.kind.label()
                ))
                .with_action(
                    "Open the release page and install the new version the same way you installed this one.",
                ));
            }
            if asset.size > MAX_ASSET_BYTES {
                return Err(Error::network(
                    "The update download is larger than Syncraft will accept.",
                ));
            }
            let prev = inner.view.state;
            let version = inner
                .view
                .available
                .clone()
                .unwrap_or_else(|| "update".to_string());
            inner.view.state = UpdateState::Downloading;
            inner.view.error = None;
            (
                asset,
                version,
                StateGuard::arm(&self.inner, &self.sender, prev),
            )
        };
        self.emit_view();

        let destination = self.paths.update_downloads_dir().join(format!(
            "{}.{}",
            sanitize(&version),
            archive_extension(&asset.format)
        ));

        if let Err(error) = fetch::download_asset(http, &asset, &destination, progress).await {
            guard.disarm();
            self.back_to_available(error.message.clone());
            return Err(error);
        }

        let stage_asset = asset.clone();
        let stage_version = version.clone();
        let stage_destination = destination.clone();
        let staged = tokio::task::spawn_blocking(move || {
            apply::stage(&stage_asset, &stage_destination, &install, &stage_version)
        })
        .await
        .map_err(|e| Error::storage(format!("The update staging task failed: {e}")));

        let _ = tokio::fs::remove_file(&destination).await;
        let staged = match staged {
            Ok(Ok(staged)) => staged,
            Ok(Err(error)) | Err(error) => {
                guard.disarm();
                self.back_to_available(error.message.clone());
                return Err(error);
            }
        };

        {
            let mut inner = self.lock();
            inner.staged = Some(staged);
            inner.view.state = UpdateState::Staged;
            inner.view.error = None;
        }
        guard.disarm();
        Ok(self.emit_view())
    }

    /// Only optional updates may be skipped. A forced one keeps blocking.
    pub async fn skip(&self, version: &str) -> Result<()> {
        {
            let mut inner = self.lock();
            if matches!(
                inner.view.state,
                UpdateState::Checking | UpdateState::Downloading | UpdateState::Applying
            ) {
                return Err(Error::not_ready(
                    "Wait for the current update step to finish before skipping.",
                ));
            }
            if inner.view.forced {
                return Err(Error::invalid(
                    "This update is required and cannot be skipped.",
                ));
            }
            let Some(available) = inner.view.available.clone() else {
                return Err(Error::not_ready("There is no update to skip."));
            };
            if version != available {
                return Err(Error::invalid(format!(
                    "The offered update is v{available}, not v{version}."
                )));
            }
            if let Some(staged) = inner.staged.take() {
                apply::discard(&staged);
            }
            inner.state.skipped_version = Some(available.clone());
            clear_offer(&mut inner);
            inner.view.skipped = Some(available);
            inner.state.save(&self.paths)?;
        }
        self.emit_view();
        Ok(())
    }

    /// Swap the staged build and relaunch. The caller has already run `shutdown()` and checked
    /// that no hosted world is left; a failure here leaves the current build installed.
    pub async fn apply(&self) -> Result<()> {
        let (staged, guard) = {
            let mut inner = self.lock();
            if inner.view.state == UpdateState::Applying {
                return Err(Error::not_ready(
                    "Syncraft is already restarting to apply the update.",
                ));
            }
            if matches!(
                inner.view.state,
                UpdateState::Checking | UpdateState::Downloading
            ) {
                return Err(Error::not_ready(
                    "Wait for the update download to finish before applying it.",
                ));
            }
            let Some(staged) = inner.staged.take() else {
                return Err(Error::not_ready(
                    "No update has been downloaded and staged yet.",
                ));
            };
            let fallback = if inner.manifest.is_some() {
                UpdateState::Available
            } else {
                UpdateState::Failed
            };
            inner.view.state = UpdateState::Applying;
            inner.view.error = None;
            (staged, StateGuard::arm(&self.inner, &self.sender, fallback))
        };
        self.emit_view();

        let paths = self.paths.clone();
        let relauncher = self.relauncher.clone();
        let wait_pid = std::process::id();
        let outcome = tokio::task::spawn_blocking(move || {
            let launched = match apply::swap(&staged, &paths) {
                Ok(launched) => launched,
                Err(error) => {
                    apply::discard(&staged);
                    return Err(error);
                }
            };
            let plan = RelaunchPlan {
                exe: launched,
                bundle: staged.target.bundle.clone(),
                wait_pid,
            };
            if let Err(error) = relauncher.relaunch(&plan) {
                // The new build is in place but will not start: put the old one back so this
                // process (and the next launch) still works.
                apply::rollback(&staged);
                apply::discard(&staged);
                if !staged.target.old_path().exists() {
                    apply::clear_journal(&paths);
                }
                return Err(error);
            }
            apply::clear_journal(&paths);
            Ok(())
        })
        .await
        .map_err(|e| Error::storage(format!("The update apply task failed: {e}")));

        guard.disarm();
        match outcome {
            Ok(Ok(())) => {
                {
                    let mut inner = self.lock();
                    inner.staged = None;
                    inner.view.state = UpdateState::Applying;
                    inner.view.error = None;
                }
                self.emit_view();
                Ok(())
            }
            Ok(Err(error)) | Err(error) => {
                self.back_to_available(error.message.clone());
                Err(error)
            }
        }
    }

    /// Return to "available" after a failed download/stage/apply so the user can retry.
    fn back_to_available(&self, message: String) {
        {
            let mut inner = self.lock();
            if let Some(staged) = inner.staged.take() {
                apply::discard(&staged);
            }
            inner.view.error = Some(message);
            inner.view.state = if inner.manifest.is_some() {
                UpdateState::Available
            } else {
                UpdateState::Failed
            };
        }
        self.emit_view();
    }

    /// Record a failure and notify the UI, without hiding the last good manifest.
    fn fail(&self, error: Error) -> Error {
        let now = fetch::now_rfc3339();
        {
            let mut inner = self.lock();
            // A failed *check* must not throw away a staged build; the user can still install
            // it offline. Anything else becomes a visible failure.
            inner.view.state = if inner.staged.is_some() {
                UpdateState::Staged
            } else {
                UpdateState::Failed
            };
            inner.view.error = Some(error.message.clone());
            inner.view.last_checked = Some(now.clone());
            inner.state.last_checked = Some(now);
            let _ = inner.state.save(&self.paths);
        }
        self.emit_view();
        error
    }

    fn emit_view(&self) -> UpdateView {
        let view = self.lock().view.clone();
        let _ = self
            .sender
            .send(CoreEvent::UpdateChanged { view: view.clone() });
        view
    }
}

fn clear_offer(inner: &mut Inner) {
    inner.manifest = None;
    inner.etag = None;
    inner.view.state = UpdateState::Idle;
    inner.view.available = None;
    inner.view.skipped = None;
    inner.view.forced = false;
    inner.view.notes = None;
    inner.view.notes_url = None;
    inner.view.error = None;
}

fn archive_extension(format: &str) -> &'static str {
    match format {
        "exe" => "exe",
        "app.tar.gz" => "app.tar.gz",
        "tar.gz" => "tar.gz",
        _ => "bin",
    }
}

fn sanitize(value: &str) -> String {
    value
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect()
}

/// The facade's guard before applying an update. `shutdown()` swallows stop errors, so a world
/// that would not stop must never be left behind while a freshly launched Syncraft starts next
/// to an orphaned Java server.
pub fn refuse_if_hosted(hosted: &[String]) -> Result<()> {
    if hosted.is_empty() {
        return Ok(());
    }
    let mut names = hosted.to_vec();
    names.sort();
    Err(Error::not_ready(format!(
        "Syncraft is still hosting {} and will not replace itself while a server is running.",
        names.join(", ")
    ))
    .with_action("Stop hosting, then try the update again."))
}
