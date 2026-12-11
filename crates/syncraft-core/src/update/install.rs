//! Install detection and relaunching.
//!
//! Self-update only makes sense for an installation Syncraft can replace: a portable binary, a
//! `.app` bundle, or an AppImage. Package-managed and read-only installs still see the update,
//! but are offered the release page instead of a swap.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// How this copy of Syncraft was installed. Only the first three are self-updatable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallKind {
    Portable,
    MacApp,
    AppImage,
    PackageManaged,
    ReadOnly,
    Unsupported,
}

impl InstallKind {
    pub fn self_updatable(self) -> bool {
        matches!(self, Self::Portable | Self::MacApp | Self::AppImage)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Portable => "portable",
            Self::MacApp => "macOS app",
            Self::AppImage => "AppImage",
            Self::PackageManaged => "package-managed",
            Self::ReadOnly => "read-only",
            Self::Unsupported => "unsupported",
        }
    }
}

/// The concrete installation the updater replaces. Tests pass one through
/// `CoreOptions::update_install`; production detects it from `current_exe()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallTarget {
    pub kind: InstallKind,
    /// The executable that is replaced (inside the bundle for macOS, the AppImage for AppImage).
    pub exe: PathBuf,
    /// The `.app` bundle root on macOS.
    pub bundle: Option<PathBuf>,
}

impl InstallTarget {
    pub fn portable(exe: impl Into<PathBuf>) -> Self {
        Self {
            kind: InstallKind::Portable,
            exe: exe.into(),
            bundle: None,
        }
    }

    /// The path that is renamed during the swap: the bundle on macOS, the executable elsewhere.
    pub fn replace_path(&self) -> &Path {
        self.bundle.as_deref().unwrap_or(&self.exe)
    }

    /// `<target>.old`, kept until the new version has started once.
    pub fn old_path(&self) -> PathBuf {
        append_suffix(self.replace_path(), ".old")
    }
}

fn append_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path
        .file_name()
        .map(|name| name.to_os_string())
        .unwrap_or_default();
    name.push(suffix);
    match path.parent() {
        Some(parent) => parent.join(name),
        None => PathBuf::from(name),
    }
}

/// Detect how this process was installed.
pub fn detect() -> InstallTarget {
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("syncraft-app"));
    let appimage = std::env::var_os("APPIMAGE")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    detect_from(exe, appimage)
}

/// Detection with explicit inputs, so the rules can be exercised without a real installation.
pub fn detect_from(exe: PathBuf, appimage: Option<PathBuf>) -> InstallTarget {
    if let Some(appimage) = appimage {
        let writable = parent_writable(&appimage);
        return InstallTarget {
            kind: if writable {
                InstallKind::AppImage
            } else {
                InstallKind::ReadOnly
            },
            exe: appimage,
            bundle: None,
        };
    }

    #[cfg(target_os = "macos")]
    if let Some(target) = macos_bundle(&exe) {
        return target;
    }

    let kind = if is_package_managed(&exe) {
        InstallKind::PackageManaged
    } else if parent_writable(&exe) {
        InstallKind::Portable
    } else {
        InstallKind::ReadOnly
    };
    InstallTarget {
        kind,
        exe,
        bundle: None,
    }
}

#[cfg(target_os = "macos")]
fn macos_bundle(exe: &Path) -> Option<InstallTarget> {
    // .../Syncraft.app/Contents/MacOS/Syncraft
    let macos_dir = exe.parent()?;
    let contents = macos_dir.parent()?;
    let bundle = contents.parent()?;
    if macos_dir.file_name()? != "MacOS" || contents.file_name()? != "Contents" {
        return None;
    }
    if bundle.extension()? != "app" {
        return None;
    }
    let plist = contents.join("Info.plist");
    let text = std::fs::read_to_string(&plist).ok()?;
    if !text.contains("app.syncraft.desktop") {
        return Some(InstallTarget {
            kind: InstallKind::Unsupported,
            exe: exe.to_path_buf(),
            bundle: None,
        });
    }
    let kind = if parent_writable(bundle) {
        InstallKind::MacApp
    } else {
        InstallKind::ReadOnly
    };
    Some(InstallTarget {
        kind,
        exe: exe.to_path_buf(),
        bundle: Some(bundle.to_path_buf()),
    })
}

fn is_package_managed(exe: &Path) -> bool {
    #[cfg(target_os = "linux")]
    {
        if std::env::var_os("SNAP").is_some() || std::env::var_os("FLATPAK_ID").is_some() {
            return true;
        }
        let path = exe.to_string_lossy();
        return [
            "/usr/",
            "/opt/",
            "/snap/",
            "/nix/store/",
            "/var/lib/flatpak/",
            "/app/",
        ]
        .iter()
        .any(|prefix| path.starts_with(prefix));
    }
    #[cfg(target_os = "windows")]
    {
        let path = exe.to_string_lossy().to_ascii_lowercase();
        for variable in ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"] {
            if let Some(root) = std::env::var_os(variable) {
                let root = root.to_string_lossy().to_ascii_lowercase();
                if !root.is_empty() && path.starts_with(&root) {
                    return true;
                }
            }
        }
        return false;
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = exe;
        false
    }
}

/// Whether the folder containing `path` accepts a new file. The probe is the real permission
/// check: `metadata().permissions()` lies about ACLs and read-only mounts.
fn parent_writable(path: &Path) -> bool {
    let Some(parent) = path.parent() else {
        return false;
    };
    if !parent.is_dir() {
        return false;
    }
    let probe = parent.join(format!(".syncraft-write-probe-{}", uuid::Uuid::new_v4()));
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// What the relaunched process is told to do. The new process waits for `wait_pid` to exit
/// before it touches the data directory, so it never races the dying process's final writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelaunchPlan {
    pub exe: PathBuf,
    pub bundle: Option<PathBuf>,
    pub wait_pid: u32,
}

/// Swappable so tests can record the plan without launching anything.
pub trait Relauncher: Send + Sync {
    fn relaunch(&self, plan: &RelaunchPlan) -> Result<()>;
}

/// The production relauncher: a detached process that inherits the environment (so
/// `SYNCRAFT_DATA_DIR` survives) and gets `SYNCRAFT_UPDATE_WAIT_PID`.
pub struct ProcessRelauncher;

impl Relauncher for ProcessRelauncher {
    fn relaunch(&self, plan: &RelaunchPlan) -> Result<()> {
        let wait = plan.wait_pid.to_string();
        #[cfg(target_os = "macos")]
        {
            // `open -n` goes through LaunchServices so the relaunched app behaves like a normal
            // launch (Dock, activation, single instance). `open` inherits our environment and
            // `--env` names both variables explicitly.
            if let Some(bundle) = &plan.bundle {
                let mut command = std::process::Command::new("open");
                command.arg("-n");
                command
                    .arg("--env")
                    .arg(format!("SYNCRAFT_UPDATE_WAIT_PID={wait}"));
                if let Ok(data_dir) = std::env::var("SYNCRAFT_DATA_DIR") {
                    command
                        .arg("--env")
                        .arg(format!("SYNCRAFT_DATA_DIR={data_dir}"));
                }
                command.arg(bundle);
                command.stdin(Stdio::null());
                match command.status() {
                    Ok(status) if status.success() => return Ok(()),
                    Ok(status) => tracing::warn!(
                        %status,
                        "open -n did not accept the relaunch; starting the binary directly"
                    ),
                    Err(err) => {
                        tracing::warn!(%err, "could not run open -n; starting the binary directly")
                    }
                }
            }
        }
        let mut command = std::process::Command::new(&plan.exe);
        command
            .env("SYNCRAFT_UPDATE_WAIT_PID", &wait)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(unix)]
        {
            // A new process group keeps the relaunched app alive when the old process's group
            // is signalled (for example a terminal Ctrl-C during development).
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        command.spawn().map_err(|e| {
            Error::storage(format!(
                "Syncraft updated but could not start the new version ({}): {e}",
                plan.exe.display()
            ))
            .with_action("Start Syncraft again from the usual place.")
        })?;
        Ok(())
    }
}

/// Wait (at most `timeout`) for the process that relaunched us to exit. A missing or already
/// dead PID returns immediately; malformed input is ignored by the caller.
pub async fn wait_for_process_exit(pid: u32, timeout: Duration) {
    if pid == std::process::id() {
        return;
    }
    let deadline = tokio::time::Instant::now() + timeout;
    let mut system = sysinfo::System::new();
    loop {
        system.refresh_processes(sysinfo::ProcessesToUpdate::All);
        if system.process(sysinfo::Pid::from_u32(pid)).is_none() {
            return;
        }
        if tokio::time::Instant::now() >= deadline {
            tracing::warn!(
                pid,
                "the previous Syncraft process did not exit; continuing"
            );
            return;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// Parse `SYNCRAFT_UPDATE_WAIT_PID`, ignoring garbage.
pub fn parse_wait_pid(value: Option<&str>) -> Option<u32> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .and_then(|value| value.parse::<u32>().ok())
        .filter(|pid| *pid > 0)
}
