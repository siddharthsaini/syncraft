//! Syncraft desktop app. The Rune layer is deliberately thin: every operation goes through
//! `syncraft-core` and every screen is a projection of `State`.

#![forbid(unsafe_code)]

mod state;
mod view;

use std::io::Write;
use std::sync::{Arc, Mutex};

use rune::{App, AppSpec, ColorScheme};
use syncraft_core::config::ThemeMode;
use syncraft_core::github::auth::NoopTokenStore;
use syncraft_core::paths::DataPaths;
use syncraft_core::{Core, CoreOptions};

/// Log to the terminal and to `<data>/logs/syncraft.log` without adding a logging dependency.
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

fn main() {
    init_logging();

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
    let headless = std::env::args().any(|arg| {
        matches!(
            arg.as_str(),
            "--snap" | "--tree" | "--html" | "--script" | "--trace" | "--strip" | "--video"
        ) || arg.starts_with("--snap=")
            || arg.starts_with("--tree=")
    });
    let core = match runtime.block_on(Core::load(CoreOptions {
        allow_browser_open: !headless,
        token_store: headless
            .then(|| Arc::new(NoopTokenStore) as Arc<dyn syncraft_core::github::auth::TokenStore>),
        ..CoreOptions::default()
    })) {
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

    let scenes = &[
        ("login", view::scene_login as fn(&mut state::State)),
        ("login-code", view::scene_login_code),
        ("offline", view::scene_offline),
        ("home", view::scene_home),
        ("home-light", view::scene_home_light),
        ("new-world", view::scene_new_world),
        ("world-play", view::scene_world_play),
        ("world-console", view::scene_world_console),
        ("world-members", view::scene_world_members),
        ("world-settings", view::scene_world_settings),
        ("invitations", view::scene_invitations),
        ("settings", view::scene_settings),
        ("error", view::scene_error),
    ];
    let spec = AppSpec::<state::State> {
        scenes,
        min_size: Some((1080.0, 700.0)),
        ..AppSpec::new("Syncraft", (1180.0, 760.0), || unreachable!(), view::view)
    };
    let startup_theme = runtime.block_on(core.config()).theme;
    let app = App::new(spec).color_scheme(match startup_theme {
        ThemeMode::System => ColorScheme::System,
        ThemeMode::Light => ColorScheme::Light,
        ThemeMode::Dark => ColorScheme::Dark,
    });
    let handle = app.handle();
    state::start_event_listener(&runtime, core.clone(), handle.clone());
    state::start_poll_loop(&runtime, core.clone(), handle.clone());

    let boot_handle = handle.clone();
    app.init(move || state::State::new(core, runtime, handle))
        .on_ready(move |_| {
            boot_handle.update(|s, _| s.bootstrap_remote());
        })
        .on_quit(state::on_quit)
        .run();
}
