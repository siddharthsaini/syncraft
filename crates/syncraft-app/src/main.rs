//! Syncraft desktop application, built with GPUI Fast.

// The macOS backdrop-blur adapter in `window_blur.rs` is the only code that talks to AppKit
// directly; `unsafe` stays forbidden everywhere else.
#![deny(unsafe_code)]

mod assets;
mod chrome;
mod frame;
mod glass;
mod input;
mod menubar;
mod ports;
mod quit;
mod state;
mod theme;
mod ui;
mod version_picker;
mod window_blur;

use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc::unbounded_channel;

use gpui::{App, AppContext, QuitMode};
use gpui_platform::application;
use syncraft_core::github::auth::NoopTokenStore;
use syncraft_core::github::auth::TokenStore;
use syncraft_core::paths::DataPaths;
use syncraft_core::update::{parse_wait_pid, wait_for_process_exit};
use syncraft_core::{Core, CoreOptions};

use crate::assets::{Assets, install_fonts};
use crate::state::{Msg, SyncraftApp};
use crate::theme::Theme;

#[derive(Clone)]
struct TeeWriter {
    file: Arc<Mutex<std::fs::File>>,
}

impl Write for TeeWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let _ = std::io::stderr().write_all(buf);
        if let Ok(mut file) = self.file.lock() {
            let _ = file.write_all(buf);
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        let _ = std::io::stderr().flush();
        if let Ok(mut file) = self.file.lock() {
            let _ = file.flush();
        }
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::writer::MakeWriter<'a> for TeeWriter {
    type Writer = TeeWriter;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

fn init_logging() {
    let env_filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| "syncraft=info,warn".into());
    let log_file = DataPaths::discover().ok().and_then(|paths| {
        std::fs::create_dir_all(paths.logs_dir()).ok()?;
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(paths.logs_dir().join("syncraft.log"))
            .ok()
    });
    match log_file {
        Some(file) => {
            let writer = TeeWriter {
                file: Arc::new(Mutex::new(file)),
            };
            tracing_subscriber::fmt()
                .with_env_filter(env_filter)
                .with_writer(writer)
                .with_ansi(false)
                .try_init()
                .ok();
        }
        None => {
            tracing_subscriber::fmt()
                .with_env_filter(env_filter)
                .with_writer(std::io::stderr)
                .try_init()
                .ok();
        }
    }
}

fn snake_args() -> (Option<String>, Option<String>) {
    let args: Vec<String> = std::env::args().collect();
    let scene = args
        .iter()
        .position(|a| a == "--scene")
        .and_then(|i| args.get(i + 1))
        .cloned();
    let snap = args
        .iter()
        .position(|a| a == "--snap")
        .and_then(|i| args.get(i + 1))
        .cloned();
    (scene, snap)
}

fn run_headless(
    scene: String,
    snap: String,
    core: Core,
    runtime: Arc<tokio::runtime::Runtime>,
    tx: tokio::sync::mpsc::UnboundedSender<Msg>,
    rx: tokio::sync::mpsc::UnboundedReceiver<Msg>,
) -> anyhow::Result<()> {
    use gpui::{HeadlessAppContext, px, size};
    let text_system = gpui_platform::current_platform(true).text_system();
    let mut ctx = HeadlessAppContext::with_platform(text_system, Arc::new(Assets), || {
        gpui_platform::current_headless_renderer()
    });
    ctx.allow_parking();
    let app = ctx.open_window(size(px(1180.0), px(760.0)), move |_window, cx| {
        install_fonts(cx);
        cx.new(|cx| SyncraftApp::demo(&scene, core, runtime, tx, rx, cx))
    })?;
    ctx.simulate_window_scale_factor_change(app.into(), 1.0);
    ctx.advance_clock(Duration::from_millis(250));
    ctx.run_until_parked();
    ctx.update_window(app.into(), |_, window, _| window.refresh())?;
    ctx.run_until_parked();
    let image = ctx.capture_screenshot(app.into())?;
    image.save(&snap)?;
    // GPUI Fast's headless Metal path tiles at half height and leaves a one-pixel seam.
    // Smooth only that capture row so documentation images match the live window.
    if let Ok(image) = image::open(&snap) {
        let mut rgba = image.to_rgba8();
        let y = rgba.height() / 2;
        if y > 0 && y + 1 < rgba.height() {
            for x in 0..rgba.width() {
                let above = *rgba.get_pixel(x, y - 1);
                let below = *rgba.get_pixel(x, y + 1);
                let blended = image::Rgba([
                    ((above[0] as u16 + below[0] as u16) / 2) as u8,
                    ((above[1] as u16 + below[1] as u16) / 2) as u8,
                    ((above[2] as u16 + below[2] as u16) / 2) as u8,
                    255,
                ]);
                rgba.put_pixel(x, y, blended);
            }
        }
        rgba.save(&snap)?;
    }
    println!("rendered {snap}");
    Ok(())
}

pub(crate) fn app_icon() -> Option<std::sync::Arc<image::RgbaImage>> {
    let image =
        image::load_from_memory(include_bytes!("../logo/icon-dark/macos/AppIcon512.png")).ok()?;
    Some(std::sync::Arc::new(image.to_rgba8()))
}

fn main() {
    init_logging();
    // The Linux frame is drawn by the app, which a Mac cannot reach; this draws it anyway so the
    // chrome can be rendered and reviewed anywhere (`docs/UI-REFERENCE.md`, "Window chrome").
    chrome::set_preview(std::env::var_os("SYNCRAFT_CLIENT_CHROME").is_some());
    let (scene, snap) = snake_args();
    let headless = scene.is_some();
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("syncraft-core")
        .build()
    {
        Ok(runtime) => runtime,
        Err(err) => {
            eprintln!("Syncraft could not start its background runtime: {err}");
            std::process::exit(1);
        }
    };
    let core = match runtime.block_on(async {
        // The relauncher passes the old process's pid. Wait for it before `Core::load`, which
        // loads the config and re-saves `index.json`, so the new process never races the dying
        // one's final writes. Headless `--scene` renders never update, so they skip this.
        if !headless {
            let wait_pid =
                parse_wait_pid(std::env::var("SYNCRAFT_UPDATE_WAIT_PID").ok().as_deref());
            if let Some(pid) = wait_pid {
                wait_for_process_exit(pid, Duration::from_secs(30)).await;
            }
        }
        Core::load(CoreOptions {
            allow_browser_open: !headless,
            skip_update_checks: headless,
            token_store: headless.then(|| Arc::new(NoopTokenStore) as Arc<dyn TokenStore>),
            invite_token_store: headless.then(|| Arc::new(NoopTokenStore) as Arc<dyn TokenStore>),
            ..CoreOptions::default()
        })
        .await
    }) {
        Ok(core) => core,
        Err(err) => {
            eprintln!("Syncraft could not start: {err}");
            if let Some(action) = err.action {
                eprintln!("{action}");
            }
            std::process::exit(1);
        }
    };
    let runtime = Arc::new(runtime);
    if let (Some(scene), Some(snap)) = (scene.clone(), snap.clone()) {
        let (tx, rx) = unbounded_channel::<Msg>();
        if let Err(err) = run_headless(scene, snap, core, runtime, tx, rx) {
            eprintln!("Syncraft snapshot failed: {err:#}");
            std::process::exit(1);
        }
        return;
    }
    let startup_config = runtime.block_on(core.config());
    let startup_theme = startup_config.theme;
    let startup_accent = startup_config.accent;
    let startup_preset = startup_config.theme_preset;
    let startup_font = startup_config.font;

    // The core, the hosting servers and the menu bar outlive every window. A window only
    // subscribes to this shared background through its message sender.
    let shared = menubar::Shared::new(core, runtime);
    menubar::forward_events(shared.clone());
    menubar::poll_worlds(shared.clone());
    menubar::poll_updates(shared.clone());

    application().with_assets(Assets).run(move |cx: &mut App| {
        // Closing the last window is a request to live in the menu bar, not to quit. The platform
        // quit paths (⌘Q, Ctrl+Q, the tray's Quit) call `App::quit` explicitly instead.
        cx.set_quit_mode(QuitMode::Explicit);
        install_fonts(cx);
        let theme = Theme::for_prefs(
            startup_theme,
            gpui::WindowAppearance::Dark,
            startup_accent,
            startup_preset,
            startup_font,
        );
        cx.set_global(theme);
        let controller = menubar::install(cx, shared.clone());
        // macOS needs its own Quit item and ⌘Q; Windows and Linux get Ctrl+Q. The listener is
        // app-level so it also works after the window has been closed and reopened.
        quit::install(cx);
        controller.open_window(cx, Some(menubar::OpenScreen::Servers));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    /// The demo pages render with the shared version section: New world shows the seed field and
    /// the picker, and world Settings shows the same picker under the world's current version.
    #[gpui::test]
    async fn demo_pages_render_with_the_shared_version_section(cx: &mut TestAppContext) {
        let runtime = Arc::new(
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .unwrap(),
        );
        let data = tempfile::tempdir().unwrap();
        let core = runtime
            .block_on(Core::load(CoreOptions {
                data_dir: Some(data.path().to_path_buf()),
                token_store: Some(Arc::new(NoopTokenStore)),
                invite_token_store: Some(Arc::new(NoopTokenStore)),
                allow_browser_open: false,
                ..CoreOptions::default()
            }))
            .unwrap();

        for scene in [
            "new-world",
            "world-settings",
            "update-optional",
            "update-forced",
            "update-downloading",
            "update-failed",
        ] {
            let (tx, rx) = unbounded_channel();
            let core = core.clone();
            let runtime = runtime.clone();
            let (view, cx) = cx.add_window_view(move |_window, cx| {
                install_fonts(cx);
                SyncraftApp::demo(scene, core, runtime, tx, rx, cx)
            });
            // Painting the page exercised every element; the state confirms the right page and
            // the updater's scene. A forced scene must expose the blocking modal's state even
            // though the test has not clicked anything.
            let (screen, banner, forced) = cx.update(|_, app| {
                let app = view.read(app);
                (app.screen, app.update_banner_visible(), app.update.forced)
            });
            match scene {
                "new-world" => assert_eq!(screen, crate::state::Screen::NewWorld),
                "world-settings" => assert_eq!(screen, crate::state::Screen::World),
                "update-optional" => {
                    assert!(banner, "the optional scene shows the dismissible banner");
                    assert!(!forced, "an optional update must not block the UI");
                }
                "update-forced" | "update-downloading" | "update-failed" => {
                    assert!(forced, "{scene} must expose the forced modal");
                    assert!(!banner, "a forced update replaces the optional banner");
                }
                _ => {}
            }
        }
    }
}
