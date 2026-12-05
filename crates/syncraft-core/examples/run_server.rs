//! Headless smoke test for the real vanilla server.
//!
//! ```sh
//! cargo run -p syncraft-core --example run_server -- 1.21.4 --accept-eula --player YourName
//! ```
//!
//! Without `--player`, the whitelist is empty (nobody can connect) but the server still starts.
//! The command reads console commands from stdin and stops the server on Ctrl-C or stdin EOF.

use std::sync::Arc;
use std::time::Duration;

use syncraft_core::config::DeviceConfig;
use syncraft_core::http::HttpClient;
use syncraft_core::jre::JreManager;
use syncraft_core::models::WorldConfig;
use syncraft_core::mojang::MojangClient;
use syncraft_core::paths::DataPaths;
use syncraft_core::server::eula;
use syncraft_core::server::supervisor::{LineSink, ServerSpec, ServerSupervisor};
use syncraft_core::server::whitelist::{MojangNameResolver, generate_whitelist};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let mut version = None;
    let mut player = None;
    let mut accept_eula = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--accept-eula" => accept_eula = true,
            "--player" => player = args.next(),
            "--help" | "-h" => {
                println!("usage: run_server <minecraft-version> [--accept-eula] [--player NAME]");
                return Ok(());
            }
            other if version.is_none() => version = Some(other.to_string()),
            other => return Err(format!("unexpected argument: {other}").into()),
        }
    }
    let version = version.ok_or("missing Minecraft version")?;
    let paths = DataPaths::discover()?;
    paths.ensure()?;
    let config = DeviceConfig::load(&paths)?;
    let http = HttpClient::new()?;
    let mojang = MojangClient::new(http.clone(), paths.clone());
    let jre = JreManager::new(http.clone(), paths.clone());

    let log = Arc::new(|task: &str| eprintln!("... {task}"));
    eprintln!("Reading Minecraft {version} metadata");
    let (jar, details) = mojang.ensure_server_jar(&version, None).await?;
    log(&format!("server jar: {}", jar.display()));
    let java = jre.ensure_java(details.java_major, None).await?;
    log(&format!("java {}: {}", java.major, java.version_line));

    let world_dir = paths.worlds_dir().join("syncraft-example");
    std::fs::create_dir_all(&world_dir)?;
    if !eula::is_accepted(&world_dir) {
        if !accept_eula {
            eprintln!(
                "The Minecraft EULA at {} must be accepted. Re-run with --accept-eula.",
                eula::EULA_URL
            );
            std::process::exit(2);
        }
        eula::accept(&world_dir)?;
    }
    std::fs::write(
        world_dir.join("syncraft.toml"),
        WorldConfig::new_owned("Example world", &version, "local").to_toml()?,
    )?;
    if let Some(name) = player {
        eprintln!("Resolving Minecraft username {name}");
        let mut config = WorldConfig::new_owned("Example world", &version, "local");
        config.members[0].minecraft = name;
        let resolver = MojangNameResolver::new(http.clone(), paths.user_cache());
        generate_whitelist(&world_dir, &config, &resolver).await?;
    } else {
        std::fs::write(world_dir.join("whitelist.json"), b"[]\n")?;
        eprintln!("warning: no --player supplied, so the whitelist is empty");
    }

    let session = uuid::Uuid::new_v4().to_string();
    let sink: LineSink = Arc::new(|line, stderr| {
        if stderr {
            eprintln!("[MC!] {line}");
        } else {
            println!("[MC] {line}");
        }
    });
    let spec = ServerSpec {
        java: java.java,
        jar,
        world_dir: world_dir.clone(),
        ram_mb: config.default_ram_mb,
        server_port: 25565,
        motd: Some("Syncraft headless test".into()),
        log_path: paths.logs_dir().join("run_server.log"),
        session: session.clone(),
    };
    eprintln!("Starting server in {}", world_dir.display());
    let server = Arc::new(ServerSupervisor::start(spec, sink).await?);
    let mut phase = server.subscribe_phase();
    let ready = tokio::time::timeout(Duration::from_secs(180), async {
        loop {
            use syncraft_core::models::ServerPhase;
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
        eprintln!(
            "server did not reach Done; see {}",
            paths.logs_dir().display()
        );
        return Err("server failed to become ready".into());
    }
    println!("Server ready. Type Minecraft console commands, or `stop`.");

    let server_for_stdin = server.clone();
    let handle = tokio::runtime::Handle::current();
    std::thread::spawn(move || {
        use std::io::BufRead;
        let stdin = std::io::stdin();
        let mut stopped = false;
        for line in stdin.lock().lines().map_while(Result::ok) {
            let line = line.trim().to_string();
            if line.is_empty() {
                continue;
            }
            stopped = line == "stop";
            let _ = handle.block_on(server_for_stdin.send_command(&line));
            if stopped {
                break;
            }
        }
        if !stopped {
            let _ = handle.block_on(server_for_stdin.send_command("stop"));
        }
    });
    let exit = tokio::select! {
        exit = server.wait() => exit,
        _ = tokio::signal::ctrl_c() => server.stop(Duration::from_secs(60)).await?,
    };
    println!(
        "server exited: code {:?}, clean={}, detail={:?}",
        exit.code, exit.clean, exit.detail
    );
    Ok(())
}
