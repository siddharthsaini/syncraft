//! Syncraft desktop app. The Rune layer is deliberately thin: every operation goes through
//! `syncraft-core` and every screen is a projection of `State`.

#![forbid(unsafe_code)]

mod state;
mod view;

use std::sync::Arc;

use rune::{App, AppSpec};
use syncraft_core::{Core, CoreOptions};

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "syncraft=info,warn".into()),
        )
        .with_writer(std::io::stderr)
        .try_init()
        .ok();

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("syncraft-core")
        .build()
        .expect("could not start the Syncraft background runtime");
    let core = match runtime.block_on(Core::load(CoreOptions {
        allow_browser_open: true,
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
        ("offline", view::scene_offline),
        ("home", view::scene_home),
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
    let app = App::new(spec);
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
