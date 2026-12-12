//! The async facade the Rune UI calls. All logic stays here or in the modules below it.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use tokio::sync::{Mutex, RwLock, broadcast};

use crate::config::{self, DeviceConfig, WorldPrefs};
use crate::error::{Error, ErrorKind, Result};
use crate::events::{CoreEvent, WorldCard};
use crate::github::api::{GithubApi, RepoInfo};
use crate::github::auth::{
    AuthManager, DeviceCode, GithubUser, LoginWait, NoopTokenStore, TokenStore,
};
use crate::github::invites::AcceptOutcome;
use crate::github::session::{KeyringSessionStore, SessionStore, SessionVault, Sessions, Slot};
use crate::http::{HttpClient, ProgressCallback};
use crate::jre::{JavaInstall, JreManager};
use crate::members::{
    GithubRemoteWorld, add_member, read_join_state, remove_member, update_my_member,
};
use crate::models::{
    IncomingInvite, JoinState, LockFile, Member, NewWorldSettings, PendingInvite,
    PerformanceSnapshot, ServerPhase, ServerStatus, SyncStatus, VersionEntry, WorldConfig,
    WorldIndex, WorldRecord, WorldState, repo_name_for, repo_name_is_syncraft, validate_github,
    validate_minecraft_version,
};
use crate::mojang::MojangClient;
use crate::net::client::ClientBridge;
use crate::net::host::HostBridge;
use crate::net::identity::DeviceIdentity;
use crate::net::invite::{self, InviteHost};
use crate::paths::DataPaths;
use crate::server::eula;
use crate::server::supervisor::{LineSink, ServerSpec, ServerSupervisor};
use crate::sync::git::{GitAuth, GitBackend, SystemGit, WorldGit, system_git_available};
use crate::sync::lock;
use crate::update::{
    self, InstallTarget, UpdateService, UpdateView, verify::PRODUCTION_PUBLIC_KEYS,
};

const REMOTE_POLL_INTERVAL: Duration = Duration::from_secs(15);

/// The `server.properties` keys the world Settings editor can change. Other keys (including ones
/// added by newer Minecraft versions) are preserved by [`crate::server::props::merge`].
pub const SUPPORTED_SERVER_PROPERTIES: &[&str] = &[
    "difficulty",
    "gamemode",
    "hardcore",
    "pvp",
    "allow-flight",
    "spawn-monsters",
    "spawn-animals",
    "spawn-npcs",
    "generate-structures",
    "allow-nether",
    "enable-command-block",
    "force-gamemode",
    "max-players",
    "view-distance",
    "simulation-distance",
    "online-mode",
];

#[derive(Default)]
pub struct CoreOptions {
    pub data_dir: Option<PathBuf>,
    pub client_id: Option<String>,
    /// Classic OAuth app client ID used only for `repo:invite` (private invitation listing).
    pub invite_client_id: Option<String>,
    pub git: Option<Arc<dyn GitBackend>>,
    /// Override the whole session store. Tests and headless renders inject an in-memory store so
    /// they never touch the real session file. When set, the two slot overrides below are ignored.
    pub session_store: Option<Arc<dyn SessionStore>>,
    /// Override only the GitHub App session slot. Production uses the shared session vault.
    pub token_store: Option<Arc<dyn TokenStore>>,
    /// Override only the invitation-token slot; headless renders and tests use a no-op so they
    /// never touch the session file.
    pub invite_token_store: Option<Arc<dyn TokenStore>>,
    pub allow_browser_open: bool,
    pub api_base: Option<String>,
    /// The base URL for Git remotes. Defaults to `https://github.com`; tests point this at local
    /// bare repositories so cloning and pushing stay offline.
    pub git_remote_base: Option<String>,
    /// Test/offline seam: use this Mojang version manifest instead of the official one. Version
    /// metadata and server downloads still come from the URLs inside that manifest.
    pub mojang_manifest_url: Option<String>,
    /// Test/offline seam: skip the eager Minecraft runtime download when creating or adding a
    /// world. Hosting still ensures the runtime before it starts the server.
    pub skip_runtime_download: bool,
    /// Test/offline seam: use this update manifest instead of the official one. An `http://` URL
    /// also trusts that host and allows plain HTTP for the updater transport only. Production
    /// never sets this.
    pub update_manifest_url: Option<String>,
    /// Test/offline seam: use this GitHub `releases/latest` URL instead of the official one to
    /// cross-check the latest release tag before fetching `latest.json`. When
    /// `update_manifest_url` is set without this field, tests bypass the release-tag pre-check.
    pub update_latest_release_url: Option<String>,
    /// Test seam: hex-encoded ed25519 public keys to trust instead of the embedded release keys.
    pub update_public_keys: Option<Vec<String>>,
    /// Test seam: pretend this version is installed (`CARGO_PKG_VERSION` is fixed at build time).
    pub update_current_version: Option<String>,
    /// Test seam: an explicit install target instead of detecting `current_exe()`.
    pub update_install: Option<InstallTarget>,
    /// Test seam: record the relaunch instead of starting a process.
    pub relauncher: Option<Arc<dyn update::Relauncher>>,
    /// Tests and headless `--scene` runs never poll GitHub for releases.
    pub skip_update_checks: bool,
}

impl CoreOptions {
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: Some(data_dir.into()),
            allow_browser_open: true,
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct CoreHealth {
    pub git_version: Option<String>,
    pub git_error: Option<String>,
    pub github_configured: bool,
    pub user: Option<GithubUser>,
    /// Whether the invitation OAuth app client ID is configured on this device.
    pub invite_configured: bool,
    /// The account the invitation OAuth token belongs to (may differ from `user`).
    pub invite_user: Option<GithubUser>,
    pub data_dir: PathBuf,
    pub device_name: String,
    pub iroh_id: Option<String>,
    pub iroh_error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct RuntimeArtifacts {
    pub jar: PathBuf,
    pub java: JavaInstall,
    pub java_major: u32,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct InstalledJre {
    pub major: u32,
    pub version: String,
    pub path: PathBuf,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AcceptInviteResult {
    pub world: Option<WorldRecord>,
    pub needs_browser: bool,
    pub browser_url: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServerPropertiesSaved {
    /// The local `server.properties` changed, or a pending property commit was published.
    pub changed: bool,
    /// The change is on GitHub, not only on this device.
    pub pushed: bool,
}

/// The result of renaming a server. `pushed` is false when the local name and repository rename
/// succeeded but publishing the new `syncraft.toml` failed; `detail` explains why.
#[derive(Debug, Clone)]
pub struct RenameResult {
    pub record: WorldRecord,
    pub pushed: bool,
    pub detail: Option<String>,
}

/// The result of changing an existing world's Minecraft version. `pushed` is false when this
/// device's `syncraft.toml` changed but publishing it to GitHub failed; `detail` explains why.
#[derive(Debug, Clone)]
pub struct VersionChangeResult {
    pub record: WorldRecord,
    pub java_major: u32,
    pub pushed: bool,
    pub detail: Option<String>,
}

#[derive(Clone)]
pub struct Core {
    inner: Arc<CoreInner>,
}

struct CoreInner {
    options: CoreOptions,
    paths: DataPaths,
    http: HttpClient,
    mojang: MojangClient,
    jre: JreManager,
    git: Arc<dyn GitBackend>,
    auth: Arc<AuthManager>,
    /// Second, narrowly scoped (`repo:invite`) OAuth session used only for invitation endpoints.
    invite_auth: Arc<AuthManager>,
    events: broadcast::Sender<CoreEvent>,
    config: RwLock<DeviceConfig>,
    index: RwLock<WorldIndex>,
    servers: Mutex<HashMap<String, Arc<HostSession>>>,
    clients: Mutex<HashMap<String, Arc<ClientBridge>>>,
    last_server: RwLock<HashMap<String, ServerStatus>>,
    join_cache: Mutex<HashMap<String, JoinState>>,
    console_history: Mutex<HashMap<String, Vec<String>>>,
    identity: Mutex<Option<Arc<DeviceIdentity>>>,
    system_monitor: Mutex<sysinfo::System>,
    git_version: RwLock<Option<String>>,
    git_error: RwLock<Option<String>>,
    iroh_error: RwLock<Option<String>>,
    invite_host: Mutex<Option<Arc<InviteHost>>>,
    incoming_invites: RwLock<Vec<IncomingInvite>>,
    /// Self-update state machine; logic lives in `crate::update`, not here.
    update: UpdateService,
    /// The updater's restricted transport (HTTPS only, GitHub hosts, read timeout).
    update_http: HttpClient,
}

struct HostSession {
    lock: LockFile,
    server: Arc<ServerSupervisor>,
    bridge: Mutex<Option<Arc<HostBridge>>>,
}

impl std::fmt::Debug for Core {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Core")
            .field("paths", &self.inner.paths)
            .finish_non_exhaustive()
    }
}

impl Core {
    pub async fn load(options: CoreOptions) -> Result<Self> {
        let paths = match options.data_dir.clone() {
            Some(path) => DataPaths::at(path),
            None => DataPaths::discover()?,
        };
        paths.ensure()?;
        let config = DeviceConfig::load(&paths)?;
        let mut index = WorldIndex::load(&paths.index_file())?;
        refresh_index_from_disk(&paths, &mut index);
        index.save(&paths.index_file())?;
        let http = HttpClient::new()?;
        // The updater gets its own transport. Explicit test seams are the only way to use a
        // non-HTTPS URL, and are never set by production code.
        let mut test_update_hosts = Vec::new();
        for raw in [
            options.update_manifest_url.as_deref(),
            options.update_latest_release_url.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            if raw.starts_with("http://") {
                let host = reqwest::Url::parse(raw)
                    .ok()
                    .and_then(|url| url.host_str().map(str::to_string))
                    .ok_or_else(|| Error::config("The test update URL has no host."))?;
                if !test_update_hosts.contains(&host) {
                    test_update_hosts.push(host);
                }
            }
        }
        let update_http = if test_update_hosts.is_empty() {
            HttpClient::for_updates()?
        } else {
            HttpClient::for_update_tests_hosts(test_update_hosts)?
        };
        let client_id = options
            .client_id
            .clone()
            .or_else(|| config::github_client_id(&paths));
        // Production keeps both sessions in one keychain item so startup performs one read and
        // the OS authorizes one item. Tests and headless renders inject whole-store or per-slot
        // stores.
        let vault_store: Option<Arc<dyn SessionStore>> =
            if let Some(store) = options.session_store.clone() {
                Some(store)
            } else if options.token_store.is_none() && options.invite_token_store.is_none() {
                Some(Arc::new(KeyringSessionStore::new(
                    paths.secrets_file(),
                    paths.invite_secrets_file(),
                )))
            } else {
                None
            };
        // A corrupt saved session must not stop the app from starting: surface it as an event and
        // continue signed out. A missing session is normal.
        let (vault, session_load_error) = match vault_store {
            Some(store) => match store.load().await {
                Ok(sessions) => (
                    Some(SessionVault::new(store, sessions.unwrap_or_default())),
                    None,
                ),
                Err(err) => (
                    Some(SessionVault::new(store, Sessions::default())),
                    Some(err),
                ),
            },
            None => (None, None),
        };
        let store: Arc<dyn TokenStore> = match &vault {
            Some(vault) => vault.token_store(Slot::App),
            None => options
                .token_store
                .clone()
                .unwrap_or_else(|| Arc::new(NoopTokenStore)),
        };
        let mut auth_manager = AuthManager::new(http.clone(), client_id, store);
        if let Some(base) = &options.api_base {
            auth_manager = auth_manager.with_api_base(base);
        }
        let auth = Arc::new(auth_manager);
        let invite_client_id = options
            .invite_client_id
            .clone()
            .or_else(|| config::github_invite_client_id(&paths));
        let invite_store: Arc<dyn TokenStore> = match &vault {
            Some(vault) => vault.token_store(Slot::Invite),
            None => options
                .invite_token_store
                .clone()
                .unwrap_or_else(|| Arc::new(NoopTokenStore)),
        };
        let mut invite_auth_manager =
            AuthManager::new(http.clone(), invite_client_id, invite_store)
                .with_scope("repo:invite");
        if let Some(base) = &options.api_base {
            invite_auth_manager = invite_auth_manager.with_api_base(base);
        }
        let invite_auth = Arc::new(invite_auth_manager);
        let git: Arc<dyn GitBackend> = options.git.clone().unwrap_or_else(|| Arc::new(SystemGit));
        let events = broadcast::channel(1024).0;
        let mojang = match options.mojang_manifest_url.clone() {
            Some(url) => MojangClient::new(http.clone(), paths.clone()).with_manifest_url(url),
            None => MojangClient::new(http.clone(), paths.clone()),
        };
        let latest_release_url = match (
            options.update_latest_release_url.clone(),
            options.update_manifest_url.as_ref(),
        ) {
            (Some(url), _) => Some(url),
            (None, Some(_)) => None,
            (None, None) => Some(update::RELEASES_PAGE.to_string()),
        };
        let update = UpdateService::new(
            update::UpdateConfig {
                manifest_url: options
                    .update_manifest_url
                    .clone()
                    .unwrap_or_else(|| update::MANIFEST_URL.to_string()),
                latest_release_url,
                current_version: options
                    .update_current_version
                    .clone()
                    .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string()),
                public_keys: options.update_public_keys.clone().unwrap_or_else(|| {
                    PRODUCTION_PUBLIC_KEYS
                        .iter()
                        .map(|key| (*key).to_string())
                        .collect()
                }),
                install: options
                    .update_install
                    .clone()
                    .unwrap_or_else(update::install::detect),
                skip_checks: options.skip_update_checks,
            },
            paths.clone(),
            events.clone(),
            options
                .relauncher
                .clone()
                .unwrap_or_else(|| Arc::new(update::ProcessRelauncher)),
        )?;
        let core = Self {
            inner: Arc::new(CoreInner {
                options,
                paths: paths.clone(),
                http: http.clone(),
                mojang,
                jre: JreManager::new(http, paths.clone()),
                git,
                auth: auth.clone(),
                invite_auth: invite_auth.clone(),
                events,
                config: RwLock::new(config),
                index: RwLock::new(index),
                servers: Mutex::new(HashMap::new()),
                clients: Mutex::new(HashMap::new()),
                last_server: RwLock::new(HashMap::new()),
                join_cache: Mutex::new(HashMap::new()),
                console_history: Mutex::new(HashMap::new()),
                identity: Mutex::new(None),
                system_monitor: Mutex::new(sysinfo::System::new()),
                git_version: RwLock::new(None),
                git_error: RwLock::new(None),
                iroh_error: RwLock::new(None),
                invite_host: Mutex::new(None),
                incoming_invites: RwLock::new(read_incoming_invites(&paths)),
                update,
                update_http,
            }),
        };
        // An outstanding link must keep working after a restart, so bind the invite endpoint only
        // when this device has unexpired tickets to serve.
        if !read_outgoing_tickets(&paths).is_empty()
            && let Err(err) = core.ensure_invite_host().await
        {
            tracing::warn!(error = %err, "could not start the invite endpoint");
        }
        match system_git_available() {
            Ok(version) => *core.inner.git_version.write().await = Some(version),
            Err(err) => {
                *core.inner.git_error.write().await = Some(err.to_string());
                core.emit(CoreEvent::Error {
                    world: None,
                    error: err,
                });
            }
        }
        if auth.configured() {
            match auth.restore().await {
                Ok(Some(user)) => {
                    if let Some(invite_user) = core.inner.invite_auth.user().await
                        && !invite_user.login.eq_ignore_ascii_case(&user.login)
                    {
                        let _ = core.inner.invite_auth.logout().await;
                    }
                    core.emit(CoreEvent::LoggedIn { login: user });
                }
                Ok(None) => {}
                Err(err) => core.emit(CoreEvent::Error {
                    world: None,
                    error: err,
                }),
            }
        }
        if invite_auth.configured() {
            match invite_auth.restore().await {
                Ok(Some(invite_user)) => {
                    if let Some(app_user) = auth.user().await
                        && !app_user.login.eq_ignore_ascii_case(&invite_user.login)
                    {
                        // The invitation token belongs to another account; require a reconnect.
                        let _ = invite_auth.logout().await;
                    }
                }
                Ok(None) => {}
                Err(err) => {
                    tracing::warn!(error = %err, "could not restore the invitation session")
                }
            }
        }
        if let Some(err) = session_load_error {
            core.emit(CoreEvent::Error {
                world: None,
                error: err,
            });
        }
        // Crash recovery and `.old` cleanup. This is the last fallible-free step of startup: the
        // config, index and sessions have loaded, so the new build is known to start.
        core.inner.update.startup();
        core.start_session_validation();
        Ok(core)
    }

    /// Validate saved sessions with GitHub after the window exists, so startup never waits on the
    /// network and an offline launch keeps working from the cached session.
    fn start_session_validation(&self) {
        let core = self.clone();
        tokio::spawn(async move {
            core.validate_sessions().await;
        });
    }

    async fn validate_sessions(&self) {
        if self.inner.auth.user().await.is_some() {
            match self.inner.auth.validate().await {
                Ok(Some(user)) => {
                    if let Some(invite_user) = self.inner.invite_auth.user().await
                        && !invite_user.login.eq_ignore_ascii_case(&user.login)
                    {
                        let _ = self.inner.invite_auth.logout().await;
                    }
                }
                Ok(None) => {}
                Err(err) if err.kind == ErrorKind::Auth => {
                    // The token was revoked or expired beyond refresh; correct the optimistic
                    // signed-in state from the cached session.
                    self.emit(CoreEvent::LoggedOut);
                    self.emit(CoreEvent::Error {
                        world: None,
                        error: err,
                    });
                }
                Err(err) => {
                    tracing::warn!(
                        error = %err,
                        "could not validate the GitHub session; keeping the cached one"
                    );
                }
            }
        }
        if self.inner.invite_auth.user().await.is_some() {
            match self.inner.invite_auth.validate().await {
                Ok(_) => {}
                Err(err) if err.kind == ErrorKind::Auth => {
                    tracing::warn!(
                        error = %err,
                        "the private invite session was rejected; it has been cleared"
                    );
                }
                Err(err) => {
                    tracing::warn!(
                        error = %err,
                        "could not validate the private invite session; keeping the cached one"
                    );
                }
            }
        }
    }

    pub fn events(&self) -> broadcast::Receiver<CoreEvent> {
        self.inner.events.subscribe()
    }

    pub fn paths(&self) -> &DataPaths {
        &self.inner.paths
    }

    pub fn data_dir(&self) -> PathBuf {
        self.inner.paths.root().to_path_buf()
    }

    pub async fn health(&self) -> CoreHealth {
        let config = self.inner.config.read().await.clone();
        let identity = self.identity().await.ok();
        CoreHealth {
            git_version: self.inner.git_version.read().await.clone(),
            git_error: self.inner.git_error.read().await.clone(),
            github_configured: self.inner.auth.configured(),
            user: self.inner.auth.user().await,
            invite_configured: self.inner.invite_auth.configured(),
            invite_user: self.inner.invite_auth.user().await,
            data_dir: self.inner.paths.root().to_path_buf(),
            device_name: config.device_name,
            iroh_id: identity.as_ref().map(|i| i.public_id()),
            iroh_error: self.inner.iroh_error.read().await.clone(),
        }
    }

    pub async fn config(&self) -> DeviceConfig {
        self.inner.config.read().await.clone()
    }

    pub async fn save_config(&self, config: DeviceConfig) -> Result<()> {
        config.save(&self.inner.paths)?;
        *self.inner.config.write().await = config;
        Ok(())
    }

    pub async fn set_prefs(&self, world: &str, prefs: WorldPrefs) -> Result<()> {
        let mut config = self.inner.config.read().await.clone();
        config.set_prefs(world, prefs);
        self.save_config(config).await
    }

    pub async fn versions(&self, include_snapshots: bool) -> Result<Vec<VersionEntry>> {
        let result = self.inner.mojang.versions(include_snapshots).await?;
        if result.from_cache {
            self.emit(CoreEvent::Warning {
                world: None,
                message: "Offline: using the cached official version list.".into(),
            });
        }
        Ok(result.versions)
    }

    pub async fn set_snapshots(&self, include: bool) -> Result<()> {
        let mut config = self.inner.config.read().await.clone();
        config.include_snapshots = include;
        self.save_config(config).await
    }

    /// Begin a GitHub App device flow without waiting. The UI owns the wait so it can show a
    /// countdown and regenerate an expired code.
    pub async fn start_login(&self) -> Result<DeviceCode> {
        if !self.inner.auth.configured() {
            return Err(Error::github_not_configured());
        }
        if self.inner.auth.user().await.is_some() {
            return Err(Error::auth("You are already signed in to GitHub."));
        }
        self.inner.auth.start_device_flow().await
    }

    /// Wait for one device code to finish (authorized, denied, or expired).
    pub async fn wait_login(&self, device: &DeviceCode) -> Result<LoginWait> {
        self.inner.auth.wait_for_login(device).await
    }

    /// Blocking-friendly convenience used by the Rune frontend: start a flow, wait, and emit
    /// events. The GPUI app uses start_login/wait_login directly instead.
    pub async fn login(&self) -> Result<DeviceCode> {
        let device = self.start_login().await?;
        let core = self.clone();
        let device_for_task = device.clone();
        tokio::spawn(async move {
            match core.wait_login(&device_for_task).await {
                Ok(LoginWait::Authorized {
                    user,
                    used_fallback_store,
                }) => {
                    core.emit(CoreEvent::LoggedIn { login: user });
                    if used_fallback_store {
                        core.emit(CoreEvent::Error {
                            world: None,
                            error: Error::config(
                                "Your OS keychain was unavailable, so the GitHub token was saved in a private local file.",
                            )
                            .with_action(format!(
                                "Keep {} safe, or install a Secret Service/keychain and sign in again.",
                                core.inner.paths.secrets_file().display()
                            )),
                        });
                    }
                    let _ = core.discover_worlds().await;
                    let _ = core.refresh_invites().await;
                }
                Ok(LoginWait::Denied) => core.emit(CoreEvent::Error {
                    world: None,
                    error: Error::auth("GitHub sign-in was cancelled. Try again."),
                }),
                Ok(LoginWait::Expired) => core.emit(CoreEvent::Error {
                    world: None,
                    error: Error::auth("GitHub sign-in expired. Try again."),
                }),
                Err(err) => core.emit(CoreEvent::Error {
                    world: None,
                    error: err,
                }),
            }
        });
        Ok(device)
    }

    pub async fn logout(&self) -> Result<()> {
        if !self.inner.servers.lock().await.is_empty() {
            return Err(Error::conflict(
                "Stop hosting before signing out; the world still needs to be pushed and unlocked.",
            ));
        }
        self.stop_all_bridges().await;
        // Clear both local sessions even if one of them fails, so sign-out never leaves the other
        // token behind. The GitHub-side authorization is not revoked (no client secret is used).
        let main = self.inner.auth.logout().await;
        let invite = self.inner.invite_auth.logout().await;
        main?;
        if let Err(err) = invite {
            tracing::warn!(error = %err, "could not clear the invitation session");
        }
        self.warn_tests_only("logged out");
        self.emit(CoreEvent::LoggedOut);
        Ok(())
    }

    pub async fn user(&self) -> Option<GithubUser> {
        self.inner.auth.user().await
    }

    pub async fn pending_invites(&self) -> Result<Vec<PendingInvite>> {
        let api = self.invite_api().await?;
        let mut invites = api.pending_invitations().await?;
        invites.retain(|invite| {
            invite
                .repo_full_name
                .rsplit('/')
                .next()
                .map(repo_name_is_syncraft)
                .unwrap_or(false)
        });
        Ok(invites)
    }

    pub async fn accept_invite(&self, invite: &PendingInvite) -> Result<AcceptInviteResult> {
        let api = self.invite_api().await?;
        let owner = invite
            .repo_full_name
            .split_once('/')
            .map(|(owner, _)| owner)
            .unwrap_or(&invite.owner);
        let repo = invite.repo_full_name.rsplit('/').next().unwrap_or_default();
        if !repo_name_is_syncraft(repo) {
            return Err(Error::github(
                "Syncraft will not accept an invitation to a repository it did not create.",
            ));
        }
        match crate::github::invites::accept_invitation(&api, invite.id, owner, repo, false).await?
        {
            AcceptOutcome::AcceptedByApi => {
                let record = self.import_repo(&invite.repo_full_name).await?;
                Ok(AcceptInviteResult {
                    world: Some(record),
                    needs_browser: false,
                    browser_url: None,
                    message: "Invitation accepted.".into(),
                })
            }
            AcceptOutcome::NeedsBrowser { url } => {
                // The invitation may already have been accepted via email/GitHub while the app
                // was open. If the collaborator permission is visible, finish in-app.
                match self.import_repo(&invite.repo_full_name).await {
                    Ok(record) => Ok(AcceptInviteResult {
                        world: Some(record),
                        needs_browser: false,
                        browser_url: None,
                        message: "Invitation accepted.".into(),
                    }),
                    Err(_) => Ok(AcceptInviteResult {
                        world: None,
                        needs_browser: true,
                        browser_url: Some(url),
                        message: "GitHub did not allow the app to accept this invitation. Accept it in your browser, then press I accepted.".into(),
                    }),
                }
            }
        }
    }

    /// Whether the classic OAuth app for private invitation sync is configured.
    pub async fn invite_configured(&self) -> bool {
        self.inner.invite_auth.configured()
    }

    /// The account the invitation OAuth token belongs to, if any.
    pub async fn invite_user(&self) -> Option<GithubUser> {
        self.inner.invite_auth.user().await
    }

    /// Start the `repo:invite` device flow (separate from the GitHub App sign-in).
    pub async fn start_invite_login(&self) -> Result<DeviceCode> {
        if !self.inner.invite_auth.configured() {
            return Err(Error::github_not_configured().with_action(
                "Register a classic OAuth app with Device Flow and the repo:invite scope, then set SYNCRAFT_INVITE_CLIENT_ID or [github] invite_client_id in config/app.toml.",
            ));
        }
        self.inner.invite_auth.start_device_flow().await
    }

    /// Wait for the invitation device flow to finish. The caller decides whether to regenerate
    /// an expired code; a user's denial is reported separately.
    pub async fn wait_invite_login(&self, device: &DeviceCode) -> Result<LoginWait> {
        let outcome = self.inner.invite_auth.wait_for_login(device).await?;
        if let LoginWait::Authorized { user, .. } = &outcome {
            // Signing out (or switching accounts) while the code is pending must not resurrect the
            // invitation token after the flow completes.
            let current = self.user().await;
            if current
                .as_ref()
                .is_none_or(|app| !app.login.eq_ignore_ascii_case(&user.login))
            {
                let _ = self.inner.invite_auth.logout().await;
                return Ok(LoginWait::Denied);
            }
        }
        if matches!(
            outcome,
            LoginWait::Authorized {
                used_fallback_store: true,
                ..
            }
        ) {
            self.emit(CoreEvent::Error {
                world: None,
                error: Error::config(
                    "Your OS keychain was unavailable, so the invitation token was saved in a private local file.",
                )
                .with_action(format!(
                    "Keep {} safe, or install a Secret Service/keychain and reconnect private invites.",
                    self.inner.paths.secrets_file().display()
                )),
            });
        }
        Ok(outcome)
    }

    pub async fn logout_invite_auth(&self) -> Result<()> {
        self.inner.invite_auth.logout().await
    }

    /// Requests this device fetched from a friend's invite link, oldest first.
    pub async fn incoming_invites(&self) -> Vec<IncomingInvite> {
        self.inner.incoming_invites.read().await.clone()
    }

    /// Resolve a pasted `syncraft:invite/...` link by asking the host over iroh. The result is only
    /// a notification; nothing is joined until the friend accepts on GitHub and `import_repo`
    /// verifies `syncraft.toml`.
    pub async fn fetch_incoming_invite(&self, link: &str) -> Result<IncomingInvite> {
        let invite = invite::fetch_invite(link).await?;
        let repo = invite.repo_full_name.rsplit('/').next().unwrap_or_default();
        if !repo_name_is_syncraft(repo) {
            return Err(Error::github(
                "Syncraft only accepts invitations to repositories named syncraft-*.",
            ));
        }
        let mut pending = self.inner.incoming_invites.write().await;
        pending.retain(|existing| existing.repo_full_name != invite.repo_full_name);
        pending.push(invite.clone());
        write_incoming_invites(&self.inner.paths, &pending)?;
        Ok(invite)
    }

    pub async fn dismiss_incoming_invite(&self, repo_full_name: &str) {
        let mut pending = self.inner.incoming_invites.write().await;
        pending.retain(|invite| invite.repo_full_name != repo_full_name);
        if let Err(err) = write_incoming_invites(&self.inner.paths, &pending) {
            tracing::warn!(error = %err, "could not persist incoming invites");
        }
    }

    /// Cheap single-shot check used while waiting for the friend to accept on GitHub.
    pub async fn probe_invite_repo(&self, full_name: &str) -> Result<bool> {
        let api = self.api().await?;
        match api.verify_syncraft_repo(full_name).await {
            Ok(Some(_)) => Ok(true),
            Ok(None) => Ok(false),
            Err(err) if matches!(err.status, Some(401 | 403 | 404)) => Ok(false),
            Err(err) => Err(err),
        }
    }

    /// Use after the browser fallback has been accepted.
    pub async fn import_repo(&self, full_name: &str) -> Result<WorldRecord> {
        let user = self.user().await.ok_or_else(Error::not_signed_in)?;
        let repo_name = full_name.rsplit('/').next().unwrap_or_default();
        if !repo_name_is_syncraft(repo_name) {
            return Err(Error::github(
                "Syncraft only joins repositories named syncraft-*.",
            ));
        }
        let api = self.api().await?;
        let mut config = None;
        let mut last_error = None;
        for attempt in 0..8 {
            match api.verify_syncraft_repo(full_name).await {
                Ok(Some(value)) => {
                    config = Some(value);
                    break;
                }
                Ok(None) => {
                    return Err(Error::github(
                        "That repository is not a Syncraft world (missing syncraft.toml or wrong name).",
                    ));
                }
                Err(err) => {
                    last_error = Some(err);
                    if attempt < 7 {
                        tokio::time::sleep(Duration::from_secs(2)).await;
                    }
                }
            }
        }
        let config = config.ok_or_else(|| {
            last_error.unwrap_or_else(|| {
                Error::github("GitHub has not granted access to the repository yet.").with_action(
                    "Accept the invitation in your browser, wait a moment, then retry.",
                )
            })
        })?;
        if !config.is_member(&user.login) {
            return Err(Error::conflict(
                "The invitation is accepted, but your GitHub user is not in syncraft.toml. Ask the host to add you.",
            ));
        }
        self.ensure_remote_unlocked(full_name).await?;
        let identity_id = self.identity_id_optional().await.unwrap_or_default();
        update_my_member(
            &self.remote_world().await?,
            full_name,
            &user.login,
            &identity_id,
        )
        .await?;
        let (owner, repo_name) = full_name
            .split_once('/')
            .ok_or_else(|| Error::invalid("Repository name is malformed."))?;
        let remote_state = read_join_state(&self.remote_world().await?, full_name).await;
        let config = remote_state.config.clone().unwrap_or(config);
        let record = WorldRecord {
            repo_name: repo_name.to_string(),
            repo_full_name: full_name.to_string(),
            owner: owner.to_string(),
            name: config.name,
            minecraft_version: config.minecraft_version,
            added_at: Utc::now(),
        };
        self.index_upsert(record.clone()).await?;
        // The acceptance just wrote this device's iroh id; keep the join cache fresh so the
        // Members list does not show "Waiting for app" until the next remote poll.
        self.inner
            .join_cache
            .lock()
            .await
            .insert(record.repo_name.clone(), remote_state);
        self.emit(CoreEvent::WorldsChanged);
        self.dismiss_incoming_invite(full_name).await;
        Ok(record)
    }

    pub async fn list_worlds(&self) -> Vec<WorldCard> {
        let records = self.inner.index.read().await.worlds.clone();
        let servers = self.inner.last_server.read().await.clone();
        let clients = self.inner.clients.lock().await.clone();
        let cache = self.inner.join_cache.lock().await.clone();
        let mut cards = Vec::new();
        for mut record in records {
            let dir = self.world_dir(&record).ok();
            let local_config = dir
                .as_ref()
                .and_then(|d| WorldConfig::load(&d.join("syncraft.toml")).ok());
            let remote_config = cache.get(&record.repo_name).and_then(|c| c.config.clone());
            let config = remote_config.or(local_config);
            if let Some(config) = &config {
                if !config.name.trim().is_empty() {
                    record.name = config.name.clone();
                }
                if !config.minecraft_version.trim().is_empty() {
                    record.minecraft_version = config.minecraft_version.clone();
                }
            }
            let local_lock = dir
                .as_ref()
                .and_then(|d| LockFile::load(&d.join("host.lock.json")).ok().flatten());
            let remote_lock = cache.get(&record.repo_name).and_then(|c| c.lock.clone());
            let server = servers.get(&record.repo_name).cloned().unwrap_or_default();
            let local_copy = dir
                .as_ref()
                .map(|d| d.join(".git").exists())
                .unwrap_or(false);
            let _ = clients.get(&record.repo_name);
            cards.push(WorldCard {
                record,
                config,
                lock: remote_lock.or(local_lock),
                local_copy,
                server,
            });
        }
        cards
    }

    pub async fn world_state(&self, world: &str) -> Result<WorldState> {
        self.world_state_inner(world, false).await
    }

    pub async fn refresh_world_state(&self, world: &str) -> Result<WorldState> {
        self.world_state_inner(world, true).await
    }

    async fn world_state_inner(&self, world: &str, force: bool) -> Result<WorldState> {
        let mut record = self.record(world).await?;
        let dir = self.world_dir(&record)?;
        let local_copy = dir.join(".git").exists();
        let mut local_config = None;
        let mut local_lock = None;
        let mut sync = SyncStatus::default();
        if local_copy {
            let repo = self.world_git(&record, self.git_auth().await.ok());
            let mut detail = None;
            if force && let Err(err) = repo.fetch().await {
                tracing::debug!(error = %err, "could not fetch while refreshing the world state");
                detail =
                    Some("Could not check GitHub. The counts are from the last fetch.".to_string());
            }
            local_config = WorldConfig::load(&dir.join("syncraft.toml")).ok();
            local_lock = repo.read_lock().await.unwrap_or(None);
            let clean = repo.is_clean().await.unwrap_or(false);
            let (ahead, behind) = repo.ahead_behind().await.unwrap_or((0, 0));
            sync = SyncStatus {
                has_clone: true,
                clean,
                ahead,
                behind,
                branch: repo.current_branch().await.ok(),
                last_commit: repo.last_commit().await,
                detail,
            };
        }
        let mut remote_config = None;
        let mut remote_lock = None;
        let mut remote_error = None;
        if self.user().await.is_some()
            && let Ok(state) = self.remote_join_state(&record, force).await
        {
            remote_config = state.config;
            remote_lock = state.lock;
            remote_error = state.error;
        }
        let hosting = self.inner.servers.lock().await.contains_key(world);
        let lock = if hosting {
            local_lock.clone()
        } else {
            remote_lock.or(local_lock.clone())
        };
        // Membership and the other repo-level fields live in `syncraft.toml`. The remote copy is
        // authoritative when it is reachable: member edits go through the Contents API, and a
        // local clone can stay one commit behind until its next fetch.
        let config = remote_config.or(local_config).ok_or_else(|| {
            Error::not_ready(format!(
                "Could not read syncraft.toml for {}. {}",
                record.name,
                remote_error.unwrap_or_default()
            ))
        })?;
        record.name = config.name.clone();
        record.minecraft_version = config.minecraft_version.clone();
        let server = self
            .inner
            .last_server
            .read()
            .await
            .get(world)
            .cloned()
            .unwrap_or_default();
        let clients = self.inner.clients.lock().await;
        let bridge_location = clients.get(world).map(|b| b.address()).or_else(|| {
            lock.as_ref().map(|_| {
                let prefs = self
                    .inner
                    .config
                    .try_read()
                    .ok()
                    .map(|c| c.prefs(world))
                    .unwrap_or_default();
                format!("localhost:{}", prefs.bridge_port.unwrap_or(25565))
            })
        });
        Ok(WorldState {
            record,
            config,
            lock,
            server,
            sync,
            bridge_location,
            local_copy,
        })
    }

    pub async fn create_world(
        &self,
        name: &str,
        version: &str,
        ram_mb: u32,
    ) -> Result<WorldRecord> {
        self.create_world_with_settings(name, version, ram_mb, NewWorldSettings::default())
            .await
    }

    pub async fn create_world_with_settings(
        &self,
        name: &str,
        version: &str,
        ram_mb: u32,
        settings: NewWorldSettings,
    ) -> Result<WorldRecord> {
        if ram_mb < 512 {
            return Err(Error::invalid("Give the server at least 512 MB of RAM."));
        }
        validate_minecraft_version(version)?;
        settings.validate()?;
        let settings = NewWorldSettings {
            seed: settings.seed.trim().to_string(),
            ..settings
        };
        let repo_name = repo_name_for(name)?;
        self.emit_create_progress(&repo_name, 0.02, "Preparing the server runtime");
        if !self.inner.options.skip_runtime_download {
            self.emit_create_progress(&repo_name, 0.05, "Downloading the server runtime");
            let _ = self.ensure_runtime(version, Some(&repo_name)).await?;
        }
        self.emit_create_progress(
            &repo_name,
            0.50,
            "Runtime ready; creating the GitHub repository",
        );
        self.create_world_repository_with_settings(name, version, ram_mb, settings)
            .await
    }

    #[cfg_attr(not(test), allow(dead_code))]
    async fn create_world_repository(
        &self,
        name: &str,
        version: &str,
        ram_mb: u32,
    ) -> Result<WorldRecord> {
        self.create_world_repository_with_settings(
            name,
            version,
            ram_mb,
            NewWorldSettings::default(),
        )
        .await
    }

    async fn create_world_repository_with_settings(
        &self,
        name: &str,
        version: &str,
        ram_mb: u32,
        settings: NewWorldSettings,
    ) -> Result<WorldRecord> {
        let user = self.user().await.ok_or_else(Error::not_signed_in)?;
        if ram_mb < 512 {
            return Err(Error::invalid("Give the server at least 512 MB of RAM."));
        }
        validate_minecraft_version(version)?;
        settings.validate()?;
        let settings = NewWorldSettings {
            seed: settings.seed.trim().to_string(),
            ..settings
        };
        let repo_name = repo_name_for(name)?;
        if self.inner.index.read().await.get(&repo_name).is_some() {
            return Err(Error::conflict(format!(
                "You already have a world called {name}."
            )));
        }
        self.emit_create_progress(&repo_name, 0.55, "Creating the private GitHub repository");
        self.emit_progress(
            Some(&repo_name),
            "Creating private GitHub repository",
            None,
            None,
        );
        let api = self.api().await?;
        let repo = api
            .create_repo(&repo_name, &format!("Syncraft world: {name}"))
            .await?;
        api.ensure_repo_access(&repo).await?;
        self.emit_progress(
            Some(&repo_name),
            "Creating private GitHub repository",
            Some(1.0),
            None,
        );
        self.emit_create_progress(&repo_name, 0.68, "Repository created; writing world files");
        let mut config = WorldConfig::new_owned(name, version, &user.login);
        config.members[0].iroh_id = self.identity_id_optional().await.unwrap_or_default();
        let server_props = properties_text(&settings);
        let files: Vec<(&str, String, &str)> = vec![
            (
                "syncraft.toml",
                config.to_toml()?,
                "syncraft: initialize world",
            ),
            (
                "server.properties",
                server_props,
                "syncraft: initialize server settings",
            ),
            (
                ".gitattributes",
                crate::models::GITATTRIBUTES.to_string(),
                "syncraft: never rewrite line endings",
            ),
            (
                ".gitignore",
                crate::models::GITIGNORE.to_string(),
                "syncraft: ignore generated server files",
            ),
        ];
        for (path, content, message) in files {
            api.put_file(
                &repo.full_name,
                path,
                message,
                content.as_bytes(),
                None,
                None,
            )
            .await?;
        }
        self.emit_create_progress(&repo_name, 0.90, "World files uploaded; finalizing");
        let record = WorldRecord {
            repo_name: repo.name.clone(),
            repo_full_name: repo.full_name.clone(),
            owner: repo.owner.login.clone(),
            name: name.to_string(),
            minecraft_version: version.to_string(),
            added_at: Utc::now(),
        };
        self.index_upsert(record.clone()).await?;
        self.set_world_ram(&repo.name, ram_mb).await?;
        self.emit(CoreEvent::WorldsChanged);
        self.emit_create_progress(&repo_name, 0.97, "Saving world settings");
        self.emit_progress(Some(&repo_name), "World created", Some(1.0), None);
        self.emit_create_progress(&repo_name, 1.0, "World created");
        Ok(record)
    }

    /// Add a world from a GitHub repository.
    ///
    /// - A repository **owned by the signed-in user** is adopted in place: Syncraft makes it
    ///   private, renames it to `syncraft-<slug>` when the world name differs, and pushes the world
    ///   metadata. No second repository is created.
    /// - A **public** repository owned by someone else is cloned and copied into a new private
    ///   `syncraft-<slug>` repository. The source is never renamed or modified, so any public
    ///   Minecraft server repository can be imported.
    /// - A **private** repository owned by someone else is refused.
    ///
    /// `version` is only a fallback when the repository has no `syncraft.toml`.
    pub async fn add_world_from_github_repo(
        &self,
        name: &str,
        version: &str,
        ram_mb: u32,
        settings: NewWorldSettings,
        repo_input: &str,
    ) -> Result<WorldRecord> {
        if ram_mb < 512 {
            return Err(Error::invalid("Give the server at least 512 MB of RAM."));
        }
        settings.validate()?;
        let user = self.user().await.ok_or_else(Error::not_signed_in)?;
        let (owner, source_name) = parse_github_repo_input(repo_input)?;
        let source_full_name = format!("{owner}/{source_name}");
        let source_repo = self
            .api()
            .await?
            .repo(&source_full_name)
            .await
            .map_err(|err| {
                let mut mapped = Error::github(format!(
                    "Syncraft could not read {source_full_name}: {}",
                    err.message
                ));
                if err.status == Some(404) {
                    mapped = mapped.with_action(
                        "Check the repository URL. For a private repository, install the Syncraft GitHub App on its owner and include the repository.",
                    );
                }
                mapped
            })?;

        let owned_by_user = source_repo.owner.login.eq_ignore_ascii_case(&user.login);
        if owned_by_user {
            self.adopt_owned_repo(&user, &source_repo, name, version, ram_mb, settings)
                .await
        } else if source_repo.private {
            Err(Error::auth(format!(
                "{} is a private repository owned by {}. Syncraft can adopt a repository in place only when it belongs to the signed-in account.",
                source_repo.full_name, source_repo.owner.login
            ))
            .with_action(
                "Ask the owner for an invitation, or make the repository public and link it again to import a copy.",
            ))
        } else {
            self.import_public_repo(&user, &source_repo, name, version, ram_mb, settings)
                .await
        }
    }

    /// Adopt a repository owned by the signed-in user in place. A public repository is made
    /// private; a repository whose name differs from the world slug is renamed to
    /// `syncraft-<slug>`. It is then cloned into the app directory and given the Syncraft metadata.
    /// No second GitHub repository is created.
    #[allow(clippy::too_many_arguments)]
    async fn adopt_owned_repo(
        &self,
        user: &GithubUser,
        source_repo: &RepoInfo,
        name: &str,
        version: &str,
        ram_mb: u32,
        settings: NewWorldSettings,
    ) -> Result<WorldRecord> {
        let api = self.api().await?;
        let source_full_name = source_repo.full_name.clone();
        if let Some(permissions) = &source_repo.permissions
            && !permissions.push
        {
            return Err(Error::auth(format!(
                "Syncraft can see {source_full_name} but does not have write access."
            ))
            .with_action(
                "Include the repository in the Syncraft GitHub App installation, then link it again.",
            ));
        }

        // A repository that already has a world keeps its display name when the user leaves the
        // field empty; the repo slug is only the fallback. Do not spend an extra Contents call when
        // the user typed a name.
        let requested_name = if name.trim().is_empty() {
            match api.get_file(&source_full_name, "syncraft.toml", None).await {
                Ok(Some(file)) => {
                    let text = String::from_utf8(file.decode()?)
                        .map_err(|_| Error::github("syncraft.toml is not valid UTF-8."))?;
                    WorldConfig::parse(&text)?.name
                }
                Ok(None) => String::new(),
                Err(err) => return Err(err),
            }
        } else {
            name.to_string()
        };
        let display_name = world_name_or_default(&requested_name, &source_repo.name);
        let target_repo_name = repo_name_for(&display_name)?;
        self.ensure_new_world_name_available(&target_repo_name, &source_full_name)
            .await?;

        let dest = self.inner.paths.world_dir(&target_repo_name);
        ensure_empty_destination(&dest)?;

        self.emit_add_progress(&target_repo_name, 0.05, "Cloning the GitHub repository");
        let auth = self.git_auth().await?;
        let source_url = self.remote_url(&source_repo.full_name);
        let mut clone =
            match WorldGit::clone(self.inner.git.clone(), &source_url, &dest, Some(auth)).await {
                Ok(clone) => clone,
                Err(err) => {
                    remove_local_copy(&dest).await;
                    return Err(err);
                }
            };

        let config_path = dest.join("syncraft.toml");
        let mut config = match WorldConfig::load(&config_path) {
            Ok(config) => config,
            Err(_) if !config_path.exists() => {
                WorldConfig::new_owned(&display_name, version.trim(), &user.login)
            }
            Err(err) => {
                remove_local_copy(&dest).await;
                return Err(err.with_action(
                    "Fix or remove syncraft.toml in the repository, then link it again.",
                ));
            }
        };
        if config.minecraft_version.trim().is_empty() {
            config.minecraft_version = version.trim().to_string();
        }
        if config.minecraft_version.trim().is_empty() {
            remove_local_copy(&dest).await;
            return Err(Error::invalid(
                "This repository has no Minecraft version. Add one to syncraft.toml or choose a version in Syncraft.",
            ));
        }
        config.name = display_name.clone();
        if !config.is_member(&user.login) {
            config.members.push(Member {
                github: user.login.clone(),
                iroh_id: self.identity_id_optional().await.unwrap_or_default(),
            });
        }
        let final_version = config.minecraft_version.clone();
        if let Err(err) = config.validate() {
            remove_local_copy(&dest).await;
            return Err(err.with_action("Fix syncraft.toml in the repository, then link it again."));
        }

        // Check the lock while the clone still points at the original repository, so a locked
        // world is refused before Syncraft renames anything on GitHub.
        let branch = match clone.current_branch().await {
            Ok(branch) => branch,
            Err(_) => {
                if let Err(err) = clone
                    .run_checked(&["checkout".into(), "-b".into(), "main".into()])
                    .await
                {
                    remove_local_copy(&dest).await;
                    return Err(err);
                }
                "main".to_string()
            }
        };
        if let Err(err) = self
            .ensure_no_host_lock(&clone, &branch, "Linking the world")
            .await
        {
            remove_local_copy(&dest).await;
            return Err(err);
        }

        if !self.inner.options.skip_runtime_download {
            self.emit_add_progress(&target_repo_name, 0.25, "Downloading the server runtime");
            if let Err(err) = self
                .ensure_runtime(&final_version, Some(&target_repo_name))
                .await
            {
                remove_local_copy(&dest).await;
                return Err(err);
            }
        }

        self.emit_add_progress(&target_repo_name, 0.45, "Updating the GitHub repository");
        let needs_update =
            !source_repo.name.eq_ignore_ascii_case(&target_repo_name) || !source_repo.private;
        let renamed = if needs_update {
            match api
                .update_repo(&source_repo.full_name, &target_repo_name, true)
                .await
            {
                Ok(repo) => repo,
                Err(err) => {
                    remove_local_copy(&dest).await;
                    return Err(err);
                }
            }
        } else {
            source_repo.clone()
        };
        if !renamed.name.eq_ignore_ascii_case(&target_repo_name) {
            remove_local_copy(&dest).await;
            return Err(Error::github(format!(
                "GitHub did not rename the repository to {target_repo_name}. Rename it manually, then link it again."
            )));
        }
        if let Err(err) = clone.set_remote(&self.remote_url(&renamed.full_name)).await {
            remove_local_copy(&dest).await;
            return Err(err);
        }

        if let Err(err) = write_world_metadata(&dest, &config, &settings) {
            remove_local_copy(&dest).await;
            return Err(err);
        }

        self.emit_add_progress(&target_repo_name, 0.80, "Publishing the world settings");
        let commit = async {
            clone.add_all().await?;
            if clone.has_staged_changes().await? {
                self.ensure_pushable(&target_repo_name, &clone)?;
                clone.commit("syncraft: adopt existing world").await?;
                clone.push().await?;
            }
            Ok::<(), Error>(())
        }
        .await;
        if let Err(err) = commit {
            remove_local_copy(&dest).await;
            return Err(err);
        }

        let record = WorldRecord {
            repo_name: target_repo_name.clone(),
            repo_full_name: format!("{}/{}", renamed.owner.login, target_repo_name),
            owner: renamed.owner.login.clone(),
            name: display_name,
            minecraft_version: final_version,
            added_at: Utc::now(),
        };
        self.index_upsert(record.clone()).await?;
        self.set_world_ram(&record.repo_name, ram_mb).await?;
        self.emit(CoreEvent::WorldsChanged);
        self.emit_add_progress(&target_repo_name, 1.0, "World added");
        Ok(record)
    }

    /// Import a public repository by cloning it to a staging folder and copying its world data into
    /// a new private `syncraft-<slug>` repository. The public source is left untouched.
    #[allow(clippy::too_many_arguments)]
    async fn import_public_repo(
        &self,
        user: &GithubUser,
        source_repo: &RepoInfo,
        name: &str,
        version: &str,
        ram_mb: u32,
        settings: NewWorldSettings,
    ) -> Result<WorldRecord> {
        let staging = self
            .inner
            .paths
            .cache_dir()
            .join(format!("public-import-{}", uuid::Uuid::new_v4()));
        self.emit_add_progress(&source_repo.name, 0.02, "Cloning the public repository");
        let auth = self.git_auth().await?;
        let source_url = self.remote_url(&source_repo.full_name);
        if let Err(err) =
            WorldGit::clone(self.inner.git.clone(), &source_url, &staging, Some(auth)).await
        {
            remove_local_copy(&staging).await;
            return Err(err);
        }

        let result = async {
            let (copy_source, is_save) = resolve_import_source(&staging)?;
            let source_config_path = copy_source.join("syncraft.toml");
            let source_config = if source_config_path.exists() {
                Some(WorldConfig::load(&source_config_path)?)
            } else {
                None
            };
            let requested_name = if name.trim().is_empty() {
                source_config
                    .as_ref()
                    .map(|config| config.name.clone())
                    .unwrap_or_default()
            } else {
                name.to_string()
            };
            let display_name = world_name_or_default(&requested_name, &source_repo.name);
            let final_version = source_config
                .as_ref()
                .map(|config| config.minecraft_version.trim().to_string())
                .filter(|version| !version.is_empty())
                .unwrap_or_else(|| version.trim().to_string());
            if final_version.is_empty() {
                return Err(Error::invalid(
                    "This repository has no Minecraft version. Choose one in Syncraft.",
                ));
            }
            self.create_world_from_folder(
                &display_name,
                &final_version,
                ram_mb,
                &settings,
                &copy_source,
                is_save,
                FolderCopy::WorldDataOnly,
                &user.login,
            )
            .await
        }
        .await;
        remove_local_copy(&staging).await;
        result
    }

    /// Import a local Minecraft world save (the folder with `level.dat`) or an existing server
    /// folder. Syncraft copies the folder into its data directory, creates a private
    /// `syncraft-<slug>` repository, and pushes the copy. The original folder is not changed.
    pub async fn add_world_from_directory(
        &self,
        name: &str,
        version: &str,
        ram_mb: u32,
        settings: NewWorldSettings,
        source_dir: &Path,
    ) -> Result<WorldRecord> {
        if ram_mb < 512 {
            return Err(Error::invalid("Give the server at least 512 MB of RAM."));
        }
        let version = version.trim();
        if version.is_empty() {
            return Err(Error::invalid(
                "Choose a Minecraft version for this folder.",
            ));
        }
        validate_minecraft_version(version)?;
        settings.validate()?;
        let user = self.user().await.ok_or_else(Error::not_signed_in)?;
        let source = source_dir.canonicalize().map_err(|err| {
            Error::storage(format!("Could not open {}: {err}", source_dir.display()))
                .with_action("Choose an existing folder on this device.")
        })?;
        if !source.is_dir() {
            return Err(Error::invalid("That path is not a folder."));
        }
        let (copy_source, is_save) = resolve_import_source(&source)?;
        let source_config_path = copy_source.join("syncraft.toml");
        let source_config = if source_config_path.exists() {
            Some(WorldConfig::load(&source_config_path)?)
        } else {
            None
        };
        let requested_name = if name.trim().is_empty() {
            source_config
                .as_ref()
                .map(|config| config.name.clone())
                .unwrap_or_default()
        } else {
            name.to_string()
        };
        let display_name = world_name_or_default(&requested_name, &folder_name(&copy_source));
        self.create_world_from_folder(
            &display_name,
            version,
            ram_mb,
            &settings,
            &copy_source,
            is_save,
            FolderCopy::WholeServer,
            &user.login,
        )
        .await
    }

    /// Create the private repository and publish a folder into it. The caller decides whether the
    /// copy is a whole user-chosen server folder or only world data from a public repository.
    #[allow(clippy::too_many_arguments)]
    async fn create_world_from_folder(
        &self,
        display_name: &str,
        version: &str,
        ram_mb: u32,
        settings: &NewWorldSettings,
        source: &Path,
        is_save: bool,
        copy: FolderCopy,
        owner_login: &str,
    ) -> Result<WorldRecord> {
        let target_repo_name = repo_name_for(display_name)?;
        self.ensure_new_world_name_available(&target_repo_name, "")
            .await?;
        let dest = self.inner.paths.world_dir(&target_repo_name);
        ensure_empty_destination(&dest)?;
        if copy == FolderCopy::WholeServer {
            self.ensure_import_source_allowed(source, &dest)?;
            ensure_source_pushable(source)?;
        }

        if !self.inner.options.skip_runtime_download {
            self.emit_add_progress(&target_repo_name, 0.05, "Downloading the server runtime");
            self.ensure_runtime(version, Some(&target_repo_name))
                .await?;
        }

        self.emit_add_progress(
            &target_repo_name,
            0.30,
            "Creating the private GitHub repository",
        );
        let api = self.api().await?;
        let repo = api
            .create_repo(
                &target_repo_name,
                &format!("Syncraft world: {display_name}"),
            )
            .await?;
        if let Err(err) = api.ensure_repo_access(&repo).await {
            let _ = api.delete_repo(&repo.owner.login, &repo.name).await;
            return Err(err);
        }

        let record = match self
            .publish_directory_import(
                display_name,
                version,
                settings,
                source,
                &dest,
                &repo,
                is_save,
                owner_login,
                copy,
            )
            .await
        {
            Ok(record) => record,
            Err(err) => {
                remove_local_copy(&dest).await;
                let _ = api.delete_repo(&repo.owner.login, &repo.name).await;
                return Err(err);
            }
        };
        // The world is on GitHub now. A registration failure must not delete it: the next launch
        // discovers the local `syncraft.toml` and rebuilds the index from disk.
        self.index_upsert(record.clone()).await?;
        self.set_world_ram(&record.repo_name, ram_mb).await?;
        self.emit(CoreEvent::WorldsChanged);
        self.emit_add_progress(&record.repo_name, 1.0, "World added");
        Ok(record)
    }

    #[allow(clippy::too_many_arguments)]
    async fn publish_directory_import(
        &self,
        display_name: &str,
        version: &str,
        settings: &NewWorldSettings,
        source: &Path,
        dest: &Path,
        repo: &RepoInfo,
        is_save: bool,
        owner_login: &str,
        copy: FolderCopy,
    ) -> Result<WorldRecord> {
        self.emit_add_progress(&repo.name, 0.40, "Preparing the local copy");
        let auth = self.git_auth().await?;
        let url = self.remote_url(&repo.full_name);
        let clone = WorldGit::clone(self.inner.git.clone(), &url, dest, Some(auth)).await?;

        self.emit_add_progress(&repo.name, 0.55, "Copying the folder into Syncraft");
        let source = source.to_path_buf();
        let target = dest.to_path_buf();
        let (files, _bytes) =
            tokio::task::spawn_blocking(move || copy_world_tree(&source, &target, is_save, copy))
                .await
                .map_err(|err| {
                    Error::storage(format!("The folder copy was interrupted: {err}"))
                })??;
        if files == 0 {
            return Err(Error::invalid("No Minecraft world files were found to add.").with_action(
                "Choose a save folder with level.dat, a server folder with world/, or a repository that contains one.",
            ));
        }

        let config_path = dest.join("syncraft.toml");
        let mut config = if config_path.exists() {
            WorldConfig::load(&config_path)?
        } else {
            WorldConfig::new_owned(display_name, version, owner_login)
        };
        config.name = display_name.to_string();
        config.minecraft_version = version.to_string();
        make_config_owner(&mut config, owner_login, self.identity_id_optional().await);
        config.validate()?;
        write_world_metadata(dest, &config, settings)?;

        let branch = match clone.current_branch().await {
            Ok(branch) => branch,
            Err(_) => {
                clone
                    .run_checked(&["checkout".into(), "-b".into(), "main".into()])
                    .await?;
                "main".to_string()
            }
        };
        self.ensure_no_host_lock(&clone, &branch, "Adding the world")
            .await?;

        self.emit_add_progress(&repo.name, 0.85, "Uploading world files");
        clone.add_all().await?;
        if clone.has_staged_changes().await? {
            self.ensure_pushable(&repo.name, &clone)?;
            clone.commit("syncraft: import existing world").await?;
            clone.push().await?;
        }

        Ok(WorldRecord {
            repo_name: repo.name.clone(),
            repo_full_name: repo.full_name.clone(),
            owner: repo.owner.login.clone(),
            name: display_name.to_string(),
            minecraft_version: version.to_string(),
            added_at: Utc::now(),
        })
    }

    pub async fn delete_world(&self, world: &str) -> Result<()> {
        let record = self.record(world).await?;
        let dir = self.world_dir(&record)?;
        self.stop_before_delete(world, &dir).await?;
        let dir = self.world_dir(&record)?;
        if dir.exists() {
            verify_world_dir(&self.inner.paths, &dir)?;
            tokio::fs::remove_dir_all(&dir).await?;
        }
        let mut index = self.inner.index.write().await;
        index.remove(world);
        index.save(&self.inner.paths.index_file())?;
        drop(index);
        self.emit(CoreEvent::WorldsChanged);
        Ok(())
    }

    /// Read this device's `server.properties` for the world editor.
    pub async fn server_properties(&self, world: &str) -> Result<BTreeMap<String, String>> {
        let record = self.record(world).await?;
        let dir = self.world_dir(&record)?;
        if !dir.exists() {
            return Err(Error::conflict(
                "This world has no local copy yet. Host or join it before editing server properties.",
            ));
        }
        Ok(crate::server::props::read(&dir))
    }

    /// Merge validated `server.properties` values into this device's copy, commit that file, and
    /// push it when the world has a GitHub clone. The local edit survives a failed push; the returned
    /// error says so. The server must be stopped so the value applies on the next start.
    pub async fn set_server_properties(
        &self,
        world: &str,
        values: BTreeMap<String, String>,
    ) -> Result<ServerPropertiesSaved> {
        let record = self.record(world).await?;
        let dir = self.world_dir(&record)?;
        if !dir.exists() {
            return Err(Error::conflict(
                "This world has no local copy yet. Host or join it before editing server properties.",
            ));
        }
        if self.inner.servers.lock().await.contains_key(world) {
            return Err(Error::conflict(
                "Stop hosting before changing server properties.",
            ));
        }
        let mut supported = BTreeMap::new();
        for (key, value) in &values {
            if !SUPPORTED_SERVER_PROPERTIES.contains(&key.as_str()) {
                continue;
            }
            match key.as_str() {
                "difficulty" => {
                    if !matches!(value.as_str(), "peaceful" | "easy" | "normal" | "hard") {
                        return Err(Error::invalid(
                            "Difficulty must be peaceful, easy, normal or hard.",
                        ));
                    }
                }
                "gamemode" => {
                    if !matches!(
                        value.as_str(),
                        "survival" | "creative" | "adventure" | "spectator"
                    ) {
                        return Err(Error::invalid(
                            "Game mode must be survival, creative, adventure or spectator.",
                        ));
                    }
                }
                "max-players" => {
                    let n: u32 = value
                        .parse()
                        .map_err(|_| Error::invalid("Max players must be a number."))?;
                    if !(1..=1000).contains(&n) {
                        return Err(Error::invalid("Max players must be between 1 and 1000."));
                    }
                }
                "view-distance" | "simulation-distance" => {
                    let n: u32 = value
                        .parse()
                        .map_err(|_| Error::invalid("Distance must be a number."))?;
                    if !(2..=32).contains(&n) {
                        return Err(Error::invalid(
                            "View and simulation distances must be 2–32.",
                        ));
                    }
                }
                "online-mode"
                | "hardcore"
                | "pvp"
                | "allow-flight"
                | "spawn-monsters"
                | "spawn-animals"
                | "spawn-npcs"
                | "generate-structures"
                | "allow-nether"
                | "enable-command-block"
                | "force-gamemode"
                    if !matches!(value.as_str(), "true" | "false") =>
                {
                    return Err(Error::invalid(format!("{key} must be true or false.")));
                }
                "online-mode"
                | "hardcore"
                | "pvp"
                | "allow-flight"
                | "spawn-monsters"
                | "spawn-animals"
                | "spawn-npcs"
                | "generate-structures"
                | "allow-nether"
                | "enable-command-block"
                | "force-gamemode" => {}
                _ => {}
            }
            supported.insert(key.clone(), value.clone());
        }
        if supported.is_empty() && !values.is_empty() {
            return Err(Error::invalid(
                "No supported server properties were provided.",
            ));
        }
        let path = crate::server::props::properties_path(&dir);
        let before = std::fs::read(&path).unwrap_or_default();
        crate::server::props::merge(&dir, &supported)?;
        let after = std::fs::read(&path).unwrap_or_default();
        let file_changed = before != after;

        if !dir.join(".git").exists() {
            return Ok(ServerPropertiesSaved {
                changed: file_changed,
                pushed: false,
            });
        }

        let repo = self.world_git(&record, self.git_auth().await.ok());
        let branch = repo
            .current_branch()
            .await
            .map_err(|err| saved_properties_error("could not read the Git branch", err))?;
        repo.fetch()
            .await
            .map_err(|err| saved_properties_error("could not check GitHub", err))?;
        self.ensure_no_host_lock(&repo, &branch, "Saving server properties")
            .await
            .map_err(|err| saved_properties_error("the push was blocked", err))?;
        repo.add("server.properties")
            .await
            .map_err(|err| saved_properties_error("could not stage server.properties", err))?;
        let committed = if repo
            .has_staged_changes()
            .await
            .map_err(|err| saved_properties_error("could not inspect server.properties", err))?
        {
            repo.commit("syncraft: update server properties")
                .await
                .map_err(|err| saved_properties_error("could not commit server.properties", err))?;
            true
        } else {
            false
        };
        let (ahead, behind) = repo
            .ahead_behind()
            .await
            .map_err(|err| saved_properties_error("could not compare with GitHub", err))?;
        if behind > 0 {
            return Err(Error::conflict(
                "Server properties saved on this device, but GitHub has newer changes, so the property change was not pushed.",
            )
            .with_action(
                "Use Sync (rebase + push) under Settings → Local changes to publish it.",
            ));
        }
        let changed = file_changed || committed;
        if ahead == 0 {
            return Ok(ServerPropertiesSaved {
                changed,
                pushed: false,
            });
        }
        repo.push()
            .await
            .map_err(|err| saved_properties_error("the push did not finish", err))?;
        Ok(ServerPropertiesSaved {
            changed,
            pushed: true,
        })
    }

    /// Rename a world. The new name is stored in `syncraft.toml` and synced to every device. The
    /// GitHub repository keeps its current name; renaming it is a separate operation.
    pub async fn rename_world(&self, world: &str, name: &str) -> Result<RenameResult> {
        let name = name.trim();
        if name.is_empty() {
            return Err(Error::invalid("Give the server a name."));
        }
        if name.chars().count() > 64 {
            return Err(Error::invalid(
                "Server name must be 64 characters or fewer.",
            ));
        }
        let user = self.user().await.ok_or_else(Error::not_signed_in)?;
        let record = self.record(world).await?;
        if !user.login.eq_ignore_ascii_case(&record.owner) {
            return Err(Error::auth("Only the world owner can rename the server.")
                .with_action("Ask the owner to rename it, or create your own world."));
        }
        let new_repo_name = repo_name_for(name)?;
        let repo_rename_needed = !new_repo_name.eq_ignore_ascii_case(&record.repo_name);
        if !repo_rename_needed && record.name == name {
            return Ok(RenameResult {
                record,
                pushed: true,
                detail: None,
            });
        }
        if self.inner.servers.lock().await.contains_key(world) {
            return Err(Error::conflict("Stop hosting before renaming the server.")
                .with_action("Use Stop hosting on the Play tab, then rename the server."));
        }

        self.emit_rename_progress(&record.repo_name, 0.05, "Checking for local changes");
        let dir = self.world_dir(&record)?;
        let mut new_full_name = record.repo_full_name.clone();
        let mut new_owner = record.owner.clone();
        let mut pushed = true;
        let mut detail = None;

        if dir.join(".git").exists() {
            let auth = self.git_auth().await.ok();
            let mut repo = self.world_git(&record, auth.clone());
            repo.fetch().await?;
            let branch = repo.current_branch().await?;
            self.ensure_no_host_lock(&repo, &branch, "Renaming the server")
                .await?;
            let clean = repo.is_clean().await?;
            let (ahead, behind) = repo.ahead_behind().await?;
            if !clean || ahead > 0 || behind > 0 {
                return Err(Error::conflict(
                    "Resolve this device's local changes before renaming the server.",
                )
                .with_action(
                    "Use Sync (rebase + push) or Discard changes under Local changes, then rename the server.",
                ));
            }

            let config_path = dir.join("syncraft.toml");
            let old_config = WorldConfig::load(&config_path)?;
            let mut new_config = old_config.clone();
            new_config.name = name.to_string();
            if new_config.name != old_config.name {
                self.emit_rename_progress(&record.repo_name, 0.20, "Preparing the new name");
                new_config.save(&config_path)?;
            }

            let repo = if repo_rename_needed {
                let api = self.api().await?;
                let new_dir_path = self.inner.paths.world_dir(&new_repo_name);
                ensure_empty_destination(&new_dir_path)?;
                self.emit_rename_progress(
                    &record.repo_name,
                    0.40,
                    "Renaming the GitHub repository",
                );
                let renamed = match api
                    .update_repo(&record.repo_full_name, &new_repo_name, true)
                    .await
                {
                    Ok(repo) => repo,
                    Err(err) => {
                        let _ = old_config.save(&config_path);
                        return Err(err);
                    }
                };
                new_full_name = renamed.full_name.clone();
                new_owner = renamed.owner.login.clone();
                let new_url = self.remote_url(&new_full_name);
                if let Err(err) = repo.set_remote(&new_url).await {
                    let _ = old_config.save(&config_path);
                    let _ = api
                        .update_repo(&new_full_name, &record.repo_name, true)
                        .await;
                    return Err(err);
                }
                if new_dir_path.exists()
                    && let Err(err) = tokio::fs::remove_dir(&new_dir_path).await
                {
                    let _ = old_config.save(&config_path);
                    let _ = api
                        .update_repo(&new_full_name, &record.repo_name, true)
                        .await;
                    let _ = repo
                        .set_remote(&self.remote_url(&record.repo_full_name))
                        .await;
                    return Err(Error::storage(format!(
                        "Could not clear {} before moving the world: {err}",
                        new_dir_path.display()
                    )));
                }
                if let Err(err) = tokio::fs::rename(&dir, &new_dir_path).await {
                    let _ = old_config.save(&config_path);
                    let _ = api
                        .update_repo(&new_full_name, &record.repo_name, true)
                        .await;
                    let _ = repo
                        .set_remote(&self.remote_url(&record.repo_full_name))
                        .await;
                    return Err(Error::storage(format!(
                        "GitHub renamed the repository, but this device's folder could not be moved: {err}"
                    ))
                    .with_action(
                        "Rename the local world folder manually, or re-add the world from its new repository.",
                    ));
                }
                WorldGit::open(self.inner.git.clone(), &new_dir_path, &new_url, auth)
            } else {
                repo
            };

            self.emit_rename_progress(&new_repo_name, 0.65, "Committing the new name");
            let publish = async {
                repo.add("syncraft.toml").await?;
                if repo.has_staged_changes().await? {
                    repo.commit("syncraft: rename server").await?;
                    self.emit_rename_progress(&new_repo_name, 0.85, "Pushing to GitHub");
                    repo.push().await?;
                }
                Ok::<(), Error>(())
            }
            .await;
            if let Err(err) = publish {
                pushed = false;
                detail = Some(err.message);
            }
        } else {
            let api = self.api().await?;
            if api
                .get_file(&record.repo_full_name, "host.lock.json", None)
                .await?
                .is_some()
            {
                return Err(Error::conflict(
                    "Someone is hosting this world. Stop hosting before renaming the server.",
                )
                .with_action("Ask the host to stop, then retry."));
            }
            let Some(file) = api
                .get_file(&record.repo_full_name, "syncraft.toml", None)
                .await?
            else {
                return Err(Error::not_ready(
                    "This world's repository has no syncraft.toml.",
                ));
            };
            let sha = file.sha.clone();
            let text = String::from_utf8(file.decode()?)
                .map_err(|_| Error::github("syncraft.toml is not valid UTF-8."))?;
            let mut config = WorldConfig::parse(&text)?;
            if repo_rename_needed {
                self.emit_rename_progress(
                    &record.repo_name,
                    0.35,
                    "Renaming the GitHub repository",
                );
                let renamed = api
                    .update_repo(&record.repo_full_name, &new_repo_name, true)
                    .await?;
                new_full_name = renamed.full_name;
                new_owner = renamed.owner.login;
            }
            if config.name != name {
                config.name = name.to_string();
                self.emit_rename_progress(&new_repo_name, 0.60, "Updating syncraft.toml");
                if let Err(err) = api
                    .put_file(
                        &new_full_name,
                        "syncraft.toml",
                        "syncraft: rename server",
                        config.to_toml()?.as_bytes(),
                        Some(&sha),
                        None,
                    )
                    .await
                {
                    if repo_rename_needed {
                        let _ = api
                            .update_repo(&new_full_name, &record.repo_name, true)
                            .await;
                    }
                    return Err(err);
                }
            }
        }

        let updated = WorldRecord {
            repo_name: new_repo_name,
            repo_full_name: new_full_name,
            owner: new_owner,
            name: name.to_string(),
            minecraft_version: record.minecraft_version.clone(),
            added_at: record.added_at,
        };
        self.finalize_world_rename(&record, &updated).await?;
        self.emit_rename_progress(&updated.repo_name, 1.0, "Server renamed");
        Ok(RenameResult {
            record: updated,
            pushed,
            detail,
        })
    }

    /// Change the Minecraft version an existing world runs. The version lives in
    /// `syncraft.toml`, so every device receives it on its next fetch and the next host downloads
    /// the matching vanilla server jar and Java runtime. Any member (the owner or an invited host)
    /// may change it, only while nothing is hosting, and only when this device has no work that is
    /// not on GitHub yet.
    pub async fn change_world_version(
        &self,
        world: &str,
        version: &str,
    ) -> Result<VersionChangeResult> {
        let version = version.trim();
        validate_minecraft_version(version)?;
        let user = self.user().await.ok_or_else(Error::not_signed_in)?;
        let record = self.record(world).await?;
        if self.inner.servers.lock().await.contains_key(world) {
            return Err(
                Error::conflict("Stop hosting before changing the Minecraft version.")
                    .with_action("Use Stop hosting on the Play tab, then change the version."),
            );
        }

        let dir = self.world_dir(&record)?;
        let local_clone = dir.join(".git").exists();
        let api = if local_clone {
            None
        } else {
            Some(self.api().await?)
        };
        // Membership, not ownership, is the permission to host and therefore to move the world to
        // another server version. Read that membership from the copy this change will edit, after
        // the local clone is known to match GitHub, so a stale clone cannot reject an invited host.
        let mut repo = None;
        let mut remote_file = None;
        let mut config = if local_clone {
            let auth = self.git_auth().await.ok();
            let clone = self.world_git(&record, auth);
            clone.fetch().await?;
            let branch = clone.current_branch().await?;
            self.ensure_no_host_lock(&clone, &branch, "Changing the Minecraft version")
                .await?;
            let clean = clone.is_clean().await?;
            let (ahead, behind) = clone.ahead_behind().await?;
            if !clean || ahead > 0 || behind > 0 {
                return Err(Error::conflict(
                    "Resolve this device's local changes before changing the Minecraft version.",
                )
                .with_action(
                    "Use Sync (rebase + push) or Discard changes under Local changes, then retry.",
                ));
            }
            let config = WorldConfig::load(&dir.join("syncraft.toml"))?;
            repo = Some(clone);
            config
        } else {
            let api = api.as_ref().expect("join mode has a GitHub API");
            if api
                .get_file(&record.repo_full_name, "host.lock.json", None)
                .await?
                .is_some()
            {
                return Err(Error::conflict(
                    "Someone is hosting this world. Stop hosting before changing the Minecraft version.",
                )
                .with_action("Ask the host to stop, then retry."));
            }
            let file = api
                .get_file(&record.repo_full_name, "syncraft.toml", None)
                .await?
                .ok_or_else(|| Error::not_ready("This world's repository has no syncraft.toml."))?;
            let text = String::from_utf8(file.decode()?)
                .map_err(|_| Error::github("syncraft.toml is not valid UTF-8."))?;
            let config = WorldConfig::parse(&text)?;
            remote_file = Some(file);
            config
        };
        if !config.is_member(&user.login) {
            return Err(Error::auth(
                "Only members of this world can change the Minecraft version.",
            )
            .with_action("Ask the world owner for an invitation, then try again."));
        }

        self.emit_version_progress(&record.repo_name, 0.05, "Checking the Minecraft version");
        let details = self.inner.mojang.version_details(version).await?;
        self.emit_version_progress(
            &record.repo_name,
            0.20,
            "Minecraft {version} has a vanilla server",
        );
        if record.minecraft_version == version {
            self.emit_version_progress(&record.repo_name, 1.0, "Minecraft version unchanged");
            return Ok(VersionChangeResult {
                record,
                java_major: details.java_major,
                pushed: true,
                detail: None,
            });
        }

        let mut pushed = true;
        let mut detail = None;
        config.minecraft_version = version.to_string();
        if let Some(repo) = repo {
            let config_path = dir.join("syncraft.toml");
            config.save(&config_path)?;
            self.emit_version_progress(&record.repo_name, 0.50, "Saving syncraft.toml");
            let publish = async {
                repo.add("syncraft.toml").await?;
                if repo.has_staged_changes().await? {
                    repo.commit("syncraft: change Minecraft version").await?;
                    self.emit_version_progress(&record.repo_name, 0.80, "Pushing to GitHub");
                    repo.push().await?;
                }
                Ok::<(), Error>(())
            }
            .await;
            if let Err(err) = publish {
                pushed = false;
                detail = Some(err.message);
            }
        } else {
            let api = api.as_ref().expect("join mode has a GitHub API");
            let file = remote_file.as_ref().expect("join mode read syncraft.toml");
            self.emit_version_progress(&record.repo_name, 0.55, "Updating syncraft.toml");
            api.put_file(
                &record.repo_full_name,
                "syncraft.toml",
                "syncraft: change Minecraft version",
                config.to_toml()?.as_bytes(),
                Some(&file.sha),
                None,
            )
            .await?;
        }

        let updated = WorldRecord {
            minecraft_version: version.to_string(),
            ..record.clone()
        };
        self.index_upsert(updated.clone()).await?;
        if let Some(state) = self
            .inner
            .join_cache
            .lock()
            .await
            .get_mut(&record.repo_name)
            && let Some(config) = state.config.as_mut()
        {
            config.minecraft_version = version.to_string();
        }
        self.emit(CoreEvent::WorldsChanged);
        self.emit_version_progress(
            &updated.repo_name,
            1.0,
            if pushed {
                "Minecraft version changed"
            } else {
                "Version saved on this device"
            },
        );
        Ok(VersionChangeResult {
            record: updated,
            java_major: details.java_major,
            pushed,
            detail,
        })
    }

    /// Migrate local bookkeeping after a rename. Server preferences, the join cache, the recent
    /// status/console/bridge entries and the world index all move from the old repository id to the
    /// new one.
    async fn finalize_world_rename(&self, old: &WorldRecord, new: &WorldRecord) -> Result<()> {
        if old.repo_name != new.repo_name {
            let mut config = self.inner.config.read().await.clone();
            if let Some(prefs) = config.worlds.remove(&old.repo_name) {
                config.worlds.insert(new.repo_name.clone(), prefs);
                config.save(&self.inner.paths)?;
                *self.inner.config.write().await = config;
            }
        }
        {
            let mut cache = self.inner.join_cache.lock().await;
            if old.repo_name != new.repo_name
                && let Some(state) = cache.remove(&old.repo_name)
            {
                cache.insert(new.repo_name.clone(), state);
            }
            if let Some(state) = cache.get_mut(&new.repo_name)
                && let Some(config) = state.config.as_mut()
            {
                config.name = new.name.clone();
            }
        }
        if old.repo_name != new.repo_name {
            if let Some(status) = self.inner.last_server.write().await.remove(&old.repo_name) {
                self.inner
                    .last_server
                    .write()
                    .await
                    .insert(new.repo_name.clone(), status);
            }
            if let Some(client) = self.inner.clients.lock().await.remove(&old.repo_name) {
                self.inner
                    .clients
                    .lock()
                    .await
                    .insert(new.repo_name.clone(), client);
            }
            if let Some(history) = self
                .inner
                .console_history
                .lock()
                .await
                .remove(&old.repo_name)
            {
                self.inner
                    .console_history
                    .lock()
                    .await
                    .insert(new.repo_name.clone(), history);
            }
        }
        if old.repo_name != new.repo_name {
            let mut index = self.inner.index.write().await;
            index.remove(&old.repo_name);
            index.upsert(new.clone());
            index.save(&self.inner.paths.index_file())?;
        } else {
            self.index_upsert(new.clone()).await?;
        }
        self.emit(CoreEvent::WorldsChanged);
        Ok(())
    }

    /// Delete the private GitHub repository and this device's copy. Only the repository owner may
    /// do this.
    pub async fn delete_world_repository(&self, world: &str) -> Result<()> {
        let user = self.user().await.ok_or_else(Error::not_signed_in)?;
        let record = self.record(world).await?;
        if !user.login.eq_ignore_ascii_case(&record.owner) {
            return Err(Error::auth(
                "Only the world owner can delete the GitHub repository.",
            ));
        }
        let (owner, repo) = split_full_name(&record)?;
        let dir = self.world_dir(&record)?;
        self.stop_before_delete(world, &dir).await?;
        self.api().await?.delete_repo(owner, repo).await?;
        self.delete_world(world).await?;
        self.emit(CoreEvent::WorldsChanged);
        Ok(())
    }

    /// Save this device's local world edits to GitHub, rebasing them onto any commits another
    /// device made. A rebase conflict aborts and leaves the local commits untouched.
    pub async fn sync_local_changes(&self, world: &str) -> Result<WorldState> {
        let repo = self.local_changes_repo(world).await?;
        self.ensure_pushable(world, &repo)?;
        repo.fetch().await?;

        let branch = repo.current_branch().await?;
        self.ensure_no_host_lock(&repo, &branch, "Sync").await?;
        repo.add_all().await?;
        if repo.has_staged_changes().await? {
            repo.commit("syncraft: save local changes").await?;
        }

        let (ahead, behind) = repo.ahead_behind().await?;
        if behind > 0 {
            if ahead > 0 {
                let upstream = format!("origin/{branch}");
                if repo.rebase(&upstream).await.is_err() {
                    let conflicts = repo.conflicted_files().await.unwrap_or_default();
                    let _ = repo.rebase_abort().await;
                    let detail = if conflicts.is_empty() {
                        "Sync stopped because this device's commits could not be rebased onto GitHub. Nothing was pushed.".to_string()
                    } else {
                        let names = conflicts
                            .iter()
                            .take(5)
                            .cloned()
                            .collect::<Vec<_>>()
                            .join(", ");
                        format!(
                            "Sync stopped because this device and GitHub changed the same files: {names}. Nothing was pushed."
                        )
                    };
                    return Err(Error::conflict(detail).with_action(
                        "Use Discard changes to reset to GitHub, or Force push under Advanced to overwrite GitHub with this device.",
                    ));
                }
            } else {
                repo.fast_forward().await?;
            }
        }

        let (ahead, _) = repo.ahead_behind().await?;
        if ahead > 0 {
            repo.push().await?;
        }
        self.emit(CoreEvent::WorldsChanged);
        self.refresh_world_state(world).await
    }

    /// Replace the GitHub branch with this device's copy. Saves a rescue tag first and uses
    /// `--force-with-lease` so a concurrent GitHub change still stops the push.
    pub async fn force_push_local_changes(&self, world: &str) -> Result<WorldState> {
        let repo = self.local_changes_repo(world).await?;
        self.ensure_pushable(world, &repo)?;
        repo.fetch().await?;

        let branch = repo.current_branch().await?;
        self.ensure_no_host_lock(&repo, &branch, "Force push")
            .await?;

        repo.add_all().await?;
        if repo.has_staged_changes().await? {
            repo.commit("syncraft: save local changes").await?;
        }

        let previous_github_head = repo.remote_head().await?;
        let rescue_tag = format!(
            "syncraft-rescue-{}-{}",
            Utc::now().format("%Y%m%d-%H%M%S"),
            &uuid::Uuid::new_v4().simple().to_string()[..6]
        );
        repo.tag(&rescue_tag, &previous_github_head).await?;
        repo.push_tag(&rescue_tag).await.map_err(|err| {
            Error::new(err.kind, err.message).with_action(
                "Syncraft could not save a rescue tag, so Force push did not run. Check GitHub access and try again.",
            )
        })?;

        repo.force_push(&previous_github_head).await?;
        self.emit(CoreEvent::WorldsChanged);
        self.refresh_world_state(world).await
    }

    /// Throw away this device's local edits and reset the clone to the latest GitHub copy. Ignored
    /// generated files such as the server jar stay in place.
    pub async fn discard_local_changes(&self, world: &str) -> Result<WorldState> {
        let repo = self.local_changes_repo(world).await?;
        repo.fetch().await?;
        let head = repo.remote_head().await?;
        repo.reset_hard(&head).await?;
        repo.clean_untracked().await?;
        if !repo.is_clean().await? {
            return Err(Error::conflict(
                "Some local files could not be discarded. Remove them from the world folder and retry.",
            ));
        }
        self.emit(CoreEvent::WorldsChanged);
        self.refresh_world_state(world).await
    }

    /// Remove only the clone, keeping the world in the list so it can be re-cloned or joined.
    pub async fn delete_local_copy(&self, world: &str) -> Result<()> {
        let record = self.record(world).await?;
        let dir = self.world_dir(&record)?;
        self.stop_before_delete(world, &dir).await?;
        let dir = self.world_dir(&record)?;
        if dir.exists() {
            verify_world_dir(&self.inner.paths, &dir)?;
            tokio::fs::remove_dir_all(&dir).await?;
        }
        self.emit(CoreEvent::WorldsChanged);
        Ok(())
    }

    async fn stop_before_delete(&self, world: &str, dir: &Path) -> Result<()> {
        let hosting = self.inner.servers.lock().await.contains_key(world);
        let locked = dir.join("host.lock.json").exists();
        if hosting || locked {
            self.stop_hosting(world).await?;
        }
        self.stop_bridge(world).await?;
        if dir.join(".git").exists() {
            let record = self.record(world).await?;
            let repo = self.world_git(&record, None);
            if !repo.is_clean().await? {
                return Err(Error::conflict(
                    "The local copy has uncommitted changes. Sync or discard them before deleting the local copy.",
                )
                .with_action("Use Sync (rebase + push) or Discard changes under Settings → Local changes."));
            }
            let (ahead, _) = repo.ahead_behind().await.unwrap_or((0, 0));
            if ahead > 0 {
                return Err(Error::conflict(
                    "The local copy has commits that were never pushed. Sync or discard them before deleting the local copy.",
                )
                .with_action("Use Sync (rebase + push) or Discard changes under Settings → Local changes."));
            }
        }
        Ok(())
    }

    /// Refuse to commit work GitHub will reject, and warn about files close to its limit.
    fn ensure_pushable(&self, world: &str, repo: &WorldGit) -> Result<()> {
        let check = lock::scan_large_files(repo.root())?;
        if !check.blocked.is_empty() {
            let names = check
                .blocked
                .iter()
                .take(3)
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join(", ");
            return Err(Error::conflict(format!(
                "The world contains a file larger than GitHub's 100 MB limit: {names}. Syncraft did not commit or push."
            ))
            .with_action(
                "Delete or move the large files out of the world folder, then try again.",
            ));
        }
        for path in check.warnings {
            let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            self.emit(CoreEvent::Warning {
                world: Some(world.to_string()),
                message: format!(
                    "{} is {} (GitHub warns above 50 MB).",
                    path.strip_prefix(repo.root()).unwrap_or(&path).display(),
                    crate::fsutil::human_size(size)
                ),
            });
        }
        Ok(())
    }

    /// Refuse to publish world data while any device holds the host lock.
    async fn ensure_no_host_lock(&self, repo: &WorldGit, branch: &str, action: &str) -> Result<()> {
        let remote_ref = format!("origin/{branch}");
        if let Some(lock) = repo.file_at(&remote_ref, "host.lock.json").await? {
            let message = match LockFile::parse(&lock) {
                Ok(lock) => format!(
                    "{} is hosting this world on GitHub. {action} would interfere with their session.",
                    lock.holder
                ),
                Err(_) => format!(
                    "GitHub has a host lock. {action} would interfere with a hosting session."
                ),
            };
            return Err(Error::conflict(message).with_action(
                "Stop hosting on the device that holds the lock, or wait for it to finish, then retry.",
            ));
        }
        if repo.read_lock().await?.is_some() {
            return Err(Error::conflict(format!(
                "This device still has a host lock. Save and release it before {}.",
                action.to_lowercase()
            ))
            .with_action("Use Stop hosting on the Play tab to save and release the world."));
        }
        Ok(())
    }

    /// Open this device's clone after checking that it exists and no server is writing to it.
    async fn local_changes_repo(&self, world: &str) -> Result<WorldGit> {
        if self.inner.servers.lock().await.contains_key(world) {
            return Err(
                Error::conflict("Stop hosting before changing this device's local copy.")
                    .with_action("Stop hosting, then retry."),
            );
        }
        let record = self.record(world).await?;
        let dir = self.world_dir(&record)?;
        if !dir.join(".git").exists() {
            return Err(
                Error::not_ready("This world has no local copy on this device.")
                    .with_action("Host or join it once to download the world."),
            );
        }
        Ok(self.world_git(&record, Some(self.git_auth().await?)))
    }

    pub async fn accept_eula(&self, world: &str) -> Result<()> {
        let dir = self.clone_dir(world).await?;
        eula::accept(&dir)
    }

    pub async fn needs_eula(&self, world: &str) -> bool {
        match self.clone_dir(world).await {
            Ok(dir) => !eula::is_accepted(&dir),
            // Before the first clone there is nowhere to write eula.txt. Starting hosting clones
            // first and reports the EULA then; do not offer an Accept button that cannot work.
            Err(_) => false,
        }
    }

    pub fn eula_url(&self) -> &'static str {
        eula::EULA_URL
    }

    pub async fn start_hosting(&self, world: &str) -> Result<WorldState> {
        self.start_hosting_impl(world, false).await
    }

    pub async fn force_takeover(&self, world: &str) -> Result<WorldState> {
        self.start_hosting_impl(world, true).await
    }

    async fn start_hosting_impl(&self, world: &str, force: bool) -> Result<WorldState> {
        if self.inner.servers.lock().await.contains_key(world) {
            return self.world_state(world).await;
        }
        let user = self.user().await.ok_or_else(Error::not_signed_in)?;
        let record = self.record(world).await?;
        let prefs = self.inner.config.read().await.prefs(world);
        if port_occupied(prefs.server_port).await {
            let port = prefs.server_port;
            let action = if port == config::DEFAULT_SERVER_PORT {
                format!(
                    "Free port {port} from Settings → Server port (or stop the Syncraft bridge or another hosted world), then start hosting again."
                )
            } else {
                format!(
                    "Free port {port} on this device, or choose another port in this world's Settings, then start hosting again."
                )
            };
            return Err(Error::conflict(format!(
                "Port {port} is already in use, so the Minecraft server cannot start."
            ))
            .with_action(action));
        }
        let artifacts = self
            .ensure_runtime(&record.minecraft_version, Some(world))
            .await?;
        let repo = self.ensure_clone(&record).await?;
        let identity_id = self.identity_id_optional().await.unwrap_or_default();
        let device_name = self.inner.config.read().await.device_name.clone();
        let lock = LockFile::new(&user.login, device_name, identity_id);
        let threshold = self.inner.config.read().await.force_takeover_hours;
        // Starting a session accepts the EULA and publishes it with the host lock, so every
        // device that clones this world gets it.
        let acquired = lock::acquire(&repo, lock, force, threshold, true).await?;
        self.emit(CoreEvent::LockChanged {
            world: world.to_string(),
            lock: Some(acquired.lock.clone()),
        });
        let cleanup = async {
            let _ = lock::release(&repo, &acquired.lock.session).await;
        };
        // Read after acquire's fetch + fast-forward so friend/member updates are included.
        let config = match WorldConfig::load(&repo.root().join("syncraft.toml")) {
            Ok(config) => config,
            Err(err) => {
                cleanup.await;
                self.emit(CoreEvent::LockChanged {
                    world: world.to_string(),
                    lock: None,
                });
                return Err(err);
            }
        };
        let session_started = tokio::time::Instant::now();
        let spec = ServerSpec {
            java: artifacts.java.java.clone(),
            jar: artifacts.jar.clone(),
            world_dir: repo.root().to_path_buf(),
            ram_mb: prefs.ram_mb,
            server_port: prefs.server_port,
            motd: prefs.motd.clone(),
            log_path: self.inner.paths.logs_dir().join(format!("{world}.log")),
            session: acquired.lock.session.clone(),
        };
        let sink = self.server_line_sink(world);
        let server = match ServerSupervisor::start(spec, sink).await {
            Ok(server) => Arc::new(server),
            Err(err) => {
                cleanup.await;
                self.set_server_status(world, ServerStatus::default()).await;
                return Err(err);
            }
        };
        self.set_server_status(
            world,
            ServerStatus {
                phase: ServerPhase::Starting,
                detail: None,
                exit_code: None,
            },
        )
        .await;
        let mut phase = server.subscribe_phase();
        let ready = tokio::time::timeout(Duration::from_secs(180), async {
            loop {
                match *phase.borrow() {
                    ServerPhase::Running => return true,
                    ServerPhase::Crashed | ServerPhase::Stopped => return false,
                    _ => {}
                }
                if phase.changed().await.is_err() {
                    return false;
                }
            }
        })
        .await
        .unwrap_or(false);
        if !ready {
            let _ = server.stop(Duration::from_secs(5)).await;
            cleanup.await;
            self.set_server_status(
                world,
                ServerStatus {
                    phase: ServerPhase::Crashed,
                    detail: Some(format!(
                        "The server did not reach Done within 180 seconds (or exited first). See {}.",
                        self.inner.paths.logs_dir().join(format!("{world}.log")).display()
                    )),
                    exit_code: None,
                },
            )
            .await;
            self.emit(CoreEvent::LockChanged {
                world: world.to_string(),
                lock: None,
            });
            return Err(Error::server(
                "The Minecraft server did not finish starting. Check the Console tab for the reason.",
            )
            .with_action("Fix the server error shown in Console, then start hosting again."));
        }
        let mut allowed = config.allowed_iroh_ids();
        if let Some(id) = Some(acquired.lock.iroh_id.clone()).filter(|id| !id.is_empty()) {
            allowed.insert(id);
        }
        let bridge_log = self.bridge_log_sink(world);
        let bridge = match HostBridge::start(
            self.identity().await?.as_ref(),
            allowed,
            prefs.server_port,
            bridge_log,
        )
        .await
        {
            Ok(bridge) => Arc::new(bridge),
            Err(err) => {
                let _ = server.stop(Duration::from_secs(10)).await;
                cleanup.await;
                self.set_server_status(world, ServerStatus::default()).await;
                self.emit(CoreEvent::LockChanged {
                    world: world.to_string(),
                    lock: None,
                });
                return Err(err);
            }
        };
        let session = Arc::new(HostSession {
            lock: acquired.lock.clone(),
            server: server.clone(),
            bridge: Mutex::new(Some(bridge.clone())),
        });
        self.inner
            .servers
            .lock()
            .await
            .insert(world.to_string(), session.clone());
        let _ = session_started;
        self.set_server_status(
            world,
            ServerStatus {
                phase: ServerPhase::Running,
                detail: None,
                exit_code: None,
            },
        )
        .await;
        self.spawn_server_monitor(world, session, bridge);
        self.emit(CoreEvent::WorldsChanged);
        self.world_state(world).await
    }

    pub async fn stop_hosting(&self, world: &str) -> Result<WorldState> {
        let record = self.record(world).await?;
        let session = self.inner.servers.lock().await.get(world).cloned();
        if let Some(session) = session {
            self.set_server_status(
                world,
                ServerStatus {
                    phase: ServerPhase::Stopping,
                    detail: None,
                    exit_code: None,
                },
            )
            .await;
            let exit = session.server.stop(Duration::from_secs(60)).await?;
            if let Some(bridge) = session.bridge.lock().await.take() {
                bridge.stop().await;
            }
            {
                let mut servers = self.inner.servers.lock().await;
                if servers
                    .get(world)
                    .map(|s| s.lock.session == session.lock.session)
                    .unwrap_or(false)
                {
                    servers.remove(world);
                }
            }
            self.set_server_status(world, exit.status()).await;
            let repo = self.world_git(&record, Some(self.git_auth().await?));
            let released = lock::release(&repo, &session.lock.session).await?;
            self.emit(CoreEvent::LockChanged {
                world: world.to_string(),
                lock: None,
            });
            for warning in released.warnings {
                self.emit(CoreEvent::Warning {
                    world: Some(world.to_string()),
                    message: warning,
                });
            }
            self.emit(CoreEvent::WorldsChanged);
            // A cached remote read can still name the lock that was just released, which
            // would leave the UI offering Stop hosting; drop it and force a fresh read.
            self.inner.join_cache.lock().await.remove(&record.repo_name);
            return self.refresh_world_state(world).await;
        }
        // Recovery path: the server crashed or the app was restarted, but a lock is still local.
        let dir = self.world_dir(&record)?;
        if !dir.join(".git").exists() {
            return Err(Error::not_ready("There is no local clone to save."));
        }
        let repo = self.world_git(&record, Some(self.git_auth().await?));
        if let Some(lock) = repo.read_lock().await? {
            let session = lock.session.clone();
            lock::release(&repo, &session).await?;
            self.emit(CoreEvent::LockChanged {
                world: world.to_string(),
                lock: None,
            });
        } else {
            repo.add_all().await?;
            if repo.has_staged_changes().await? {
                repo.commit("syncraft: save world (retry)").await?;
            }
            lock::push_pending(&repo).await?;
        }
        self.emit(CoreEvent::WorldsChanged);
        self.inner.join_cache.lock().await.remove(&record.repo_name);
        self.refresh_world_state(world).await
    }

    pub async fn console_send(&self, world: &str, line: &str) -> Result<()> {
        if line.trim() == "stop" {
            self.stop_hosting(world).await?;
            return Ok(());
        }
        let session = self.inner.servers.lock().await.get(world).cloned();
        let session = session.ok_or_else(|| {
            Error::not_ready("The console is only available while this device is hosting.")
        })?;
        if line.len() > 4096 {
            return Err(Error::invalid("Console command is too long."));
        }
        session.server.send_command(line).await
    }

    pub async fn console_history(&self, world: &str) -> Vec<String> {
        self.inner
            .console_history
            .lock()
            .await
            .get(world)
            .cloned()
            .unwrap_or_default()
    }

    pub async fn start_bridge(&self, world: &str, preferred_port: Option<u16>) -> Result<u16> {
        if let Some(bridge) = self.inner.clients.lock().await.get(world).cloned() {
            return Ok(bridge.local_port());
        }
        let record = self.record(world).await?;
        let state = self.remote_join_state(&record, true).await?;
        let lock = state
            .lock
            .or_else(|| {
                LockFile::load(&self.world_dir(&record).ok()?.join("host.lock.json"))
                    .ok()
                    .flatten()
            })
            .ok_or_else(|| {
                Error::not_ready("Nobody is hosting this world right now.")
                    .with_action("Ask a friend to start hosting, or start hosting yourself.")
            })?;
        if lock.iroh_id.trim().is_empty() {
            return Err(Error::not_ready(
                "The host has not published an iroh id yet. Ask them to start hosting with the current Syncraft.",
            ));
        }
        let identity = self.identity().await?;
        let prefs = self.inner.config.read().await.prefs(world);
        let port = preferred_port.or(prefs.bridge_port).unwrap_or(25565);
        let log = self.bridge_log_sink(world);
        let bridge = Arc::new(ClientBridge::start(&identity, &lock.iroh_id, port, log).await?);
        let actual = bridge.local_port();
        let mut config = self.inner.config.read().await.clone();
        let mut prefs = config.prefs(world);
        prefs.bridge_port = Some(actual);
        config.set_prefs(world, prefs);
        config.save(&self.inner.paths)?;
        *self.inner.config.write().await = config;
        self.inner
            .clients
            .lock()
            .await
            .insert(world.to_string(), bridge);
        self.emit(CoreEvent::BridgeState {
            world: world.to_string(),
            address: Some(format!("localhost:{actual}")),
            detail: Some(format!("{} is hosting.", lock.holder)),
        });
        Ok(actual)
    }

    pub async fn stop_bridge(&self, world: &str) -> Result<()> {
        let bridge = self.inner.clients.lock().await.remove(world);
        if let Some(bridge) = bridge {
            bridge.stop().await;
        }
        self.emit(CoreEvent::BridgeState {
            world: world.to_string(),
            address: None,
            detail: None,
        });
        Ok(())
    }

    pub async fn invite(&self, world: &str, github: &str) -> Result<crate::models::InviteResult> {
        validate_github(github)?;
        let user = self.user().await.ok_or_else(Error::not_signed_in)?;
        let record = self.record(world).await?;
        if !user.login.eq_ignore_ascii_case(&record.owner) {
            return Err(Error::auth(
                "Only the world owner can invite or remove members.",
            ));
        }
        self.ensure_remote_unlocked(&record.repo_full_name).await?;
        let (owner, repo) = split_full_name(&record)?;
        let api = self.api().await?;
        let invitation = api.add_collaborator(owner, repo, github).await?;
        let remote = self.remote_world().await?;
        match add_member(&remote, &record.repo_full_name, github).await {
            Ok(config) => {
                self.cache_remote_config(&record, config).await;
                // A fresh GitHub invitation is the only case that needs a link. "Already had
                // access" means there is nothing to accept, so the friend needs no ticket.
                let invite_link = if invitation.is_some() {
                    match self.create_invite_link(&record, &user.login, github).await {
                        Ok(link) => Some(link),
                        Err(err) => {
                            tracing::warn!(error = %err, "could not create an invite link");
                            None
                        }
                    }
                } else {
                    None
                };
                Ok(crate::models::InviteResult {
                    repo_full_name: record.repo_full_name.clone(),
                    github: github.to_string(),
                    collaborator_status: if invitation.is_some() {
                        "Invitation sent".into()
                    } else {
                        "Already had access".into()
                    },
                    invite_link,
                })
            }
            Err(err) => {
                if invitation.is_some() {
                    let _ = api.remove_collaborator(owner, repo, github).await;
                }
                Err(err)
            }
        }
    }

    pub async fn remove_member(&self, world: &str, github: &str) -> Result<()> {
        let user = self.user().await.ok_or_else(Error::not_signed_in)?;
        let record = self.record(world).await?;
        if !user.login.eq_ignore_ascii_case(&record.owner) {
            return Err(Error::auth(
                "Only the world owner can invite or remove members.",
            ));
        }
        self.ensure_remote_unlocked(&record.repo_full_name).await?;
        let (owner, repo) = split_full_name(&record)?;
        let api = self.api().await?;
        match api.remove_collaborator(owner, repo, github).await {
            Ok(()) => {}
            Err(err) if err.status == Some(404) => {}
            Err(err) => return Err(err),
        }
        let config =
            remove_member(&self.remote_world().await?, &record.repo_full_name, github).await?;
        self.cache_remote_config(&record, config).await;
        self.revoke_invite_links(&record.repo_full_name).await;
        self.emit(CoreEvent::WorldsChanged);
        Ok(())
    }

    pub async fn decline_invite(&self, id: u64) -> Result<()> {
        let api = self.invite_api().await?;
        api.decline_invitation(id).await?;
        self.emit(CoreEvent::InvitationsChanged {
            invitations: self.pending_invites().await?,
        });
        Ok(())
    }

    /// Re-read remote lock/member state for every known world, respecting the 15 second cache.
    pub async fn refresh_all_remote_states(&self) -> Vec<WorldCard> {
        if self.user().await.is_some() {
            if let Err(err) = self.discover_worlds().await {
                tracing::debug!(error = %err, "world discovery failed during remote refresh");
            }
            let records = self.inner.index.read().await.worlds.clone();
            let refreshes = records
                .iter()
                .map(|record| self.remote_join_state(record, false));
            let states = futures_util::future::join_all(refreshes).await;
            // The repository can still be readable after the owner removes the member entry from
            // `syncraft.toml` (for example when collaborator removal lagged), or the user may
            // reach it through another GitHub permission. Membership, not file access, decides
            // whether the world belongs in this account's list.
            if let Some(user) = self.user().await {
                for (record, state) in records.iter().zip(states) {
                    let Ok(state) = state else { continue };
                    let Some(config) = state.config.as_ref() else {
                        continue;
                    };
                    if record.owner.eq_ignore_ascii_case(&user.login) {
                        continue;
                    }
                    if !config.is_member(&user.login) {
                        self.forget_world(record, "this account is no longer a member")
                            .await;
                    }
                }
            }
        }
        self.list_worlds().await
    }

    /// Drop a world this account can no longer use. The local folder is deliberately kept: it may
    /// hold the only copy of unsynced work. `WorldIndex::removed` stops the startup index rebuild
    /// from resurrecting the card, and an explicit re-invite clears that marker.
    async fn forget_world(&self, record: &WorldRecord, reason: &str) {
        if self
            .inner
            .servers
            .lock()
            .await
            .contains_key(&record.repo_name)
        {
            tracing::warn!(
                world = %record.repo_name,
                "not removing a world listing while this device is hosting it"
            );
            return;
        }
        let bridge = self.inner.clients.lock().await.remove(&record.repo_name);
        if let Some(bridge) = bridge {
            bridge.stop().await;
        }
        self.inner
            .last_server
            .write()
            .await
            .remove(&record.repo_name);
        self.inner
            .console_history
            .lock()
            .await
            .remove(&record.repo_name);
        self.inner.join_cache.lock().await.remove(&record.repo_name);

        {
            let mut index = self.inner.index.write().await;
            index.mark_removed(&record.repo_name);
            if let Err(err) = index.save(&self.inner.paths.index_file()) {
                tracing::warn!(error = %err, "could not persist a removed world");
            }
        }
        tracing::info!(repo = %record.repo_full_name, reason, "removed an inaccessible world");
        self.emit(CoreEvent::Warning {
            world: None,
            message: format!(
                "Removed “{}” from your worlds because {reason}. Its local copy was kept on this device.",
                record.name
            ),
        });
        self.emit(CoreEvent::WorldsChanged);
    }

    /// Discover `syncraft-*` repositories the signed-in user owns or collaborates on via
    /// `GET /user/repos`, add missing worlds, and forget worlds this account can no longer reach.
    pub async fn discover_worlds(&self) -> Result<Vec<WorldRecord>> {
        let Some(user) = self.user().await else {
            return Ok(Vec::new());
        };
        let api = self.api().await?;
        let repos = api.list_syncraft_repos().await?;
        self.reconcile_worlds(&api, &user, &repos).await
    }

    async fn reconcile_worlds(
        &self,
        api: &GithubApi,
        user: &GithubUser,
        repos: &[RepoInfo],
    ) -> Result<Vec<WorldRecord>> {
        let mut added = Vec::new();
        for repo in repos {
            if self.inner.index.read().await.get(&repo.name).is_some() {
                continue;
            }
            let config = match api.verify_syncraft_repo(&repo.full_name).await {
                Ok(Some(config)) => config,
                Ok(None) => continue,
                Err(err) => {
                    tracing::debug!(repo = %repo.full_name, error = %err, "skipping candidate repo during discovery");
                    continue;
                }
            };
            if !config.is_member(&user.login) {
                continue;
            }
            let mut updated_config = config.clone();
            let needs_iroh_id = updated_config
                .members
                .iter()
                .find(|m| m.github.eq_ignore_ascii_case(&user.login))
                .map(|m| m.iroh_id.trim().is_empty())
                .unwrap_or(false);
            if needs_iroh_id
                && let Some(identity_id) = self.identity_id_optional().await
                && self.ensure_remote_unlocked(&repo.full_name).await.is_ok()
                && let Ok(remote) = self.remote_world().await
                && let Ok(saved) =
                    update_my_member(&remote, &repo.full_name, &user.login, &identity_id).await
            {
                updated_config = saved;
            }
            let record = WorldRecord {
                repo_name: repo.name.clone(),
                repo_full_name: repo.full_name.clone(),
                owner: repo.owner.login.clone(),
                name: updated_config.name,
                minecraft_version: updated_config.minecraft_version,
                added_at: Utc::now(),
            };
            self.index_upsert(record.clone()).await?;
            tracing::info!(repo = %record.repo_full_name, "discovered shared world");
            added.push(record);
        }
        // `/user/repos` is the authoritative list of repositories this account can still reach.
        // A world that disappeared from it was unshared, deleted or renamed. Confirm with a direct
        // read first: the affiliation filter is not exhaustive (organization membership can grant
        // access) and only a 404 means the account truly cannot see the repository any more.
        // A transient error leaves the world in the list for the next poll.
        let known = self.inner.index.read().await.worlds.clone();
        for record in known {
            if record.owner.eq_ignore_ascii_case(&user.login) {
                // Losing the GitHub App installation for your own repository is a permission
                // problem, not a membership change. Keep the world and let the error surface.
                continue;
            }
            if repos
                .iter()
                .any(|repo| repo.full_name.eq_ignore_ascii_case(&record.repo_full_name))
            {
                continue;
            }
            match api.repo(&record.repo_full_name).await {
                Ok(_) => {}
                Err(err) if err.status == Some(404) => {
                    self.forget_world(&record, "GitHub no longer grants access")
                        .await;
                }
                Err(err) => {
                    tracing::debug!(
                        repo = %record.repo_full_name,
                        error = %err,
                        "could not verify world access; keeping the world"
                    );
                }
            }
        }
        if !added.is_empty() {
            self.emit(CoreEvent::WorldsChanged);
        }
        Ok(added)
    }

    pub async fn installed_jres(&self) -> Vec<InstalledJre> {
        let mut out = Vec::new();
        let Ok(entries) = std::fs::read_dir(self.inner.paths.jre_dir()) else {
            return out;
        };
        for entry in entries.flatten() {
            if !entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                continue;
            }
            let path = entry.path();
            if let Some(java) = crate::jre::JavaInstall::load_metadata(&path) {
                out.push(InstalledJre {
                    major: java.major,
                    version: java.version_line,
                    path,
                });
            }
        }
        out.sort_by_key(|j| j.major);
        out
    }

    pub async fn refresh_invites(&self) -> Result<Vec<PendingInvite>> {
        match self.pending_invites().await {
            Ok(invites) => {
                tracing::debug!(
                    count = invites.len(),
                    "refreshed pending GitHub invitations"
                );
                self.emit(CoreEvent::InvitationsChanged {
                    invitations: invites.clone(),
                });
                Ok(invites)
            }
            Err(err) => {
                if err.status == Some(401) && self.inner.invite_auth.user().await.is_some() {
                    let _ = self.inner.invite_auth.logout().await;
                }
                tracing::warn!(error = %err, "failed to refresh pending GitHub invitations");
                if err.kind != ErrorKind::Auth {
                    self.emit(CoreEvent::Error {
                        world: None,
                        error: err.clone(),
                    });
                }
                Err(err)
            }
        }
    }

    /// Graceful shutdown for the app quit hook: stop every server, save/push, release locks, and
    /// stop client bridges. Errors are returned only in aggregate through events; quitting must
    /// continue.
    pub async fn shutdown(&self) {
        let ids: Vec<String> = self.inner.servers.lock().await.keys().cloned().collect();
        for id in ids {
            if let Err(err) = self.stop_hosting(&id).await {
                self.emit(CoreEvent::Error {
                    world: Some(id),
                    error: err,
                });
            }
        }
        self.stop_all_bridges().await;
    }

    pub async fn hosted_worlds(&self) -> Vec<String> {
        self.inner.servers.lock().await.keys().cloned().collect()
    }

    /// Every server this device currently supervises, with the last status emitted for it. A
    /// menu bar (or any other view without a world screen) needs one small snapshot rather than a
    /// full remote world read per hosted world.
    pub async fn hosted_servers(&self) -> Vec<(String, ServerStatus)> {
        let servers = self.inner.servers.lock().await;
        let last = self.inner.last_server.read().await;
        let mut hosted: Vec<(String, ServerStatus)> = servers
            .keys()
            .map(|world| (world.clone(), last.get(world).cloned().unwrap_or_default()))
            .collect();
        hosted.sort_by(|a, b| a.0.cmp(&b.0));
        hosted
    }

    /// The updater's in-memory snapshot. Cheap enough for the tray to read on every tick.
    pub async fn update_state(&self) -> UpdateView {
        self.inner.update.view().await
    }

    /// ETag-aware check against the signed stable manifest. Emits `CoreEvent::UpdateChanged`.
    pub async fn check_for_update(&self) -> Result<UpdateView> {
        self.inner.update.check(&self.inner.update_http).await
    }

    /// Download, verify and stage the update beside the install. Hosting keeps running; progress
    /// arrives through the normal `CoreEvent::Progress` rows.
    pub async fn download_update(&self) -> Result<UpdateView> {
        let view = self.inner.update.view().await;
        let task = match &view.available {
            Some(version) => format!("Downloading Syncraft {version}"),
            None => "Downloading Syncraft update".to_string(),
        };
        let progress = self.progress_callback(None, &task, None);
        self.inner
            .update
            .download(&self.inner.update_http, Some(progress))
            .await
    }

    /// Ask not to be offered this version again. Only optional updates can be skipped.
    pub async fn skip_update_version(&self, version: &str) -> Result<()> {
        self.inner.update.skip(version).await
    }

    /// Swap the staged build and spawn the relauncher. The caller runs `shutdown()` first and
    /// quits after this returns `Ok`. It refuses while any world is still hosted, because
    /// `shutdown()` swallows stop errors and an update must never leave an orphaned server.
    pub async fn apply_staged_update(&self) -> Result<()> {
        let hosted = self.hosted_worlds().await;
        update::refuse_if_hosted(&hosted)?;
        self.inner.update.apply().await
    }

    pub async fn open_data_folder(&self) -> Result<()> {
        open::that(self.inner.paths.root()).map_err(|e| {
            Error::storage(format!(
                "Could not open {}: {e}",
                self.inner.paths.root().display()
            ))
        })
    }

    pub async fn open_world_folder(&self, world: &str) -> Result<()> {
        let record = self.record(world).await?;
        let dir = self.world_dir(&record)?;
        if !dir.exists() {
            return Err(Error::not_ready("This world has no local files yet.")
                .with_action("Start hosting once to clone the world files to this device."));
        }
        open::that(&dir)
            .map_err(|e| Error::storage(format!("Could not open {}: {e}", dir.display())))
    }

    pub async fn ensure_runtime(
        &self,
        version: &str,
        world: Option<&str>,
    ) -> Result<RuntimeArtifacts> {
        self.emit_progress(
            world,
            &format!("Reading Minecraft {version} metadata"),
            None,
            None,
        );
        let details = self.inner.mojang.version_details(version).await?;
        self.emit_progress(
            world,
            &format!("Reading Minecraft {version} metadata"),
            Some(1.0),
            None,
        );
        let jar_progress = self.progress_callback(
            world,
            "Downloading Minecraft server jar",
            Some(details.server.size),
        );
        let (jar, details) = self
            .inner
            .mojang
            .ensure_server_jar(version, Some(jar_progress))
            .await?;
        let jre_progress = self.progress_callback(
            world,
            &format!("Downloading Java {}+ (Temurin JRE)", details.java_major),
            None,
        );
        let java = self
            .inner
            .jre
            .ensure_java(details.java_major, Some(jre_progress))
            .await?;
        self.emit_progress(world, "Runtime ready", Some(1.0), None);
        Ok(RuntimeArtifacts {
            jar,
            java_major: java.major,
            java,
        })
    }

    async fn git_auth(&self) -> Result<GitAuth> {
        let user = self.user().await.ok_or_else(Error::not_signed_in)?;
        let token = self.inner.auth.token().await?;
        Ok(GitAuth::new(user.login, token))
    }

    /// GitHub API bound to the invitation token when it belongs to the signed-in account.
    /// Falls back to the GitHub App token otherwise (the previous behaviour).
    async fn invite_api(&self) -> Result<GithubApi> {
        let app_user = self.user().await.ok_or_else(Error::not_signed_in)?;
        let invite_user = self.inner.invite_auth.user().await;
        let token = match invite_user {
            Some(invite) if invite.login.eq_ignore_ascii_case(&app_user.login) => {
                self.inner.invite_auth.token().await?
            }
            _ => self.inner.auth.token().await?,
        };
        let mut api = GithubApi::new(self.inner.http.clone(), token);
        if let Some(base) = &self.inner.options.api_base {
            api = api.with_base(base);
        }
        Ok(api)
    }

    async fn api(&self) -> Result<GithubApi> {
        if !self.inner.auth.configured() {
            return Err(Error::github_not_configured());
        }
        let token = self.inner.auth.token().await?;
        let mut api = GithubApi::new(self.inner.http.clone(), token);
        if let Some(base) = &self.inner.options.api_base {
            api = api.with_base(base);
        }
        Ok(api)
    }

    /// Start (or reuse) the always-on invite endpoint. It uses its own key so it can coexist with
    /// the hosting endpoint, which shares the device identity.
    async fn ensure_invite_host(&self) -> Result<Arc<InviteHost>> {
        let mut guard = self.inner.invite_host.lock().await;
        if let Some(host) = guard.as_ref() {
            return Ok(host.clone());
        }
        let identity = DeviceIdentity::load_or_create(&self.inner.paths.invite_key_file())?;
        let tickets = read_outgoing_tickets(&self.inner.paths);
        let host = Arc::new(InviteHost::start(&identity, tickets).await?);
        *guard = Some(host.clone());
        Ok(host)
    }

    /// Register one ticket and return the shareable link. The token is a capability: anyone with
    /// it can read this repo's name and world name, but GitHub still gates access.
    async fn create_invite_link(
        &self,
        record: &WorldRecord,
        inviter: &str,
        invitee: &str,
    ) -> Result<String> {
        let host = self.ensure_invite_host().await?;
        let token = uuid::Uuid::new_v4().simple().to_string();
        let (owner, repo) = record
            .repo_full_name
            .split_once('/')
            .unwrap_or((&record.owner, &record.repo_name));
        let invite = IncomingInvite {
            repo_full_name: record.repo_full_name.clone(),
            world_name: record.name.clone(),
            invitee: invitee.to_string(),
            inviter: inviter.to_string(),
            html_url: crate::github::invites::invitations_url(owner, repo),
            received_at: Some(Utc::now()),
        };
        host.add(token.clone(), invite).await;
        let tickets = host.snapshot().await;
        if let Err(err) = write_outgoing_tickets(&self.inner.paths, &tickets) {
            tracing::warn!(error = %err, "could not persist the invite ticket");
        }
        Ok(invite::invite_link(&host.endpoint_id(), &token))
    }

    async fn revoke_invite_links(&self, repo_full_name: &str) {
        let host = self.inner.invite_host.lock().await.as_ref().cloned();
        let Some(host) = host else {
            return;
        };
        host.remove_repo(repo_full_name).await;
        let tickets = host.snapshot().await;
        if let Err(err) = write_outgoing_tickets(&self.inner.paths, &tickets) {
            tracing::warn!(error = %err, "could not persist outgoing invites");
        }
    }

    async fn remote_world(&self) -> Result<GithubRemoteWorld> {
        Ok(GithubRemoteWorld::new(self.api().await?))
    }

    /// Member metadata is committed through the Contents API. Those commits must not race a
    /// host's final world push, so membership edits are blocked while host.lock.json exists.
    async fn ensure_remote_unlocked(&self, repo_full_name: &str) -> Result<()> {
        let api = self.api().await?;
        if api
            .get_file(repo_full_name, "host.lock.json", None)
            .await?
            .is_some()
        {
            return Err(Error::conflict(
                "Someone is hosting this world. Stop hosting before changing members.",
            )
            .with_action(
                "Ask the host to stop, then retry. Syncraft blocks member edits during hosting so the host's final push never diverges.",
            ));
        }
        Ok(())
    }

    async fn remote_join_state(&self, record: &WorldRecord, force: bool) -> Result<JoinState> {
        if !force {
            let cache = self.inner.join_cache.lock().await;
            if let Some(state) = cache.get(&record.repo_name)
                && let Some(checked) = state.checked_at
                && Utc::now().signed_duration_since(checked)
                    < chrono::Duration::from_std(REMOTE_POLL_INTERVAL).unwrap()
            {
                return Ok(state.clone());
            }
        }
        let remote = self.remote_world().await?;
        let state = read_join_state(&remote, &record.repo_full_name).await;
        self.inner
            .join_cache
            .lock()
            .await
            .insert(record.repo_name.clone(), state.clone());
        Ok(state)
    }

    /// Keep the remote-state cache in step with a membership write. Member edits are serialized
    /// against the host lock, so the fresh state has no lock.
    async fn cache_remote_config(&self, record: &WorldRecord, config: WorldConfig) {
        let mut cache = self.inner.join_cache.lock().await;
        let state = cache
            .entry(record.repo_name.clone())
            .or_insert_with(JoinState::default);
        state.config = Some(config);
        state.lock = None;
        state.error = None;
        state.checked_at = Some(Utc::now());
    }

    async fn ensure_git_access(&self, record: &WorldRecord) -> Result<()> {
        let api = self.api().await?;
        let repo = api.repo(&record.repo_full_name).await.map_err(|err| {
            Error::github(format!(
                "Syncraft cannot access {}: {}",
                record.repo_full_name, err.message
            ))
            .with_action(
                "Install the Syncraft GitHub App on the account that owns the world and include this repository (All repositories is easiest).",
            )
        })?;
        if let Some(permissions) = repo.permissions
            && !permissions.push
        {
            return Err(Error::auth(
                "The Syncraft GitHub App can see this repository but does not have Contents: read and write.",
            )
            .with_action(
                "Open the Syncraft GitHub App settings, set Repository permissions → Contents to Read and write, then approve the updated permissions.",
            ));
        }
        Ok(())
    }

    async fn ensure_clone(&self, record: &WorldRecord) -> Result<WorldGit> {
        self.ensure_git_access(record).await?;
        let dir = self.world_dir(record)?;
        let auth = self.git_auth().await?;
        if dir.join(".git").exists() {
            return Ok(self.world_git(record, Some(auth)));
        }
        self.emit_progress(
            Some(&record.repo_name),
            "Cloning world from GitHub",
            None,
            None,
        );
        let url = self.remote_url(&record.repo_full_name);
        let repo = WorldGit::clone(self.inner.git.clone(), &url, &dir, Some(auth)).await?;
        self.emit_progress(
            Some(&record.repo_name),
            "Cloning world from GitHub",
            Some(1.0),
            None,
        );
        Ok(repo)
    }

    fn world_git(&self, record: &WorldRecord, auth: Option<GitAuth>) -> WorldGit {
        let dir = self.inner.paths.world_dir(&record.repo_name);
        let url = self.remote_url(&record.repo_full_name);
        WorldGit::open(self.inner.git.clone(), &dir, &url, auth)
    }

    /// The HTTPS remote for a GitHub repository. `git_remote_base` lets the offline test suite
    /// point at local bare repositories.
    fn remote_url(&self, full_name: &str) -> String {
        match &self.inner.options.git_remote_base {
            Some(base) if !base.trim().is_empty() => {
                format!("{}/{}.git", base.trim_end_matches('/'), full_name)
            }
            _ => format!("https://github.com/{full_name}.git"),
        }
    }

    /// Refuse a name that is already registered, or a repository that is already linked.
    async fn ensure_new_world_name_available(
        &self,
        repo_name: &str,
        full_name: &str,
    ) -> Result<()> {
        let index = self.inner.index.read().await;
        if let Some(existing) = index
            .worlds
            .iter()
            .find(|world| world.repo_name.eq_ignore_ascii_case(repo_name))
        {
            return Err(Error::conflict(format!(
                "You already have a world called “{}”.",
                existing.name
            )));
        }
        if !full_name.is_empty()
            && let Some(existing) = index
                .worlds
                .iter()
                .find(|world| world.repo_full_name.eq_ignore_ascii_case(full_name))
        {
            return Err(Error::conflict(format!(
                "{} is already linked as “{}”.",
                existing.repo_full_name, existing.name
            )));
        }
        Ok(())
    }

    /// Refuse to copy a folder into or out of Syncraft's own data tree.
    fn ensure_import_source_allowed(&self, source: &Path, dest: &Path) -> Result<()> {
        let data_root = absolute_path(self.inner.paths.root())?;
        let dest = absolute_path(dest)?;
        if source.starts_with(&data_root) || data_root.starts_with(source) {
            return Err(
                Error::invalid("Choose a folder outside Syncraft's data directory.")
                    .with_action("Copy the world somewhere else first, then add that folder."),
            );
        }
        if source.starts_with(&dest) || dest.starts_with(source) {
            return Err(Error::invalid(
                "The folder and the new Syncraft world copy cannot overlap.",
            ));
        }
        Ok(())
    }

    /// Persist this device's RAM choice for a world.
    async fn set_world_ram(&self, repo_name: &str, ram_mb: u32) -> Result<()> {
        let mut device_config = self.inner.config.read().await.clone();
        let mut prefs = device_config.prefs(repo_name);
        prefs.ram_mb = ram_mb;
        device_config.set_prefs(repo_name, prefs);
        device_config.save(&self.inner.paths)?;
        *self.inner.config.write().await = device_config;
        Ok(())
    }

    async fn clone_dir(&self, world: &str) -> Result<PathBuf> {
        let record = self.record(world).await?;
        let dir = self.world_dir(&record)?;
        if !dir.join(".git").exists() {
            return Err(Error::not_ready(
                "The world has not been cloned yet. Start hosting once to download it.",
            ));
        }
        Ok(dir)
    }

    pub async fn record(&self, world: &str) -> Result<WorldRecord> {
        self.inner
            .index
            .read()
            .await
            .get(world)
            .cloned()
            .ok_or_else(|| Error::invalid(format!("Unknown world: {world}")))
    }

    async fn index_upsert(&self, record: WorldRecord) -> Result<()> {
        let mut index = self.inner.index.write().await;
        index.upsert(record);
        index.save(&self.inner.paths.index_file())
    }

    fn world_dir(&self, record: &WorldRecord) -> Result<PathBuf> {
        if !repo_name_is_syncraft(&record.repo_name) || record.repo_name.contains(['/', '\\']) {
            return Err(Error::invalid(
                "World id is not a valid Syncraft repository.",
            ));
        }
        Ok(self.inner.paths.world_dir(&record.repo_name))
    }

    async fn identity(&self) -> Result<Arc<DeviceIdentity>> {
        let mut guard = self.inner.identity.lock().await;
        if let Some(identity) = guard.as_ref() {
            return Ok(identity.clone());
        }
        match DeviceIdentity::load_or_create(&self.inner.paths.iroh_key_file()) {
            Ok(identity) => {
                let identity = Arc::new(identity);
                *guard = Some(identity.clone());
                Ok(identity)
            }
            Err(err) => {
                *self.inner.iroh_error.write().await = Some(err.to_string());
                Err(err)
            }
        }
    }

    async fn identity_id_optional(&self) -> Option<String> {
        self.identity().await.ok().map(|i| i.public_id())
    }

    fn emit(&self, event: CoreEvent) {
        let _ = self.inner.events.send(event);
    }

    fn emit_progress(
        &self,
        world: Option<&str>,
        task: &str,
        pct: Option<f32>,
        detail: Option<String>,
    ) {
        self.emit(CoreEvent::Progress {
            world: world.map(str::to_string),
            task: task.to_string(),
            pct,
            detail,
        });
    }

    /// One weighted bar across world creation: runtime download, repository setup, file uploads,
    /// and final settings. Sub-task rows still carry their own live progress.
    fn emit_create_progress(&self, world: &str, pct: f32, stage: &str) {
        self.emit_progress(
            Some(world),
            "Creating world",
            Some(pct.clamp(0.0, 1.0)),
            Some(stage.to_string()),
        );
    }

    /// The same weighted bar for adding an existing repository or folder.
    fn emit_add_progress(&self, world: &str, pct: f32, stage: &str) {
        self.emit_progress(
            Some(world),
            "Adding world",
            Some(pct.clamp(0.0, 1.0)),
            Some(stage.to_string()),
        );
    }

    /// The weighted bar for renaming a server, shown inline in Settings.
    fn emit_rename_progress(&self, world: &str, pct: f32, stage: &str) {
        self.emit_progress(
            Some(world),
            "Renaming server",
            Some(pct.clamp(0.0, 1.0)),
            Some(stage.to_string()),
        );
    }

    /// The weighted bar for changing a world's Minecraft version, shown inline in Settings.
    fn emit_version_progress(&self, world: &str, pct: f32, stage: &str) {
        self.emit_progress(
            Some(world),
            "Changing Minecraft version",
            Some(pct.clamp(0.0, 1.0)),
            Some(stage.to_string()),
        );
    }

    fn progress_callback(
        &self,
        world: Option<&str>,
        task: &str,
        _total_hint: Option<u64>,
    ) -> ProgressCallback {
        struct ProgressGate {
            last_pct: u8,
            last_emit: std::time::Instant,
            last_bytes: u64,
        }
        let sender = self.inner.events.clone();
        let world = world.map(str::to_string);
        let task = task.to_string();
        let gate = Arc::new(std::sync::Mutex::new(ProgressGate {
            last_pct: 101,
            last_emit: std::time::Instant::now(),
            last_bytes: 0,
        }));
        Arc::new(move |done, total| {
            let pct = total
                .filter(|t| *t > 0)
                .map(|t| ((done as f64 / t as f64) * 100.0).clamp(0.0, 100.0) as u8);
            let changed = if let Ok(mut guard) = gate.lock() {
                match pct {
                    Some(value) => {
                        if guard.last_pct != value {
                            guard.last_pct = value;
                            guard.last_emit = std::time::Instant::now();
                            guard.last_bytes = done;
                            true
                        } else {
                            false
                        }
                    }
                    None => {
                        let due = done == 0
                            || done.saturating_sub(guard.last_bytes) >= 256 * 1024
                            || guard.last_emit.elapsed() >= Duration::from_millis(100);
                        if due {
                            guard.last_emit = std::time::Instant::now();
                            guard.last_bytes = done;
                        }
                        due
                    }
                }
            } else {
                true
            };
            if changed {
                let _ = sender.send(CoreEvent::Progress {
                    world: world.clone(),
                    task: task.clone(),
                    pct: pct.map(|p| p as f32 / 100.0),
                    detail: None,
                });
            }
        })
    }

    fn server_line_sink(&self, world: &str) -> LineSink {
        let core = self.clone();
        let world = world.to_string();
        Arc::new(move |line, _stderr| {
            {
                if let Ok(mut history) = core.inner.console_history.try_lock() {
                    let entry = history.entry(world.clone()).or_default();
                    entry.push(line.clone());
                    if entry.len() > 2000 {
                        entry.drain(0..entry.len() - 2000);
                    }
                }
            }
            core.emit(CoreEvent::ConsoleLine {
                world: world.clone(),
                line: line.clone(),
            });
            if line.contains("Done (") {
                let core = core.clone();
                let world = world.clone();
                tokio::spawn(async move {
                    core.set_server_status(
                        &world,
                        ServerStatus {
                            phase: ServerPhase::Running,
                            detail: None,
                            exit_code: None,
                        },
                    )
                    .await;
                });
            }
        })
    }

    fn bridge_log_sink(&self, world: &str) -> Arc<dyn Fn(String) + Send + Sync> {
        let core = self.clone();
        let world = world.to_string();
        Arc::new(move |line| {
            core.emit(CoreEvent::ConsoleLine {
                world: world.clone(),
                line,
            });
        })
    }

    async fn set_server_status(&self, world: &str, status: ServerStatus) {
        self.inner
            .last_server
            .write()
            .await
            .insert(world.to_string(), status.clone());
        self.emit(CoreEvent::ServerState {
            world: world.to_string(),
            status,
        });
    }

    fn spawn_server_monitor(
        &self,
        world: &str,
        session: Arc<HostSession>,
        bridge: Arc<HostBridge>,
    ) {
        let core = self.clone();
        let world = world.to_string();
        let session_id = session.lock.session.clone();
        tokio::spawn(async move {
            let exit = session.server.wait().await;
            bridge.stop().await;
            {
                let mut servers = core.inner.servers.lock().await;
                if servers
                    .get(&world)
                    .map(|s| s.lock.session == session_id)
                    .unwrap_or(false)
                {
                    servers.remove(&world);
                }
            }
            let status = exit.status();
            core.inner
                .last_server
                .write()
                .await
                .insert(world.clone(), status.clone());
            core.emit(CoreEvent::ServerState {
                world: world.clone(),
                status,
            });
            core.emit(CoreEvent::WorldsChanged);
        });
    }

    async fn stop_all_bridges(&self) {
        let bridges: Vec<_> = self
            .inner
            .clients
            .lock()
            .await
            .drain()
            .map(|(_, b)| b)
            .collect();
        for bridge in bridges {
            bridge.stop().await;
        }
    }

    fn warn_tests_only(&self, _what: &str) {}

    pub async fn bridge_status(&self, world: &str) -> Option<String> {
        let clients = self.inner.clients.lock().await;
        let bridge = clients.get(world)?;
        Some(bridge.address())
    }

    pub async fn bridge_error(&self, world: &str) -> Option<String> {
        let clients = self.inner.clients.lock().await;
        let bridge = clients.get(world)?.clone();
        bridge.last_error().await
    }

    pub async fn world_members(&self, world: &str) -> Result<WorldConfig> {
        Ok(self.world_state(world).await?.config)
    }

    pub async fn world_performance(&self, world: &str) -> Result<PerformanceSnapshot> {
        let record = self.record(world).await?;
        let dir = self.world_dir(&record)?;
        let prefs = self.inner.config.read().await.prefs(world);
        let session = self.inner.servers.lock().await.get(world).cloned();
        let console_lines = self
            .inner
            .console_history
            .lock()
            .await
            .get(world)
            .map(|h| h.len())
            .unwrap_or(0);

        let world_disk_bytes = if dir.exists() {
            let scan_dir = dir.clone();
            tokio::task::spawn_blocking(move || {
                walkdir::WalkDir::new(&scan_dir)
                    .into_iter()
                    .filter_map(|e| e.ok())
                    .filter(|e| e.file_type().is_file())
                    .filter_map(|e| e.metadata().ok().map(|m| m.len()))
                    .sum::<u64>()
            })
            .await
            .unwrap_or(0)
        } else {
            0
        };

        let (hosting, server_pid, allocated_ram_mb, uptime_secs) = match session {
            Some(ref s) => {
                let elapsed = Utc::now()
                    .signed_duration_since(s.server.started_at())
                    .num_seconds()
                    .max(0) as u64;
                (true, s.server.pid(), s.server.ram_mb(), Some(elapsed))
            }
            None => (false, None, prefs.ram_mb, None),
        };

        let mut sys = self.inner.system_monitor.lock().await;
        sys.refresh_cpu_usage();
        sys.refresh_memory();
        let cpu_cores = sys.cpus().len().max(1);
        let system_cpu_pct = sys.global_cpu_usage();
        let system_used_ram_mb = sys.used_memory() / (1024 * 1024);
        let system_total_ram_mb = sys.total_memory() / (1024 * 1024);

        let (server_cpu_pct, server_ram_mb) = if let Some(pid) = server_pid {
            let sys_pid = sysinfo::Pid::from_u32(pid);
            sys.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[sys_pid]));
            match sys.process(sys_pid) {
                Some(proc_info) => (
                    Some(proc_info.cpu_usage() / cpu_cores as f32),
                    Some(proc_info.memory() / (1024 * 1024)),
                ),
                None => (None, None),
            }
        } else {
            (None, None)
        };

        Ok(PerformanceSnapshot {
            hosting,
            server_pid,
            server_cpu_pct,
            server_ram_mb,
            allocated_ram_mb,
            uptime_secs,
            system_cpu_pct,
            system_used_ram_mb,
            system_total_ram_mb,
            cpu_cores,
            world_disk_bytes,
            console_lines,
        })
    }
}

fn refresh_index_from_disk(paths: &DataPaths, index: &mut WorldIndex) {
    let Ok(entries) = std::fs::read_dir(paths.worlds_dir()) else {
        return;
    };
    for entry in entries.flatten() {
        if !entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if !repo_name_is_syncraft(&name) || index.get(&name).is_some() || index.is_removed(&name) {
            continue;
        }
        let Ok(config) = WorldConfig::load(&entry.path().join("syncraft.toml")) else {
            continue;
        };
        index.upsert(WorldRecord {
            repo_name: name.clone(),
            repo_full_name: format!("{}/{}", config.owner().github, name),
            owner: config.owner().github.clone(),
            name: config.name.clone(),
            minecraft_version: config.minecraft_version.clone(),
            added_at: Utc::now(),
        });
    }
}

fn verify_world_dir(paths: &DataPaths, dir: &Path) -> Result<()> {
    let worlds = paths.worlds_dir();
    let dir = dir
        .canonicalize()
        .map_err(|e| Error::storage(format!("Could not resolve {}: {e}", dir.display())))?;
    let worlds = worlds
        .canonicalize()
        .map_err(|e| Error::storage(format!("Could not resolve data folder: {e}")))?;
    if !dir.starts_with(&worlds) || dir == worlds {
        return Err(Error::storage(
            "Refusing to delete a folder outside Syncraft's worlds directory.",
        ));
    }
    Ok(())
}

fn split_full_name(record: &WorldRecord) -> Result<(&str, &str)> {
    record.repo_full_name.split_once('/').ok_or_else(|| {
        Error::invalid("The world's GitHub repository name is malformed. Re-add the world.")
    })
}

/// Keep the local save visible when the follow-up GitHub push fails.
fn saved_properties_error(context: &str, err: Error) -> Error {
    let action = err.action.unwrap_or_else(|| {
        "Retry Save server properties, or publish the change with Sync under Settings → Local changes."
            .to_string()
    });
    let mut wrapped = Error::new(
        err.kind,
        format!(
            "Server properties saved on this device, but {context}: {}",
            err.message
        ),
    )
    .with_action(action);
    if let Some(status) = err.status {
        wrapped = wrapped.with_status(status);
    }
    wrapped
}

fn read_outgoing_tickets(paths: &DataPaths) -> HashMap<String, IncomingInvite> {
    let Ok(bytes) = std::fs::read(paths.outgoing_invites_file()) else {
        return HashMap::new();
    };
    let Ok(mut tickets) = serde_json::from_slice::<HashMap<String, IncomingInvite>>(&bytes) else {
        tracing::warn!("outgoing invite tickets were unreadable; ignoring them");
        return HashMap::new();
    };
    let now = Utc::now();
    tickets.retain(|_, invite| {
        let syncraft = invite
            .repo_full_name
            .rsplit('/')
            .next()
            .is_some_and(repo_name_is_syncraft);
        syncraft
            && invite
                .received_at
                .is_none_or(|issued| now - issued <= chrono::Duration::days(7))
    });
    tickets
}

fn write_outgoing_tickets(
    paths: &DataPaths,
    tickets: &HashMap<String, IncomingInvite>,
) -> Result<()> {
    let bytes = serde_json::to_vec(tickets)?;
    crate::fsutil::write_private(&paths.outgoing_invites_file(), &bytes)
}

fn read_incoming_invites(paths: &DataPaths) -> Vec<IncomingInvite> {
    let Ok(bytes) = std::fs::read(paths.incoming_invites_file()) else {
        return Vec::new();
    };
    match serde_json::from_slice::<Vec<IncomingInvite>>(&bytes) {
        Ok(mut invites) => {
            invites.retain(|invite| {
                invite
                    .repo_full_name
                    .rsplit('/')
                    .next()
                    .is_some_and(repo_name_is_syncraft)
            });
            invites
        }
        Err(_) => {
            tracing::warn!("incoming invite requests were unreadable; ignoring them");
            Vec::new()
        }
    }
}

fn write_incoming_invites(paths: &DataPaths, invites: &[IncomingInvite]) -> Result<()> {
    let bytes = serde_json::to_vec(invites)?;
    crate::fsutil::write_private(&paths.incoming_invites_file(), &bytes)
}

/// Accept the URL shapes GitHub shows: `https://github.com/owner/repo`, `owner/repo`,
/// `git@github.com:owner/repo.git`, and a trailing `/` or `.git`.
fn parse_github_repo_input(input: &str) -> Result<(String, String)> {
    let trimmed = input.trim().trim_end_matches('/');
    let without_scheme = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .unwrap_or(trimmed);
    let path = if let Some(rest) = without_scheme.strip_prefix("github.com/") {
        rest
    } else if let Some(rest) = without_scheme.strip_prefix("www.github.com/") {
        rest
    } else if let Some(rest) = without_scheme.strip_prefix("git@github.com:") {
        rest
    } else {
        without_scheme
    };
    let path = path.strip_suffix(".git").unwrap_or(path);
    let mut parts = path.split('/');
    let owner = parts.next().unwrap_or_default().trim();
    let repo = parts.next().unwrap_or_default().trim();
    if owner.is_empty() || repo.is_empty() {
        return Err(Error::invalid(
            "Paste a GitHub repository URL or owner/repo.",
        ));
    }
    validate_github(owner)?;
    if repo.len() > 100
        || repo == "."
        || repo == ".."
        || !repo
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
    {
        return Err(Error::invalid(
            "That does not look like a GitHub repository name.",
        ));
    }
    Ok((owner.to_string(), repo.to_string()))
}

/// The requested display name, or a readable name derived from a repository/folder name. World
/// names are capped at the same 64 characters `syncraft.toml` validates.
fn world_name_or_default(requested: &str, fallback: &str) -> String {
    let requested = requested.trim();
    let fallback = fallback
        .trim()
        .strip_prefix("syncraft-")
        .unwrap_or(fallback.trim());
    let name = if requested.is_empty() {
        humanize_world_name(fallback)
    } else {
        requested.to_string()
    };
    let name = name.chars().take(64).collect::<String>().trim().to_string();
    if name.is_empty() {
        "Imported world".to_string()
    } else {
        name
    }
}

/// `friends-smp` -> `Friends Smp`; an already human name is only trimmed.
fn humanize_world_name(value: &str) -> String {
    let mut out = String::new();
    let mut capitalise = true;
    for ch in value.replace(['-', '_'], " ").chars() {
        if ch.is_whitespace() {
            if !out.is_empty() && !out.ends_with(' ') {
                out.push(' ');
            }
            capitalise = true;
        } else if capitalise {
            out.extend(ch.to_uppercase());
            capitalise = false;
        } else {
            out.push(ch);
        }
    }
    out.trim().to_string()
}

fn folder_name(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .map(str::to_string)
        .unwrap_or_default()
}

/// Fail early when the destination world folder exists and has anything in it.
fn ensure_empty_destination(dest: &Path) -> Result<()> {
    if !dest.exists() {
        return Ok(());
    }
    let empty = std::fs::read_dir(dest)
        .map(|mut entries| entries.next().is_none())
        .unwrap_or(false);
    if !empty {
        return Err(Error::conflict(format!(
            "{} already exists and is not empty. Choose a different world name or remove the old folder.",
            dest.display()
        )));
    }
    Ok(())
}

async fn remove_local_copy(dir: &Path) {
    let _ = tokio::fs::remove_dir_all(dir).await;
}

/// Canonicalise a path that may not exist yet by canonicalising its parent.
fn absolute_path(path: &Path) -> Result<PathBuf> {
    if let Ok(path) = path.canonicalize() {
        return Ok(path);
    }
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let parent = parent
        .canonicalize()
        .unwrap_or_else(|_| parent.to_path_buf());
    Ok(parent.join(path.file_name().unwrap_or_default()))
}

fn properties_text(settings: &NewWorldSettings) -> String {
    let mut text = settings
        .server_properties()
        .into_iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<Vec<_>>()
        .join("\n");
    text.push('\n');
    text
}

/// Write the files every Syncraft world needs. An imported `server.properties` is preserved: the
/// new-world switches only fill in a missing file. The line-ending and ignore files are
/// canonical because a fresh clone has no untracked files to reveal.
fn write_world_metadata(
    dir: &Path,
    config: &WorldConfig,
    settings: &NewWorldSettings,
) -> Result<()> {
    config.save(&dir.join("syncraft.toml"))?;
    std::fs::write(
        dir.join(".gitattributes"),
        crate::models::GITATTRIBUTES.as_bytes(),
    )?;
    std::fs::write(dir.join(".gitignore"), crate::models::GITIGNORE.as_bytes())?;
    if !dir.join("server.properties").exists() {
        crate::server::props::merge(dir, &settings.server_properties())?;
    }
    Ok(())
}

/// Copy a save folder (into `world/`) or a server folder (as-is) into the world clone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FolderCopy {
    /// Copy every non-generated file from a folder the user chose.
    WholeServer,
    /// Copy only world directories and small server configuration files from a public server
    /// repository. Launchers, tunnels, jars, crash logs and other runtime baggage are left behind.
    WorldDataOnly,
}

fn copy_world_tree(
    source: &Path,
    dest: &Path,
    into_world: bool,
    copy: FolderCopy,
) -> Result<(u64, u64)> {
    let target_root = if into_world {
        dest.join("world")
    } else {
        dest.to_path_buf()
    };
    std::fs::create_dir_all(&target_root)?;
    let mut files = 0u64;
    let mut bytes = 0u64;
    let walker = walkdir::WalkDir::new(source)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| {
            let relative = entry.path().strip_prefix(source).unwrap_or(entry.path());
            if relative.as_os_str().is_empty() {
                return true;
            }
            if relative
                .components()
                .any(|component| component.as_os_str() == ".git")
            {
                return false;
            }
            if relative.file_name().and_then(|name| name.to_str()) == Some("host.lock.json") {
                return false;
            }
            if crate::sync::lock::should_skip_world_path(relative) {
                return false;
            }
            if copy == FolderCopy::WorldDataOnly {
                let name = relative.file_name().and_then(|name| name.to_str());
                if matches!(
                    name,
                    Some("syncraft.toml" | ".gitattributes" | ".gitignore")
                ) {
                    return false;
                }
            }
            if copy == FolderCopy::WorldDataOnly && !into_world {
                if relative.components().count() > 1 {
                    return true;
                }
                if entry.file_type().is_dir() {
                    let name = relative.to_string_lossy();
                    return name.starts_with("world")
                        || source.join(relative).join("level.dat").is_file();
                }
                let name = relative.to_string_lossy();
                return matches!(
                    name.as_ref(),
                    "server.properties"
                        | "eula.txt"
                        | "ops.json"
                        | "whitelist.json"
                        | "banned-ips.json"
                        | "banned-players.json"
                        | "server-icon.png"
                        | "level.dat"
                        | "level.dat_old"
                );
            }
            true
        });
    for entry in walker {
        let entry =
            entry.map_err(|err| Error::storage(format!("Could not read the folder: {err}")))?;
        let relative = entry.path().strip_prefix(source).unwrap_or(entry.path());
        if relative.as_os_str().is_empty() {
            continue;
        }
        let target = target_root.join(relative);
        if entry.file_type().is_dir() {
            std::fs::create_dir_all(&target)?;
        } else if entry.file_type().is_file() {
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::copy(entry.path(), &target).map_err(|err| {
                Error::storage(format!("Could not copy {}: {err}", entry.path().display()))
            })?;
            files += 1;
            bytes += entry.metadata().map(|metadata| metadata.len()).unwrap_or(0);
        }
    }
    Ok((files, bytes))
}

/// Refuse a source folder that contains a file GitHub will reject before Syncraft copies anything.
fn ensure_source_pushable(source: &Path) -> Result<()> {
    let check = crate::sync::lock::scan_large_files(source)?;
    if check.blocked.is_empty() {
        return Ok(());
    }
    let names = check
        .blocked
        .iter()
        .take(3)
        .map(|path| {
            path.strip_prefix(source)
                .unwrap_or(path)
                .display()
                .to_string()
        })
        .collect::<Vec<_>>()
        .join(", ");
    Err(Error::conflict(format!(
        "The folder contains a file larger than GitHub's 100 MB limit: {names}. Syncraft did not copy it."
    ))
    .with_action("Move the large files out of the folder, then add it again."))
}

fn is_world_save_folder(dir: &Path) -> bool {
    dir.join("level.dat").is_file() || dir.join("level.dat_old").is_file()
}

/// A copied world belongs to the account that publishes it: keep every existing member but put
/// the signed-in user first, which is the owner slot in `syncraft.toml`.
fn make_config_owner(config: &mut WorldConfig, login: &str, iroh_id: Option<String>) {
    if let Some(position) = config
        .members
        .iter()
        .position(|member| member.github.eq_ignore_ascii_case(login))
    {
        let mut member = config.members.remove(position);
        if member.iroh_id.trim().is_empty() {
            member.iroh_id = iroh_id.unwrap_or_default();
        }
        config.members.insert(0, member);
    } else {
        config.members.insert(
            0,
            Member {
                github: login.to_string(),
                iroh_id: iroh_id.unwrap_or_default(),
            },
        );
    }
}

/// A saves directory contains several worlds; importing it would silently mix them. Resolve what
/// to copy: a save folder's contents go into `world/`, a server folder is copied as-is, and a
/// `saves` parent with a single world imports that world.
fn resolve_import_source(source: &Path) -> Result<(PathBuf, bool)> {
    if is_world_save_folder(source) {
        return Ok((source.to_path_buf(), true));
    }
    let mut nested = Vec::new();
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == "world" || name.starts_with("world_") {
            continue;
        }
        if entry.path().join("level.dat").is_file() {
            nested.push(entry.path());
        }
    }
    if nested.len() > 1 {
        return Err(Error::invalid(
            "That folder contains more than one Minecraft world. Choose a single world folder.",
        )
        .with_action("Open the folder and choose the save that contains level.dat."));
    }
    if nested.len() == 1 {
        // A server root with a custom `level-name` has its save beside server.properties. A
        // plain saves directory has no server files, so the single save is what the user meant.
        let server_root = [
            "server.properties",
            "eula.txt",
            "ops.json",
            "whitelist.json",
            "banned-ips.json",
            "banned-players.json",
            "usercache.json",
        ]
        .iter()
        .any(|name| source.join(name).is_file());
        if !server_root {
            return Ok((nested.pop().unwrap_or_default(), true));
        }
    }
    Ok((source.to_path_buf(), false))
}

#[allow(dead_code)]
fn _keep_imports(_: BTreeMap<(), ()>) {}

pub use crate::github::invites;

async fn port_occupied(port: u16) -> bool {
    for host in ["127.0.0.1", "::1"] {
        if let Ok(Ok(_)) = tokio::time::timeout(
            Duration::from_millis(300),
            tokio::net::TcpStream::connect((host, port)),
        )
        .await
        {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::auth::{MemoryTokenStore, NoopTokenStore};

    async fn test_core(dir: &Path) -> Core {
        Core::load(CoreOptions {
            data_dir: Some(dir.to_path_buf()),
            allow_browser_open: false,
            token_store: Some(Arc::new(MemoryTokenStore::default())),
            invite_token_store: Some(Arc::new(NoopTokenStore)),
            ..CoreOptions::default()
        })
        .await
        .unwrap()
    }

    fn seed_world(dir: &Path) {
        let world = dir.join("worlds").join("syncraft-friends");
        std::fs::create_dir_all(world.join(".git")).unwrap();
        let config = WorldConfig::new_owned("Friends", "1.21.4", "alice");
        std::fs::write(world.join("syncraft.toml"), config.to_toml().unwrap()).unwrap();
        let lock = LockFile::new("alice", "Alice-PC", "abc");
        lock.save(&world.join("host.lock.json")).unwrap();
    }

    #[tokio::test]
    async fn loads_health_with_the_bundled_github_client_id() {
        let dir = tempfile::tempdir().unwrap();
        let core = test_core(dir.path()).await;
        let health = core.health().await;
        assert!(health.github_configured);
        assert!(health.user.is_none());
        assert!(health.data_dir.exists());
        assert_eq!(
            crate::config::BUNDLED_GITHUB_CLIENT_ID,
            Some("Iv23li5LAvR6NvPq92G3")
        );
    }

    #[tokio::test]
    async fn discovers_a_cloned_world_on_startup() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("worlds")).unwrap();
        seed_world(dir.path());
        let core = test_core(dir.path()).await;
        let worlds = core.list_worlds().await;
        assert_eq!(worlds.len(), 1);
        assert_eq!(worlds[0].record.repo_name, "syncraft-friends");
        assert!(worlds[0].local_copy);
        assert_eq!(worlds[0].lock.as_ref().unwrap().holder, "alice");
    }

    #[tokio::test]
    async fn world_state_reads_local_members_and_lock() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("worlds")).unwrap();
        seed_world(dir.path());
        let core = test_core(dir.path()).await;
        let state = core.world_state("syncraft-friends").await.unwrap();
        assert_eq!(state.config.name, "Friends");
        assert_eq!(state.lock.unwrap().device, "Alice-PC");
        assert!(state.local_copy);
        assert_eq!(state.bridge_location.as_deref(), Some("localhost:25565"));
    }

    #[tokio::test]
    async fn eula_and_delete_local_copy() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("worlds")).unwrap();
        seed_world(dir.path());
        let core = test_core(dir.path()).await;
        assert!(core.needs_eula("syncraft-friends").await);
        core.accept_eula("syncraft-friends").await.unwrap();
        assert!(!core.needs_eula("syncraft-friends").await);
        std::fs::remove_file(dir.path().join("worlds/syncraft-friends/host.lock.json")).unwrap();
        std::fs::remove_dir_all(dir.path().join("worlds/syncraft-friends/.git")).unwrap();
        core.delete_local_copy("syncraft-friends").await.unwrap();
        assert!(!dir.path().join("worlds/syncraft-friends").exists());
        assert_eq!(core.list_worlds().await.len(), 1);
        assert!(!core.list_worlds().await[0].local_copy);
    }

    #[tokio::test]
    async fn creates_a_private_repo_and_does_not_overwrite_the_generated_readme() {
        use serde_json::json;
        use wiremock::matchers::{body_partial_json, method, path, path_regex};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/user"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "login": "alice", "id": 1
            })))
            .mount(&server)
            .await;
        let repo = json!({
            "id": 42, "name": "syncraft-friends-smp",
            "full_name": "alice/syncraft-friends-smp", "private": true,
            "owner": {"login": "alice"}, "default_branch": "main"
        });
        Mock::given(method("POST"))
            .and(path("/user/repos"))
            .and(body_partial_json(
                json!({"private": true, "auto_init": true}),
            ))
            .respond_with(ResponseTemplate::new(201).set_body_json(repo.clone()))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/repos/alice/syncraft-friends-smp"))
            .respond_with(ResponseTemplate::new(200).set_body_json(repo))
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path_regex(
                r"^/repos/alice/syncraft-friends-smp/contents/.*",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "content": {"sha": "abc"}, "commit": {"sha": "def"}
            })))
            .mount(&server)
            .await;

        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(MemoryTokenStore::default());
        store
            .seed(
                "test-token",
                crate::github::auth::GithubUser {
                    login: "alice".into(),
                    id: 1,
                    name: None,
                    avatar_url: None,
                    html_url: None,
                },
            )
            .await;
        let core = Core::load(CoreOptions {
            data_dir: Some(dir.path().to_path_buf()),
            client_id: Some("test-client".into()),
            token_store: Some(store),
            invite_token_store: Some(Arc::new(NoopTokenStore)),
            api_base: Some(server.uri()),
            allow_browser_open: false,
            ..CoreOptions::default()
        })
        .await
        .unwrap();
        let record = core
            .create_world_repository("Friends SMP", "1.21.4", 4096)
            .await
            .unwrap();
        assert_eq!(record.repo_full_name, "alice/syncraft-friends-smp");
        assert_eq!(core.list_worlds().await.len(), 1);
        let requests = server.received_requests().await.unwrap();
        let paths: Vec<String> = requests.iter().map(|r| r.url.path().to_string()).collect();
        assert!(paths.iter().any(|p| p.ends_with("syncraft.toml")));
        assert!(paths.iter().any(|p| p.ends_with(".gitattributes")));
        assert!(paths.iter().any(|p| p.ends_with(".gitignore")));
        assert!(!paths.iter().any(|p| p.ends_with("README.md")));
    }

    #[tokio::test]
    async fn preferences_persist() {
        let dir = tempfile::tempdir().unwrap();
        let core = test_core(dir.path()).await;
        let mut prefs = core.config().await.prefs("syncraft-friends");
        prefs.ram_mb = 6144;
        prefs.server_port = 25570;
        core.set_prefs("syncraft-friends", prefs.clone())
            .await
            .unwrap();
        let core2 = test_core(dir.path()).await;
        assert_eq!(core2.config().await.prefs("syncraft-friends"), prefs);
    }

    #[tokio::test]
    async fn discovers_shared_worlds_from_github_user_repos() {
        use base64::Engine;
        use serde_json::json;
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        let encode_toml = |cfg: &WorldConfig| {
            base64::engine::general_purpose::STANDARD.encode(cfg.to_toml().unwrap().as_bytes())
        };

        let mut bob_cfg = WorldConfig::new_owned("Bob SMP", "1.21.4", "bob");
        bob_cfg.members.push(crate::models::Member {
            github: "alice".into(),
            iroh_id: String::new(),
        });
        let bob_toml_b64 = encode_toml(&bob_cfg);

        let mut carol_cfg = WorldConfig::new_owned("Carol Live", "1.21.4", "carol");
        carol_cfg.members.push(crate::models::Member {
            github: "alice".into(),
            iroh_id: String::new(),
        });
        let carol_toml_b64 = encode_toml(&carol_cfg);

        let other_cfg = WorldConfig::new_owned("Other", "1.21.4", "bob");
        let other_toml_b64 = encode_toml(&other_cfg);

        let lock_b64 = base64::engine::general_purpose::STANDARD
            .encode(serde_json::to_vec(&LockFile::new("carol", "Carol-PC", "iroh-carol")).unwrap());

        Mock::given(method("GET"))
            .and(path("/user"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "login": "alice", "id": 1
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/user/repos"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {
                    "id": 1, "name": "not-a-world", "full_name": "alice/not-a-world",
                    "private": true, "owner": {"login": "alice"}, "default_branch": "main"
                },
                {
                    "id": 2, "name": "syncraft-empty", "full_name": "alice/syncraft-empty",
                    "private": true, "owner": {"login": "alice"}, "default_branch": "main"
                },
                {
                    "id": 3, "name": "syncraft-other", "full_name": "bob/syncraft-other",
                    "private": true, "owner": {"login": "bob"}, "default_branch": "main"
                },
                {
                    "id": 4, "name": "syncraft-smp", "full_name": "bob/syncraft-smp",
                    "private": true, "owner": {"login": "bob"}, "default_branch": "main"
                },
                {
                    "id": 5, "name": "syncraft-live", "full_name": "carol/syncraft-live",
                    "private": true, "owner": {"login": "carol"}, "default_branch": "main"
                }
            ])))
            .mount(&server)
            .await;

        for (id, name, full, owner) in [
            (2, "syncraft-empty", "alice/syncraft-empty", "alice"),
            (3, "syncraft-other", "bob/syncraft-other", "bob"),
            (4, "syncraft-smp", "bob/syncraft-smp", "bob"),
            (5, "syncraft-live", "carol/syncraft-live", "carol"),
        ] {
            Mock::given(method("GET"))
                .and(path(format!("/repos/{full}")))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "id": id, "name": name, "full_name": full,
                    "private": true, "owner": {"login": owner}, "default_branch": "main"
                })))
                .mount(&server)
                .await;
        }

        Mock::given(method("GET"))
            .and(path("/repos/alice/syncraft-empty/contents/syncraft.toml"))
            .respond_with(ResponseTemplate::new(404).set_body_json(json!({"message": "Not Found"})))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/repos/bob/syncraft-other/contents/syncraft.toml"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "name": "syncraft.toml", "path": "syncraft.toml", "sha": "s1",
                "content": other_toml_b64, "encoding": "base64"
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/repos/bob/syncraft-smp/contents/syncraft.toml"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "name": "syncraft.toml", "path": "syncraft.toml", "sha": "s2",
                "content": bob_toml_b64, "encoding": "base64"
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/repos/bob/syncraft-smp/contents/host.lock.json"))
            .respond_with(ResponseTemplate::new(404).set_body_json(json!({"message": "Not Found"})))
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path("/repos/bob/syncraft-smp/contents/syncraft.toml"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "content": {"sha": "s2-new"}, "commit": {"sha": "c1"}
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/repos/carol/syncraft-live/contents/syncraft.toml"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "name": "syncraft.toml", "path": "syncraft.toml", "sha": "s3",
                "content": carol_toml_b64, "encoding": "base64"
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/repos/carol/syncraft-live/contents/host.lock.json"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "name": "host.lock.json", "path": "host.lock.json", "sha": "l1",
                "content": lock_b64, "encoding": "base64"
            })))
            .mount(&server)
            .await;

        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(MemoryTokenStore::default());
        store
            .seed(
                "test-token",
                crate::github::auth::GithubUser {
                    login: "alice".into(),
                    id: 1,
                    name: None,
                    avatar_url: None,
                    html_url: None,
                },
            )
            .await;
        let core = Core::load(CoreOptions {
            data_dir: Some(dir.path().to_path_buf()),
            client_id: Some("test-client".into()),
            token_store: Some(store),
            invite_token_store: Some(Arc::new(NoopTokenStore)),
            api_base: Some(server.uri()),
            allow_browser_open: false,
            ..CoreOptions::default()
        })
        .await
        .unwrap();

        let discovered = core.discover_worlds().await.unwrap();
        assert_eq!(discovered.len(), 2);
        let worlds = core.list_worlds().await;
        let names: Vec<&str> = worlds
            .iter()
            .map(|w| w.record.repo_full_name.as_str())
            .collect();
        assert!(names.contains(&"bob/syncraft-smp"));
        assert!(names.contains(&"carol/syncraft-live"));

        // Second pass is idempotent and does not duplicate worlds.
        let second = core.discover_worlds().await.unwrap();
        assert!(second.is_empty());
        assert_eq!(core.list_worlds().await.len(), 2);

        // Persisted in worlds.json across restarts.
        let reloaded = WorldIndex::load(&dir.path().join("worlds.json")).unwrap();
        assert_eq!(reloaded.worlds.len(), 2);
    }

    #[tokio::test]
    async fn creates_world_with_custom_server_properties() {
        use base64::Engine;
        use serde_json::json;
        use wiremock::matchers::{method, path, path_regex};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/user"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "login": "alice", "id": 1
            })))
            .mount(&server)
            .await;
        let repo = json!({
            "id": 43, "name": "syncraft-hardcore-realm",
            "full_name": "alice/syncraft-hardcore-realm", "private": true,
            "owner": {"login": "alice"}, "default_branch": "main"
        });
        Mock::given(method("POST"))
            .and(path("/user/repos"))
            .respond_with(ResponseTemplate::new(201).set_body_json(repo.clone()))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/repos/alice/syncraft-hardcore-realm"))
            .respond_with(ResponseTemplate::new(200).set_body_json(repo))
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path_regex(
                r"^/repos/alice/syncraft-hardcore-realm/contents/.*",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "content": {"sha": "abc"}, "commit": {"sha": "def"}
            })))
            .mount(&server)
            .await;

        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(MemoryTokenStore::default());
        store
            .seed(
                "test-token",
                crate::github::auth::GithubUser {
                    login: "alice".into(),
                    id: 1,
                    name: None,
                    avatar_url: None,
                    html_url: None,
                },
            )
            .await;
        let core = Core::load(CoreOptions {
            data_dir: Some(dir.path().to_path_buf()),
            client_id: Some("test-client".into()),
            token_store: Some(store),
            invite_token_store: Some(Arc::new(NoopTokenStore)),
            api_base: Some(server.uri()),
            allow_browser_open: false,
            ..CoreOptions::default()
        })
        .await
        .unwrap();

        let settings = NewWorldSettings {
            hardcore: true,
            online_mode: false,
            pvp: false,
            allow_flight: true,
            seed: String::new(),
        };
        core.create_world_repository_with_settings("Hardcore Realm", "1.21.4", 4096, settings)
            .await
            .unwrap();

        let requests = server.received_requests().await.unwrap();
        let props_req = requests
            .iter()
            .find(|r| r.url.path().ends_with("/contents/server.properties"))
            .expect("server.properties should be committed on world creation");
        let body: serde_json::Value = serde_json::from_slice(&props_req.body).unwrap();
        let encoded = body["content"].as_str().unwrap();
        let decoded = String::from_utf8(
            base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .unwrap(),
        )
        .unwrap();
        assert!(decoded.contains("hardcore=true"));
        assert!(decoded.contains("online-mode=false"));
        assert!(decoded.contains("pvp=false"));
        assert!(decoded.contains("allow-flight=true"));

        // Opening world folder before local clone returns a clear not-ready error.
        let err = core
            .open_world_folder("syncraft-hardcore-realm")
            .await
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::NotReady);
    }

    #[tokio::test]
    async fn world_performance_reports_system_and_world_disk_metrics() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("worlds")).unwrap();
        seed_world(dir.path());
        let region = dir.path().join("worlds/syncraft-friends/world/region");
        std::fs::create_dir_all(&region).unwrap();
        std::fs::write(region.join("r.0.0.mca"), vec![0u8; 4096]).unwrap();

        let core = test_core(dir.path()).await;
        let perf = core.world_performance("syncraft-friends").await.unwrap();
        assert!(perf.system_total_ram_mb > 0);
        assert!(perf.system_used_ram_mb > 0);
        assert!(perf.world_disk_bytes >= 4096);
        assert!(perf.server_pid.is_none());
        assert!(perf.server_ram_mb.is_none());
        assert!(perf.uptime_secs.is_none());
        assert_eq!(perf.allocated_ram_mb, 4096);

        assert!(core.world_performance("does-not-exist").await.is_err());
    }
}
