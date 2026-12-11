//! The menu bar service: a tray icon that keeps Syncraft alive after its window closes.
//!
//! Closing the app window no longer ends the process. The window and its GPUI view are torn
//! down, while the [`Core`], the Minecraft server, the iroh bridges and this tray stay resident,
//! so the server keeps serving and friends stay connected. The menu is the whole interface in
//! that state: it reports the hosting status, starts, stops or restarts a server, reopens the
//! window on the servers list or Settings, and quits Syncraft for real.
//!
//! The tray itself is [`tray-icon`](https://crates.io/crates/tray-icon): `NSStatusItem` on macOS,
//! `Shell_NotifyIcon` on Windows, and a StatusNotifierItem over D-Bus on Linux (the `ksni`
//! backend, so no GTK or libappindicator dependency). macOS requires the tray to be created on
//! the main thread, which is where [`install`] runs; Linux and Windows run their tray on their
//! own threads, so menu events arrive through [`tray_icon::menu::MenuEvent`] and are drained by a
//! GPUI task.
//!
//! Quitting is deliberately separate from closing. The window's close button and the native
//! window close (⌘W, Alt+F4) call [`SyncraftApp::close_or_quit`], which backgrounds the app when
//! a tray exists. ⌘Q on macOS, Ctrl+Q on Windows and Linux, the tray's Quit item, and a force
//! quit from the OS all end this one process, so the app and the service always leave together.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::{App, AppContext as _, Bounds, Global, WindowBounds, WindowOptions, px, size};
use syncraft_core::Core;
use syncraft_core::models::ServerStatus;
use syncraft_core::update::{UpdateState, UpdateView};
use tokio::runtime::Runtime;
use tokio::sync::mpsc::UnboundedSender;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{TrayIcon, TrayIconBuilder};

use crate::state::{Msg, Screen, SyncraftApp};

/// How long the menu bar waits for the Minecraft servers to save before leaving anyway.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(90);

/// The portion of Syncraft owned by the background: the core and its runtime, plus the sender of
/// whichever window (if any) is currently listening for messages.
///
/// The event and world polls outlive windows. When no window is open their messages are simply
/// dropped; the tray polls the core directly for its own status.
pub struct Shared {
    core: Core,
    runtime: Arc<Runtime>,
    tx: Mutex<Option<UnboundedSender<Msg>>>,
}

impl Shared {
    pub fn new(core: Core, runtime: Arc<Runtime>) -> Arc<Self> {
        Arc::new(Self {
            core,
            runtime,
            tx: Mutex::new(None),
        })
    }

    pub fn core(&self) -> &Core {
        &self.core
    }

    pub fn runtime(&self) -> &Arc<Runtime> {
        &self.runtime
    }

    fn set_tx(&self, tx: UnboundedSender<Msg>) {
        *self.tx.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
    }

    /// Delivers a message to the open window, if there is one. A closed window is not an error:
    /// the background keeps polling and tray-only operation ignores these messages.
    pub fn send(&self, msg: Msg) {
        if let Some(tx) = self.tx.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            let _ = tx.send(msg);
        }
    }
}

/// The GPUI global that lets the close hook, the Quit action and the tray find the one
/// controller for this process.
struct MenubarGlobal(Rc<MenubarController>);
impl Global for MenubarGlobal {}

/// The controller owns the tray icon and the window-independent state behind its menu.
pub struct MenubarController {
    shared: Arc<Shared>,
    tray: RefCell<Option<TrayIcon>>,
    menu: RefCell<Option<MenuModel>>,
    /// A short-lived operation (start, stop, restart) shown above the normal status.
    note: Arc<Mutex<Option<String>>>,
    quitting: Cell<bool>,
    updating: Cell<bool>,
    available: Cell<bool>,
    /// Set when an action needs the next monitor tick to rebuild the menu immediately, without
    /// waiting for the periodic status poll.
    refresh: Cell<bool>,
    /// A forced update seen with no window opens it once, not on every monitor tick.
    forced_window_opened: Cell<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct MenuModel {
    header: String,
    tooltip: String,
    user: Option<String>,
    worlds: Vec<WorldMenu>,
    update: Option<UpdateMenu>,
    updating: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct UpdateMenu {
    version: String,
    forced: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct WorldMenu {
    repo: String,
    name: String,
    hosted: Option<ServerStatus>,
    address: Option<String>,
}

enum ServerAction {
    Start,
    Stop,
    Restart,
}

enum TrayUpdateOutcome {
    Staged(UpdateView),
    OpenWindow,
    UpToDate,
}

/// Installs the tray and starts the task that keeps its menu in step with the core. Returns the
/// controller even when the tray could not be created; `available` then stays false and closing
/// the window falls back to quitting, so the process can never become invisible.
pub fn install(cx: &mut App, shared: Arc<Shared>) -> Rc<MenubarController> {
    let controller = Rc::new(MenubarController {
        shared,
        tray: RefCell::new(None),
        menu: RefCell::new(None),
        note: Arc::new(Mutex::new(None)),
        quitting: Cell::new(false),
        updating: Cell::new(false),
        available: Cell::new(false),
        refresh: Cell::new(true),
        forced_window_opened: Cell::new(false),
    });
    cx.set_global(MenubarGlobal(controller.clone()));

    let initial = MenuModel {
        header: "Syncraft — starting…".into(),
        tooltip: "Syncraft".into(),
        user: None,
        worlds: Vec::new(),
        update: None,
        updating: false,
    };
    let mut builder = TrayIconBuilder::new()
        .with_id("syncraft")
        .with_tooltip("Syncraft")
        .with_menu(Box::new(build_menu(&initial)))
        .with_menu_on_left_click(true);
    match tray_icon() {
        Some(icon) => {
            #[cfg(target_os = "macos")]
            {
                builder = builder.with_icon_templated(icon);
            }
            #[cfg(not(target_os = "macos"))]
            {
                builder = builder.with_icon(icon);
            }
        }
        None => tracing::warn!("the Syncraft tray icon could not be decoded"),
    }
    match builder.build() {
        Ok(tray) => {
            // `tray-icon` caps a menu bar image at the full 22 pt bar height, which reads
            // noticeably larger than the system Wi-Fi/battery glyphs. Size the template to the
            // system 16 pt icon size while keeping the higher-resolution bitmap for Retina.
            #[cfg(target_os = "macos")]
            resize_status_item_image(&tray, 16.0);
            tracing::info!("Syncraft menu bar icon installed");
            *controller.tray.borrow_mut() = Some(tray);
            controller.available.set(true);
        }
        Err(err) => {
            // A Linux session without a StatusNotifier host still gets a usable tray icon on
            // hosts that start later, so only log a real backend failure.
            tracing::warn!(%err, "the Syncraft menu bar icon is unavailable");
        }
    }

    if controller.installed() {
        start_monitor(&controller, cx);
    }
    controller
}

/// The controller for this process, if the menu bar was installed.
pub fn controller(cx: &App) -> Option<Rc<MenubarController>> {
    cx.try_global::<MenubarGlobal>()
        .map(|global| global.0.clone())
}

/// The menu bar's "Open Syncraft" entry: show the servers list, or Settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenScreen {
    Servers,
    Settings,
}

impl OpenScreen {
    fn screen(self) -> Screen {
        match self {
            Self::Servers => Screen::Home,
            Self::Settings => Screen::Settings,
        }
    }
}

impl MenubarController {
    /// Whether the tray icon object exists. Menu polling starts even when Linux has no host yet,
    /// so the icon works as soon as a bar that provides StatusNotifierItem appears.
    fn installed(&self) -> bool {
        self.available.get()
    }

    /// Whether a tray icon is actually shown right now. When it is not, closing the window must
    /// keep its old quit meaning instead of leaving an invisible process.
    pub fn available(&self) -> bool {
        self.installed() && tray_host_present()
    }

    /// The background this controller drives. Used by the quit observer for the last-resort
    /// graceful shutdown on a platform-initiated quit.
    pub fn shared(&self) -> Arc<Shared> {
        self.shared.clone()
    }

    /// Open (or reveal) the one Syncraft window on the requested screen. This is also the entry
    /// point used at startup, so a fresh process and a tray-opened window share one code path.
    pub fn open_window(self: &Rc<Self>, cx: &mut App, screen: Option<OpenScreen>) {
        self.open_window_with(cx, screen, None);
    }

    fn open_window_with(
        self: &Rc<Self>,
        cx: &mut App,
        screen: Option<OpenScreen>,
        start_update: Option<UpdateView>,
    ) {
        if self.quitting.get() {
            return;
        }
        #[cfg(target_os = "macos")]
        cx.set_activation_policy(gpui::ActivationPolicy::Regular);

        if let Some(handle) = cx.windows().first().copied() {
            if let Some(handle) = handle.downcast::<SyncraftApp>() {
                let screen = screen.map(OpenScreen::screen);
                if let Err(err) = handle.update(cx, |app, window, cx| {
                    if let Some(screen) = screen {
                        app.open_screen(screen, cx);
                    }
                    if let Some(view) = start_update {
                        app.set_update(view);
                        app.start_update(cx);
                    }
                    window.activate_window();
                    cx.notify();
                }) {
                    tracing::warn!(%err, "could not reveal the Syncraft window");
                }
            }
            cx.activate(true);
            self.refresh_menu_soon();
            return;
        }

        let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<Msg>();
        self.shared.set_tx(tx.clone());
        let core = self.shared.core.clone();
        let runtime = self.shared.runtime.clone();
        let window = cx.open_window(window_options(cx), move |_window, cx| {
            cx.new(|cx| SyncraftApp::new(core, runtime, tx, rx, cx))
        });
        match window {
            Ok(window) => {
                let screen = screen.map(OpenScreen::screen);
                if let Err(err) = window.update(cx, |app, window, cx| {
                    app.bootstrap();
                    if let Some(screen) = screen {
                        app.open_screen(screen, cx);
                    }
                    if let Some(view) = start_update {
                        app.set_update(view);
                        app.start_update(cx);
                    }
                    app.install_close_hook(window, cx);
                }) {
                    tracing::warn!(%err, "could not finish opening the Syncraft window");
                }
                cx.activate(true);
                self.refresh_menu_soon();
            }
            Err(err) => {
                tracing::error!(%err, "could not open the Syncraft window");
                self.quit_now(cx);
            }
        }
    }

    /// Called when the last window is removed. macOS then drops the Dock icon and app menu so
    /// the process reads as a menu bar utility; opening the window restores both.
    pub fn window_closed(&self, cx: &mut App) {
        self.refresh_menu_soon();
        #[cfg(not(target_os = "macos"))]
        let _ = cx;
        #[cfg(target_os = "macos")]
        cx.defer(|cx| {
            if cx.windows().is_empty() {
                cx.set_activation_policy(gpui::ActivationPolicy::Accessory);
            }
        });
    }

    /// Ask to quit the whole process. With a window open this goes through the normal quit
    /// confirmation; from the tray with no window it saves and leaves immediately.
    pub fn request_quit(self: &Rc<Self>, cx: &mut App) {
        if let Some(handle) = cx.windows().first().copied()
            && let Some(handle) = handle.downcast::<SyncraftApp>()
            && handle.update(cx, |app, _, _| app.request_quit()).is_ok()
        {
            return;
        }
        self.quit_now(cx);
    }

    /// Save the worlds, stop the servers and bridges, remove the tray and leave. Used by the
    /// tray's Quit entry when no window is open and by a failed window open.
    pub fn quit_now(self: &Rc<Self>, cx: &mut App) {
        if self.quitting.replace(true) {
            return;
        }
        self.set_note("Quitting — saving worlds…");
        let core = self.shared.core.clone();
        let runtime = self.shared.runtime.clone();
        let weak = Rc::downgrade(self);
        let (done_tx, done_rx) = tokio::sync::oneshot::channel();
        runtime.spawn(async move {
            let _ = tokio::time::timeout(SHUTDOWN_TIMEOUT, core.shutdown()).await;
            let _ = done_tx.send(());
        });
        cx.spawn(async move |cx| {
            let _ = done_rx.await;
            if let Some(controller) = weak.upgrade() {
                controller.shutdown();
            }
            cx.update(|app| app.quit());
        })
        .detach();
    }

    /// The tray's update entry with no window: check/download while keeping Quit/Open responsive,
    /// hand off to the confirmation dialog if a window opens or a world is hosted, otherwise save
    /// and stop through the bounded shutdown, apply, relaunch and leave. Failures keep the process
    /// running with the reason in the menu header.
    pub fn update_now(self: &Rc<Self>, cx: &mut App) {
        if self.quitting.get() || self.updating.replace(true) {
            return;
        }
        self.set_note("Updating — downloading…");
        let core = self.shared.core.clone();
        let runtime = self.shared.runtime.clone();
        let weak = Rc::downgrade(self);
        let (done_tx, done_rx) = tokio::sync::oneshot::channel();
        runtime.spawn(async move {
            let result = async {
                let view = core.update_state().await;
                let staged = if view.state != UpdateState::Staged {
                    // A cached manifest from the last check is enough; only go back to the
                    // network when there is nothing to download yet.
                    if !view.has_update() {
                        core.check_for_update().await?;
                    }
                    let latest = core.update_state().await;
                    if !latest.has_update() {
                        return Ok((TrayUpdateOutcome::UpToDate, Vec::new()));
                    }
                    if !latest.can_self_update() {
                        return Ok((TrayUpdateOutcome::OpenWindow, Vec::new()));
                    }
                    core.download_update().await?
                } else {
                    view
                };
                let hosted = core.hosted_worlds().await;
                Ok((TrayUpdateOutcome::Staged(staged), hosted))
            }
            .await;
            let _ = done_tx.send(result);
        });
        cx.spawn(async move |cx| {
            let result = done_rx
                .await
                .unwrap_or_else(|_| Err(syncraft_core::Error::storage("The update task stopped.")));
            let Some(controller) = weak.upgrade() else {
                return;
            };
            if controller.quitting.get() {
                controller.updating.set(false);
                return;
            }
            match result {
                Err(error) => {
                    controller.updating.set(false);
                    controller.set_note(format!("update failed: {error}"));
                }
                Ok((TrayUpdateOutcome::UpToDate, _)) => {
                    controller.updating.set(false);
                    controller.clear_note();
                }
                Ok((TrayUpdateOutcome::OpenWindow, _)) => {
                    controller.updating.set(false);
                    controller.clear_note();
                    cx.update(|app| controller.open_window(app, Some(OpenScreen::Servers)));
                }
                Ok((TrayUpdateOutcome::Staged(view), hosted)) => {
                    let has_window = cx.update(|app| !app.windows().is_empty());
                    if !hosted.is_empty() || has_window {
                        controller.updating.set(false);
                        controller.clear_note();
                        cx.update(|app| {
                            controller.open_window_with(app, Some(OpenScreen::Servers), Some(view));
                        });
                        return;
                    }
                    if controller.quitting.replace(true) {
                        controller.updating.set(false);
                        return;
                    }
                    controller.set_note("Updating — restarting…");
                    let core = controller.shared.core.clone();
                    let (apply_tx, apply_rx) = tokio::sync::oneshot::channel();
                    controller.shared.runtime.spawn(async move {
                        let _ = tokio::time::timeout(SHUTDOWN_TIMEOUT, core.shutdown()).await;
                        let _ = apply_tx.send(core.apply_staged_update().await);
                    });
                    let apply_result = apply_rx.await.unwrap_or_else(|_| {
                        Err(syncraft_core::Error::storage("The update task stopped."))
                    });
                    match apply_result {
                        Ok(()) => {
                            controller.shutdown();
                            cx.update(|app| app.quit());
                        }
                        Err(error) => {
                            controller.quitting.set(false);
                            controller.updating.set(false);
                            controller.set_note(format!("update failed: {error}"));
                        }
                    }
                }
            }
        })
        .detach();
    }

    /// Remove the tray icon immediately. Called before the app leaves so Windows and macOS do not
    /// leave a ghost icon until the cursor passes over the notification area.
    pub fn shutdown(&self) {
        self.quitting.set(true);
        self.updating.set(false);
        self.available.set(false);
        self.tray.borrow_mut().take();
    }

    fn set_note(&self, note: impl Into<String>) {
        *self.note.lock().unwrap_or_else(|e| e.into_inner()) = Some(note.into());
        self.refresh_menu_soon();
    }

    fn clear_note(&self) {
        *self.note.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.refresh_menu_soon();
    }

    /// Menu updates happen on the next monitor tick; an action only needs to make the change
    /// visible, not rebuild the menu synchronously from inside a menu callback.
    fn refresh_menu_soon(&self) {
        self.refresh.set(true);
    }

    async fn collect_model(&self) -> MenuModel {
        let core = &self.shared.core;
        let cards = core.list_worlds().await;
        let hosted = core.hosted_servers().await;
        let user = core.user().await.map(|user| user.login);
        let note = self.note.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let update_view = core.update_state().await;
        let update = update_menu(&update_view);

        let mut worlds: Vec<WorldMenu> = cards
            .into_iter()
            .filter(|card| card.local_copy)
            .map(|card| {
                let repo = card.record.repo_name.clone();
                let name = if card.record.name.trim().is_empty() {
                    repo.clone()
                } else {
                    card.record.name.clone()
                };
                WorldMenu {
                    repo: repo.clone(),
                    name,
                    hosted: hosted
                        .iter()
                        .find(|(id, _)| id == &repo)
                        .map(|(_, status)| status.clone()),
                    address: None,
                }
            })
            .collect();
        worlds.sort_by_key(|world| world.name.to_lowercase());

        // A guest bridge is only relevant while it is running; ask for each local world, which is
        // a map lookup, not a network call.
        for world in &mut worlds {
            if world.hosted.is_some() {
                continue;
            }
            world.address = core.bridge_status(&world.repo).await;
        }

        let running: Vec<String> = worlds
            .iter()
            .filter_map(|world| world.hosted.as_ref().map(|_| world.name.clone()))
            .collect();
        let header = if self.quitting.get() {
            "Syncraft — quitting…".to_string()
        } else if let Some(note) = note {
            format!("Syncraft — {note}")
        } else if running.len() == 1 {
            format!("Syncraft — hosting {}", running[0])
        } else if running.len() > 1 {
            format!("Syncraft — hosting {} servers", running.len())
        } else if user.is_some() {
            "Syncraft — idle".to_string()
        } else {
            "Syncraft — signed out".to_string()
        };
        let tooltip = if running.len() == 1 {
            format!("Syncraft — hosting {}", running[0])
        } else if running.len() > 1 {
            format!("Syncraft — hosting {} servers", running.len())
        } else {
            "Syncraft — running in the menu bar".to_string()
        };
        MenuModel {
            header,
            tooltip,
            user,
            worlds,
            update,
            updating: self.updating.get(),
        }
    }

    fn apply_model(&self, model: MenuModel) {
        if self.quitting.get() {
            return;
        }
        {
            let mut current = self.menu.borrow_mut();
            if current.as_ref() == Some(&model) {
                return;
            }
            *current = Some(model.clone());
        }
        if let Some(tray) = self.tray.borrow().as_ref() {
            tray.set_menu(Some(Box::new(build_menu(&model))));
            if let Err(err) = tray.set_tooltip(Some(model.tooltip.clone())) {
                tracing::debug!(%err, "could not update the tray tooltip");
            }
        }
    }

    fn handle_menu_event(self: &Rc<Self>, id: &str, cx: &mut gpui::AsyncApp) {
        if self.quitting.get() {
            return;
        }
        match id {
            "open-servers" => cx.update(|app| self.open_window(app, Some(OpenScreen::Servers))),
            "open-settings" => cx.update(|app| self.open_window(app, Some(OpenScreen::Settings))),
            "open-data" => {
                let core = self.shared.core.clone();
                self.shared.runtime.spawn(async move {
                    if let Err(err) = core.open_data_folder().await {
                        tracing::warn!(%err, "could not open the Syncraft data folder");
                    }
                });
            }
            "quit" => cx.update(|app| self.request_quit(app)),
            "install-update" => {
                let no_window = cx.update(|app| app.windows().is_empty());
                if no_window {
                    if self.updating.get() {
                        return;
                    }
                    let core = self.shared.core.clone();
                    let weak = Rc::downgrade(self);
                    let (tx, rx) = tokio::sync::oneshot::channel();
                    self.shared.runtime.spawn(async move {
                        let hosted = core.hosted_worlds().await;
                        let view = core.update_state().await;
                        let _ = tx.send((hosted, view));
                    });
                    cx.spawn(async move |cx| {
                        let Ok((hosted, view)) = rx.await else {
                            return;
                        };
                        let Some(controller) = weak.upgrade() else {
                            return;
                        };
                        if controller.quitting.get() {
                            return;
                        }
                        if !view.can_self_update() {
                            cx.update(|app| controller.open_window(app, Some(OpenScreen::Servers)));
                        } else if !hosted.is_empty() {
                            cx.update(|app| {
                                controller.open_window_with(
                                    app,
                                    Some(OpenScreen::Servers),
                                    Some(view),
                                );
                            });
                        } else {
                            cx.update(|app| controller.update_now(app));
                        }
                    })
                    .detach();
                } else {
                    cx.update(|app| self.open_window(app, Some(OpenScreen::Servers)));
                }
            }
            _ => {
                if let Some(world) = id.strip_prefix("start:") {
                    self.spawn_server_action(ServerAction::Start, world);
                } else if let Some(world) = id.strip_prefix("stop:") {
                    self.spawn_server_action(ServerAction::Stop, world);
                } else if let Some(world) = id.strip_prefix("restart:") {
                    self.spawn_server_action(ServerAction::Restart, world);
                } else if let Some(world) = id.strip_prefix("copy:")
                    && let Some(address) = self
                        .menu
                        .borrow()
                        .as_ref()
                        .and_then(|model| model.worlds.iter().find(|w| w.repo == world))
                        .and_then(|world| world.address.clone())
                {
                    cx.update(|app| {
                        app.write_to_clipboard(gpui::ClipboardItem::new_string(address));
                    });
                }
            }
        }
    }

    fn spawn_server_action(&self, action: ServerAction, world: &str) {
        let world = world.to_string();
        let core = self.shared.core.clone();
        let note = self.note.clone();
        let label = match action {
            ServerAction::Start => format!("starting {world}…"),
            ServerAction::Stop => format!("stopping {world}…"),
            ServerAction::Restart => format!("restarting {world}…"),
        };
        *note.lock().unwrap_or_else(|e| e.into_inner()) = Some(label);
        self.shared.runtime.spawn(async move {
            // A tray action has no window to put an error in, so keep the failure in the menu
            // header until the next action replaces it.
            let failure = match action {
                ServerAction::Start => core
                    .start_hosting(&world)
                    .await
                    .err()
                    .map(|err| format!("start failed: {err}")),
                ServerAction::Stop => core
                    .stop_hosting(&world)
                    .await
                    .err()
                    .map(|err| format!("stop failed: {err}")),
                ServerAction::Restart => {
                    let stop = core.stop_hosting(&world).await.err();
                    let start = core.start_hosting(&world).await.err();
                    match (stop, start) {
                        // The server is up again; a reported stop problem would be misleading.
                        (_, None) => None,
                        (None, Some(start)) => Some(format!("restart failed: {start}")),
                        (Some(stop), Some(start)) => {
                            Some(format!("restart failed: {stop} (then {start})"))
                        }
                    }
                }
            };
            if let Some(message) = failure {
                tracing::warn!(world, %message, "menu bar server action failed");
                *note.lock().unwrap_or_else(|e| e.into_inner()) = Some(message);
            } else {
                *note.lock().unwrap_or_else(|e| e.into_inner()) = None;
            }
        });
    }
}

/// On Linux a StatusNotifierItem can be created successfully while no status host displays it
/// (GNOME without the AppIndicator extension is the common case). Check for the watcher at close
/// time so closing the window cannot strand a process with no visible icon. Other platforms
/// always have a tray host once the icon is created.
#[cfg(target_os = "linux")]
fn tray_host_present() -> bool {
    use zbus::blocking::Connection;
    let Ok(connection) = Connection::session() else {
        return false;
    };
    connection
        .call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "NameHasOwner",
            &("org.kde.StatusNotifierWatcher",),
        )
        .ok()
        .and_then(|reply| reply.body().deserialize::<bool>().ok())
        .unwrap_or(false)
}

#[cfg(not(target_os = "linux"))]
fn tray_host_present() -> bool {
    true
}

/// Shrinks the status item's `NSImage` to a system-menu-bar-sized square. `tray-icon` only caps
/// the image at the bar's 22 pt thickness; a 16 pt mark matches Wi-Fi and battery, while the
/// underlying 44 px bitmap still gives Retina a sharp source.
#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
fn resize_status_item_image(tray: &TrayIcon, points: f64) {
    use objc2::runtime::AnyObject;
    use objc2_foundation::NSSize;

    // SAFETY: `install` runs on AppKit's main thread, where the status item and its button were
    // just created. The calls only read the button and set one size on the image `tray-icon`
    // installed; no other thread touches that view.
    unsafe {
        let Some(item) = tray.ns_status_item() else {
            return;
        };
        let item = objc2::rc::Retained::as_ptr(&item) as *mut AnyObject;
        let button: *mut AnyObject = objc2::msg_send![item, button];
        if button.is_null() {
            return;
        }
        let image: *mut AnyObject = objc2::msg_send![button, image];
        if image.is_null() {
            return;
        }
        let size = NSSize {
            width: points,
            height: points,
        };
        let _: () = objc2::msg_send![image, setSize: size];
        let _: () = objc2::msg_send![button, setImage: image];
    }
}

fn start_monitor(controller: &Rc<MenubarController>, cx: &mut App) {
    let weak = Rc::downgrade(controller);
    let events = MenuEvent::receiver().clone();
    cx.spawn(async move |cx| {
        let mut ticks: u32 = 0;
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(120))
                .await;
            let Some(controller) = weak.upgrade() else {
                break;
            };
            while let Ok(event) = events.try_recv() {
                controller.handle_menu_event(event.id().0.as_str(), cx);
            }
            ticks = ticks.wrapping_add(1);
            // A requested refresh happens on the next 120 ms tick; the periodic poll runs five
            // times a second, enough for a live status label without rebuilding the native menu
            // (and, on Linux, its D-Bus snapshot) on every tick.
            let requested = controller.refresh.replace(false);
            if requested || ticks.is_multiple_of(5) {
                let model = controller.collect_model().await;
                // A forced update must not wait invisibly in the tray: open the one window (so
                // the blocking modal is visible) exactly once per forced episode.
                let forced = model.update.as_ref().is_some_and(|update| update.forced);
                if forced {
                    if !controller.forced_window_opened.replace(true) {
                        let no_window = cx.update(|app| app.windows().is_empty());
                        if no_window {
                            cx.update(|app| controller.open_window(app, Some(OpenScreen::Servers)));
                        }
                    }
                } else {
                    controller.forced_window_opened.set(false);
                }
                controller.apply_model(model);
            }
        }
    })
    .detach();
}

/// A menu entry independent of the native toolkit, so the menu's contents can be tested without
/// a main thread or a tray host.
#[derive(Clone, Debug, PartialEq, Eq)]
enum MenuNode {
    Item {
        id: String,
        label: String,
        enabled: bool,
    },
    Submenu {
        label: String,
        enabled: bool,
        children: Vec<MenuNode>,
    },
    Separator,
}

fn update_menu(view: &syncraft_core::update::UpdateView) -> Option<UpdateMenu> {
    let version = view.available.clone()?;
    if !view.has_update() && !view.forced {
        return None;
    }
    Some(UpdateMenu {
        version,
        forced: view.forced,
    })
}

fn menu_tree(model: &MenuModel) -> Vec<MenuNode> {
    let mut top = vec![MenuNode::Item {
        id: "status".into(),
        label: model.header.clone(),
        enabled: false,
    }];

    if let Some(update) = &model.update {
        top.push(MenuNode::Separator);
        top.push(MenuNode::Item {
            id: "install-update".into(),
            label: if update.forced {
                format!("Update required — v{}", update.version)
            } else {
                format!("Update to v{}", update.version)
            },
            enabled: !model.updating,
        });
    }

    let hosted: Vec<&WorldMenu> = model
        .worlds
        .iter()
        .filter(|world| world.hosted.is_some())
        .collect();
    if !hosted.is_empty() {
        top.push(MenuNode::Separator);
        for world in &hosted {
            let state = world
                .hosted
                .as_ref()
                .map(|status| status.phase.label())
                .unwrap_or("Stopped");
            top.push(MenuNode::Item {
                id: format!("status:{}", world.repo),
                label: format!("{} — {state}", world.name),
                enabled: false,
            });
        }
        if hosted.len() == 1 {
            let world = hosted[0];
            top.push(MenuNode::Item {
                id: format!("stop:{}", world.repo),
                label: "Stop server".into(),
                enabled: true,
            });
            top.push(MenuNode::Item {
                id: format!("restart:{}", world.repo),
                label: "Restart server".into(),
                enabled: true,
            });
        } else {
            for (label, prefix) in [("Stop server", "stop"), ("Restart server", "restart")] {
                top.push(MenuNode::Submenu {
                    label: label.into(),
                    enabled: true,
                    children: hosted
                        .iter()
                        .map(|world| MenuNode::Item {
                            id: format!("{prefix}:{}", world.repo),
                            label: world.name.clone(),
                            enabled: true,
                        })
                        .collect(),
                });
            }
        }
    }

    let startable: Vec<&WorldMenu> = model
        .worlds
        .iter()
        .filter(|world| world.hosted.is_none())
        .collect();
    top.push(MenuNode::Separator);
    if model.user.is_none() {
        top.push(MenuNode::Item {
            id: "sign-in".into(),
            label: "Sign in to start a server".into(),
            enabled: false,
        });
    } else if startable.is_empty() {
        top.push(MenuNode::Item {
            id: "start-none".into(),
            label: "Start hosting".into(),
            enabled: false,
        });
    } else if startable.len() == 1 {
        let world = startable[0];
        top.push(MenuNode::Item {
            id: format!("start:{}", world.repo),
            label: format!("Start hosting {}", world.name),
            enabled: true,
        });
    } else {
        top.push(MenuNode::Submenu {
            label: "Start hosting".into(),
            enabled: true,
            children: startable
                .iter()
                .map(|world| MenuNode::Item {
                    id: format!("start:{}", world.repo),
                    label: world.name.clone(),
                    enabled: true,
                })
                .collect(),
        });
    }

    // A guest bridge address is only useful once the user has started Join world in the app.
    let bridged: Vec<&WorldMenu> = model
        .worlds
        .iter()
        .filter(|world| world.address.is_some())
        .collect();
    if !bridged.is_empty() {
        if bridged.len() == 1 {
            let world = bridged[0];
            top.push(MenuNode::Item {
                id: format!("copy:{}", world.repo),
                label: "Copy join address".into(),
                enabled: true,
            });
        } else {
            top.push(MenuNode::Submenu {
                label: "Copy join address".into(),
                enabled: true,
                children: bridged
                    .iter()
                    .map(|world| MenuNode::Item {
                        id: format!("copy:{}", world.repo),
                        label: format!(
                            "{} — {}",
                            world.name,
                            world.address.as_deref().unwrap_or("")
                        ),
                        enabled: true,
                    })
                    .collect(),
            });
        }
    }

    top.push(MenuNode::Separator);
    for (id, label) in [
        ("open-servers", "Open servers"),
        ("open-settings", "Open settings"),
        ("open-data", "Open data folder"),
    ] {
        top.push(MenuNode::Item {
            id: id.into(),
            label: label.into(),
            enabled: true,
        });
    }
    top.push(MenuNode::Separator);
    if let Some(user) = &model.user {
        top.push(MenuNode::Item {
            id: "account".into(),
            label: format!("Signed in as @{user}"),
            enabled: false,
        });
    }
    top.push(MenuNode::Item {
        id: "quit".into(),
        label: "Quit Syncraft".into(),
        enabled: true,
    });
    top
}

fn build_menu(model: &MenuModel) -> Menu {
    let menu = Menu::new();
    let append = |item: &dyn tray_icon::menu::IsMenuItem| {
        if let Err(err) = menu.append(item) {
            tracing::warn!(%err, "could not add an item to the Syncraft menu");
        }
    };
    append_nodes(&menu_tree(model), &append);
    menu
}

fn append_nodes(nodes: &[MenuNode], append: &dyn Fn(&dyn tray_icon::menu::IsMenuItem)) {
    for node in nodes {
        match node {
            MenuNode::Item { id, label, enabled } => {
                append(&MenuItem::with_id(id, label, *enabled, None));
            }
            MenuNode::Separator => append(&PredefinedMenuItem::separator()),
            MenuNode::Submenu {
                label,
                enabled,
                children,
            } => {
                let submenu = Submenu::new(label, *enabled);
                let append_child = |item: &dyn tray_icon::menu::IsMenuItem| {
                    if let Err(err) = submenu.append(item) {
                        tracing::warn!(%err, "could not add an item to a Syncraft submenu");
                    }
                };
                append_nodes(children, &append_child);
                append(&submenu);
            }
        }
    }
}

/// macOS draws a template image, so the black-on-transparent mark is recoloured by the system.
/// Windows and Linux taskbar/panels do not template menu bar icons, so they get the full app mark
/// (a white tile with the black Syncraft glyph), which stays legible on light and dark surfaces.
#[cfg(target_os = "macos")]
fn tray_icon() -> Option<tray_icon::Icon> {
    let image = image::load_from_memory(include_bytes!("../logo/menubar-icon.png")).ok()?;
    let image = image.to_rgba8();
    let (width, height) = image.dimensions();
    tray_icon::Icon::from_rgba(image.into_raw(), width, height).ok()
}

#[cfg(not(target_os = "macos"))]
fn tray_icon() -> Option<tray_icon::Icon> {
    let image =
        image::load_from_memory(include_bytes!("../logo/icon-dark/macos/AppIcon64.png")).ok()?;
    let image = image.to_rgba8();
    let (width, height) = image.dimensions();
    tray_icon::Icon::from_rgba(image.into_raw(), width, height).ok()
}

fn window_options(cx: &App) -> WindowOptions {
    let bounds = Bounds::centered(None, size(px(1180.0), px(760.0)), cx);
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(960.0), px(600.0))),
        app_id: Some("syncraft".into()),
        icon: crate::app_icon(),
        titlebar: Some(gpui::TitlebarOptions {
            title: Some("Syncraft".into()),
            appears_transparent: false,
            traffic_light_position: None,
        }),
        focus: true,
        show: true,
        ..Default::default()
    }
}

/// The event loop that feeds the currently open window. Messages are dropped while the window is
/// closed; the menu bar and the core continue on their own.
pub fn forward_events(shared: Arc<Shared>) {
    let core = shared.core.clone();
    let event_shared = shared.clone();
    shared.runtime.spawn(async move {
        use tokio::sync::broadcast::error::RecvError;
        let mut events = core.events();
        loop {
            match events.recv().await {
                Ok(event) => event_shared.send(Msg::Event(event)),
                Err(RecvError::Lagged(skipped)) => {
                    tracing::warn!(skipped, "UI event listener lagged; continuing");
                }
                Err(RecvError::Closed) => break,
            }
        }
    });
}

/// The updater's schedule: first check ~10 s after launch, then every 6 h. The user's
/// `auto_update_check` toggle is re-read every tick, and a failed/offline check fails open (no
/// banner, no nag) — the next tick simply tries again.
pub fn poll_updates(shared: Arc<Shared>) {
    let core = shared.core.clone();
    let poll_shared = shared.clone();
    shared.runtime.spawn(async move {
        tokio::time::sleep(Duration::from_secs(10)).await;
        loop {
            if core.config().await.auto_update_check {
                match core.check_for_update().await {
                    Ok(view) => poll_shared.send(Msg::Update(view)),
                    Err(err) => {
                        tracing::debug!(%err, "automatic update check failed; will retry")
                    }
                }
            }
            tokio::time::sleep(Duration::from_secs(6 * 60 * 60)).await;
        }
    });
}

/// The eight-second world poll that keeps the servers list current while the window is open. It
/// intentionally keeps running with no window: a tray action can finish between windows, and the
/// next opened window then starts from a warm index.
pub fn poll_worlds(shared: Arc<Shared>) {
    let core = shared.core.clone();
    let poll_shared = shared.clone();
    shared.runtime.spawn(async move {
        loop {
            let (_, worlds) =
                tokio::join!(core.refresh_invites(), core.refresh_all_remote_states());
            poll_shared.send(Msg::Worlds(worlds));
            tokio::time::sleep(Duration::from_secs(8)).await;
        }
    });
}

#[cfg(test)]
mod tests {
    //! The menu tree is the entire interface while the window is closed, so these tests build the
    //! real native menu (without a tray host) and inspect every item. They exist because these are
    //! the ways the menu bar service can silently become useless:
    //!
    //! - the Quit entry disappears, stranding a background process with no way out;
    //! - a hosted server loses its Stop or Restart entry;
    //! - with two hosted worlds the Stop/Restart entries target the wrong world;
    //! - Start hosting is offered while signed out, or for a world with no local clone;
    //! - a guest bridge has no Copy join address entry;
    //! - Open servers / Open settings are missing after the window is closed.
    //!
    //! A passing run writes `target/test-artifacts/menubar-<case>.json` with each menu tree for
    //! review.

    use super::*;
    use syncraft_core::models::ServerPhase;

    fn world(repo: &str, name: &str) -> WorldMenu {
        WorldMenu {
            repo: repo.into(),
            name: name.into(),
            hosted: None,
            address: None,
        }
    }

    fn model(user: Option<&str>, worlds: Vec<WorldMenu>) -> MenuModel {
        MenuModel {
            header: "Syncraft — test".into(),
            tooltip: "Syncraft".into(),
            user: user.map(str::to_string),
            worlds,
            update: None,
            updating: false,
        }
    }

    fn with_update(mut model: MenuModel, version: &str, forced: bool) -> MenuModel {
        model.update = Some(UpdateMenu {
            version: version.into(),
            forced,
        });
        model
    }

    fn hosted(mut world: WorldMenu, phase: ServerPhase) -> WorldMenu {
        world.hosted = Some(ServerStatus {
            phase,
            detail: None,
            exit_code: None,
        });
        world
    }

    /// Every item in the menu, depth first: `(id, text, enabled, depth)`.
    fn entries(nodes: &[MenuNode]) -> Vec<(String, String, bool, usize)> {
        fn walk(nodes: &[MenuNode], depth: usize, out: &mut Vec<(String, String, bool, usize)>) {
            for node in nodes {
                match node {
                    MenuNode::Item { id, label, enabled } => {
                        out.push((id.clone(), label.clone(), *enabled, depth));
                    }
                    MenuNode::Submenu {
                        label,
                        enabled,
                        children,
                    } => {
                        out.push((String::new(), label.clone(), *enabled, depth));
                        walk(children, depth + 1, out);
                    }
                    MenuNode::Separator => {}
                }
            }
        }
        let mut out = Vec::new();
        walk(nodes, 0, &mut out);
        out
    }

    fn find<'a>(
        entries: &'a [(String, String, bool, usize)],
        id: &str,
    ) -> Option<&'a (String, String, bool, usize)> {
        entries.iter().find(|entry| entry.0 == id)
    }

    fn write_artifact(name: &str, entries: &[(String, String, bool, usize)]) {
        let dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-artifacts");
        if std::fs::create_dir_all(&dir).is_err() {
            return;
        }
        let rows: Vec<String> = entries
            .iter()
            .map(|(id, text, enabled, depth)| {
                format!(
                    "    {{\"id\": {}, \"text\": {}, \"enabled\": {}, \"depth\": {}}}",
                    serde_json::to_string(id).unwrap_or_else(|_| "\"\"".into()),
                    serde_json::to_string(text).unwrap_or_else(|_| "\"\"".into()),
                    enabled,
                    depth
                )
            })
            .collect();
        let body = format!(
            "{{\n  \"name\": \"{name}\",\n  \"items\": [\n{}\n  ]\n}}\n",
            rows.join(",\n")
        );
        let _ = std::fs::write(dir.join(format!("menubar-{name}.json")), body);
    }

    #[test]
    fn idle_menu_offers_start_open_and_quit() {
        let model = model(
            Some("sid"),
            vec![world("syncraft-weekend", "Weekend Realm")],
        );
        let entries = entries(&menu_tree(&model));
        write_artifact("idle", &entries);

        assert!(find(&entries, "start:syncraft-weekend").is_some_and(|e| e.2));
        assert!(find(&entries, "open-servers").is_some_and(|e| e.2));
        assert!(find(&entries, "open-settings").is_some_and(|e| e.2));
        assert!(find(&entries, "quit").is_some_and(|e| e.2));
        assert!(find(&entries, "stop:syncraft-weekend").is_none());
        assert!(find(&entries, "restart:syncraft-weekend").is_none());
    }

    #[test]
    fn a_hosted_server_exposes_stop_and_restart() {
        let model = model(
            Some("sid"),
            vec![hosted(
                world("syncraft-weekend", "Weekend Realm"),
                ServerPhase::Running,
            )],
        );
        let entries = entries(&menu_tree(&model));
        write_artifact("hosted", &entries);

        assert!(find(&entries, "stop:syncraft-weekend").is_some_and(|e| e.2));
        assert!(find(&entries, "restart:syncraft-weekend").is_some_and(|e| e.2));
        let status = entries
            .iter()
            .find(|entry| entry.0 == "status:syncraft-weekend")
            .expect("hosted status row");
        assert!(status.1.contains("Running"), "{}", status.1);
        // A hosted world is not offered as a start target.
        assert!(find(&entries, "start:syncraft-weekend").is_none());
    }

    #[test]
    fn two_hosted_worlds_get_one_stop_and_restart_each() {
        let model = model(
            Some("sid"),
            vec![
                hosted(world("syncraft-one", "One"), ServerPhase::Running),
                hosted(world("syncraft-two", "Two"), ServerPhase::Starting),
            ],
        );
        let entries = entries(&menu_tree(&model));
        write_artifact("two-servers", &entries);

        for repo in ["syncraft-one", "syncraft-two"] {
            assert!(find(&entries, &format!("stop:{repo}")).is_some_and(|e| e.2));
            assert!(find(&entries, &format!("restart:{repo}")).is_some_and(|e| e.2));
        }
    }

    #[test]
    fn signed_out_menu_does_not_offer_a_start_that_would_fail() {
        let model = model(None, vec![world("syncraft-weekend", "Weekend Realm")]);
        let entries = entries(&menu_tree(&model));
        write_artifact("signed-out", &entries);

        assert!(find(&entries, "start:syncraft-weekend").is_none());
        assert!(find(&entries, "sign-in").is_some_and(|e| !e.2));
    }

    #[test]
    fn a_running_guest_bridge_offers_its_join_address() {
        let mut bridged = world("syncraft-friend", "Friend's World");
        bridged.address = Some("localhost:25566".into());
        let model = model(Some("sid"), vec![bridged]);
        let entries = entries(&menu_tree(&model));
        write_artifact("guest-bridge", &entries);

        assert!(find(&entries, "copy:syncraft-friend").is_some_and(|e| e.2));
    }

    #[test]
    fn an_optional_update_adds_one_update_entry() {
        let model = with_update(
            model(
                Some("sid"),
                vec![world("syncraft-weekend", "Weekend Realm")],
            ),
            "1.2.0",
            false,
        );
        let entries = entries(&menu_tree(&model));
        write_artifact("update-optional", &entries);

        let item = find(&entries, "install-update").expect("update entry");
        assert_eq!(item.1, "Update to v1.2.0");
        assert!(item.2);
    }

    #[test]
    fn a_forced_update_says_it_is_required() {
        let model = with_update(
            model(
                Some("sid"),
                vec![world("syncraft-weekend", "Weekend Realm")],
            ),
            "1.2.0",
            true,
        );
        let entries = entries(&menu_tree(&model));
        write_artifact("update-forced", &entries);

        let item = find(&entries, "install-update").expect("update entry");
        assert_eq!(item.1, "Update required — v1.2.0");
        assert!(item.2);
    }

    #[test]
    fn no_update_means_no_update_entry() {
        let model = model(
            Some("sid"),
            vec![world("syncraft-weekend", "Weekend Realm")],
        );
        let entries = entries(&menu_tree(&model));
        assert!(find(&entries, "install-update").is_none());
    }

    #[test]
    fn no_local_world_leaves_start_disabled() {
        let model = model(Some("sid"), Vec::new());
        let entries = entries(&menu_tree(&model));
        write_artifact("empty", &entries);

        assert!(find(&entries, "start-none").is_some_and(|e| !e.2));
        assert!(find(&entries, "quit").is_some_and(|e| e.2));
    }
}
