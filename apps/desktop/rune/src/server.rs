//! Local `mitsuro serve` discovery and detached auto-start for the Rune desktop client.
//!
//! Keeps the desktop binary strictly decoupled from `mitsuro-core` / `mitsuro-server`:
//! it probes `MITSURO_SERVER_URL`, falls back to `~/.mitsuro/server.pid` + `GET /health`,
//! and if no daemon is running spawns `mitsuro serve --desktop-managed`.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use serde::Deserialize;

const HEALTH_IDENTITY: &str = "mitsuro-server";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PidRecord {
    pub pid: u32,
    pub port: u16,
}

#[derive(Debug, Deserialize)]
struct HealthResponse {
    status: String,
    identity: Option<String>,
}

/// Parse `~/.mitsuro/server.pid` content (`"<pid>\n<port>"` or `"<pid>:<port>"`).
pub fn parse_pid_file(contents: &str) -> Option<PidRecord> {
    let trimmed = contents.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some((pid_str, port_str)) = trimmed.split_once(':') {
        return Some(PidRecord {
            pid: pid_str.trim().parse().ok()?,
            port: port_str.trim().parse().ok()?,
        });
    }
    let mut lines = trimmed.lines().map(str::trim).filter(|l| !l.is_empty());
    let pid = lines.next()?.parse().ok()?;
    let port = lines.next()?.parse().ok()?;
    Some(PidRecord { pid, port })
}

fn default_pid_path() -> Option<PathBuf> {
    dirs::home_dir().map(|h| h.join(".mitsuro").join("server.pid"))
}

/// Resolve an already-running Mitsuro server URL, or auto-start a local loopback daemon.
pub async fn resolve_or_autostart_server(client: &reqwest::Client) -> Result<String> {
    if let Ok(env_url) = std::env::var("MITSURO_SERVER_URL") {
        let trimmed = env_url.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.trim_end_matches('/').to_string());
        }
    }

    if let Some(url) = probe_pid_server(client).await {
        return Ok(url);
    }

    spawn_managed_server()?;

    let deadline = Instant::now() + Duration::from_secs(6);
    while Instant::now() < deadline {
        if let Some(url) = probe_pid_server(client).await {
            return Ok(url);
        }
        tokio::time::sleep(Duration::from_millis(140)).await;
    }

    Err(anyhow!(
        "Timed out waiting for local `mitsuro serve` to become healthy"
    ))
}

async fn probe_pid_server(client: &reqwest::Client) -> Option<String> {
    let pid_path = default_pid_path()?;
    let record = read_pid_record(&pid_path)?;
    let url = format!("http://127.0.0.1:{}", record.port);
    if check_health(client, &url).await {
        Some(url)
    } else {
        None
    }
}

fn read_pid_record(path: &Path) -> Option<PidRecord> {
    let text = std::fs::read_to_string(path).ok()?;
    parse_pid_file(&text)
}

async fn check_health(client: &reqwest::Client, base_url: &str) -> bool {
    let Ok(resp) = client
        .get(format!("{base_url}/health"))
        .timeout(Duration::from_millis(900))
        .send()
        .await
    else {
        return false;
    };
    if !resp.status().is_success() {
        return false;
    }
    let Ok(body) = resp.json::<HealthResponse>().await else {
        return false;
    };
    body.status == "ok"
        && body
            .identity
            .as_deref()
            .is_none_or(|id| id == HEALTH_IDENTITY)
}

fn spawn_managed_server() -> Result<()> {
    let bin = find_mitsuro_binary();
    let mut cmd = std::process::Command::new(&bin);
    cmd.args(["serve", "--desktop-managed"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    detach_daemon_command(&mut cmd);
    cmd.spawn()
        .with_context(|| format!("spawning `{}` serve --desktop-managed", bin.display()))?;
    Ok(())
}

#[cfg(unix)]
fn detach_daemon_command(cmd: &mut std::process::Command) {
    use std::os::unix::process::CommandExt;
    // SAFETY: `setsid()` is async-signal-safe and places the spawned server
    // in its own session so closing the desktop app or parent terminal cannot
    // tear down the shared server via SIGHUP.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

#[cfg(windows)]
fn detach_daemon_command(cmd: &mut std::process::Command) {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
}

#[cfg(not(any(unix, windows)))]
fn detach_daemon_command(_cmd: &mut std::process::Command) {}

fn find_mitsuro_binary() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sibling = dir.join(if cfg!(windows) {
                "mitsuro.exe"
            } else {
                "mitsuro"
            });
            if sibling.is_file() {
                return sibling;
            }
        }
    }
    PathBuf::from("mitsuro")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_colon_and_multiline_pid_records() {
        assert_eq!(
            parse_pid_file("12345:4193\n"),
            Some(PidRecord {
                pid: 12345,
                port: 4193
            })
        );
        assert_eq!(
            parse_pid_file("9981\n4200\n"),
            Some(PidRecord {
                pid: 9981,
                port: 4200
            })
        );
        assert_eq!(parse_pid_file("invalid"), None);
    }
}
