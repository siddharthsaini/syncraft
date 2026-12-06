//! Who is listening on a TCP port, and freeing it. Used by Settings' "Free port 25565"
//! troubleshooting row. The commands are the platform's own: `lsof` (or `ss`) and `kill` on
//! Unix, `netstat`/`tasklist`/`taskkill` on Windows.

use std::process::Command;
use std::time::{Duration, Instant};

/// A process found listening on the port.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortOwner {
    pub pid: u32,
    pub name: String,
}

/// Every process listening on `port`.
pub fn listeners(port: u16) -> Result<Vec<PortOwner>, String> {
    #[cfg(unix)]
    {
        unix_listeners(port)
    }
    #[cfg(windows)]
    {
        windows_listeners(port)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = port;
        Err("Port inspection is not supported on this platform.".into())
    }
}

/// Terminate every process listening on `port` and wait for the port to become free. Refuses to
/// touch Syncraft's own process.
pub fn free(port: u16) -> Result<Vec<PortOwner>, String> {
    let owners = listeners(port)?;
    if owners.is_empty() {
        return Ok(owners);
    }
    if let Some(own) = owners.iter().find(|o| o.pid == std::process::id()) {
        return Err(format!(
            "Port {port} is held by Syncraft itself (PID {}). Stop hosting or the bridge instead.",
            own.pid
        ));
    }

    for owner in &owners {
        let _ = terminate(owner.pid, false);
    }
    if wait_until_free(port, Duration::from_millis(1500))? {
        return Ok(owners);
    }
    for owner in &owners {
        let _ = terminate(owner.pid, true);
    }
    if wait_until_free(port, Duration::from_millis(2000))? {
        return Ok(owners);
    }
    Err(format!(
        "Port {port} is still in use after terminating {}. Close it yourself and try again.",
        owner_list(&owners)
    ))
}

fn owner_list(owners: &[PortOwner]) -> String {
    owners
        .iter()
        .map(|o| format!("{} (PID {})", o.name, o.pid))
        .collect::<Vec<_>>()
        .join(", ")
}

fn wait_until_free(port: u16, timeout: Duration) -> Result<bool, String> {
    let deadline = Instant::now() + timeout;
    loop {
        if listeners(port)?.is_empty() {
            return Ok(true);
        }
        if Instant::now() >= deadline {
            return Ok(false);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(unix)]
fn unix_listeners(port: u16) -> Result<Vec<PortOwner>, String> {
    match Command::new("lsof")
        .args(["-nP", &format!("-iTCP:{port}"), "-sTCP:LISTEN", "-F", "pc"])
        .output()
    {
        Ok(output) => Ok(parse_lsof(&String::from_utf8_lossy(&output.stdout))),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            match Command::new("ss")
                .args(["-ltnp", &format!("sport = :{port}")])
                .output()
            {
                Ok(output) => Ok(parse_ss(&String::from_utf8_lossy(&output.stdout))),
                Err(ss) => Err(format!(
                    "Could not inspect port {port}: neither lsof nor ss is available ({ss})."
                )),
            }
        }
        Err(err) => Err(format!("Could not inspect port {port}: {err}")),
    }
}

#[cfg(unix)]
fn parse_lsof(text: &str) -> Vec<PortOwner> {
    use std::collections::BTreeSet;
    let mut owners = Vec::new();
    let mut seen = BTreeSet::new();
    let mut current: Option<(u32, String)> = None;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix('p') {
            if let Some((pid, name)) = current.take()
                && seen.insert(pid)
            {
                owners.push(PortOwner { pid, name });
            }
            if let Ok(pid) = rest.parse() {
                current = Some((pid, String::new()));
            }
        } else if let Some(rest) = line.strip_prefix('c')
            && let Some((_, name)) = current.as_mut()
        {
            *name = rest.to_string();
        }
    }
    if let Some((pid, name)) = current
        && seen.insert(pid)
    {
        owners.push(PortOwner { pid, name });
    }
    owners
}

#[cfg(unix)]
fn parse_ss(text: &str) -> Vec<PortOwner> {
    use std::collections::BTreeSet;
    let mut owners = Vec::new();
    let mut seen = BTreeSet::new();
    for line in text.lines() {
        let Some(pos) = line.find("users:((") else {
            continue;
        };
        let rest = &line[pos + "users:((".len()..];
        let rest = rest.strip_prefix('"').unwrap_or(rest);
        let name = rest.split('"').next().unwrap_or("process").to_string();
        let pid = rest
            .split("pid=")
            .nth(1)
            .and_then(|s| s.split(|c: char| !c.is_ascii_digit()).next())
            .and_then(|s| s.parse().ok());
        if let Some(pid) = pid
            && seen.insert(pid)
        {
            owners.push(PortOwner { pid, name });
        }
    }
    owners
}

#[cfg(windows)]
fn windows_listeners(port: u16) -> Result<Vec<PortOwner>, String> {
    let output = Command::new("netstat")
        .args(["-ano", "-p", "tcp"])
        .output()
        .map_err(|err| format!("Could not inspect port {port}: {err}"))?;
    let text = String::from_utf8_lossy(&output.stdout);
    let mut pids = std::collections::BTreeSet::new();
    for line in text.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let Some(local) = fields.get(1) else {
            continue;
        };
        if !line.to_ascii_uppercase().contains("LISTENING") || !local.ends_with(&format!(":{port}"))
        {
            continue;
        }
        if let Some(pid) = fields.last().and_then(|p| p.parse().ok()) {
            pids.insert(pid);
        }
    }
    let mut owners = Vec::new();
    for pid in pids {
        let name = tasklist_name(pid).unwrap_or_else(|| "process".into());
        owners.push(PortOwner { pid, name });
    }
    Ok(owners)
}

#[cfg(windows)]
fn tasklist_name(pid: u32) -> Option<String> {
    let output = Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let name = text.lines().next()?.split(',').next()?.trim_matches('"');
    (!name.is_empty()).then(|| name.to_string())
}

#[cfg(unix)]
fn terminate(pid: u32, force: bool) -> Result<(), String> {
    let signal = if force { "-KILL" } else { "-TERM" };
    let status = Command::new("kill")
        .args([signal, &pid.to_string()])
        .status()
        .map_err(|err| format!("Could not signal PID {pid}: {err}"))?;
    status
        .success()
        .then_some(())
        .ok_or_else(|| format!("Could not signal PID {pid}."))
}

#[cfg(windows)]
fn terminate(pid: u32, _force: bool) -> Result<(), String> {
    let status = Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .status()
        .map_err(|err| format!("Could not terminate PID {pid}: {err}"))?;
    status
        .success()
        .then_some(())
        .ok_or_else(|| format!("Could not terminate PID {pid}."))
}
