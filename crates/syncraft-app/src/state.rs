//! UI state and the async bridge to the core.

use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use rune::{AppHandle, TextEdit, Tx};
use syncraft_core::config::{DeviceConfig, ThemeMode, WorldPrefs};
use syncraft_core::events::WorldCard;
use syncraft_core::models::{LockFile, PendingInvite, VersionEntry, WorldState};
use syncraft_core::{AcceptInviteResult, Core, CoreEvent, CoreHealth, Error, InstalledJre};
use tokio::runtime::Runtime;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Login,
    Home,
    NewWorld,
    World,
    Invitations,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorldTab {
    Play,
    Console,
    Members,
    Settings,
}

#[derive(Debug, Clone, Default)]
pub struct LoginUi {
    pub starting: bool,
    pub device_code: Option<syncraft_core::github::auth::DeviceCode>,
    pub waiting: bool,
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
}

pub struct LoadedWorld {
    pub state: WorldState,
    pub needs_eula: bool,
    pub history: Vec<String>,
    pub prefs: WorldPrefs,
    pub bridge_address: Option<String>,
    pub bridge_error: Option<String>,
}

pub struct State {
    pub core: Core,
    pub rt: Arc<Runtime>,
    pub handle: AppHandle<State>,
    pub screen: Screen,
    pub tab: WorldTab,
    pub user: Option<syncraft_core::github::auth::GithubUser>,
    pub health: Option<CoreHealth>,
    pub worlds: Vec<WorldCard>,
    pub selected: Option<String>,
    pub world: Option<WorldState>,
    pub needs_eula: bool,
    pub lock: Option<LockFile>,
    pub bridge_address: Option<String>,
    pub bridge_error: Option<String>,
    pub invitations: Vec<PendingInvite>,
    pub versions: Vec<VersionEntry>,
    pub versions_loading: bool,
    pub versions_include_snapshots: bool,
    pub selected_version: Option<String>,
    pub open_select: Option<String>,
    pub login: LoginUi,
    pub browser_url: Option<String>,
    pub browser_invite: Option<PendingInvite>,
    pub error: Option<UiError>,
    pub notice: Option<String>,
    pub in_flight: usize,
    pub progress: Vec<ProgressItem>,
    pub console_by_world: HashMap<String, Vec<String>>,
    pub jres: Vec<InstalledJre>,
    pub health_loaded: bool,
    pub confirm_delete: bool,
    pub dark: Option<bool>,
    pub new_name: TextEdit,
    pub new_ram: TextEdit,
    pub console_input: TextEdit,
    pub invite_github: TextEdit,
    pub invite_minecraft: TextEdit,
    pub my_minecraft: TextEdit,
    pub invite_name: TextEdit,
    pub server_port: TextEdit,
    pub world_ram: TextEdit,
    pub motd: TextEdit,
    pub device_name: TextEdit,
    pub force_hours: TextEdit,
    pub theme: ThemeMode,
    pub takeover_hours: u32,
    pub confirm_force: bool,
    pub confirm_remove: Option<String>,
    pub load_generation: u64,
    pub demo: bool,
}

impl State {
    pub fn new(core: Core, rt: Arc<Runtime>, handle: AppHandle<State>) -> Self {
        let user = rt.block_on(core.user());
        let worlds = rt.block_on(core.list_worlds());
        let health = rt.block_on(core.health());
        let config = rt.block_on(core.config());
        let invitations = Vec::new();
        let screen = if user.is_some() {
            Screen::Home
        } else {
            Screen::Login
        };
        let default_ram = config.default_ram_mb.to_string();
        Self {
            core,
            rt,
            handle,
            screen,
            tab: WorldTab::Play,
            user,
            health: Some(health),
            worlds,
            selected: None,
            world: None,
            needs_eula: false,
            lock: None,
            bridge_address: None,
            bridge_error: None,
            invitations,
            versions: Vec::new(),
            versions_loading: false,
            versions_include_snapshots: config.include_snapshots,
            selected_version: None,
            open_select: None,
            login: LoginUi::default(),
            browser_url: None,
            browser_invite: None,
            error: None,
            notice: None,
            in_flight: 0,
            progress: Vec::new(),
            console_by_world: HashMap::new(),
            jres: Vec::new(),
            health_loaded: false,
            confirm_delete: false,
            dark: None,
            new_name: TextEdit::default(),
            new_ram: TextEdit::new(default_ram),
            console_input: TextEdit::default(),
            invite_github: TextEdit::default(),
            invite_minecraft: TextEdit::default(),
            my_minecraft: TextEdit::default(),
            invite_name: TextEdit::default(),
            server_port: TextEdit::new("25565"),
            world_ram: TextEdit::new(config.default_ram_mb.to_string()),
            motd: TextEdit::default(),
            device_name: TextEdit::new(config.device_name.clone()),
            force_hours: TextEdit::new(config.force_takeover_hours.to_string()),
            theme: config.theme,
            takeover_hours: config.force_takeover_hours,
            confirm_force: false,
            confirm_remove: None,
            load_generation: 0,
            demo: false,
        }
    }

    pub fn clear_error(&mut self) {
        self.error = None;
        self.notice = None;
    }

    pub fn set_error(&mut self, error: impl Into<UiError>) {
        self.error = Some(error.into());
    }

    pub fn set_notice(&mut self, notice: impl Into<String>) {
        self.notice = Some(notice.into());
        self.error = None;
    }

    pub fn is_hosting(&self) -> bool {
        self.world
            .as_ref()
            .map(|w| w.server.phase == syncraft_core::models::ServerPhase::Running)
            .unwrap_or(false)
    }

    pub fn lock_is_mine(&self, lock: &LockFile) -> bool {
        let login_match = self
            .user
            .as_ref()
            .map(|user| lock.holder.eq_ignore_ascii_case(&user.login))
            .unwrap_or(false);
        let device_match = self
            .health
            .as_ref()
            .map(|health| lock.device.eq_ignore_ascii_case(&health.device_name))
            .unwrap_or(false);
        login_match && device_match
    }

    pub fn is_host(&self) -> bool {
        self.lock
            .as_ref()
            .map(|lock| self.lock_is_mine(lock))
            .unwrap_or(false)
    }

    pub fn stale_after_hours(&self) -> u32 {
        self.takeover_hours
    }

    pub fn lock_is_stale(&self) -> bool {
        self.lock
            .as_ref()
            .map(|lock| lock.is_stale(self.stale_after_hours()))
            .unwrap_or(false)
    }

    pub fn refresh_worlds(&mut self) {
        let core = self.core.clone();
        spawn_result(
            self,
            async move { Ok::<_, Error>(core.list_worlds().await) },
            |s, result, _| {
                if let Ok(worlds) = result {
                    s.worlds = worlds;
                }
            },
        );
    }

    pub fn open_world(&mut self, id: String) {
        self.screen = Screen::World;
        self.selected = Some(id.clone());
        self.tab = WorldTab::Play;
        self.world = None;
        self.needs_eula = false;
        self.lock = None;
        self.bridge_address = None;
        self.error = None;
        self.notice = None;
        self.confirm_delete = false;
        self.confirm_force = false;
        self.confirm_remove = None;
        self.console_input = TextEdit::default();
        self.invite_github = TextEdit::default();
        self.invite_minecraft = TextEdit::default();
        self.load_world(id);
    }

    pub fn load_world(&mut self, id: String) {
        self.load_generation = self.load_generation.wrapping_add(1);
        let generation = self.load_generation;
        let core = self.core.clone();
        let load_id = id.clone();
        spawn_result(
            self,
            async move {
                let state = core.world_state(&load_id).await?;
                let needs_eula = core.needs_eula(&load_id).await;
                let history = core.console_history(&load_id).await;
                let prefs = core.config().await.prefs(&load_id);
                let bridge_address = core.bridge_status(&load_id).await;
                let bridge_error = core.bridge_error(&load_id).await;
                Ok(LoadedWorld {
                    state,
                    needs_eula,
                    history,
                    prefs,
                    bridge_address,
                    bridge_error,
                })
            },
            move |s, result, _| {
                if s.load_generation != generation {
                    return;
                }
                match result {
                    Ok(loaded) => {
                        s.apply_loaded(loaded);
                        s.selected = Some(id.clone());
                    }
                    Err(err) => s.set_error(err),
                }
            },
        );
    }

    fn apply_loaded(&mut self, loaded: LoadedWorld) {
        self.lock = loaded.state.lock.clone();
        self.needs_eula = loaded.needs_eula;
        self.bridge_address = loaded.bridge_address;
        self.bridge_error = loaded.bridge_error;
        self.server_port = TextEdit::new(loaded.prefs.server_port.to_string());
        self.world_ram = TextEdit::new(loaded.prefs.ram_mb.to_string());
        self.motd = TextEdit::new(loaded.prefs.motd.unwrap_or_default());
        if let Some(id) = self.selected.clone()
            && !loaded.history.is_empty()
        {
            self.console_by_world.insert(id, loaded.history);
        }
        self.my_minecraft.text = loaded
            .state
            .config
            .member(self.user.as_ref().map(|u| u.login.as_str()).unwrap_or(""))
            .map(|m| m.minecraft.clone())
            .unwrap_or_default();
        self.world = Some(loaded.state);
    }

    pub fn start_login(&mut self) {
        if !self.core_configured() {
            self.set_error(Error::github_not_configured());
            return;
        }
        self.login.starting = true;
        self.error = None;
        let core = self.core.clone();
        spawn_result(self, async move { core.login().await }, |s, result, tx| {
            s.login.starting = false;
            match result {
                Ok(code) => {
                    let url = code.verification_uri.clone();
                    tx.copy(&code.user_code);
                    s.login.device_code = Some(code);
                    s.login.waiting = true;
                    if let Err(err) = open::that(&url) {
                        s.set_error(
                            Error::storage(format!("Could not open your browser: {err}"))
                                .with_action(
                                    "Use the Open GitHub button below and enter the code shown.",
                                ),
                        );
                    } else {
                        s.set_notice(
                            "GitHub was opened in your browser. The sign-in code was copied to your clipboard.",
                        );
                    }
                }
                Err(err) => s.set_error(err),
            }
        });
    }

    fn core_configured(&self) -> bool {
        self.health
            .as_ref()
            .map(|h| h.github_configured)
            .unwrap_or(true)
    }

    pub fn open_browser(&mut self, url: String) {
        if let Err(err) = open::that(&url) {
            self.set_error(
                Error::storage(format!("Could not open your browser: {err}"))
                    .with_action("Open the address manually."),
            );
        }
    }

    pub fn load_versions(&mut self, snapshots: bool) {
        if self.versions_loading {
            return;
        }
        self.versions_include_snapshots = snapshots;
        self.versions_loading = true;
        let core = self.core.clone();
        let persist_core = core.clone();
        self.rt.spawn(async move {
            let _ = persist_core.set_snapshots(snapshots).await;
        });
        spawn_result(
            self,
            async move { core.versions(snapshots).await },
            move |s, result, _| {
                s.versions_loading = false;
                match result {
                    Ok(versions) => {
                        s.versions = versions;
                        if s.selected_version.is_none() {
                            s.selected_version = s
                                .versions
                                .iter()
                                .find(|v| !v.is_snapshot())
                                .map(|v| v.id.clone())
                                .or_else(|| s.versions.first().map(|v| v.id.clone()));
                        }
                    }
                    Err(err) => s.set_error(err),
                }
            },
        );
    }

    pub fn create_world(&mut self) {
        let name = self.new_name.text.trim().to_string();
        if name.is_empty() {
            self.set_error(Error::invalid("Give the world a name."));
            return;
        }
        let Some(version) = self.selected_version.clone() else {
            self.set_error(Error::invalid("Pick a Minecraft version."));
            return;
        };
        let ram: u32 = match self.new_ram.text.trim().parse() {
            Ok(value) if value >= 512 => value,
            _ => {
                self.set_error(Error::invalid("RAM must be a number of at least 512 MB."));
                return;
            }
        };
        self.clear_error();
        self.progress.clear();
        let core = self.core.clone();
        let save_name = name.clone();
        spawn_result(
            self,
            async move { core.create_world(&save_name, &version, ram).await },
            move |s, result, _| match result {
                Ok(record) => {
                    s.set_notice(
                        "World created. Add your Minecraft name in Members before hosting.",
                    );
                    s.versions.clear();
                    s.new_name = TextEdit::default();
                    s.selected = Some(record.repo_name.clone());
                    s.refresh_worlds();
                    s.load_world(record.repo_name);
                    s.screen = Screen::World;
                    s.tab = WorldTab::Members;
                }
                Err(err) => s.set_error(err),
            },
        );
    }

    pub fn start_hosting(&mut self, force: bool) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        self.clear_error();
        self.progress.clear();
        self.confirm_force = false;
        let core = self.core.clone();
        let run_id = id.clone();
        let fut = async move {
            if force {
                core.force_takeover(&run_id).await
            } else {
                core.start_hosting(&run_id).await
            }
        };
        spawn_result(self, fut, move |s, result, _| match result {
            Ok(state) => {
                s.lock = state.lock.clone();
                s.world = Some(state);
                s.needs_eula = false;
                s.set_notice(if force {
                    "Took over hosting."
                } else {
                    "Hosting started. Friends can join from their Play tab."
                });
                s.refresh_worlds();
            }
            Err(err) => {
                if err.action.as_deref() == Some(syncraft_core::server::eula::EULA_URL)
                    || err.message.to_ascii_lowercase().contains("eula")
                {
                    s.needs_eula = true;
                }
                s.set_error(err);
            }
        });
    }

    pub fn stop_hosting(&mut self) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        self.clear_error();
        let core = self.core.clone();
        spawn_result(
            self,
            async move { core.stop_hosting(&id).await },
            |s, result, _| match result {
                Ok(state) => {
                    s.lock = state.lock.clone();
                    s.world = Some(state);
                    s.set_notice("World saved, pushed, and the host lock released.");
                    s.refresh_worlds();
                }
                Err(err) => s.set_error(err),
            },
        );
    }

    pub fn accept_eula(&mut self) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        let core = self.core.clone();
        spawn_result(
            self,
            async move { core.accept_eula(&id).await },
            |s, result, _| match result {
                Ok(()) => {
                    s.needs_eula = false;
                    s.set_notice("EULA accepted for this world. You can start hosting now.");
                }
                Err(err) => s.set_error(err),
            },
        );
    }

    pub fn join_world(&mut self) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        self.clear_error();
        let core = self.core.clone();
        let watch_id = id.clone();
        spawn_result(
            self,
            async move { core.start_bridge(&id, None).await },
            move |s, result, _| match result {
                Ok(port) => {
                    let address = format!("localhost:{port}");
                    s.bridge_address = Some(address.clone());
                    s.bridge_error = None;
                    s.set_notice(format!("Bridge ready. Add {address} in Minecraft."));
                    watch_bridge(s, watch_id);
                }
                Err(err) => s.set_error(err),
            },
        );
    }

    pub fn stop_bridge(&mut self) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        let core = self.core.clone();
        spawn_result(
            self,
            async move { core.stop_bridge(&id).await },
            |s, result, _| match result {
                Ok(()) => {
                    s.bridge_address = None;
                    s.set_notice("Local bridge stopped.");
                }
                Err(err) => s.set_error(err),
            },
        );
    }

    pub fn send_console(&mut self) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        let line = self.console_input.text.trim().to_string();
        if line.is_empty() {
            return;
        }
        self.console_input = TextEdit::default();
        self.console_by_world
            .entry(id.clone())
            .or_default()
            .push(format!("> {line}"));
        let core = self.core.clone();
        spawn_result(
            self,
            async move { core.console_send(&id, &line).await },
            |s, result, _| {
                if let Err(err) = result {
                    s.set_error(err);
                }
            },
        );
    }

    pub fn invite_member(&mut self) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        let github = self.invite_github.text.trim().to_string();
        let minecraft = self.invite_minecraft.text.trim().to_string();
        if github.is_empty() {
            self.set_error(Error::invalid("Enter your friend's GitHub username."));
            return;
        }
        let _ = &minecraft;
        let core = self.core.clone();
        spawn_result(
            self,
            async move { core.invite(&id, &github, &minecraft).await },
            |s, result, _| match result {
                Ok(result) => {
                    s.invite_github = TextEdit::default();
                    s.invite_minecraft = TextEdit::default();
                    s.set_notice(format!("{}: {}", result.github, result.collaborator_status));
                    if let Some(id) = s.selected.clone() {
                        s.load_world(id);
                    }
                    s.refresh_worlds();
                }
                Err(err) => s.set_error(err),
            },
        );
    }

    pub fn remove_member(&mut self, github: String) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        let core = self.core.clone();
        spawn_result(
            self,
            async move { core.remove_member(&id, &github).await },
            |s, result, _| match result {
                Ok(()) => {
                    s.set_notice("Member removed.");
                    if let Some(id) = s.selected.clone() {
                        s.load_world(id);
                    }
                }
                Err(err) => s.set_error(err),
            },
        );
    }

    pub fn save_my_name(&mut self) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        let name = self.my_minecraft.text.trim().to_string();
        let core = self.core.clone();
        spawn_result(
            self,
            async move { core.set_my_minecraft_name(&id, &name).await },
            |s, result, _| match result {
                Ok(_) => {
                    s.set_notice(
                        "Minecraft name saved. The whitelist will include you on the next start.",
                    );
                    if let Some(id) = s.selected.clone() {
                        s.load_world(id);
                    }
                }
                Err(err) => s.set_error(err),
            },
        );
    }

    pub fn save_world_settings(&mut self) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        let port: u16 = match self.server_port.text.trim().parse() {
            Ok(value) if value > 0 => value,
            _ => {
                self.set_error(Error::invalid(
                    "Server port must be a number from 1 to 65535.",
                ));
                return;
            }
        };
        let ram: u32 = match self.world_ram.text.trim().parse() {
            Ok(value) if value >= 512 => value,
            _ => {
                self.set_error(Error::invalid("RAM must be a number of at least 512 MB."));
                return;
            }
        };
        let motd = self.motd.text.trim().to_string();
        let core = self.core.clone();
        let save_id = id.clone();
        let existing = self.rt.block_on(core.config()).prefs(&id);
        let new_prefs = WorldPrefs {
            ram_mb: ram,
            server_port: port,
            bridge_port: existing.bridge_port,
            motd: if motd.is_empty() { None } else { Some(motd) },
        };
        spawn_result(
            self,
            async move { core.set_prefs(&save_id, new_prefs).await },
            |s, result, _| match result {
                Ok(()) => s.set_notice(
                    "World settings saved. They apply the next time you start hosting.",
                ),
                Err(err) => s.set_error(err),
            },
        );
    }

    pub fn apply_theme(&self, tx: &mut Tx) {
        tx.set_color_scheme(match self.theme {
            ThemeMode::System => rune::ColorScheme::System,
            ThemeMode::Light => rune::ColorScheme::Light,
            ThemeMode::Dark => rune::ColorScheme::Dark,
        });
    }

    pub fn set_theme(&mut self, theme: ThemeMode, tx: &mut Tx) {
        self.theme = theme;
        self.apply_theme(tx);
        let core = self.core.clone();
        let handle = self.handle.clone();
        self.rt.spawn(async move {
            let mut config = core.config().await;
            config.theme = theme;
            if let Err(err) = core.save_config(config).await {
                handle.update(move |s, _| s.set_error(err));
            }
        });
    }

    pub fn save_global_settings(&mut self) {
        let device = self.device_name.text.trim().to_string();
        if device.is_empty() {
            self.set_error(Error::invalid("Device name cannot be empty."));
            return;
        }
        let hours: u32 = self.force_hours.text.trim().parse().unwrap_or(12);
        let core = self.core.clone();
        let mut config: DeviceConfig = self.rt.block_on(core.config());
        config.device_name = device.clone();
        config.force_takeover_hours = hours;
        spawn_result(
            self,
            async move { core.save_config(config).await },
            move |s, result, _| match result {
                Ok(()) => {
                    s.takeover_hours = hours;
                    if let Some(health) = &mut s.health {
                        health.device_name = device.clone();
                    }
                    s.set_notice("Device settings saved.");
                }
                Err(err) => s.set_error(err),
            },
        );
    }

    pub fn delete_local_copy(&mut self) {
        if !self.confirm_delete {
            self.confirm_delete = true;
            self.set_notice(
                "Press Delete local copy again to confirm. The GitHub world is not touched.",
            );
            return;
        }
        let Some(id) = self.selected.clone() else {
            return;
        };
        let core = self.core.clone();
        spawn_result(
            self,
            async move { core.delete_local_copy(&id).await },
            |s, result, _| match result {
                Ok(()) => {
                    s.confirm_delete = false;
                    s.screen = Screen::Home;
                    s.set_notice("Local copy deleted. The GitHub world is unchanged.");
                    s.refresh_worlds();
                }
                Err(err) => s.set_error(err),
            },
        );
    }

    pub fn bootstrap_remote(&mut self) {
        if self.user.is_some() {
            self.refresh_invitations();
            self.refresh_worlds();
        }
    }

    pub fn refresh_invitations(&mut self) {
        let core = self.core.clone();
        spawn_result(
            self,
            async move { core.refresh_invites().await },
            |s, result, _| match result {
                Ok(invites) => s.invitations = invites,
                Err(err) => s.set_error(err),
            },
        );
    }

    pub fn accept_invite(&mut self, invite: PendingInvite) {
        let name = self.invite_name.text.trim().to_string();
        if name.is_empty() {
            self.set_error(Error::invalid(
                "Enter your Minecraft username before accepting.",
            ));
            return;
        }
        let core = self.core.clone();
        let inv = invite.clone();
        spawn_result(
            self,
            async move { core.accept_invite(&inv, &name).await },
            move |s, result, _| match result {
                Ok(AcceptInviteResult {
                    world: Some(record),
                    ..
                }) => {
                    s.set_notice("Invitation accepted. You can now join when a friend hosts.");
                    s.refresh_worlds();
                    s.open_world(record.repo_name);
                    s.screen = Screen::Home;
                }
                Ok(AcceptInviteResult {
                    needs_browser: true,
                    browser_url,
                    message,
                    ..
                }) => {
                    s.browser_url = browser_url;
                    s.browser_invite = Some(invite.clone());
                    s.set_notice(message);
                }
                Ok(AcceptInviteResult { message, .. }) => s.set_notice(message),
                Err(err) => s.set_error(err),
            },
        );
    }

    pub fn import_invited(&mut self) {
        let Some(invite) = self.browser_invite.clone() else {
            self.set_error(Error::invalid("There is no pending browser acceptance."));
            return;
        };
        let name = self.invite_name.text.trim().to_string();
        if name.is_empty() {
            self.set_error(Error::invalid("Enter your Minecraft username first."));
            return;
        }
        let core = self.core.clone();
        let full_name = invite.repo_full_name.clone();
        spawn_result(
            self,
            async move { core.import_repo(&full_name, &name).await },
            |s, result, _| match result {
                Ok(record) => {
                    s.browser_invite = None;
                    s.browser_url = None;
                    s.refresh_worlds();
                    s.open_world(record.repo_name);
                    s.screen = Screen::Home;
                    s.set_notice("World added.");
                }
                Err(err) => s.set_error(err),
            },
        );
    }

    pub fn decline_invite(&mut self, id: u64) {
        let core = self.core.clone();
        spawn_result(
            self,
            async move { core.decline_invite(id).await },
            |s, result, _| match result {
                Ok(()) => {
                    s.set_notice("Invitation declined.");
                    s.refresh_invitations();
                }
                Err(err) => s.set_error(err),
            },
        );
    }

    pub fn logout(&mut self) {
        let core = self.core.clone();
        spawn_result(
            self,
            async move { core.logout().await },
            |s, result, _| match result {
                Ok(()) => {
                    s.user = None;
                    s.screen = Screen::Login;
                    s.invitations.clear();
                    s.worlds.clear();
                    s.set_notice("Signed out.");
                }
                Err(err) => s.set_error(err),
            },
        );
    }

    pub fn refresh_health_and_jres(&mut self) {
        let core = self.core.clone();
        spawn_result(
            self,
            async move { Ok::<_, Error>((core.health().await, core.installed_jres().await)) },
            |s, result, _| {
                if let Ok((health, jres)) = result {
                    s.health = Some(health);
                    s.jres = jres;
                    s.health_loaded = true;
                }
            },
        );
    }

    pub fn apply_event(&mut self, event: CoreEvent) {
        match event {
            CoreEvent::Progress {
                world, task, pct, ..
            } => {
                if let Some(world) = world
                    && self.selected.as_deref() != Some(&world)
                    && self.screen == Screen::World
                {
                    return;
                }
                if let Some(item) = self.progress.iter_mut().find(|p| p.task == task) {
                    item.pct = pct;
                } else {
                    self.progress.push(ProgressItem { task, pct });
                }
                if self.progress.len() > 6 {
                    self.progress
                        .retain(|p| p.pct.map(|v| v < 1.0).unwrap_or(true));
                    let excess = self.progress.len().saturating_sub(6);
                    self.progress.drain(0..excess);
                }
            }
            CoreEvent::ConsoleLine { world, line } => {
                let entry = self.console_by_world.entry(world).or_default();
                entry.push(line);
                if entry.len() > 2000 {
                    let excess = entry.len() - 2000;
                    entry.drain(0..excess);
                }
            }
            CoreEvent::ServerState { world, status } => {
                if let Some(card) = self.worlds.iter_mut().find(|w| w.record.repo_name == world) {
                    card.server = status.clone();
                }
                if self.selected.as_deref() == Some(&world)
                    && let Some(state) = &mut self.world
                {
                    state.server = status.clone();
                }
            }
            CoreEvent::LockChanged { world, lock } => {
                if let Some(card) = self.worlds.iter_mut().find(|w| w.record.repo_name == world) {
                    card.lock = lock.clone();
                }
                if self.selected.as_deref() == Some(&world) {
                    self.lock = lock.clone();
                    if let Some(state) = &mut self.world {
                        state.lock = lock;
                    }
                }
            }
            CoreEvent::WorldsChanged => {}
            CoreEvent::InvitationsChanged { invitations } => {
                self.invitations = invitations;
            }
            CoreEvent::LoggedIn { login } => {
                self.user = Some(login);
                self.screen = Screen::Home;
                self.login.waiting = false;
                self.login.device_code = None;
                self.set_notice("Signed in to GitHub.");
            }
            CoreEvent::LoggedOut => {
                self.user = None;
                self.screen = Screen::Login;
            }
            CoreEvent::BridgeState {
                world,
                address,
                detail,
            } => {
                if self.selected.as_deref() == Some(&world) {
                    self.bridge_address = address.clone();
                    if let Some(detail) = detail {
                        self.set_notice(detail);
                    }
                }
            }
            CoreEvent::Error { error, world: None } => {
                if self.screen == Screen::Login {
                    self.login.device_code = None;
                    self.login.waiting = false;
                    self.login.starting = false;
                }
                self.set_error(error);
            }
            CoreEvent::Error { error, .. } => self.set_error(error),
            CoreEvent::Warning { world, message } => {
                if world.is_none() || world.as_deref() == self.selected.as_deref() {
                    self.set_notice(message);
                }
            }
        }
    }
}

pub fn spawn_result<T, F, D>(state: &mut State, future: F, done: D)
where
    T: Send + 'static,
    F: Future<Output = std::result::Result<T, Error>> + Send + 'static,
    D: FnOnce(&mut State, std::result::Result<T, Error>, &mut Tx) + Send + 'static,
{
    let handle = state.handle.clone();
    let rt = state.rt.clone();
    state.in_flight += 1;
    rt.spawn(async move {
        let result = future.await;
        handle.update(move |s, tx| {
            s.in_flight = s.in_flight.saturating_sub(1);
            done(s, result, tx);
        });
    });
}

pub fn start_event_listener(rt: &Arc<Runtime>, core: Core, handle: AppHandle<State>) {
    let mut events = core.events();
    let listener_core = core.clone();
    rt.spawn(async move {
        loop {
            let event = match events.recv().await {
                Ok(event) => event,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => break,
            };
            match event {
                CoreEvent::WorldsChanged => {
                    let worlds = listener_core.list_worlds().await;
                    let handle = handle.clone();
                    handle.update(move |s, _| {
                        s.worlds = worlds;
                    });
                }
                CoreEvent::LoggedIn { login } => {
                    let worlds = listener_core.list_worlds().await;
                    let handle = handle.clone();
                    handle.update(move |s, _| {
                        s.user = Some(login.clone());
                        s.screen = Screen::Home;
                        s.login.waiting = false;
                        s.login.device_code = None;
                        s.worlds = worlds;
                        s.set_notice("Signed in to GitHub.");
                    });
                    let _ = listener_core.refresh_invites().await;
                }
                other => {
                    handle.update(move |s, _| s.apply_event(other));
                }
            }
        }
    });
}

pub fn start_poll_loop(rt: &Arc<Runtime>, core: Core, handle: AppHandle<State>) {
    rt.spawn(async move {
        let mut ticks = 0u32;
        loop {
            tokio::time::sleep(Duration::from_secs(15)).await;
            ticks = ticks.wrapping_add(1);
            if ticks.is_multiple_of(4) {
                let _ = core.refresh_invites().await;
            }
            let worlds = core.refresh_all_remote_states().await;
            let handle = handle.clone();
            handle.update(move |s, _| {
                if !s.demo {
                    if let Some(selected) = &s.selected
                        && let Some(card) = worlds.iter().find(|w| &w.record.repo_name == selected)
                    {
                        s.lock = card.lock.clone();
                        if let Some(world) = &mut s.world {
                            world.lock = card.lock.clone();
                        }
                    }
                    s.worlds = worlds;
                }
            });
        }
    });
}

fn watch_bridge(state: &mut State, world: String) {
    let core = state.core.clone();
    let handle = state.handle.clone();
    state.rt.spawn(async move {
        for _ in 0..6 {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let err = core.bridge_error(&world).await;
            let handle = handle.clone();
            let watch_id = world.clone();
            handle.update(move |s, _| {
                if s.selected.as_deref() == Some(watch_id.as_str()) {
                    s.bridge_error = err;
                }
            });
        }
    });
}

pub fn on_quit(s: &mut State, _: &mut Tx) {
    if s.demo {
        return;
    }
    let core = s.core.clone();
    s.rt.block_on(async move {
        let _ = tokio::time::timeout(Duration::from_secs(90), core.shutdown()).await;
    });
}
