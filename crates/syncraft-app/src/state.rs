use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{Duration as ChronoDuration, Utc};
use gpui::{AppContext, Bounds, ClipboardItem, Context, Entity, PathPromptOptions, Pixels, Point};
use syncraft_core::config::{Accent, DEFAULT_SERVER_PORT, DeviceConfig, ThemeMode, WorldPrefs};
use syncraft_core::events::WorldCard;
use syncraft_core::github::auth::LoginWait;
use syncraft_core::models::{
    IncomingInvite, LockFile, Member, NewWorldSettings, PendingInvite, PerformanceSnapshot,
    ServerPhase, ServerStatus, SyncStatus, WorldConfig, WorldRecord, WorldState, validate_seed,
};
use syncraft_core::update::{UpdateState, UpdateView};
use syncraft_core::{
    AcceptInviteResult, Core, CoreEvent, CoreHealth, Error, RenameResult, Result,
    ServerPropertiesSaved,
};
use tokio::runtime::Runtime;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

use crate::input::TextInput;
use crate::ports::PortOwner;
use crate::theme::Theme;
use crate::version_picker::VersionPicker;

/// How many times an expired code is regenerated before asking the user to retry.
const MAX_CODE_REGENERATIONS: u32 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Login,
    Home,
    NewWorld,
    World,
    Requests,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorldTab {
    Play,
    Console,
    Performance,
    Members,
    Settings,
}

/// What the New World page is asking the user to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewWorldMode {
    Create,
    LinkRepo,
    ImportFolder,
}

/// The host job the Play button is waiting on, so the button can show its loader and stay
/// disabled until the job ends (successfully or with a dismissible error).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostAction {
    Starting,
    Stopping,
}

/// Why the quit pipeline is running: a normal quit, or restarting into a staged update.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum QuitIntent {
    #[default]
    Quit,
    ApplyUpdate,
}

/// The two sliders under the frosted-glass switch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlassSlider {
    Frost,
    Transparency,
    Blur,
}

#[derive(Debug, Clone, Default)]
pub struct LoginUi {
    pub starting: bool,
    pub device_code: Option<syncraft_core::github::auth::DeviceCode>,
    pub waiting: bool,
    pub expires_at: Option<Instant>,
    pub generation: u64,
    pub attempts: u32,
}

/// State for the second, invitation-only (`repo:invite`) device flow.
#[derive(Default)]
pub struct InviteAuthUi {
    pub configured: bool,
    pub connected: Option<syncraft_core::github::auth::GithubUser>,
    pub starting: bool,
    pub device_code: Option<syncraft_core::github::auth::DeviceCode>,
    pub waiting: bool,
    pub expires_at: Option<Instant>,
    pub generation: u64,
    pub attempts: u32,
}

#[derive(Debug, Clone)]
pub struct UiError {
    pub message: String,
    pub action: Option<String>,
}

impl From<Error> for UiError {
    fn from(value: Error) -> Self {
        Self {
            message: value.message,
            action: value.action,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ProgressItem {
    pub task: String,
    pub pct: Option<f32>,
    pub detail: Option<String>,
}

pub struct LoadedWorld {
    pub state: WorldState,
    pub needs_eula: bool,
    pub history: Vec<String>,
    pub prefs: WorldPrefs,
    pub bridge_address: Option<String>,
    pub bridge_error: Option<String>,
    pub properties: BTreeMap<String, String>,
}

pub enum Msg {
    Event(CoreEvent),
    Busy(String),
    Health(CoreHealth),
    Config(DeviceConfig),
    Worlds(Vec<WorldCard>),
    Invites(Result<Vec<PendingInvite>>),
    IncomingList(Vec<IncomingInvite>),
    LinkFetched(Result<IncomingInvite>),
    LinkAccepted {
        generation: Option<u64>,
        repo_full_name: String,
        result: Result<WorldRecord>,
    },
    LinkReviewExpired {
        generation: u64,
    },
    InviteAuthStarted {
        generation: u64,
        result: Result<syncraft_core::github::auth::DeviceCode>,
    },
    InviteAuthDone {
        generation: u64,
        result: Result<LoginWait>,
    },
    InviteAuthCleared(Result<()>),
    LoginStarted {
        generation: u64,
        result: Result<syncraft_core::github::auth::DeviceCode>,
    },
    LoginDone {
        generation: u64,
        result: Result<LoginWait>,
    },
    Loaded {
        generation: u64,
        result: Result<LoadedWorld>,
    },
    Created(Result<WorldRecord>),
    AddedExisting(Result<WorldRecord>),
    Renamed(Result<RenameResult>),
    /// Changing the Minecraft version of an existing world from its Settings tab.
    VersionChanged(Result<syncraft_core::VersionChangeResult>),
    Hosted(Result<WorldState>),
    Stopped(Result<WorldState>),
    Bridge(Result<u16>),
    BridgeStopped(Result<()>),
    Invited(Result<syncraft_core::models::InviteResult>),
    MemberRemoved(Result<()>),
    Accepted {
        invite: PendingInvite,
        result: Result<AcceptInviteResult>,
    },
    Imported(Result<WorldRecord>),
    Declined(Result<()>),
    ConfigSaved(Result<()>),
    PrefsSaved(Result<()>),
    Versions(Result<Vec<syncraft_core::models::VersionEntry>>),
    ConsoleSent(Result<()>),
    LocalChangesSynced(Result<WorldState>),
    LocalChangesDiscarded(Result<WorldState>),
    LocalChangesForcePushed(Result<WorldState>),
    WorldRefreshed(Result<WorldState>),
    LocalDeleted(Result<()>),
    RepoDeleted(Result<()>),
    FolderOpened(Result<()>),
    PropertiesSaved(Result<ServerPropertiesSaved>),
    Performance(Result<PerformanceSnapshot>),
    Ports(std::result::Result<Vec<PortOwner>, String>),
    PortFreed(std::result::Result<Vec<PortOwner>, String>),
    Logout(Result<()>),
    /// The core's answer to a quit request: the worlds whose server it is hosting.
    QuitHosted(Vec<String>),
    /// The graceful shutdown is done; the app leaves or applies an update.
    QuitReady,
    /// A fresh updater snapshot (bootstrap, the 6 h poll, or the tray).
    Update(UpdateView),
    /// The Settings "Check now" result.
    UpdateChecked(Result<UpdateView>),
    /// `download_update` finished: staged on success.
    UpdateDownloaded(Result<UpdateView>),
    /// `skip_update_version` finished.
    UpdateSkipped(Result<()>),
    /// `apply_staged_update` finished: on success the app relaunches and quits.
    UpdateApplied(Result<()>),
}

pub struct SyncraftApp {
    pub core: Core,
    pub rt: Arc<Runtime>,
    pub tx: UnboundedSender<Msg>,
    pub screen: Screen,
    pub tab: WorldTab,
    pub user: Option<syncraft_core::github::auth::GithubUser>,
    pub health: Option<CoreHealth>,
    pub config: DeviceConfig,
    pub worlds: Vec<WorldCard>,
    pub selected: Option<String>,
    pub world: Option<WorldState>,
    pub needs_eula: bool,
    pub lock: Option<LockFile>,
    pub bridge_address: Option<String>,
    pub bridge_error: Option<String>,
    pub server_props: BTreeMap<String, String>,
    pub invitations: Vec<PendingInvite>,
    /// Requests fetched from a friend's `syncraft:invite` link. Advisory only; GitHub acceptance
    /// still gates access.
    pub incoming: Vec<IncomingInvite>,
    pub link_input: Entity<TextInput>,
    pub last_invite_link: Option<(String, String)>,
    /// Generation and repo of the request currently being polled after "Review on GitHub".
    pub link_review: Option<(u64, String)>,
    link_generation: u64,
    pub versions: Vec<syncraft_core::models::VersionEntry>,
    pub versions_loading: bool,
    pub include_snapshots: bool,
    /// New world's version section: snapshot switch, release chips and exact-version field.
    pub new_version: Entity<VersionPicker>,
    pub new_settings: NewWorldSettings,
    pub login: LoginUi,
    pub invite_auth: InviteAuthUi,
    pub browser_url: Option<String>,
    pub browser_invite: Option<PendingInvite>,
    pub error: Option<UiError>,
    pub notice: Option<String>,
    pub in_flight: usize,
    pub progress: Vec<ProgressItem>,
    pub console: Vec<String>,
    /// The console log's scroll position. New lines follow the bottom only while the log is
    /// there, the way a terminal follows unless you scroll back.
    pub console_scroll: gpui::ScrollHandle,
    pub performance: Option<PerformanceSnapshot>,
    pub perf_history: Vec<PerformanceSnapshot>,
    pub confirm_delete: bool,
    pub confirm_discard: bool,
    pub confirm_force_push: bool,
    pub confirm_repo_delete: bool,
    pub confirm_force: bool,
    pub confirm_remove: Option<String>,
    pub busy: Option<String>,
    pub busy_hidden: bool,
    pub host_action: Option<HostAction>,
    /// Quitting (`crate::quit`): the confirmation is up, the worlds whose server it would end,
    /// whether the core is being asked, and whether the shutdown has started.
    pub quit_open: bool,
    pub quit_worlds: Vec<String>,
    pub quit_checking: bool,
    pub quitting: bool,
    /// Whether the quit pipeline is a normal quit or an update restart.
    pub quit_intent: QuitIntent,
    /// The updater snapshot. Every new field exists in both `new()` and `demo()`.
    pub update: UpdateView,
    /// "Later" on the optional banner only dismisses it for this session.
    pub update_deferred: bool,
    /// Whether the optional banner's release notes are expanded.
    pub update_notes_open: bool,
    /// True while the New world form is creating its repository and runtime.
    pub creating: bool,
    /// True while the Settings rename action is checking and publishing.
    pub renaming: bool,
    /// True while the Settings version action is checking and publishing.
    pub changing_version: bool,
    /// The New World page's chosen flow: a fresh world, a linked repository, or a copied folder.
    pub new_world_mode: NewWorldMode,
    pub theme_mode: ThemeMode,
    pub theme: Theme,
    pub account_menu_open: bool,
    pub account_menu_closed_at: Option<gpui::Point<gpui::Pixels>>,
    /// The Settings sliders' track bounds, and which one is being dragged.
    pub frost_track: Rc<Cell<Option<Bounds<Pixels>>>>,
    pub transparency_track: Rc<Cell<Option<Bounds<Pixels>>>>,
    pub blur_track: Rc<Cell<Option<Bounds<Pixels>>>>,
    pub glass_dragging: Option<GlassSlider>,
    /// The native window background last applied, so the blur view is not recreated each frame.
    pub window_background: Option<gpui::WindowBackgroundAppearance>,
    /// The blur radius and window size last requested from the native backdrop, so the view tree
    /// is not walked every frame.
    pub window_blur: Option<(u8, f32, f32)>,
    pub port_checked: bool,
    pub port_owners: Vec<PortOwner>,
    pub port_checking: bool,
    pub port_error: Option<String>,
    pub confirm_free_port: bool,
    pub demo: bool,
    pub load_generation: u64,
    pub new_name: Entity<TextInput>,
    pub link_repo_input: Entity<TextInput>,
    pub import_dir_input: Entity<TextInput>,
    pub new_ram: Entity<TextInput>,
    pub new_seed: Entity<TextInput>,
    /// The open world's version section, used by Settings to switch it.
    pub server_version: Entity<VersionPicker>,
    pub console_input: Entity<TextInput>,
    pub invite_github: Entity<TextInput>,
    pub server_port: Entity<TextInput>,
    pub world_ram: Entity<TextInput>,
    pub server_name: Entity<TextInput>,
    pub motd: Entity<TextInput>,
    pub max_players: Entity<TextInput>,
    pub view_distance: Entity<TextInput>,
    pub simulation_distance: Entity<TextInput>,
    pub device_name: Entity<TextInput>,
    pub force_hours: Entity<TextInput>,
}

impl SyncraftApp {
    /// Build one version section. Its snapshot switch asks this app to reload the release list;
    /// the component itself only owns the picked value and the exact-version field.
    fn create_version_picker(
        cx: &mut Context<Self>,
        id: &'static str,
        placeholder: &'static str,
    ) -> Entity<VersionPicker> {
        let app = cx.weak_entity();
        cx.new(|cx| {
            VersionPicker::new(
                cx,
                id,
                placeholder,
                false,
                Rc::new(move |include, _window, cx| {
                    // The switch lives inside this picker, so updating both pickers synchronously
                    // would re-enter the one whose click is being handled. Defer to the next
                    // effect turn, after that update has finished.
                    let app = app.clone();
                    cx.defer(move |cx| {
                        if let Some(app) = app.upgrade() {
                            app.update(cx, |app, cx| app.set_snapshots(include, cx));
                        }
                    });
                }),
            )
        })
    }

    pub fn new(
        core: Core,
        rt: Arc<Runtime>,
        tx: UnboundedSender<Msg>,
        rx: UnboundedReceiver<Msg>,
        cx: &mut Context<Self>,
    ) -> Self {
        let user = rt.block_on(core.user());
        let worlds = rt.block_on(core.list_worlds());
        let health = rt.block_on(core.health());
        let config = rt.block_on(core.config());
        let update = rt.block_on(core.update_state());
        let theme = Theme::for_prefs(
            config.theme,
            gpui::WindowAppearance::Dark,
            config.accent,
            config.theme_preset,
            config.font,
        );
        let screen = if user.is_some() {
            Screen::Home
        } else {
            Screen::Login
        };
        let theme_mode = config.theme;
        let new_ram = config.default_ram_mb.to_string();
        let world_ram = config.default_ram_mb.to_string();
        let device_name = config.device_name.clone();
        let force_hours = config.force_takeover_hours.to_string();
        let app = Self {
            core,
            rt,
            tx,
            screen,
            tab: WorldTab::Play,
            user,
            health: Some(health),
            config,
            worlds,
            selected: None,
            world: None,
            needs_eula: false,
            lock: None,
            bridge_address: None,
            bridge_error: None,
            server_props: BTreeMap::new(),
            invitations: Vec::new(),
            incoming: Vec::new(),
            link_input: cx.new(|cx| TextInput::new(cx, "syncraft:invite/…", "")),
            last_invite_link: None,
            link_review: None,
            link_generation: 0,
            versions: Vec::new(),
            versions_loading: false,
            include_snapshots: false,
            new_version: Self::create_version_picker(cx, "new-version", "e.g. 1.16.5"),
            new_settings: NewWorldSettings::default(),
            login: LoginUi::default(),
            invite_auth: InviteAuthUi::default(),
            browser_url: None,
            browser_invite: None,
            error: None,
            notice: None,
            in_flight: 0,
            progress: Vec::new(),
            console: Vec::new(),
            console_scroll: gpui::ScrollHandle::new(),
            performance: None,
            perf_history: Vec::new(),
            confirm_delete: false,
            confirm_discard: false,
            confirm_force_push: false,
            confirm_repo_delete: false,
            confirm_force: false,
            confirm_remove: None,
            busy: None,
            busy_hidden: false,
            host_action: None,
            quit_open: false,
            quit_worlds: Vec::new(),
            quit_checking: false,
            quitting: false,
            quit_intent: QuitIntent::Quit,
            update,
            update_deferred: false,
            update_notes_open: false,
            creating: false,
            renaming: false,
            changing_version: false,
            new_world_mode: NewWorldMode::Create,
            theme_mode,
            theme,
            account_menu_open: false,
            account_menu_closed_at: None,
            frost_track: Rc::new(Cell::new(None)),
            transparency_track: Rc::new(Cell::new(None)),
            blur_track: Rc::new(Cell::new(None)),
            glass_dragging: None,
            window_background: None,
            window_blur: None,
            port_checked: false,
            port_owners: Vec::new(),
            port_checking: false,
            port_error: None,
            confirm_free_port: false,
            demo: false,
            load_generation: 0,
            new_name: cx.new(|cx| TextInput::new(cx, "Weekend Realm", "")),
            link_repo_input: cx.new(|cx| TextInput::new(cx, "https://github.com/owner/repo", "")),
            import_dir_input: cx.new(|cx| TextInput::new(cx, "Choose a world folder…", "")),
            new_ram: cx.new(|cx| TextInput::new(cx, "4096", new_ram)),
            new_seed: cx.new(|cx| TextInput::new(cx, "Leave empty for a random world", "")),
            server_version: Self::create_version_picker(cx, "server-version", "e.g. 1.21.4"),
            console_input: cx.new(|cx| TextInput::new(cx, "say hello, list, stop…", "")),
            invite_github: cx.new(|cx| TextInput::new(cx, "GitHub username", "")),
            server_port: cx.new(|cx| TextInput::new(cx, "25565", "25565")),
            world_ram: cx.new(|cx| TextInput::new(cx, "4096", world_ram)),
            server_name: cx.new(|cx| TextInput::new(cx, "Server name", "")),
            motd: cx.new(|cx| TextInput::new(cx, "A private world for friends", "")),
            max_players: cx.new(|cx| TextInput::new(cx, "20", "20")),
            view_distance: cx.new(|cx| TextInput::new(cx, "10", "10")),
            simulation_distance: cx.new(|cx| TextInput::new(cx, "10", "10")),
            device_name: cx.new(|cx| TextInput::new(cx, "This device", device_name)),
            force_hours: cx.new(|cx| TextInput::new(cx, "12", force_hours)),
        };
        cx.spawn(async move |this, cx| {
            let mut rx = rx;
            while let Some(msg) = rx.recv().await {
                if this.update(cx, |this, cx| this.apply(msg, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(2))
                    .await;
                let keep_going = this
                    .update(cx, |this, _| {
                        if this.screen == Screen::World && this.tab == WorldTab::Performance {
                            this.refresh_performance();
                        }
                    })
                    .is_ok();
                if !keep_going {
                    break;
                }
            }
        })
        .detach();
        app
    }

    pub fn bootstrap(&mut self) {
        self.refresh_worlds();
        self.refresh_remote_worlds();
        self.refresh_invites();
        self.refresh_incoming();
        self.refresh_health();
        self.refresh_config();
        self.refresh_update();
    }

    fn begin_action(&mut self, label: impl Into<String>) {
        if self.busy.is_none() {
            let label = label.into();
            self.busy = Some(label.clone());
            self.busy_hidden = false;
            let _ = self.tx.send(Msg::Busy(label));
        }
    }

    fn clear_progress(&mut self) {
        self.progress.clear();
        self.in_flight = 0;
    }

    pub fn clear_error(&mut self) {
        self.error = None;
        self.notice = None;
    }

    /// Puts an error where the in-flight run's progress was: a failure must not leave a
    /// half-finished progress row behind, only a dismissible error.
    pub fn set_error(&mut self, error: impl Into<UiError>) {
        self.clear_progress();
        self.notice = None;
        self.error = Some(error.into());
    }

    pub fn set_notice(&mut self, notice: impl Into<String>) {
        self.notice = Some(notice.into());
        self.error = None;
    }

    pub fn is_hosting(&self) -> bool {
        self.world
            .as_ref()
            .map(|w| w.server.phase == ServerPhase::Running)
            .unwrap_or(false)
    }

    /// True when the open world has work on this device that is not on GitHub yet.
    pub(crate) fn local_changes_need_resolution(&self) -> bool {
        let Some(world) = &self.world else {
            return false;
        };
        world.local_copy
            && self.host_action.is_none()
            && !self.is_hosting()
            && (!world.sync.clean || world.sync.ahead > 0)
    }

    pub fn lock_is_mine(&self, lock: &LockFile) -> bool {
        let login_match = self
            .user
            .as_ref()
            .map(|u| lock.holder.eq_ignore_ascii_case(&u.login))
            .unwrap_or(false);
        let device_match = self
            .health
            .as_ref()
            .map(|h| lock.device.eq_ignore_ascii_case(&h.device_name))
            .unwrap_or(false);
        login_match && device_match
    }

    pub fn is_host(&self) -> bool {
        self.lock
            .as_ref()
            .map(|l| self.lock_is_mine(l))
            .unwrap_or(false)
    }

    pub fn lock_is_stale(&self) -> bool {
        self.lock
            .as_ref()
            .map(|l| l.is_stale(self.config.force_takeover_hours))
            .unwrap_or(false)
    }

    pub fn refresh_config(&mut self) {
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let _ = tx.send(Msg::Config(core.config().await));
        });
    }

    /// Pull the updater's in-memory snapshot. Messages are dropped while no window is open, so a
    /// newly opened window bootstraps from this instead of waiting for the next check.
    pub fn refresh_update(&mut self) {
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let _ = tx.send(Msg::Update(core.update_state().await));
        });
    }

    /// The Settings "Check now" button.
    pub fn check_update(&mut self) {
        if matches!(
            self.update.state,
            UpdateState::Checking | UpdateState::Downloading | UpdateState::Applying
        ) {
            return;
        }
        self.clear_error();
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let _ = tx.send(Msg::UpdateChecked(core.check_for_update().await));
        });
    }

    /// Download and stage, then run the normal quit pipeline. Hosting continues during the
    /// download; if a server is running the quit confirmation appears before anything stops.
    pub fn start_update(&mut self, cx: &mut Context<Self>) {
        if self.quitting
            || matches!(
                self.update.state,
                UpdateState::Checking | UpdateState::Downloading | UpdateState::Applying
            )
        {
            return;
        }
        if self.update.state == UpdateState::Staged {
            self.request_apply_update(cx);
            return;
        }
        if !self.update.can_self_update() {
            return;
        }
        self.clear_error();
        self.update_deferred = false;
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let _ = tx.send(Msg::UpdateDownloaded(core.download_update().await));
        });
        cx.notify();
    }

    fn prepare_apply_update(&mut self, cx: &mut Context<Self>) {
        if self.quitting || self.update.state != UpdateState::Staged {
            return;
        }
        self.request_apply_update(cx);
    }

    /// Ask the core which worlds it is hosting before restarting, so the confirmation can name
    /// them exactly like a normal quit does.
    pub fn request_apply_update(&mut self, cx: &mut Context<Self>) {
        if self.quitting || self.quit_open || self.quit_checking {
            return;
        }
        self.quit_intent = QuitIntent::ApplyUpdate;
        self.quit_checking = true;
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let hosted = core.hosted_worlds().await;
            let _ = tx.send(Msg::QuitHosted(hosted));
        });
        cx.notify();
    }

    pub fn defer_update(&mut self, cx: &mut Context<Self>) {
        self.update_deferred = true;
        cx.notify();
    }

    pub fn toggle_update_notes(&mut self, cx: &mut Context<Self>) {
        self.update_notes_open = !self.update_notes_open;
        cx.notify();
    }

    pub fn skip_update(&mut self, cx: &mut Context<Self>) {
        if self.update.forced
            || matches!(
                self.update.state,
                UpdateState::Checking | UpdateState::Downloading | UpdateState::Applying
            )
        {
            return;
        }
        let Some(version) = self.update.available.clone() else {
            return;
        };
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let _ = tx.send(Msg::UpdateSkipped(core.skip_update_version(&version).await));
        });
        cx.notify();
    }

    pub fn set_auto_update_check(&mut self, on: bool, cx: &mut Context<Self>) {
        self.config.auto_update_check = on;
        self.persist_config();
        if on {
            // Turning it back on should not wait up to six hours for the next scheduled tick.
            self.check_update();
        }
        cx.notify();
    }

    /// The optional banner: a real update this build can install, not dismissed this session.
    pub fn update_banner_visible(&self) -> bool {
        self.update.has_update() && !self.update.forced && !self.update_deferred
    }

    /// Take a new updater snapshot. "Later" is per offered version: a newer release must not
    /// inherit an earlier dismissal.
    pub(crate) fn set_update(&mut self, view: UpdateView) {
        if view.available != self.update.available {
            self.update_deferred = false;
        }
        if view.forced {
            self.account_menu_open = false;
        }
        self.update = view;
    }

    /// Re-read the open world so the Settings tab shows its current git state.
    pub fn refresh_world(&mut self) {
        self.refresh_world_with(true);
    }

    /// Reload the open world from the remote-state cache. Used right after a membership write,
    /// which already refreshed that cache.
    fn refresh_world_from_cache(&mut self) {
        self.refresh_world_with(false);
    }

    fn refresh_world_with(&mut self, force: bool) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let result = if force {
                core.refresh_world_state(&id).await
            } else {
                core.world_state(&id).await
            };
            let _ = tx.send(Msg::WorldRefreshed(result));
        });
    }

    pub fn refresh_health(&mut self) {
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let _ = tx.send(Msg::Health(core.health().await));
        });
    }

    pub fn refresh_worlds(&mut self) {
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let _ = tx.send(Msg::Worlds(core.list_worlds().await));
        });
    }

    pub fn refresh_remote_worlds(&mut self) {
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let _ = tx.send(Msg::Worlds(core.refresh_all_remote_states().await));
        });
    }

    pub fn refresh_invites(&mut self) {
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let _ = tx.send(Msg::Invites(core.refresh_invites().await));
        });
    }

    pub fn refresh_incoming(&mut self) {
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let _ = tx.send(Msg::IncomingList(core.incoming_invites().await));
        });
    }

    /// Unique worlds asking to join: GitHub invitations plus link requests, minus worlds already
    /// added locally.
    pub fn request_count(&self) -> usize {
        let mut repos: BTreeSet<&str> = self
            .invitations
            .iter()
            .map(|invite| invite.repo_full_name.as_str())
            .collect();
        repos.extend(
            self.incoming
                .iter()
                .filter(|invite| self.incoming_is_for_current_user(invite))
                .map(|invite| invite.repo_full_name.as_str()),
        );
        for world in &self.worlds {
            repos.remove(world.record.repo_full_name.as_str());
        }
        repos.len()
    }

    /// Incoming link requests are advisory and stored locally; only show the ones addressed to the
    /// signed-in GitHub account so switching accounts cannot leak the previous account's requests.
    pub fn incoming_is_for_current_user(&self, invite: &IncomingInvite) -> bool {
        invite.invitee.is_empty()
            || self
                .user
                .as_ref()
                .is_some_and(|user| invite.invitee.eq_ignore_ascii_case(&user.login))
    }

    /// True when the invitation token belongs to the currently signed-in account.
    pub fn invite_auth_is_current(&self) -> bool {
        match (&self.invite_auth.connected, &self.user) {
            (Some(invite), Some(app)) => invite.login.eq_ignore_ascii_case(&app.login),
            _ => false,
        }
    }

    pub fn start_invite_auth(&mut self) {
        if self.invite_auth.starting || self.invite_auth.waiting {
            return;
        }
        self.clear_error();
        self.invite_auth.attempts = 0;
        self.begin_invite_auth();
    }

    fn begin_invite_auth(&mut self) {
        self.clear_error();
        self.invite_auth.starting = true;
        self.invite_auth.waiting = false;
        self.invite_auth.device_code = None;
        self.invite_auth.expires_at = None;
        self.invite_auth.generation = self.invite_auth.generation.wrapping_add(1);
        let generation = self.invite_auth.generation;
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let result = core.start_invite_login().await;
            let _ = tx.send(Msg::InviteAuthStarted { generation, result });
        });
    }

    fn spawn_invite_clock(&self, cx: &mut Context<Self>, generation: u64) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let keep = this
                    .update(cx, |this, cx| {
                        if this.invite_auth.waiting && this.invite_auth.generation == generation {
                            cx.notify();
                            true
                        } else {
                            false
                        }
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        })
        .detach();
    }

    pub fn open_invite_auth_url(&mut self) {
        if let Some(device) = &self.invite_auth.device_code {
            let url = device.verification_uri.clone();
            self.open_url(url);
        }
    }

    pub fn copy_invite_auth_code(&mut self, cx: &mut Context<Self>) {
        if let Some(device) = &self.invite_auth.device_code {
            cx.write_to_clipboard(ClipboardItem::new_string(device.user_code.clone()));
            self.set_notice("Invitation code copied.");
        }
    }

    pub fn disconnect_invite_auth(&mut self) {
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let _ = tx.send(Msg::InviteAuthCleared(core.logout_invite_auth().await));
        });
    }

    pub fn refresh_performance(&mut self) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let _ = tx.send(Msg::Performance(core.world_performance(&id).await));
        });
    }

    pub fn set_snapshots(&mut self, include: bool, cx: &mut Context<Self>) {
        self.include_snapshots = include;
        self.versions.clear();
        self.versions_loading = false;
        // Both forms share the release list, so both switch immediately and show no stale chips
        // while the reload is in flight.
        for picker in [self.new_version.clone(), self.server_version.clone()] {
            picker.update(cx, |picker, cx| picker.set_options(Vec::new(), include, cx));
        }
        self.refresh_versions();
    }

    /// Push the current release list into both version sections.
    fn sync_version_pickers(&mut self, cx: &mut Context<Self>) {
        let versions = self.versions.clone();
        let include_snapshots = self.include_snapshots;
        self.new_version.update(cx, |picker, cx| {
            picker.set_options(versions.clone(), include_snapshots, cx)
        });
        self.server_version.update(cx, |picker, cx| {
            picker.set_options(versions, include_snapshots, cx)
        });
    }

    pub fn refresh_versions(&mut self) {
        if self.versions_loading {
            return;
        }
        self.versions_loading = true;
        let core = self.core.clone();
        let tx = self.tx.clone();
        let snapshots = self.include_snapshots;
        self.rt.spawn(async move {
            let _ = core.set_snapshots(snapshots).await;
            let _ = tx.send(Msg::Versions(core.versions(snapshots).await));
        });
    }

    pub fn open_world(&mut self, id: String, cx: &mut Context<Self>) {
        self.begin_action("Opening world…");
        self.screen = Screen::World;
        self.selected = Some(id.clone());
        self.tab = WorldTab::Play;
        self.world = None;
        self.needs_eula = false;
        self.lock = None;
        self.bridge_address = None;
        self.bridge_error = None;
        self.console.clear();
        self.performance = None;
        self.perf_history.clear();
        self.error = None;
        self.notice = None;
        self.confirm_delete = false;
        self.confirm_discard = false;
        self.confirm_force_push = false;
        self.confirm_repo_delete = false;
        self.confirm_force = false;
        self.renaming = false;
        self.changing_version = false;
        self.confirm_remove = None;
        self.last_invite_link = None;
        // The Settings tab offers the same release list as New world, so both share one cache.
        self.refresh_versions();
        self.load_generation = self.load_generation.wrapping_add(1);
        let generation = self.load_generation;
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let result = async {
                let state = core.refresh_world_state(&id).await?;
                let needs_eula = core.needs_eula(&id).await;
                let history = core.console_history(&id).await;
                let prefs = core.config().await.prefs(&id);
                let bridge_address = core.bridge_status(&id).await;
                let bridge_error = core.bridge_error(&id).await;
                let properties = core.server_properties(&id).await.unwrap_or_default();
                Ok::<_, Error>(LoadedWorld {
                    state,
                    needs_eula,
                    history,
                    prefs,
                    bridge_address,
                    bridge_error,
                    properties,
                })
            }
            .await;
            let _ = tx.send(Msg::Loaded { generation, result });
        });
        cx.notify();
    }

    /// Open a page requested from outside the window, such as the menu bar's "Open servers" and
    /// "Open settings". Signed-out users always land on the login page, which is the only screen
    /// that can make the requested page reachable.
    pub fn open_screen(&mut self, screen: Screen, cx: &mut Context<Self>) {
        if self.user.is_none() {
            self.go(Screen::Login, cx);
        } else {
            self.go(screen, cx);
        }
    }

    pub fn go(&mut self, screen: Screen, cx: &mut Context<Self>) {
        self.screen = screen;
        self.error = None;
        self.notice = None;
        self.confirm_free_port = false;
        if screen == Screen::Settings {
            self.refresh_port();
        }
        if screen == Screen::NewWorld {
            self.refresh_versions();
            // Keep the chosen chip, but clear a typed exact version so the form starts clean.
            self.new_version
                .update(cx, |picker, cx| picker.clear_typed(cx));
            self.new_world_mode = NewWorldMode::Create;
        }
        if screen == Screen::Requests {
            self.refresh_invites();
        }
        cx.notify();
    }

    pub fn start_login(&mut self) {
        if self.login.starting || self.login.waiting {
            return;
        }
        if !self
            .health
            .as_ref()
            .map(|h| h.github_configured)
            .unwrap_or(true)
        {
            self.set_error(Error::github_not_configured());
            return;
        }
        self.login.attempts = 0;
        self.error = None;
        self.begin_login();
    }

    fn begin_login(&mut self) {
        self.begin_action("Starting GitHub sign-in…");
        self.login.starting = true;
        self.login.waiting = false;
        self.login.device_code = None;
        self.login.expires_at = None;
        self.login.generation = self.login.generation.wrapping_add(1);
        let generation = self.login.generation;
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let result = core.start_login().await;
            let _ = tx.send(Msg::LoginStarted { generation, result });
        });
    }

    /// Repaint once a second while a device code is on screen, so the countdown stays live.
    fn spawn_login_clock(&self, cx: &mut Context<Self>, generation: u64) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let keep = this
                    .update(cx, |this, cx| {
                        if this.login.waiting && this.login.generation == generation {
                            cx.notify();
                            true
                        } else {
                            false
                        }
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        })
        .detach();
    }

    pub fn logout(&mut self) {
        self.begin_action("Signing out…");
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let result = core.logout().await;
            let _ = tx.send(Msg::Logout(result));
        });
    }

    pub fn create_world(&mut self, cx: &mut Context<Self>) {
        if self.creating {
            return;
        }
        let name = self.new_name.read(cx).value().trim().to_string();
        if name.is_empty() {
            self.set_error(Error::invalid("Give the world a name."));
            return;
        }
        let version = self.new_world_version(cx);
        if version.is_empty() {
            self.set_error(Error::invalid("Pick a Minecraft version."));
            return;
        }
        if let Err(err) = syncraft_core::models::validate_minecraft_version(&version) {
            self.set_error(err);
            return;
        }
        let Some(ram) = self.new_world_ram(cx) else {
            return;
        };
        let seed = self.new_seed.read(cx).value().trim().to_string();
        if let Err(err) = validate_seed(&seed) {
            self.set_error(err);
            return;
        }
        self.clear_error();
        self.clear_progress();
        self.creating = true;
        let core = self.core.clone();
        let tx = self.tx.clone();
        let mut settings = self.new_settings.clone();
        settings.seed = seed;
        self.rt.spawn(async move {
            let _ = tx.send(Msg::Created(
                core.create_world_with_settings(&name, &version, ram, settings)
                    .await,
            ));
        });
        cx.notify();
    }

    /// Switch the New World page between creating a fresh world, linking a GitHub repository, and
    /// copying a local folder.
    pub fn set_new_world_mode(&mut self, mode: NewWorldMode, cx: &mut Context<Self>) {
        if self.creating {
            return;
        }
        self.new_world_mode = mode;
        self.clear_error();
        cx.notify();
    }

    /// Open the platform folder picker and put the chosen directory in the import field. Typing a
    /// path by hand remains available when the platform has no picker.
    pub fn browse_world_folder(&mut self, cx: &mut Context<Self>) {
        if self.creating {
            return;
        }
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose a Minecraft world folder".into()),
        });
        cx.spawn(async move |this, cx| match receiver.await {
            Ok(Ok(Some(mut paths))) => {
                if let Some(path) = paths.pop() {
                    let _ = this.update(cx, |this, cx| {
                        this.new_world_mode = NewWorldMode::ImportFolder;
                        this.import_dir_input.update(cx, |input, cx| {
                            input.set_value(path.to_string_lossy().to_string());
                            cx.notify();
                        });
                        cx.notify();
                    });
                }
            }
            Ok(Ok(None)) => {}
            Ok(Err(err)) => {
                let _ = this.update(cx, |this, cx| {
                    this.set_error(
                        Error::storage(format!("Could not open the folder picker: {err}"))
                            .with_action("Type the folder path in the field instead."),
                    );
                    cx.notify();
                });
            }
            Err(err) => {
                let _ = this.update(cx, |this, cx| {
                    this.set_error(
                        Error::storage(format!("Could not read the folder picker: {err}"))
                            .with_action("Type the folder path in the field instead."),
                    );
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Link an existing GitHub repository as a world. The repository is cloned, renamed and made
    /// private by the core.
    pub fn add_world_from_repo(&mut self, cx: &mut Context<Self>) {
        if self.creating {
            return;
        }
        let repo = self.link_repo_input.read(cx).value().trim().to_string();
        if repo.is_empty() {
            self.set_error(Error::invalid(
                "Paste a GitHub repository URL or owner/repo.",
            ));
            return;
        }
        let name = self.new_name.read(cx).value().trim().to_string();
        let version = self.new_world_version(cx);
        if version.is_empty() {
            self.set_error(Error::invalid(
                "Pick a Minecraft version to use when the repository has none.",
            ));
            return;
        }
        let Some(ram) = self.new_world_ram(cx) else {
            return;
        };
        self.clear_error();
        self.clear_progress();
        self.creating = true;
        let core = self.core.clone();
        let tx = self.tx.clone();
        let mut settings = self.new_settings.clone();
        // The seed field belongs to a world generated from scratch; an imported world already
        // has its own save.
        settings.seed.clear();
        self.rt.spawn(async move {
            let _ = tx.send(Msg::AddedExisting(
                core.add_world_from_github_repo(&name, &version, ram, settings, &repo)
                    .await,
            ));
        });
        cx.notify();
    }

    /// Copy a local world save or server folder into Syncraft and publish it to a new private
    /// repository.
    pub fn add_world_from_directory(&mut self, cx: &mut Context<Self>) {
        if self.creating {
            return;
        }
        let dir = self.import_dir_input.read(cx).value().trim().to_string();
        if dir.is_empty() {
            self.set_error(Error::invalid("Choose a world folder to add."));
            return;
        }
        let name = self.new_name.read(cx).value().trim().to_string();
        let version = self.new_world_version(cx);
        if version.is_empty() {
            self.set_error(Error::invalid("Pick a Minecraft version."));
            return;
        }
        let Some(ram) = self.new_world_ram(cx) else {
            return;
        };
        self.clear_error();
        self.clear_progress();
        self.creating = true;
        let core = self.core.clone();
        let tx = self.tx.clone();
        let mut settings = self.new_settings.clone();
        settings.seed.clear();
        let source = PathBuf::from(dir);
        self.rt.spawn(async move {
            let _ = tx.send(Msg::AddedExisting(
                core.add_world_from_directory(&name, &version, ram, settings, &source)
                    .await,
            ));
        });
        cx.notify();
    }

    fn new_world_version(&self, cx: &Context<Self>) -> String {
        self.new_version.read(cx).value(cx)
    }

    fn new_world_ram(&mut self, cx: &Context<Self>) -> Option<u32> {
        match self.new_ram.read(cx).value().trim().parse() {
            Ok(v) if v >= 512 => Some(v),
            _ => {
                self.set_error(Error::invalid("RAM must be a number of at least 512 MB."));
                None
            }
        }
    }

    pub fn start_hosting(&mut self, force: bool) {
        if self.host_action.is_some() {
            return;
        }
        let Some(id) = self.selected.clone() else {
            return;
        };
        self.clear_error();
        self.clear_progress();
        self.confirm_force = false;
        self.host_action = Some(HostAction::Starting);
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let result = if force {
                core.force_takeover(&id).await
            } else {
                core.start_hosting(&id).await
            };
            let _ = tx.send(Msg::Hosted(result));
        });
    }

    pub fn stop_hosting(&mut self) {
        if self.host_action.is_some() {
            return;
        }
        let Some(id) = self.selected.clone() else {
            return;
        };
        self.clear_error();
        self.host_action = Some(HostAction::Stopping);
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let _ = tx.send(Msg::Stopped(core.stop_hosting(&id).await));
        });
    }

    pub fn start_bridge(&mut self) {
        self.begin_action("Starting bridge…");
        let Some(id) = self.selected.clone() else {
            return;
        };
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let _ = tx.send(Msg::Bridge(core.start_bridge(&id, None).await));
        });
    }

    pub fn stop_bridge(&mut self) {
        self.begin_action("Stopping bridge…");
        let Some(id) = self.selected.clone() else {
            return;
        };
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let _ = tx.send(Msg::BridgeStopped(core.stop_bridge(&id).await));
        });
    }

    pub fn sync_local_changes(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        self.confirm_discard = false;
        self.confirm_force_push = false;
        self.begin_action("Syncing local changes…");
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let _ = tx.send(Msg::LocalChangesSynced(core.sync_local_changes(&id).await));
        });
        cx.notify();
    }

    pub fn discard_local_changes(&mut self, cx: &mut Context<Self>) {
        if !self.confirm_discard {
            self.confirm_force_push = false;
            self.confirm_discard = true;
            self.set_notice(
                "This discards uncommitted changes and unpushed commits on this device, then resets to the latest GitHub copy. Press Confirm discard to continue.",
            );
            cx.notify();
            return;
        }
        let Some(id) = self.selected.clone() else {
            return;
        };
        self.confirm_discard = false;
        self.begin_action("Discarding local changes…");
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let _ = tx.send(Msg::LocalChangesDiscarded(
                core.discard_local_changes(&id).await,
            ));
        });
        cx.notify();
    }

    pub fn force_push_local_changes(&mut self, cx: &mut Context<Self>) {
        if !self.confirm_force_push {
            self.confirm_force_push = true;
            self.confirm_discard = false;
            self.set_notice(
                "Force push overwrites GitHub with this device and cannot be undone. Syncraft saves the current GitHub commit as a rescue tag first. Press Confirm force push to continue.",
            );
            cx.notify();
            return;
        }
        let Some(id) = self.selected.clone() else {
            return;
        };
        self.confirm_force_push = false;
        self.begin_action("Force pushing to GitHub…");
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let _ = tx.send(Msg::LocalChangesForcePushed(
                core.force_push_local_changes(&id).await,
            ));
        });
        cx.notify();
    }

    pub fn delete_local_copy(&mut self, cx: &mut Context<Self>) {
        if !self.confirm_delete {
            if self.local_changes_need_resolution() {
                self.set_notice(
                    "Sync (rebase + push) or discard local changes before deleting the local copy.",
                );
                cx.notify();
                return;
            }
            self.confirm_delete = true;
            self.set_notice("This removes the cloned world from this device. Press Delete local copy again to confirm.");
            cx.notify();
            return;
        }
        let Some(id) = self.selected.clone() else {
            return;
        };
        self.confirm_delete = false;
        self.begin_action("Removing local copy…");
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let _ = tx.send(Msg::LocalDeleted(core.delete_local_copy(&id).await));
        });
    }

    pub fn delete_repository(&mut self, cx: &mut Context<Self>) {
        if !self.confirm_repo_delete {
            self.confirm_repo_delete = true;
            self.set_notice(
                "This permanently deletes the private GitHub repository and this local copy. Press Delete repository again to confirm.",
            );
            cx.notify();
            return;
        }
        let Some(id) = self.selected.clone() else {
            return;
        };
        self.confirm_repo_delete = false;
        self.begin_action("Deleting GitHub repository…");
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let _ = tx.send(Msg::RepoDeleted(core.delete_world_repository(&id).await));
        });
        cx.notify();
    }

    pub fn rename_server(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        let name = self.server_name.read(cx).value().trim().to_string();
        if name.is_empty() {
            self.set_error(Error::invalid("Give the server a name."));
            return;
        }
        if self.world.as_ref().map(|world| world.record.name.as_str()) == Some(name.as_str()) {
            self.set_notice("Server name unchanged.");
            return;
        }
        if self.busy.is_some() {
            return;
        }
        self.clear_error();
        self.begin_action("Renaming server…");
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let _ = tx.send(Msg::Renamed(core.rename_world(&id, &name).await));
        });
        cx.notify();
    }

    /// Change the open world's Minecraft version from the Settings tab. The core checks that the
    /// version exists, refuses while a server or host lock is active, and publishes the new
    /// `syncraft.toml` so every device hosts the same version.
    pub fn change_world_version(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        let version = self.server_version.read(cx).value(cx);
        if let Err(err) = syncraft_core::models::validate_minecraft_version(&version) {
            self.set_error(err);
            return;
        }
        if self
            .world
            .as_ref()
            .map(|world| world.record.minecraft_version.as_str())
            == Some(version.as_str())
        {
            self.set_notice("Minecraft version unchanged.");
            return;
        }
        if self.busy.is_some() {
            return;
        }
        self.clear_error();
        self.changing_version = true;
        self.begin_action("Changing Minecraft version…");
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let _ = tx.send(Msg::VersionChanged(
                core.change_world_version(&id, &version).await,
            ));
        });
        cx.notify();
    }

    pub fn save_server_properties(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        let mut values = self.server_props.clone();
        for (key, input) in [
            ("max-players", &self.max_players),
            ("view-distance", &self.view_distance),
            ("simulation-distance", &self.simulation_distance),
        ] {
            values.insert(key.to_string(), input.read(cx).value().trim().to_string());
        }
        // The editor loads every key in the file, but only these are editable. Sending the rest
        // would fail validation on properties from newer Minecraft versions.
        values.retain(|key, _| syncraft_core::SUPPORTED_SERVER_PROPERTIES.contains(&key.as_str()));
        self.begin_action("Saving server properties…");
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let _ = tx.send(Msg::PropertiesSaved(
                core.set_server_properties(&id, values).await,
            ));
        });
        cx.notify();
    }

    pub fn set_property(&mut self, key: &str, value: impl Into<String>, cx: &mut Context<Self>) {
        self.server_props.insert(key.to_string(), value.into());
        cx.notify();
    }

    pub fn prop_bool(&self, key: &str, default: bool) -> bool {
        self.server_props
            .get(key)
            .map(|value| value == "true")
            .unwrap_or(default)
    }

    pub fn prop_value(&self, key: &str, default: &str) -> String {
        self.server_props
            .get(key)
            .cloned()
            .unwrap_or_else(|| default.to_string())
    }

    pub fn toggle_property(&mut self, key: &str, default: bool, cx: &mut Context<Self>) {
        let next = !self.prop_bool(key, default);
        self.set_property(key, if next { "true" } else { "false" }, cx);
    }

    pub fn send_console(&mut self, cx: &mut Context<Self>) {
        let line = self.console_input.read(cx).value().trim().to_string();
        if line.is_empty() {
            return;
        }
        let Some(id) = self.selected.clone() else {
            return;
        };
        self.begin_action("Sending command…");
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.console_input.update(cx, |input, cx| {
            input.set_value("");
            cx.notify();
        });
        self.rt.spawn(async move {
            let _ = tx.send(Msg::ConsoleSent(core.console_send(&id, &line).await));
        });
    }

    pub fn invite(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        let github = self.invite_github.read(cx).value().trim().to_string();
        if github.is_empty() {
            self.set_error(Error::invalid("Enter your friend's GitHub username."));
            return;
        }
        self.clear_error();
        self.begin_action("Sending request…");
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let _ = tx.send(Msg::Invited(core.invite(&id, &github).await));
        });
    }

    pub fn fetch_invite_link(&mut self, cx: &mut Context<Self>) {
        let link = self.link_input.read(cx).value().trim().to_string();
        if link.is_empty() {
            self.set_error(Error::invalid(
                "Paste the syncraft:invite link your friend sent you.",
            ));
            return;
        }
        self.clear_error();
        self.begin_action("Fetching invite…");
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let _ = tx.send(Msg::LinkFetched(core.fetch_incoming_invite(&link).await));
        });
    }

    /// Open GitHub and poll until the acceptance becomes visible, then import the world.
    pub fn review_link(&mut self, invite: IncomingInvite) {
        let url = if invite.html_url.is_empty() {
            format!("https://github.com/{}/invitations", invite.repo_full_name)
        } else {
            invite.html_url.clone()
        };
        self.open_url(url);
        self.link_generation = self.link_generation.wrapping_add(1);
        let generation = self.link_generation;
        self.link_review = Some((generation, invite.repo_full_name.clone()));
        self.set_notice(
            "Opened GitHub. Syncraft will check every 10 seconds until the invitation is accepted.",
        );
        let repo = invite.repo_full_name;
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            for _ in 0..60 {
                tokio::time::sleep(std::time::Duration::from_secs(10)).await;
                if let Ok(true) = core.probe_invite_repo(&repo).await {
                    let result = core.import_repo(&repo).await;
                    let _ = tx.send(Msg::LinkAccepted {
                        generation: Some(generation),
                        repo_full_name: repo,
                        result,
                    });
                    return;
                }
            }
            let _ = tx.send(Msg::LinkReviewExpired { generation });
        });
    }

    /// One-shot check for the "Check acceptance" button.
    pub fn check_link(&mut self, invite: IncomingInvite) {
        self.begin_action("Checking GitHub…");
        let core = self.core.clone();
        let tx = self.tx.clone();
        let repo = invite.repo_full_name;
        self.rt.spawn(async move {
            let result = core.import_repo(&repo).await;
            let _ = tx.send(Msg::LinkAccepted {
                generation: None,
                repo_full_name: repo,
                result,
            });
        });
    }

    pub fn remove_member(&mut self, github: String) {
        self.begin_action("Removing member…");
        let Some(id) = self.selected.clone() else {
            return;
        };
        self.confirm_remove = None;
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let _ = tx.send(Msg::MemberRemoved(core.remove_member(&id, &github).await));
        });
    }

    pub fn accept_invite(&mut self, invite: PendingInvite) {
        self.begin_action("Accepting request…");
        self.clear_error();
        let core = self.core.clone();
        let tx = self.tx.clone();
        let inv = invite.clone();
        self.rt.spawn(async move {
            let result = core.accept_invite(&inv).await;
            let _ = tx.send(Msg::Accepted {
                invite: inv,
                result,
            });
        });
        self.browser_url = None;
        self.browser_invite = None;
    }

    pub fn decline_invite(&mut self, id: u64) {
        self.begin_action("Declining request…");
        if self.browser_invite.as_ref().is_some_and(|inv| inv.id == id) {
            self.browser_invite = None;
            self.browser_url = None;
        }
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let _ = tx.send(Msg::Declined(core.decline_invite(id).await));
        });
    }

    pub fn import_invited(&mut self) {
        let Some(invite) = self.browser_invite.clone() else {
            self.set_error(Error::invalid("There is no pending GitHub approval."));
            return;
        };
        self.clear_error();
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let _ = tx.send(Msg::Imported(
                core.import_repo(&invite.repo_full_name).await,
            ));
        });
    }

    pub fn save_prefs(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        let port: u16 = match self.server_port.read(cx).value().trim().parse() {
            Ok(v) if v > 1024 => v,
            _ => {
                self.set_error(Error::invalid("Server port must be above 1024."));
                return;
            }
        };
        let ram: u32 = match self.world_ram.read(cx).value().trim().parse() {
            Ok(v) if v >= 512 => v,
            _ => {
                self.set_error(Error::invalid("RAM must be at least 512 MB."));
                return;
            }
        };
        let motd = self.motd.read(cx).value().trim().to_string();
        let mut prefs = self.config.prefs(&id);
        prefs.server_port = port;
        prefs.ram_mb = ram;
        prefs.motd = (!motd.is_empty()).then_some(motd);
        self.config.set_prefs(&id, prefs.clone());
        self.begin_action("Saving world settings…");
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let _ = tx.send(Msg::PrefsSaved(core.set_prefs(&id, prefs).await));
        });
    }

    pub fn save_device(&mut self, cx: &mut Context<Self>) {
        let mut config = self.config.clone();
        config.device_name = self.device_name.read(cx).value().trim().to_string();
        if config.device_name.is_empty() {
            self.set_error(Error::invalid("Device name cannot be empty."));
            return;
        }
        config.force_takeover_hours = self
            .force_hours
            .read(cx)
            .value()
            .trim()
            .parse()
            .unwrap_or(12)
            .max(1);
        config.theme = self.theme_mode;
        self.begin_action("Saving device settings…");
        self.config = config.clone();
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let _ = tx.send(Msg::ConfigSaved(core.save_config(config).await));
        });
    }

    pub fn set_theme(&mut self, mode: ThemeMode, cx: &mut Context<Self>) {
        self.theme_mode = mode;
        self.theme = Theme::for_prefs(
            mode,
            gpui::WindowAppearance::Dark,
            self.config.accent,
            self.config.theme_preset,
            self.config.font,
        );
        cx.set_global(self.theme);
        let mut config = self.config.clone();
        config.theme = mode;
        self.config = config.clone();
        let core = self.core.clone();
        self.rt.spawn(async move {
            let _ = core.save_config(config).await;
        });
        cx.notify();
    }

    pub fn set_accent(&mut self, accent: Accent, cx: &mut Context<Self>) {
        self.config.accent = accent;
        self.theme = Theme::for_prefs(
            self.theme_mode,
            gpui::WindowAppearance::Dark,
            accent,
            self.config.theme_preset,
            self.config.font,
        );
        cx.set_global(self.theme);
        let config = self.config.clone();
        let core = self.core.clone();
        self.rt.spawn(async move {
            let _ = core.save_config(config).await;
        });
        cx.notify();
    }

    /// Turns the opt-in frosted look on or off and saves it immediately.
    pub fn set_frosted_glass(&mut self, on: bool, cx: &mut Context<Self>) {
        self.config.frosted_glass = on;
        self.persist_config();
        cx.notify();
    }

    /// Starts dragging one of the two glass sliders and takes its first value.
    pub(crate) fn start_glass_slider(
        &mut self,
        kind: GlassSlider,
        at: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.glass_dragging = Some(kind);
        self.pick_glass_slider(kind, at, cx);
    }

    /// The slider's live value while it is dragged; saved on release.
    pub(crate) fn pick_glass_slider(
        &mut self,
        kind: GlassSlider,
        at: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let area = match kind {
            GlassSlider::Frost => self.frost_track.get(),
            GlassSlider::Transparency => self.transparency_track.get(),
            GlassSlider::Blur => self.blur_track.get(),
        };
        let Some(area) = area else {
            return;
        };
        let width: f32 = area.size.width.into();
        if width <= 0. {
            return;
        }
        let max = match kind {
            GlassSlider::Frost | GlassSlider::Transparency => 100.,
            GlassSlider::Blur => 100.,
        };
        let across: f32 = (at.x - area.origin.x).into();
        let value = ((across / width).clamp(0., 1.) * max).round() as u8;
        let slot = match kind {
            GlassSlider::Frost => &mut self.config.frost,
            GlassSlider::Transparency => &mut self.config.transparency,
            GlassSlider::Blur => &mut self.config.blur,
        };
        if *slot != value {
            *slot = value;
            cx.notify();
        }
    }

    /// Saves the slider amount once it is let go.
    pub(crate) fn finish_glass_slider(&mut self, kind: GlassSlider, cx: &mut Context<Self>) {
        if self.glass_dragging == Some(kind) {
            self.glass_dragging = None;
            self.persist_config();
            cx.notify();
        }
    }

    fn persist_config(&mut self) {
        let config = self.config.clone();
        let core = self.core.clone();
        self.rt.spawn(async move {
            let _ = core.save_config(config).await;
        });
    }

    /// Asks the platform who listens on the Minecraft port, without blocking the UI.
    pub fn refresh_port(&mut self) {
        if self.port_checking {
            return;
        }
        self.port_checking = true;
        self.port_checked = false;
        self.port_error = None;
        self.confirm_free_port = false;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result = crate::ports::listeners(DEFAULT_SERVER_PORT);
            let _ = tx.send(Msg::Ports(result));
        });
    }

    /// Terminates whatever occupies the Minecraft port. Only offered when Syncraft is not the
    /// listener and not hosting; the platform helper refuses this process as a final guard.
    pub fn free_port(&mut self) {
        if self.port_checking {
            return;
        }
        if self.is_hosting() {
            self.port_error =
                Some("Syncraft is hosting. Stop hosting before freeing port 25565.".into());
            return;
        }
        self.port_checking = true;
        self.port_error = None;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result = crate::ports::free(DEFAULT_SERVER_PORT);
            let _ = tx.send(Msg::PortFreed(result));
        });
    }

    pub fn open_path(&mut self, path: String) {
        if let Err(err) = open::that(&path) {
            self.set_error(Error::storage(format!("Could not open {path}: {err}")));
        }
    }

    pub fn open_world_folder(&mut self) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let _ = tx.send(Msg::FolderOpened(core.open_world_folder(&id).await));
        });
    }

    pub fn open_url(&mut self, url: String) {
        if let Err(err) = open::that(&url) {
            self.set_error(Error::storage(format!(
                "Could not open your browser: {err}"
            )));
        }
    }

    pub(crate) fn apply(&mut self, msg: Msg, cx: &mut Context<Self>) {
        let clear_busy = !matches!(
            &msg,
            Msg::Event(_)
                | Msg::Busy(_)
                | Msg::Health(_)
                | Msg::Config(_)
                | Msg::Worlds(_)
                | Msg::WorldRefreshed(_)
                | Msg::Invites(_)
                | Msg::IncomingList(_)
                | Msg::Versions(_)
                | Msg::Performance(_)
                | Msg::Ports(_)
                | Msg::PortFreed(_)
                | Msg::QuitHosted(_)
                | Msg::QuitReady
                | Msg::Update(_)
                | Msg::UpdateChecked(_)
                | Msg::UpdateDownloaded(_)
                | Msg::UpdateSkipped(_)
                | Msg::UpdateApplied(_)
        );
        match msg {
            Msg::Event(event) => self.apply_event(event, cx),
            Msg::Busy(label) => {
                if self.busy.is_none() {
                    self.busy = Some(label);
                    self.busy_hidden = false;
                }
            }
            Msg::Health(health) => {
                self.user = health.user.clone();
                self.invite_auth.configured = health.invite_configured;
                self.invite_auth.connected = health.invite_user.clone();
                self.health = Some(health);
            }
            Msg::Config(config) => self.config = config,
            Msg::Worlds(worlds) => {
                // The remote `syncraft.toml` changes when a friend accepts (their iroh id is
                // written at that point). Overlay the freshly polled remote config onto the open
                // world so Members updates without leaving and reopening the tab.
                let previous_name = self.world.as_ref().map(|world| world.config.name.clone());
                let typed_name = self.server_name.read(cx).value().to_string();
                let previous_version = self
                    .world
                    .as_ref()
                    .map(|world| world.config.minecraft_version.clone());
                let typed_version = self.server_version.read(cx).value(cx);
                let mut renamed_to = None;
                let mut version_changed_to = None;
                if let Some(selected) = self.selected.clone()
                    && let Some(open) = self.world.as_mut()
                    && let Some(card) = worlds.iter().find(|card| card.record.repo_name == selected)
                {
                    if let Some(config) = card.config.clone() {
                        if previous_name.as_deref() == Some(typed_name.as_str())
                            && config.name != typed_name
                        {
                            renamed_to = Some(config.name.clone());
                        }
                        if previous_version.as_deref() == Some(typed_version.as_str())
                            && config.minecraft_version != typed_version
                        {
                            version_changed_to = Some(config.minecraft_version.clone());
                        }
                        open.record.name = config.name.clone();
                        open.record.minecraft_version = config.minecraft_version.clone();
                        open.config = config;
                    }
                    open.lock = card.lock.clone();
                }
                if let Some(name) = renamed_to {
                    self.server_name.update(cx, |input, cx| {
                        input.set_value(name);
                        cx.notify();
                    });
                }
                if let Some(version) = version_changed_to {
                    self.server_version
                        .update(cx, |picker, cx| picker.select(version, cx));
                }
                self.worlds = worlds;
            }
            Msg::Invites(Ok(invites)) => {
                let previous: Vec<u64> = self.invitations.iter().map(|i| i.id).collect();
                let fresh: Vec<String> = invites
                    .iter()
                    .filter(|i| !previous.contains(&i.id))
                    .map(|i| i.repo_full_name.clone())
                    .collect();
                self.invitations = invites;
                if !self.demo && !fresh.is_empty() {
                    self.set_notice(format!(
                        "New world request: {}. Open Requests to accept.",
                        fresh.join(", ")
                    ));
                }
            }
            Msg::Invites(Err(err)) if err.kind != syncraft_core::ErrorKind::Auth => {
                self.refresh_health();
                self.set_error(err)
            }
            Msg::Invites(Err(err)) => {
                if err.status == Some(401) && self.invite_auth.connected.is_some() {
                    self.invite_auth.connected = None;
                    self.set_notice("Private invite sync expired. Turn it on again.");
                }
                self.refresh_health();
            }
            Msg::IncomingList(invites) => self.incoming = invites,
            Msg::LinkFetched(Ok(invite)) => {
                self.link_input.update(cx, |input, cx| {
                    input.set_value("");
                    cx.notify();
                });
                if !self
                    .incoming
                    .iter()
                    .any(|existing| existing.repo_full_name == invite.repo_full_name)
                {
                    self.incoming.push(invite);
                }
                self.set_notice(
                    "Invite added. Review it on GitHub, accept, and Syncraft will import the world.",
                );
            }
            Msg::LinkFetched(Err(err)) => self.set_error(err),
            Msg::LinkAccepted {
                generation,
                repo_full_name,
                result,
            } => {
                let current = self.link_review.as_ref().map(|(id, _)| *id);
                if generation.is_none() || generation == current {
                    if generation.is_some() {
                        self.link_review = None;
                    }
                    match result {
                        Ok(record) => {
                            self.incoming
                                .retain(|invite| invite.repo_full_name != repo_full_name);
                            self.set_notice("Invitation accepted. Opening the world…");
                            self.refresh_worlds();
                            self.refresh_invites();
                            self.open_world(record.repo_name, cx);
                        }
                        Err(err) => self.set_error(err),
                    }
                }
            }
            Msg::LinkReviewExpired { generation } => {
                if self.link_review.as_ref().map(|(id, _)| *id) == Some(generation) {
                    self.link_review = None;
                    self.set_notice(
                        "GitHub has not granted access yet. Accept the invitation in your browser, then press Check acceptance.",
                    );
                }
            }
            Msg::InviteAuthStarted { generation, result } => {
                if generation == self.invite_auth.generation {
                    match result {
                        Ok(code) => {
                            self.invite_auth.starting = false;
                            self.invite_auth.waiting = true;
                            self.invite_auth.expires_at =
                                Some(Instant::now() + Duration::from_secs(code.expires_in));
                            cx.write_to_clipboard(ClipboardItem::new_string(
                                code.user_code.clone(),
                            ));
                            let url = code.verification_uri.clone();
                            self.invite_auth.device_code = Some(code.clone());
                            if let Err(err) = open::that(&url) {
                                self.set_error(Error::storage(format!(
                                    "Could not open your browser: {err}"
                                )));
                            } else {
                                self.set_notice(
                                    "GitHub was opened. The invitation code is on your clipboard.",
                                );
                            }
                            let core = self.core.clone();
                            let tx = self.tx.clone();
                            let wait_code = code.clone();
                            self.rt.spawn(async move {
                                let result = core.wait_invite_login(&wait_code).await;
                                let _ = tx.send(Msg::InviteAuthDone { generation, result });
                            });
                            self.spawn_invite_clock(cx, generation);
                        }
                        Err(err) => {
                            self.invite_auth.starting = false;
                            self.set_error(err);
                        }
                    }
                }
            }
            Msg::InviteAuthDone { generation, result } => {
                if generation == self.invite_auth.generation {
                    self.invite_auth.waiting = false;
                    self.invite_auth.device_code = None;
                    self.invite_auth.expires_at = None;
                    match result {
                        Ok(LoginWait::Authorized {
                            user,
                            used_fallback_store,
                        }) => {
                            self.invite_auth.connected = Some(user.clone());
                            self.invite_auth.attempts = 0;
                            self.set_notice(format!(
                                "Private invite sync is on for @{}.",
                                user.login
                            ));
                            if used_fallback_store {
                                self.set_notice(format!(
                                    "Your OS keychain was unavailable, so the invitation token was saved in {} with owner-only permissions.",
                                    self.core.paths().secrets_file().display()
                                ));
                            }
                            self.refresh_invites();
                            self.refresh_health();
                        }
                        Ok(LoginWait::Denied) => self
                            .set_error(Error::auth("Private invite authorization was cancelled.")),
                        Ok(LoginWait::Expired) => {
                            if self.invite_auth.attempts < MAX_CODE_REGENERATIONS {
                                self.invite_auth.attempts += 1;
                                self.set_notice("Invitation code expired — generating a new one…");
                                self.begin_invite_auth();
                            } else {
                                self.invite_auth.attempts = 0;
                                self.set_error(Error::auth(
                                    "The invitation code kept expiring. Turn on private invites again.",
                                ));
                            }
                        }
                        Err(err) => self.set_error(err),
                    }
                }
            }
            Msg::InviteAuthCleared(result) => {
                self.invite_auth.device_code = None;
                self.invite_auth.waiting = false;
                self.invite_auth.starting = false;
                self.invite_auth.expires_at = None;
                match result {
                    Ok(()) => {
                        self.invite_auth.connected = None;
                        self.set_notice("Private invite sync disconnected.");
                        self.refresh_invites();
                        self.refresh_health();
                    }
                    Err(err) => self.set_error(err),
                }
            }
            Msg::LoginStarted { generation, result } => {
                if generation == self.login.generation {
                    match result {
                        Ok(code) => {
                            self.login.starting = false;
                            self.login.waiting = true;
                            self.login.expires_at =
                                Some(Instant::now() + Duration::from_secs(code.expires_in));
                            let url = code.verification_uri.clone();
                            let user_code = code.user_code.clone();
                            self.login.device_code = Some(code.clone());
                            cx.write_to_clipboard(ClipboardItem::new_string(user_code));
                            if let Err(err) = open::that(&url) {
                                self.set_error(
                                    Error::storage(format!("Could not open your browser: {err}"))
                                        .with_action(
                                            "Use the Open GitHub button and enter the code.",
                                        ),
                                );
                            } else {
                                self.set_notice(
                                    "GitHub was opened. The sign-in code is on your clipboard.",
                                );
                            }
                            let core = self.core.clone();
                            let tx = self.tx.clone();
                            let wait_code = code.clone();
                            self.rt.spawn(async move {
                                let result = core.wait_login(&wait_code).await;
                                let _ = tx.send(Msg::LoginDone { generation, result });
                            });
                            self.spawn_login_clock(cx, generation);
                        }
                        Err(err) => {
                            self.login.starting = false;
                            self.set_error(err);
                        }
                    }
                }
            }
            Msg::LoginDone { generation, result } => {
                if generation == self.login.generation {
                    self.login.waiting = false;
                    self.login.expires_at = None;
                    match result {
                        Ok(LoginWait::Authorized {
                            user,
                            used_fallback_store,
                        }) => {
                            self.login.device_code = None;
                            self.login.attempts = 0;
                            self.apply_event(CoreEvent::LoggedIn { login: user }, cx);
                            if used_fallback_store {
                                self.set_notice(format!(
                                    "Your OS keychain was unavailable, so the GitHub token was saved in {} with owner-only permissions.",
                                    self.core.paths().secrets_file().display()
                                ));
                            }
                        }
                        Ok(LoginWait::Denied) => {
                            self.login.device_code = None;
                            self.set_error(Error::auth("GitHub sign-in was cancelled. Try again."));
                        }
                        Ok(LoginWait::Expired) => {
                            self.login.device_code = None;
                            if self.login.attempts < MAX_CODE_REGENERATIONS {
                                self.login.attempts += 1;
                                self.set_notice("Sign-in code expired — generating a new one…");
                                self.begin_login();
                            } else {
                                self.login.attempts = 0;
                                self.set_error(Error::auth(
                                    "The sign-in code kept expiring. Press Continue with GitHub to try again.",
                                ));
                            }
                        }
                        Err(err) => {
                            self.login.device_code = None;
                            self.set_error(err);
                        }
                    }
                }
            }
            Msg::Loaded { generation, result } => {
                if generation != self.load_generation {
                    return;
                }
                match result {
                    Ok(loaded) => {
                        self.lock = loaded.state.lock.clone();
                        self.needs_eula = loaded.needs_eula;
                        self.bridge_address = loaded.bridge_address;
                        self.bridge_error = loaded.bridge_error;
                        let loaded_name = loaded.state.config.name.clone();
                        self.world = Some(loaded.state);
                        self.console = loaded.history;
                        self.server_port.update(cx, |input, cx| {
                            input.set_value(loaded.prefs.server_port.to_string());
                            cx.notify();
                        });
                        self.world_ram.update(cx, |input, cx| {
                            input.set_value(loaded.prefs.ram_mb.to_string());
                            cx.notify();
                        });
                        self.server_name.update(cx, |input, cx| {
                            input.set_value(loaded_name.clone());
                            cx.notify();
                        });
                        let loaded_version = self
                            .world
                            .as_ref()
                            .map(|world| world.config.minecraft_version.clone())
                            .unwrap_or_default();
                        self.server_version
                            .update(cx, |picker, cx| picker.select(loaded_version, cx));
                        self.motd.update(cx, |input, cx| {
                            input.set_value(loaded.prefs.motd.unwrap_or_default());
                            cx.notify();
                        });
                        self.server_props = loaded.properties.clone();
                        let p = |key: &str, default: &str| {
                            loaded
                                .properties
                                .get(key)
                                .cloned()
                                .unwrap_or_else(|| default.into())
                        };
                        self.max_players.update(cx, |input, cx| {
                            input.set_value(p("max-players", "20"));
                            cx.notify();
                        });
                        self.view_distance.update(cx, |input, cx| {
                            input.set_value(p("view-distance", "10"));
                            cx.notify();
                        });
                        self.simulation_distance.update(cx, |input, cx| {
                            input.set_value(p("simulation-distance", "10"));
                            cx.notify();
                        });
                    }
                    Err(err) => self.set_error(err),
                }
            }
            Msg::Created(result) => match result {
                Ok(record) => {
                    self.creating = false;
                    self.clear_progress();
                    self.new_settings = NewWorldSettings::default();
                    self.set_notice("World created. Invite friends by GitHub username.");
                    self.new_name.update(cx, |i, cx| {
                        i.set_value("");
                        cx.notify();
                    });
                    self.new_seed.update(cx, |input, cx| {
                        input.set_value("");
                        cx.notify();
                    });
                    self.refresh_worlds();
                    self.refresh_config();
                    self.open_world(record.repo_name, cx);
                    self.tab = WorldTab::Members;
                }
                Err(err) => {
                    self.creating = false;
                    self.set_error(err);
                }
            },
            Msg::AddedExisting(result) => match result {
                Ok(record) => {
                    self.creating = false;
                    self.clear_progress();
                    self.new_settings = NewWorldSettings::default();
                    self.set_notice("World added. Invite friends by GitHub username.");
                    self.new_name.update(cx, |input, cx| {
                        input.set_value("");
                        cx.notify();
                    });
                    self.link_repo_input.update(cx, |input, cx| {
                        input.set_value("");
                        cx.notify();
                    });
                    self.import_dir_input.update(cx, |input, cx| {
                        input.set_value("");
                        cx.notify();
                    });
                    self.refresh_worlds();
                    self.refresh_config();
                    self.open_world(record.repo_name, cx);
                    self.tab = WorldTab::Members;
                }
                Err(err) => {
                    self.creating = false;
                    self.set_error(err);
                }
            },
            Msg::Renamed(result) => {
                self.renaming = false;
                self.clear_progress();
                match result {
                    Ok(outcome) => {
                        let record = outcome.record;
                        let old_id = self.selected.clone();
                        self.refresh_worlds();
                        self.open_world(record.repo_name.clone(), cx);
                        self.tab = WorldTab::Settings;
                        let notice = if let Some(detail) = outcome.detail {
                            format!(
                                "Server renamed to “{}”, but the new name was not published to GitHub: {detail} Use Sync under Local changes to publish it.",
                                record.name
                            )
                        } else if old_id.as_deref() != Some(record.repo_name.as_str()) {
                            format!(
                                "Server renamed to “{}”. GitHub repository renamed to {}.",
                                record.name, record.repo_full_name
                            )
                        } else {
                            format!("Server renamed to “{}”.", record.name)
                        };
                        self.set_notice(notice);
                    }
                    Err(err) => self.set_error(err),
                }
            }
            Msg::VersionChanged(result) => {
                self.changing_version = false;
                self.clear_progress();
                match result {
                    Ok(outcome) => {
                        let version = outcome.record.minecraft_version.clone();
                        self.server_version
                            .update(cx, |picker, cx| picker.select(version.clone(), cx));
                        self.refresh_worlds();
                        self.refresh_world();
                        self.tab = WorldTab::Settings;
                        self.set_notice(if let Some(detail) = outcome.detail {
                            format!(
                                "Minecraft version changed to {version} on this device, but the new version was not published to GitHub: {detail} Use Sync under Local changes to publish it."
                            )
                        } else {
                            format!(
                                "Minecraft version changed to {version}. The next host downloads the matching server and Java {}.",
                                outcome.java_major
                            )
                        });
                    }
                    Err(err) => {
                        if err.kind == syncraft_core::ErrorKind::Conflict {
                            self.refresh_world();
                        }
                        self.set_error(err);
                    }
                }
            }
            Msg::Hosted(result) => {
                self.host_action = None;
                match result {
                    Ok(state) => {
                        self.lock = state.lock.clone();
                        self.world = Some(state);
                        self.needs_eula = false;
                        self.confirm_force = false;
                        self.clear_progress();
                        self.set_notice("Hosting started. Friends can join from Play.");
                        self.refresh_worlds();
                    }
                    Err(err) => {
                        if err.message.to_ascii_lowercase().contains("eula") {
                            self.needs_eula = true;
                        }
                        self.set_error(err);
                    }
                }
            }
            Msg::Stopped(result) => {
                self.host_action = None;
                match result {
                    Ok(mut state) => {
                        self.clear_progress();
                        // A successful stop released the host lock. The remote read can lag
                        // behind the push, so never carry a stale lock back into the button.
                        state.lock = None;
                        self.lock = None;
                        self.bridge_address = None;
                        self.bridge_error = None;
                        self.world = Some(state);
                        self.set_notice("World saved, pushed and unlocked.");
                        self.refresh_worlds();
                    }
                    Err(err) => self.set_error(err),
                }
            }
            Msg::Bridge(result) => match result {
                Ok(port) => {
                    self.bridge_address = Some(format!("localhost:{port}"));
                    self.set_notice(format!(
                        "Minecraft LAN bridge is listening on localhost:{port}."
                    ));
                }
                Err(err) => self.set_error(err),
            },
            Msg::BridgeStopped(result) => match result {
                Ok(()) => {
                    self.bridge_address = None;
                    self.set_notice("Bridge stopped.");
                }
                Err(err) => self.set_error(err),
            },
            Msg::Invited(result) => match result {
                Ok(invite) => {
                    self.invite_github.update(cx, |i, cx| {
                        i.set_value("");
                        cx.notify();
                    });
                    self.last_invite_link = invite
                        .invite_link
                        .clone()
                        .map(|link| (invite.github.clone(), link));
                    if self.last_invite_link.is_some() {
                        self.set_notice(format!(
                            "{}: {}. Copy the invite link below and send it to @{}.",
                            invite.github, invite.collaborator_status, invite.github
                        ));
                    } else {
                        self.set_notice(format!(
                            "{}: {}.",
                            invite.github, invite.collaborator_status
                        ));
                    }
                    self.refresh_world_from_cache();
                    self.refresh_worlds();
                }
                Err(err) => self.set_error(err),
            },
            Msg::MemberRemoved(result) => match result {
                Ok(()) => {
                    self.set_notice("Member removed.");
                    self.refresh_world_from_cache();
                    self.refresh_worlds();
                }
                Err(err) => self.set_error(err),
            },
            Msg::Accepted { invite, result } => match result {
                Ok(AcceptInviteResult {
                    world: Some(record),
                    ..
                }) => {
                    self.browser_invite = None;
                    self.browser_url = None;
                    self.incoming
                        .retain(|pending| pending.repo_full_name != record.repo_full_name);
                    self.set_notice("Request accepted. You can join when a friend hosts.");
                    self.refresh_worlds();
                    self.refresh_invites();
                    self.open_world(record.repo_name, cx);
                }
                Ok(AcceptInviteResult {
                    needs_browser: true,
                    browser_url,
                    message,
                    ..
                }) => {
                    self.browser_invite = Some(invite);
                    self.browser_url = browser_url;
                    self.set_notice(message);
                }
                Ok(AcceptInviteResult { message, .. }) => self.set_notice(message),
                Err(err) => self.set_error(err),
            },
            Msg::Imported(result) => match result {
                Ok(record) => {
                    self.browser_invite = None;
                    self.browser_url = None;
                    self.incoming
                        .retain(|pending| pending.repo_full_name != record.repo_full_name);
                    self.set_notice("Request accepted. You can join when a friend hosts.");
                    self.refresh_worlds();
                    self.refresh_invites();
                    self.open_world(record.repo_name, cx);
                }
                Err(err) => self.set_error(err),
            },
            Msg::Declined(result) => {
                if let Err(err) = result {
                    self.set_error(err);
                } else {
                    self.refresh_invites();
                }
            }
            Msg::ConfigSaved(result) => match result {
                Ok(()) => self.set_notice("Device settings saved."),
                Err(err) => self.set_error(err),
            },
            Msg::PrefsSaved(result) => match result {
                Ok(()) => self.set_notice("World settings saved."),
                Err(err) => self.set_error(err),
            },
            Msg::Versions(result) => {
                self.versions_loading = false;
                match result {
                    Ok(versions) => {
                        self.versions = versions;
                        self.sync_version_pickers(cx);
                    }
                    Err(err) => self.set_error(err),
                }
            }
            Msg::RepoDeleted(result) => match result {
                Ok(()) => {
                    self.confirm_repo_delete = false;
                    self.set_notice("GitHub repository and local copy deleted.");
                    self.selected = None;
                    self.world = None;
                    self.screen = Screen::Home;
                    self.refresh_worlds();
                }
                Err(err) => {
                    if err.kind == syncraft_core::ErrorKind::Conflict {
                        self.refresh_world();
                    }
                    self.set_error(err);
                }
            },
            Msg::PropertiesSaved(result) => {
                match result {
                    Ok(saved) => {
                        self.set_notice(if saved.pushed {
                            "Server properties saved and pushed to GitHub. They apply on the next start."
                        } else if saved.changed {
                            "Server properties saved on this device. They apply on the next start."
                        } else {
                            "Server properties unchanged."
                        });
                    }
                    Err(err) => self.set_error(err),
                }
                self.refresh_world_from_cache();
            }
            Msg::ConsoleSent(result) => {
                if let Err(err) = result {
                    self.set_error(err);
                }
            }
            Msg::LocalChangesSynced(result) => match result {
                Ok(state) => {
                    self.lock = state.lock.clone();
                    self.world = Some(state);
                    self.set_notice("Local changes pushed to GitHub.");
                    self.refresh_worlds();
                }
                Err(err) => {
                    if err.kind == syncraft_core::ErrorKind::Conflict {
                        self.refresh_world();
                    }
                    self.set_error(err);
                }
            },
            Msg::LocalChangesDiscarded(result) => match result {
                Ok(state) => {
                    self.lock = state.lock.clone();
                    self.world = Some(state);
                    self.set_notice(
                        "Local changes discarded. This device matches the latest GitHub copy.",
                    );
                    self.refresh_worlds();
                }
                Err(err) => self.set_error(err),
            },
            Msg::LocalChangesForcePushed(result) => match result {
                Ok(state) => {
                    self.lock = state.lock.clone();
                    self.world = Some(state);
                    self.set_notice(
                        "GitHub now matches this device. The previous GitHub commit is saved as a rescue tag.",
                    );
                    self.refresh_worlds();
                }
                Err(err) => {
                    if err.kind == syncraft_core::ErrorKind::Conflict {
                        self.refresh_world();
                    }
                    self.set_error(err);
                }
            },
            Msg::WorldRefreshed(result) => {
                if let Ok(state) = result {
                    self.lock = state.lock.clone();
                    self.world = Some(state);
                    self.refresh_worlds();
                }
            }
            Msg::LocalDeleted(result) => match result {
                Ok(()) => {
                    self.set_notice("Local copy removed. Join mode can download it again.");
                    self.refresh_worlds();
                }
                Err(err) => {
                    if err.kind == syncraft_core::ErrorKind::Conflict {
                        self.refresh_world();
                    }
                    self.set_error(err);
                }
            },
            Msg::FolderOpened(result) => {
                if let Err(err) = result {
                    self.set_error(err);
                }
            }
            Msg::Performance(result) => {
                if let Ok(snapshot) = result {
                    self.performance = Some(snapshot.clone());
                    self.perf_history.push(snapshot);
                    if self.perf_history.len() > 24 {
                        self.perf_history.drain(..self.perf_history.len() - 24);
                    }
                }
            }

            Msg::Logout(result) => {
                self.busy = None;
                self.busy_hidden = false;
                match result {
                    Ok(()) => {
                        self.user = None;
                        self.host_action = None;
                        self.screen = Screen::Login;
                        self.worlds.clear();
                        self.world = None;
                        self.selected = None;
                        self.account_menu_open = false;
                        self.clear_progress();
                        self.set_notice("Signed out.");
                    }
                    Err(err) => self.set_error(err),
                }
            }
            Msg::Ports(result) => {
                self.port_checking = false;
                self.port_checked = true;
                self.confirm_free_port = false;
                match result {
                    Ok(owners) => {
                        self.port_owners = owners;
                        self.port_error = None;
                    }
                    Err(err) => {
                        self.port_owners.clear();
                        self.port_error = Some(err);
                    }
                }
            }
            Msg::PortFreed(result) => {
                self.port_checking = false;
                self.confirm_free_port = false;
                match result {
                    Ok(owners) => {
                        let message = if owners.is_empty() {
                            format!("Port {DEFAULT_SERVER_PORT} was already free.")
                        } else {
                            format!(
                                "Freed port {DEFAULT_SERVER_PORT} from {}.",
                                owners
                                    .iter()
                                    .map(|o| format!("{} (PID {})", o.name, o.pid))
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            )
                        };
                        self.port_owners.clear();
                        self.port_error = None;
                        self.set_notice(message);
                        self.refresh_port();
                    }
                    Err(err) => self.port_error = Some(err),
                }
            }
            Msg::Update(view) => self.set_update(view),
            Msg::UpdateChecked(result) => match result {
                Ok(view) => {
                    if view.error.is_none() {
                        self.clear_error();
                    }
                    if view.error.is_none() && !view.has_update() && !view.forced {
                        if let Some(skipped) = view.skipped.as_deref() {
                            self.set_notice(format!("Syncraft v{skipped} is available (skipped)."));
                        } else {
                            self.set_notice(format!(
                                "Syncraft is already on the latest release (v{}).",
                                view.current
                            ));
                        }
                    }
                    self.set_update(view);
                }
                Err(err) => self.set_error(err),
            },
            Msg::UpdateDownloaded(result) => match result {
                Ok(view) => {
                    if view.error.is_none() {
                        self.clear_error();
                    }
                    self.set_update(view);
                    self.prepare_apply_update(cx);
                }
                Err(err) => self.set_error(err),
            },
            Msg::UpdateSkipped(result) => match result {
                Ok(()) => {
                    self.set_notice("Syncraft will not offer this version again.");
                    self.refresh_update();
                }
                Err(err) => self.set_error(err),
            },
            Msg::UpdateApplied(result) => match result {
                Ok(()) => {
                    // Remove the status item before the process leaves; the tray must not
                    // survive as a ghost icon until the cursor passes over it.
                    if let Some(controller) = crate::menubar::controller(cx) {
                        controller.shutdown();
                    }
                    cx.quit()
                }
                Err(err) => {
                    // The world was saved before the attempt; stay running so the user can
                    // retry. Nothing was swapped on a failure.
                    self.quitting = false;
                    self.quit_open = false;
                    self.quit_checking = false;
                    self.quit_intent = QuitIntent::Quit;
                    self.set_error(err);
                    self.refresh_update();
                }
            },
            Msg::QuitHosted(hosted) => {
                self.quit_checking = false;
                if hosted.is_empty() {
                    self.begin_quit(cx);
                } else {
                    self.quit_worlds = hosted
                        .into_iter()
                        .map(|id| {
                            self.worlds
                                .iter()
                                .find(|card| card.record.repo_name == id)
                                .map(|card| card.record.name.clone())
                                .unwrap_or(id)
                        })
                        .collect();
                    self.quit_open = true;
                    self.account_menu_open = false;
                    cx.notify();
                }
            }
            Msg::QuitReady => {
                if self.quit_intent == QuitIntent::ApplyUpdate {
                    // The shutdown is done. Swap the staged build and relaunch; only after the
                    // relauncher succeeds does the app leave. An error keeps it running.
                    let core = self.core.clone();
                    let tx = self.tx.clone();
                    self.rt.spawn(async move {
                        let _ = tx.send(Msg::UpdateApplied(core.apply_staged_update().await));
                    });
                    cx.notify();
                } else {
                    // Remove the status item before the process leaves; Windows and macOS would
                    // otherwise keep a ghost icon until the cursor passed over the tray.
                    if let Some(controller) = crate::menubar::controller(cx) {
                        controller.shutdown();
                    }
                    cx.quit()
                }
            }
        }
        if clear_busy {
            self.busy = None;
            self.busy_hidden = false;
        }
        cx.notify();
    }

    /// Whether the console log is showing its newest line. New lines follow the bottom only
    /// then: scrolling back to read history is not undone by the next line.
    pub fn console_follows(&self) -> bool {
        let max = self.console_scroll.max_offset().y;
        let offset = self.console_scroll.offset().y;
        let gap = f32::from(-max - offset);
        gap > -4. && gap < 4.
    }

    fn apply_event(&mut self, event: CoreEvent, cx: &mut Context<Self>) {
        match event {
            CoreEvent::Progress {
                task, pct, detail, ..
            } => {
                if pct.is_some_and(|p| p >= 1.0) {
                    // A completed load leaves the card instead of sitting at 100 %.
                    self.progress.retain(|p| p.task != task);
                } else if let Some(item) = self.progress.iter_mut().find(|p| p.task == task) {
                    item.pct = pct;
                    item.detail = detail;
                } else {
                    self.progress.push(ProgressItem { task, pct, detail });
                }
                self.in_flight = self.progress.len();
            }
            CoreEvent::ConsoleLine { line, .. } => {
                self.console.push(line);
                if self.console.len() > 600 {
                    self.console.drain(..100);
                }
            }
            CoreEvent::ServerState { status, .. } => {
                if let Some(world) = &mut self.world {
                    world.server = status.clone();
                }
                if status.phase == ServerPhase::Stopped {
                    self.lock = None;
                }
            }
            CoreEvent::LockChanged { lock, .. } => {
                if let Some(world) = &mut self.world {
                    world.lock = lock.clone();
                }
                self.lock = lock;
            }
            CoreEvent::WorldsChanged => self.refresh_worlds(),
            CoreEvent::InvitationsChanged { invitations } => {
                self.apply(Msg::Invites(Ok(invitations)), cx);
            }
            CoreEvent::LoggedIn { login } => {
                self.user = Some(login);
                self.screen = Screen::Home;
                self.login = LoginUi::default();
                self.set_notice("Signed in to GitHub.");
                self.refresh_remote_worlds();
                self.refresh_invites();
                self.refresh_health();
            }
            CoreEvent::LoggedOut => {
                self.user = None;
                self.host_action = None;
                self.busy = None;
                self.busy_hidden = false;
                self.screen = Screen::Login;
                self.worlds.clear();
                self.world = None;
                self.selected = None;
                self.login = LoginUi::default();
                self.invite_auth = InviteAuthUi::default();
                self.invitations.clear();
                self.browser_url = None;
                self.browser_invite = None;
                self.link_review = None;
            }
            CoreEvent::BridgeState {
                address, detail, ..
            } => {
                self.bridge_address = address;
                self.bridge_error = detail;
            }
            CoreEvent::Error { error, .. } => self.set_error(error),
            CoreEvent::Warning { message, .. } => self.set_notice(message),
            CoreEvent::UpdateChanged { view } => self.set_update(view),
        }
    }

    pub fn world_member_count(&self, card: &WorldCard) -> usize {
        card.config.as_ref().map(|c| c.members.len()).unwrap_or(0)
    }

    pub fn demo(
        scene: &str,
        core: Core,
        rt: Arc<Runtime>,
        tx: UnboundedSender<Msg>,
        rx: UnboundedReceiver<Msg>,
        cx: &mut Context<Self>,
    ) -> Self {
        let now = Utc::now();
        let record = WorldRecord {
            repo_name: "syncraft-friends-smp".into(),
            repo_full_name: "alice/syncraft-friends-smp".into(),
            owner: "alice".into(),
            name: "Friends SMP".into(),
            minecraft_version: "1.21.4".into(),
            added_at: now,
        };
        let record2 = WorldRecord {
            repo_name: "syncraft-builders-united".into(),
            repo_full_name: "alice/syncraft-builders-united".into(),
            owner: "alice".into(),
            name: "Builders United".into(),
            minecraft_version: "1.20.6".into(),
            added_at: now,
        };
        let mut config = WorldConfig::new_owned("Friends SMP", "1.21.4", "alice");
        config.members[0].iroh_id = "a1b2c3".into();
        config.members.push(Member {
            github: "bob".into(),
            iroh_id: "d4e5f6".into(),
        });
        let config2 = WorldConfig::new_owned("Builders United", "1.20.6", "alice");
        let lock = LockFile {
            holder: "alice".into(),
            device: "Alice-PC".into(),
            iroh_id: "a1b2c3".into(),
            session: "demo".into(),
            started_at: now - ChronoDuration::minutes(24),
        };
        let state = WorldState {
            record: record.clone(),
            config: config.clone(),
            lock: Some(lock.clone()),
            server: ServerStatus {
                phase: ServerPhase::Running,
                detail: Some("Bridge ready".into()),
                exit_code: None,
            },
            sync: SyncStatus {
                has_clone: true,
                clean: true,
                ahead: 0,
                behind: 0,
                branch: Some("main".into()),
                last_commit: Some("1a2b3c4 syncraft: save world and release host lock".into()),
                detail: None,
            },
            bridge_location: Some("localhost:25565".into()),
            local_copy: true,
        };
        let user = syncraft_core::github::auth::GithubUser {
            login: "alice".into(),
            id: 1,
            name: Some("Alice".into()),
            avatar_url: None,
            html_url: None,
        };
        let health = CoreHealth {
            git_version: Some("git version 2.45.2".into()),
            git_error: None,
            github_configured: true,
            user: Some(user.clone()),
            invite_configured: true,
            invite_user: Some(user.clone()),
            data_dir: "/home/alice/.local/share/syncraft".into(),
            device_name: "Alice-PC".into(),
            iroh_id: Some("demo-device-iroh-public-key".into()),
            iroh_error: None,
        };
        let mut app = Self {
            core,
            rt,
            tx,
            screen: Screen::Home,
            tab: WorldTab::Play,
            user: Some(user.clone()),
            health: Some(health),
            config: DeviceConfig {
                device_name: "Alice-PC".into(),
                default_ram_mb: 4096,
                force_takeover_hours: 12,
                include_snapshots: false,
                theme: ThemeMode::Dark,
                ..DeviceConfig::default()
            },
            worlds: vec![
                WorldCard {
                    record: record.clone(),
                    config: Some(config.clone()),
                    lock: Some(lock.clone()),
                    local_copy: true,
                    server: state.server.clone(),
                },
                WorldCard {
                    record: record2,
                    config: Some(config2),
                    lock: None,
                    local_copy: true,
                    server: ServerStatus::default(),
                },
            ],
            selected: Some(record.repo_name.clone()),
            world: Some(state),
            needs_eula: false,
            lock: Some(lock),
            bridge_address: Some("localhost:25565".into()),
            bridge_error: None,
            server_props: BTreeMap::new(),
            invitations: vec![PendingInvite {
                id: 1,
                repo_full_name: "bob/syncraft-bobs-world".into(),
                owner: "bob".into(),
                inviter: "bob".into(),
                html_url: "https://github.com/bob/syncraft-bobs-world/invitations".into(),
                created_at: Some((now - ChronoDuration::hours(2)).to_rfc3339()),
            }],
            incoming: vec![IncomingInvite {
                repo_full_name: "charlie/syncraft-weekend-realm".into(),
                world_name: "Weekend Realm".into(),
                invitee: "alice".into(),
                inviter: "charlie".into(),
                html_url: "https://github.com/charlie/syncraft-weekend-realm/invitations".into(),
                received_at: Some(now),
            }],
            link_input: cx.new(|cx| TextInput::new(cx, "syncraft:invite/…", "")),
            last_invite_link: None,
            link_review: None,
            link_generation: 0,
            versions: Vec::new(),
            versions_loading: false,
            include_snapshots: false,
            new_version: Self::create_version_picker(cx, "new-version", "e.g. 1.16.5"),
            new_settings: NewWorldSettings::default(),
            login: LoginUi::default(),
            invite_auth: InviteAuthUi {
                configured: true,
                connected: Some(user.clone()),
                ..InviteAuthUi::default()
            },
            browser_url: None,
            browser_invite: None,
            error: None,
            notice: None,
            in_flight: 0,
            progress: Vec::new(),
            console: vec![
                "[12:00:01] [Server thread/INFO]: Starting minecraft server version 1.21.4".into(),
                "[12:00:03] [Server thread/INFO]: Preparing level \"world\"".into(),
                "[12:00:04] [Server thread/INFO]: Done (2.841s)! For help, type \"help\"".into(),
                "[12:00:18] [Server thread/INFO]: Alice joined the game".into(),
                "[12:01:02] [Server thread/INFO]: Bob joined the game".into(),
            ],
            console_scroll: gpui::ScrollHandle::new(),
            performance: None,
            perf_history: Vec::new(),
            confirm_delete: false,
            confirm_discard: false,
            confirm_force_push: false,
            confirm_repo_delete: false,
            confirm_force: false,
            confirm_remove: None,
            busy: None,
            busy_hidden: false,
            host_action: None,
            quit_open: false,
            quit_worlds: Vec::new(),
            quit_checking: false,
            quitting: false,
            quit_intent: QuitIntent::Quit,
            update: UpdateView {
                state: UpdateState::Idle,
                current: env!("CARGO_PKG_VERSION").to_string(),
                available: None,
                skipped: None,
                forced: false,
                notes: None,
                notes_url: None,
                install_kind: syncraft_core::InstallKind::Portable,
                last_checked: None,
                error: None,
            },
            update_deferred: false,
            update_notes_open: false,
            creating: false,
            renaming: false,
            changing_version: false,
            new_world_mode: NewWorldMode::Create,
            theme_mode: ThemeMode::Dark,
            theme: Theme::dark(),
            account_menu_open: false,
            account_menu_closed_at: None,
            frost_track: Rc::new(Cell::new(None)),
            transparency_track: Rc::new(Cell::new(None)),
            blur_track: Rc::new(Cell::new(None)),
            glass_dragging: None,
            window_background: None,
            window_blur: None,
            port_checked: true,
            port_owners: Vec::new(),
            port_checking: false,
            port_error: None,
            confirm_free_port: false,
            demo: true,
            load_generation: 0,
            new_name: cx.new(|cx| TextInput::new(cx, "Weekend Realm", "Weekend Realm")),
            link_repo_input: cx.new(|cx| {
                TextInput::new(
                    cx,
                    "https://github.com/owner/repo",
                    "https://github.com/alice/syncraft-weekend-realm",
                )
            }),
            import_dir_input: cx.new(|cx| {
                TextInput::new(
                    cx,
                    "Choose a world folder…",
                    "~/Minecraft/saves/Weekend Realm",
                )
            }),
            new_ram: cx.new(|cx| TextInput::new(cx, "4096", "4096")),
            new_seed: cx.new(|cx| TextInput::new(cx, "Leave empty for a random world", "")),
            server_version: Self::create_version_picker(cx, "server-version", "e.g. 1.21.4"),
            console_input: cx.new(|cx| TextInput::new(cx, "say hello, list, stop…", "")),
            invite_github: cx.new(|cx| TextInput::new(cx, "GitHub username", "charlie")),
            server_port: cx.new(|cx| TextInput::new(cx, "25565", "25565")),
            world_ram: cx.new(|cx| TextInput::new(cx, "4096", "4096")),
            server_name: cx.new(|cx| TextInput::new(cx, "Server name", "Friends SMP")),
            motd: cx.new(|cx| TextInput::new(cx, "A private world for friends", "Friends only")),
            max_players: cx.new(|cx| TextInput::new(cx, "20", "20")),
            view_distance: cx.new(|cx| TextInput::new(cx, "10", "10")),
            simulation_distance: cx.new(|cx| TextInput::new(cx, "10", "10")),
            device_name: cx.new(|cx| TextInput::new(cx, "This device", "Alice-PC")),
            force_hours: cx.new(|cx| TextInput::new(cx, "12", "12")),
        };
        cx.spawn(async move |this, cx| {
            let mut rx = rx;
            while let Some(msg) = rx.recv().await {
                if this.update(cx, |this, cx| this.apply(msg, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(2))
                    .await;
                let keep_going = this
                    .update(cx, |this, _| {
                        if this.screen == Screen::World && this.tab == WorldTab::Performance {
                            this.refresh_performance();
                        }
                    })
                    .is_ok();
                if !keep_going {
                    break;
                }
            }
        })
        .detach();
        let snapshot = PerformanceSnapshot {
            hosting: true,
            server_pid: Some(48213),
            server_cpu_pct: Some(7.2),
            server_ram_mb: Some(1240),
            allocated_ram_mb: 4096,
            uptime_secs: Some(1845),
            system_cpu_pct: 18.4,
            system_used_ram_mb: 9216,
            system_total_ram_mb: 16384,
            cpu_cores: 10,
            world_disk_bytes: 734_003_200,
            console_lines: 5,
        };
        app.perf_history = (0..24)
            .map(|i| {
                let mut sample = snapshot.clone();
                sample.server_ram_mb = Some(900 + i * 14);
                sample.system_cpu_pct = 12.0 + (i % 7) as f32 * 1.6;
                sample
            })
            .collect();
        app.performance = Some(snapshot);
        // The demo has no live Mojang manifest; seed the release list the version sections show.
        let versions: Vec<syncraft_core::models::VersionEntry> = [
            "26.4", "26.3", "26.2", "26.1.2", "26.1.1", "26.1", "1.21.11", "1.21.10", "1.21.9",
            "1.21.8", "1.21.7", "1.21.6",
        ]
        .into_iter()
        .map(|id| syncraft_core::models::VersionEntry {
            id: id.into(),
            kind: "release".into(),
            release_time: String::new(),
            url: String::new(),
        })
        .collect();
        app.versions = versions.clone();
        app.new_version.update(cx, |picker, cx| {
            picker.set_options(versions.clone(), false, cx);
            picker.select("26.4", cx);
        });
        app.server_version.update(cx, |picker, cx| {
            picker.set_options(versions, false, cx);
            picker.select("1.21.4", cx);
        });
        match scene {
            "login" => {
                app.user = None;
                app.screen = Screen::Login;
            }
            "login-code" => {
                app.user = None;
                app.screen = Screen::Login;
                app.login.waiting = true;
                app.login.device_code = Some(syncraft_core::github::auth::DeviceCode {
                    device_code: syncraft_core::secret::SecretString::new("demo"),
                    user_code: "ABCD-EFGH".into(),
                    verification_uri: "https://github.com/login/device".into(),
                    expires_in: 900,
                    interval: 5,
                });
            }
            "offline" => {
                app.error = Some(UiError {
                    message: "GitHub is unreachable. Check your connection and try again.".into(),
                    action: None,
                });
            }
            "new-world" => app.screen = Screen::NewWorld,
            "new-world-link" => {
                app.screen = Screen::NewWorld;
                app.new_world_mode = NewWorldMode::LinkRepo;
            }
            "new-world-folder" => {
                app.screen = Screen::NewWorld;
                app.new_world_mode = NewWorldMode::ImportFolder;
            }
            "world-play" => {
                app.screen = Screen::World;
                app.tab = WorldTab::Play;
            }
            "busy" => {
                app.screen = Screen::World;
                app.tab = WorldTab::Play;
                app.host_action = Some(HostAction::Stopping);
            }
            "quit" => {
                app.quit_open = true;
                app.quit_worlds = vec!["Friends SMP".into()];
            }
            "busy-toast" => {
                app.busy = Some("Signing out…".into());
            }
            "locked" => {
                app.screen = Screen::World;
                app.tab = WorldTab::Play;
                app.bridge_address = None;
                let held = app.lock.clone();
                if let Some(world) = &mut app.world {
                    world.server = ServerStatus::default();
                    world.bridge_location = None;
                    world.lock = held;
                }
            }
            "dirty" => {
                app.screen = Screen::World;
                app.tab = WorldTab::Settings;
                app.bridge_address = None;
                app.lock = None;
                if let Some(world) = &mut app.world {
                    world.server = ServerStatus::default();
                    world.bridge_location = None;
                    world.lock = None;
                    world.sync.has_clone = true;
                    world.sync.clean = false;
                    world.sync.ahead = 1;
                }
            }
            "world-console" => {
                app.screen = Screen::World;
                app.tab = WorldTab::Console;
                // A session's worth of lines, so the shot shows the log following its newest line
                // instead of a box with room to spare.
                for i in 0..40 {
                    let at = format!("[12:{:02}:{:02}]", 1 + i / 20, (i * 3) % 60);
                    let line = match i % 5 {
                        0 => format!("{at} [Server thread/INFO]: <alice> mining trip sounds good"),
                        1 => {
                            format!("{at} [Server thread/INFO]: <bob> on my way, meet at the base")
                        }
                        2 => format!(
                            "{at} [Server thread/INFO]: Saving the game (this may take a moment!)"
                        ),
                        3 => format!("{at} [Server thread/INFO]: Saved the game"),
                        _ => format!(
                            "{at} [Server thread/INFO]: alice has made the advancement [Diamonds!]"
                        ),
                    };
                    app.apply_event(
                        CoreEvent::ConsoleLine {
                            world: "syncraft-friends-smp".into(),
                            line,
                        },
                        cx,
                    );
                }
                app.apply_event(
                    CoreEvent::ConsoleLine {
                        world: "syncraft-friends-smp".into(),
                        line:
                            "[MC!] Can't keep up! Is the server overloaded? Running 2063ms behind"
                                .into(),
                    },
                    cx,
                );
            }
            "world-performance" => {
                app.screen = Screen::World;
                app.tab = WorldTab::Performance;
            }
            "world-members" => {
                app.screen = Screen::World;
                app.tab = WorldTab::Members;
            }
            "world-settings" => {
                app.screen = Screen::World;
                app.tab = WorldTab::Settings;
            }
            "invitations" => app.screen = Screen::Requests,
            "private-invites-off" => {
                app.screen = Screen::Requests;
                app.invite_auth.configured = true;
                app.invite_auth.connected = None;
                app.invite_auth.starting = false;
                app.invite_auth.device_code = None;
                app.invite_auth.waiting = false;
            }
            "settings" => app.screen = Screen::Settings,
            "error" => {
                app.error = Some(UiError {
                    message: "A non-fast-forward push was rejected. Your local save was kept."
                        .into(),
                    action: Some("Retry when the other host has finished.".into()),
                });
            }
            "home-light" => {
                app.theme = Theme::light();
                app.theme_mode = ThemeMode::Light;
            }
            "frosted" => {
                app.config.frosted_glass = true;
                app.config.frost = 60;
            }
            "frosted-world" => {
                app.screen = Screen::World;
                app.tab = WorldTab::Play;
                app.config.frosted_glass = true;
                app.config.frost = 60;
            }
            "frosted-settings" => {
                app.screen = Screen::Settings;
                app.config.frosted_glass = true;
                app.config.frost = 60;
            }
            "frosted-light" => {
                app.config.frosted_glass = true;
                app.config.frost = 60;
                app.theme = Theme::light();
                app.theme_mode = ThemeMode::Light;
            }
            "glass-clear" => {
                app.config.frosted_glass = true;
                app.config.frost = 60;
                app.config.transparency = 80;
                app.config.blur = 0;
            }
            "glass-blur" => {
                app.config.frosted_glass = true;
                app.config.frost = 60;
                app.config.transparency = 80;
                app.config.blur = 100;
            }
            "glass-opaque" => {
                app.config.frosted_glass = true;
                app.config.frost = 60;
                app.config.transparency = 0;
            }
            "glass-transparent" => {
                app.config.frosted_glass = true;
                app.config.frost = 60;
                app.config.transparency = 100;
                app.config.blur = 0;
            }
            "glass-milky" => {
                app.config.frosted_glass = true;
                app.config.frost = 90;
                app.config.transparency = 35;
                app.config.blur = 50;
            }
            "port-busy" => {
                app.screen = Screen::Settings;
                app.config.frosted_glass = true;
                app.port_checked = true;
                app.port_owners = vec![PortOwner {
                    pid: 4242,
                    name: "another-server".into(),
                }];
                app.lock = None;
                if let Some(world) = &mut app.world {
                    world.server = ServerStatus::default();
                    world.lock = None;
                }
            }
            "frosted-clear" => {
                app.config.frosted_glass = true;
                app.config.frost = 10;
                app.config.transparency = 80;
                app.config.blur = 0;
            }
            "frosted-milky" => {
                app.config.frosted_glass = true;
                app.config.frost = 90;
                app.config.transparency = 20;
                app.config.blur = 50;
            }
            "account-menu" => {
                app.account_menu_open = true;
            }
            "update-optional" => {
                app.update = demo_update(UpdateState::Available, false);
            }
            "update-forced" => {
                app.update = demo_update(UpdateState::Available, true);
            }
            "update-downloading" => {
                app.update = demo_update(UpdateState::Downloading, true);
                app.progress.push(ProgressItem {
                    task: "Downloading Syncraft 1.3.0".into(),
                    pct: Some(0.42),
                    detail: Some("32 MB of 76 MB".into()),
                });
                app.in_flight = 1;
            }
            "update-failed" => {
                app.update = demo_update(UpdateState::Failed, true);
                app.update.error = Some(
                    "GitHub is unreachable. Syncraft will try again when the connection is back."
                        .into(),
                );
            }
            _ => {}
        }
        app
    }
}

/// A representative optional update for the headless scenes (`scripts/render-screens.sh`).
fn demo_update(state: UpdateState, forced: bool) -> UpdateView {
    UpdateView {
        state,
        current: env!("CARGO_PKG_VERSION").to_string(),
        available: Some("1.3.0".into()),
        skipped: None,
        forced,
        notes: Some(
            "A new Syncraft is available.\n\n- Hosting is more reliable on Windows.\n- The world list loads faster.\n- Fixed a rare crash when quitting while a server was saving.".into(),
        ),
        notes_url: Some("https://github.com/siddharthsaini/syncraft/releases/tag/v1.3.0".into()),
        install_kind: syncraft_core::InstallKind::Portable,
        last_checked: Some("2026-12-12T01:00:00Z".into()),
        error: None,
    }
}
