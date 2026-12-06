//! Launch, stream, stop, and classify a Minecraft server process.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{mpsc, watch};

use crate::error::{Error, Result};
use crate::fsutil::open_append;
use crate::models::{ServerPhase, ServerStatus};
use crate::server::{eula, props};

#[derive(Debug, Clone)]
pub struct ServerSpec {
    pub java: PathBuf,
    pub jar: PathBuf,
    pub world_dir: PathBuf,
    pub ram_mb: u32,
    pub server_port: u16,
    pub motd: Option<String>,
    pub log_path: PathBuf,
    pub session: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerExit {
    pub code: Option<i32>,
    pub clean: bool,
    pub stopped_by_user: bool,
    pub detail: Option<String>,
}

impl ServerExit {
    pub fn status(&self) -> ServerStatus {
        ServerStatus {
            phase: if self.clean {
                ServerPhase::Stopped
            } else {
                ServerPhase::Crashed
            },
            detail: self.detail.clone(),
            exit_code: self.code,
        }
    }
}

pub type LineSink = Arc<dyn Fn(String, bool) + Send + Sync>;

pub struct ServerSupervisor {
    pid: Option<u32>,
    ram_mb: u32,
    started_at: chrono::DateTime<chrono::Utc>,
    stdin: tokio::sync::Mutex<Option<ChildStdin>>,
    kill_tx: mpsc::UnboundedSender<()>,
    exit_rx: watch::Receiver<Option<ServerExit>>,
    phase_rx: watch::Receiver<ServerPhase>,
    stop_requested: Arc<AtomicBool>,
    _monitor: tokio::task::JoinHandle<()>,
    log_path: PathBuf,
}

impl std::fmt::Debug for ServerSupervisor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServerSupervisor")
            .field("phase", &*self.phase_rx.borrow())
            .field("log_path", &self.log_path)
            .finish_non_exhaustive()
    }
}

impl ServerSupervisor {
    /// Validate the EULA and properties, then spawn Java. The caller must have downloaded the jar
    /// and JRE first.
    pub async fn start(spec: ServerSpec, lines: LineSink) -> Result<Self> {
        if !spec.world_dir.is_dir() {
            return Err(Error::not_ready(format!(
                "The world folder {} does not exist. Start hosting again to clone it.",
                spec.world_dir.display()
            )));
        }
        if !spec.junit_jar_exists() {
            return Err(Error::not_ready(format!(
                "The server jar is missing from {}. Re-download it by starting hosting again.",
                spec.jar.display()
            )));
        }
        if !spec.java.exists() {
            return Err(Error::not_ready(format!(
                "The Java runtime is missing from {}. Start hosting again to reinstall it.",
                spec.java.display()
            )));
        }
        if !eula::is_accepted(&spec.world_dir) {
            return Err(Error::not_ready(
                "You must accept the Minecraft EULA before the server can start.",
            )
            .with_action(eula::EULA_URL));
        }
        props::enforce(&spec.world_dir, spec.server_port, spec.motd.as_deref())?;

        let mut log_file = open_append(&spec.log_path)?;
        use std::io::Write;
        let _ = writeln!(
            log_file,
            "\n--- Syncraft session {} starting {} with {} MB RAM ---",
            spec.session,
            spec.jar.display(),
            spec.ram_mb
        );
        let log = Arc::new(Mutex::new(log_file));

        let mut command = Command::new(&spec.java);
        command
            .arg(format!("-Xmx{}M", spec.ram_mb.max(512)))
            .arg("-jar")
            .arg(&spec.jar)
            .arg("nogui")
            .current_dir(&spec.world_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        {
            command.process_group(0);
        }
        let mut child = command.spawn().map_err(|e| {
            Error::server(format!("Could not start Java: {e}")).with_action(
                "Check that your antivirus did not quarantine the Java runtime, then retry.",
            )
        })?;
        let pid = child.id();
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| Error::server("Could not open the server console."))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| Error::server("Could not read server output."))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| Error::server("Could not read server errors."))?;

        let (phase_tx, phase_rx) = watch::channel(ServerPhase::Starting);
        let phase_for_lines = phase_tx.clone();
        let line_sink = lines.clone();
        spawn_reader(
            stdout,
            false,
            log.clone(),
            line_sink.clone(),
            Some(phase_for_lines.clone()),
        );
        spawn_reader(stderr, true, log.clone(), line_sink, Some(phase_for_lines));

        let (kill_tx, mut kill_rx) = mpsc::unbounded_channel::<()>();
        let (exit_tx, exit_rx) = watch::channel::<Option<ServerExit>>(None);
        let stop_requested = Arc::new(AtomicBool::new(false));
        let stop_flag = stop_requested.clone();
        let log_path = spec.log_path.clone();
        let log_path_for_monitor = log_path.clone();
        let monitor = tokio::spawn(async move {
            let status = tokio::select! {
                status = child.wait() => status,
                _ = kill_rx.recv() => {
                    kill_tree(pid, &mut child).await;
                    child.wait().await
                }
            };
            let stopped_by_user = stop_flag.load(Ordering::SeqCst);
            let (code, detail) = match status {
                Ok(status) => (status.code(), None),
                Err(e) => (
                    None,
                    Some(format!("Could not wait for the server process: {e}")),
                ),
            };
            let clean = code == Some(0) || (stopped_by_user && code.is_none());
            let detail = if clean {
                None
            } else {
                Some(detail.unwrap_or_else(|| {
                    format!(
                        "The Minecraft server exited unexpectedly{}.",
                        code.map(|c| format!(" (exit code {c})"))
                            .unwrap_or_default()
                    )
                }))
            };
            if let Ok(mut file) = open_append(&log_path_for_monitor) {
                use std::io::Write;
                let _ = writeln!(
                    file,
                    "--- server exited (code {:?}{}) ---",
                    code,
                    if stopped_by_user {
                        ", stopped by Syncraft"
                    } else {
                        ""
                    }
                );
            }
            let exit = ServerExit {
                code,
                clean,
                stopped_by_user,
                detail,
            };
            let _ = phase_tx.send(if clean {
                ServerPhase::Stopped
            } else {
                ServerPhase::Crashed
            });
            let _ = exit_tx.send(Some(exit));
        });

        Ok(Self {
            pid,
            ram_mb: spec.ram_mb.max(512),
            started_at: chrono::Utc::now(),
            stdin: tokio::sync::Mutex::new(Some(stdin)),
            kill_tx,
            exit_rx,
            phase_rx,
            stop_requested,
            _monitor: monitor,
            log_path,
        })
    }

    pub fn pid(&self) -> Option<u32> {
        self.pid
    }

    pub fn ram_mb(&self) -> u32 {
        self.ram_mb
    }

    pub fn started_at(&self) -> chrono::DateTime<chrono::Utc> {
        self.started_at
    }

    pub fn phase(&self) -> ServerPhase {
        *self.phase_rx.borrow()
    }

    pub fn log_path(&self) -> &Path {
        &self.log_path
    }

    pub fn try_exit(&self) -> Option<ServerExit> {
        self.exit_rx.borrow().clone()
    }

    pub async fn wait(&self) -> ServerExit {
        let exit = wait_for_exit(self.exit_rx.clone()).await;
        exit.unwrap_or(ServerExit {
            code: None,
            clean: false,
            stopped_by_user: self.stop_requested.load(Ordering::SeqCst),
            detail: Some("The server process ended without an exit status.".into()),
        })
    }

    pub async fn send_command(&self, line: &str) -> Result<()> {
        let mut guard = self.stdin.lock().await;
        let stdin = guard
            .as_mut()
            .ok_or_else(|| Error::server("The server console is closed."))?;
        stdin.write_all(line.as_bytes()).await?;
        stdin.write_all(b"\n").await?;
        stdin.flush().await?;
        Ok(())
    }

    /// Ask Minecraft to stop, wait up to `grace`, then kill the process.
    pub async fn stop(&self, grace: Duration) -> Result<ServerExit> {
        if self.try_exit().is_none() {
            self.stop_requested.store(true, Ordering::SeqCst);
            let _ = self.send_command("stop").await;
        }
        if let Some(exit) = wait_for_exit_timeout(self.exit_rx.clone(), grace).await {
            return Ok(exit);
        }
        tracing::warn!(
            "Minecraft did not stop within {}s; killing it",
            grace.as_secs()
        );
        let _ = self.kill_tx.send(());
        if let Some(exit) =
            wait_for_exit_timeout(self.exit_rx.clone(), Duration::from_secs(10)).await
        {
            return Ok(exit);
        }
        Err(Error::server(
            "The server did not stop after being asked and killed. Save your world before retrying.",
        ))
    }

    pub async fn kill(&self) {
        self.stop_requested.store(true, Ordering::SeqCst);
        let _ = self.kill_tx.send(());
    }

    pub fn subscribe_phase(&self) -> watch::Receiver<ServerPhase> {
        self.phase_rx.clone()
    }
}

impl ServerSpec {
    fn junit_jar_exists(&self) -> bool {
        self.jar.is_file()
    }
}

impl Drop for ServerSupervisor {
    fn drop(&mut self) {
        let _ = self.kill_tx.send(());
    }
}

fn spawn_reader<R>(
    reader: R,
    is_stderr: bool,
    log: Arc<Mutex<std::fs::File>>,
    sink: LineSink,
    phase: Option<watch::Sender<ServerPhase>>,
) where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut lines = BufReader::new(reader).lines();
        loop {
            match lines.next_line().await {
                Ok(Some(line)) => {
                    if let Ok(mut file) = log.lock() {
                        use std::io::Write;
                        let _ = writeln!(file, "{line}");
                    }
                    if !is_stderr
                        && line.contains("Done (")
                        && let Some(phase) = &phase
                    {
                        let _ = phase.send(ServerPhase::Running);
                    }
                    sink(line, is_stderr);
                }
                Ok(None) => break,
                Err(e) => {
                    tracing::warn!("server output reader stopped: {e}");
                    break;
                }
            }
        }
    });
}

async fn kill_tree(_pid: Option<u32>, child: &mut Child) {
    #[cfg(windows)]
    if let Some(pid) = _pid {
        let pid = pid.to_string();
        let _ = Command::new("taskkill")
            .args(["/PID", &pid, "/T", "/F"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await;
    }
    let _ = child.kill().await;
}

async fn wait_for_exit(mut rx: watch::Receiver<Option<ServerExit>>) -> Option<ServerExit> {
    loop {
        if let Some(exit) = rx.borrow().clone() {
            return Some(exit);
        }
        if rx.changed().await.is_err() {
            return rx.borrow().clone();
        }
    }
}

async fn wait_for_exit_timeout(
    mut rx: watch::Receiver<Option<ServerExit>>,
    timeout: Duration,
) -> Option<ServerExit> {
    if let Some(exit) = rx.borrow().clone() {
        return Some(exit);
    }
    tokio::time::timeout(timeout, async {
        loop {
            if rx.changed().await.is_err() {
                return None;
            }
            if let Some(exit) = rx.borrow().clone() {
                return Some(exit);
            }
        }
    })
    .await
    .unwrap_or_default()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::server::eula;

    fn script(dir: &Path, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("fake-java.sh");
        std::fs::write(&path, body).unwrap();
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&path, perms).unwrap();
        path
    }

    fn spec(dir: &Path, java: PathBuf) -> ServerSpec {
        let world = dir.join("world");
        std::fs::create_dir_all(&world).unwrap();
        eula::accept(&world).unwrap();
        std::fs::write(dir.join("server.jar"), b"not really a jar").unwrap();
        ServerSpec {
            java,
            jar: dir.join("server.jar"),
            world_dir: world,
            ram_mb: 1024,
            server_port: 25565,
            motd: Some("Test".into()),
            log_path: dir.join("server.log"),
            session: "test-session".into(),
        }
    }

    #[tokio::test]
    async fn starts_accepts_console_and_stops_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let java = script(
            dir.path(),
            "#!/bin/sh\necho 'Starting fake server'\necho 'Done (0.1s)! For help, type help'\nwhile IFS= read -r line; do\n  echo \"CMD: $line\"\n  if [ \"$line\" = stop ]; then echo 'Stopping'; exit 0; fi\ndone\n",
        );
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen2 = seen.clone();
        let sink: LineSink = Arc::new(move |line, _| seen2.lock().unwrap().push(line));
        let server = ServerSupervisor::start(spec(dir.path(), java), sink)
            .await
            .unwrap();
        let mut phase = server.subscribe_phase();
        tokio::time::timeout(Duration::from_secs(5), async {
            while *phase.borrow() != ServerPhase::Running {
                phase.changed().await.unwrap();
            }
        })
        .await
        .unwrap();
        server.send_command("say hi").await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        let exit = server.stop(Duration::from_secs(5)).await.unwrap();
        assert!(exit.clean, "{exit:?}");
        assert!(
            seen.lock()
                .unwrap()
                .iter()
                .any(|l| l.contains("CMD: say hi"))
        );
        assert!(
            std::fs::read_to_string(dir.path().join("server.log"))
                .unwrap()
                .contains("Starting fake")
        );
    }

    #[tokio::test]
    async fn classifies_crash() {
        let dir = tempfile::tempdir().unwrap();
        let java = script(dir.path(), "#!/bin/sh\necho 'boom' >&2\nexit 7\n");
        let sink: LineSink = Arc::new(|_, _| {});
        let server = ServerSupervisor::start(spec(dir.path(), java), sink)
            .await
            .unwrap();
        let exit = server.wait().await;
        assert!(!exit.clean);
        assert_eq!(exit.code, Some(7));
    }

    #[tokio::test]
    async fn refuses_without_eula() {
        let dir = tempfile::tempdir().unwrap();
        let spec = spec(dir.path(), PathBuf::from("/bin/sh"));
        std::fs::remove_file(crate::server::eula::eula_path(&spec.world_dir)).unwrap();
        let sink: LineSink = Arc::new(|_, _| {});
        let err = ServerSupervisor::start(spec, sink).await.unwrap_err();
        assert_eq!(err.kind, crate::error::ErrorKind::NotReady);
    }

    #[tokio::test]
    async fn enforces_properties_before_start() {
        let dir = tempfile::tempdir().unwrap();
        let java = script(
            dir.path(),
            "#!/bin/sh\nwhile read line; do [ \"$line\" = stop ] && exit 0; done\n",
        );
        let s = spec(dir.path(), java);
        let sink: LineSink = Arc::new(|_, _| {});
        let server = ServerSupervisor::start(s, sink).await.unwrap();
        let text = std::fs::read_to_string(crate::server::props::properties_path(&server_log_dir(
            dir.path(),
        )))
        .unwrap();
        assert!(text.contains("server-ip=127.0.0.1"));
        server.stop(Duration::from_secs(2)).await.unwrap();
    }

    fn server_log_dir(dir: &Path) -> PathBuf {
        dir.join("world")
    }
}
