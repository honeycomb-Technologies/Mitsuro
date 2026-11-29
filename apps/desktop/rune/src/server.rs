//! Local `mitsuro serve` discovery, graceful version upgrade, and detached auto-start
//! for the Rune desktop client.
//!
//! Keeps the desktop binary strictly decoupled from `mitsuro-core` / `mitsuro-server`:
//! it probes `MITSURO_SERVER_URL`, falls back to `~/.mitsuro/server.pid` + `GET /health`
//! (and default loopback `:3000`), upgrades an idle strictly-older local daemon when a
//! newer bundled `mitsuro` binary is available, and otherwise spawns
//! `mitsuro serve --desktop-managed` detached in its own session.

use std::fs::OpenOptions;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use serde::Deserialize;

const HEALTH_IDENTITY: &str = "mitsuro-server";
const DEFAULT_LOCAL_PORT: u16 = 3000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PidRecord {
    pub pid: u32,
    pub port: u16,
}

#[derive(Debug, Clone, Deserialize)]
pub struct HealthInfo {
    pub status: String,
    #[serde(default)]
    pub identity: Option<String>,
    #[serde(default)]
    pub pid: Option<u32>,
    #[serde(default)]
    pub version: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ServerStatusProbe {
    #[serde(default)]
    active_agent_streams: usize,
}

/// Returns `true` when `url` targets the local loopback interface.
pub fn is_local_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("http://127.0.0.1")
        || lower.starts_with("http://localhost")
        || lower.starts_with("http://[::1]")
        || lower.starts_with("https://127.0.0.1")
        || lower.starts_with("https://localhost")
        || lower.starts_with("https://[::1]")
}

/// Parse a `MAJOR.MINOR.PATCH` version string (ignoring optional leading `v` or prerelease/build tags).
pub fn parse_semver(version: &str) -> Option<(u64, u64, u64)> {
    let cleaned = version.trim().strip_prefix('v').unwrap_or(version.trim());
    let core = cleaned.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    Some((major, minor, patch))
}

/// Returns `true` when `running` is strictly older than `expected`.
pub fn is_server_version_older(running: &str, expected: &str) -> bool {
    match (parse_semver(running), parse_semver(expected)) {
        (Some(run), Some(exp)) => run < exp,
        _ => false,
    }
}

/// Extract a semver token from `mitsuro --version` output (e.g. `"mitsuro 0.11.0\n"`).
pub fn parse_cli_version_output(output: &str) -> Option<String> {
    output
        .split_whitespace()
        .find(|token| parse_semver(token).is_some())
        .map(|token| token.trim_start_matches('v').to_string())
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

fn autostart_log_path() -> Option<PathBuf> {
    dirs::home_dir().map(|h| {
        h.join(".mitsuro")
            .join("logs")
            .join("mitsuro-serve-autostart.log")
    })
}

fn open_autostart_stderr() -> Stdio {
    let Some(path) = autostart_log_path() else {
        return Stdio::null();
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map(Stdio::from)
        .unwrap_or_else(|_| Stdio::null())
}

/// Resolve an already-running Mitsuro server URL, gracefully upgrading an idle older
/// local daemon when a newer binary is installed, or auto-starting a local loopback daemon.
pub async fn resolve_or_autostart_server(client: &reqwest::Client) -> Result<String> {
    if let Ok(env_url) = std::env::var("MITSURO_SERVER_URL") {
        let trimmed = env_url.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.trim_end_matches('/').to_string());
        }
    }

    if let Some((url, health)) = probe_local_server(client).await {
        if let Some(ref running_ver) = health.version {
            if is_server_version_older(running_ver, env!("CARGO_PKG_VERSION")) {
                if let Some(upgraded) =
                    try_auto_upgrade_idle_server(client, &url, &health, running_ver).await
                {
                    return Ok(upgraded);
                }
            }
        }
        return Ok(url);
    }

    spawn_managed_server()?;
    wait_for_local_server(client, Duration::from_secs(6)).await
}

/// Gracefully restart the local Mitsuro server when no agent runs are actively streaming.
pub async fn restart_local_server(client: &reqwest::Client, current_url: &str) -> Result<String> {
    if !is_local_url(current_url) {
        bail!("Restart is only supported for local loopback servers.");
    }

    if let Some(active) = fetch_active_agent_streams(client, current_url).await {
        if active > 0 {
            bail!(
                "Cannot restart server while {active} active agent {} streaming. Wait for completion or cancel first.",
                if active == 1 { "run is" } else { "runs are" }
            );
        }
    }

    if is_systemd_serve_active() {
        tracing::info!("Restarting systemd user unit mitsuro-serve.service");
        let status = tokio::process::Command::new("systemctl")
            .args(["--user", "restart", "mitsuro-serve.service"])
            .status()
            .await
            .context("running `systemctl --user restart mitsuro-serve.service`")?;
        if !status.success() {
            bail!("`systemctl --user restart mitsuro-serve.service` exited with {status}");
        }
        return wait_for_local_server(client, Duration::from_secs(8)).await;
    }

    let running_pid = fetch_health(client, current_url)
        .await
        .and_then(|h| h.pid)
        .or_else(|| default_pid_path().and_then(|p| read_pid_record(&p).map(|r| r.pid)));

    if let Some(pid) = running_pid {
        tracing::info!(pid, "Sending SIGTERM to local mitsuro server for restart");
        if !stop_pid_gracefully(pid, Duration::from_secs(5)).await {
            bail!(
                "Local mitsuro server (PID {pid}) did not exit within 5s after SIGTERM; aborting restart."
            );
        }
    }

    spawn_managed_server()?;
    wait_for_local_server(client, Duration::from_secs(8)).await
}

async fn try_auto_upgrade_idle_server(
    client: &reqwest::Client,
    url: &str,
    health: &HealthInfo,
    running_version: &str,
) -> Option<String> {
    let active = fetch_active_agent_streams(client, url).await?;
    if active > 0 {
        tracing::info!(
            running_version,
            desktop_version = env!("CARGO_PKG_VERSION"),
            active_agent_streams = active,
            "Deferring automatic local server upgrade while agent streams are active"
        );
        return None;
    }

    if is_systemd_serve_active() {
        let systemd_bin = systemd_serve_binary_path()?;
        let candidate_ver = binary_version(&systemd_bin)?;
        if !is_server_version_older(running_version, &candidate_ver) {
            return None;
        }
        tracing::info!(
            running_version,
            candidate_ver,
            "Upgrading idle systemd mitsuro-serve.service to newer installed binary"
        );
        let status = tokio::process::Command::new("systemctl")
            .args(["--user", "restart", "mitsuro-serve.service"])
            .status()
            .await
            .ok()?;
        if !status.success() {
            return None;
        }
        return wait_for_local_server(client, Duration::from_secs(6))
            .await
            .ok();
    }

    let candidate_bin = find_mitsuro_binary();
    let candidate_ver = binary_version(&candidate_bin)?;
    if !is_server_version_older(running_version, &candidate_ver) {
        return None;
    }

    let pid = health
        .pid
        .or_else(|| default_pid_path().and_then(|p| read_pid_record(&p).map(|r| r.pid)))?;
    tracing::info!(
        pid,
        running_version,
        candidate_ver,
        binary = %candidate_bin.display(),
        "Gracefully upgrading idle local mitsuro server to newer binary"
    );
    if !stop_pid_gracefully(pid, Duration::from_secs(5)).await {
        tracing::warn!(
            pid,
            "Older local server did not exit within 5s; keeping existing connection"
        );
        return None;
    }
    if let Err(err) = spawn_managed_server() {
        tracing::warn!(%err, "Failed to spawn upgraded local mitsuro server");
        return None;
    }
    wait_for_local_server(client, Duration::from_secs(6))
        .await
        .ok()
}

async fn wait_for_local_server(client: &reqwest::Client, timeout: Duration) -> Result<String> {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if let Some((url, _)) = probe_local_server(client).await {
            return Ok(url);
        }
        tokio::time::sleep(Duration::from_millis(140)).await;
    }

    Err(anyhow!(
        "Timed out waiting for local `mitsuro serve` to become healthy"
    ))
}

async fn probe_local_server(client: &reqwest::Client) -> Option<(String, HealthInfo)> {
    if let Some(pid_path) = default_pid_path() {
        if let Some(record) = read_pid_record(&pid_path) {
            let url = format!("http://127.0.0.1:{}", record.port);
            if let Some(health) = fetch_health(client, &url).await {
                return Some((url, health));
            }
        }
    }

    let fallback_url = format!("http://127.0.0.1:{DEFAULT_LOCAL_PORT}");
    fetch_health(client, &fallback_url)
        .await
        .map(|health| (fallback_url, health))
}

fn read_pid_record(path: &Path) -> Option<PidRecord> {
    let text = std::fs::read_to_string(path).ok()?;
    parse_pid_file(&text)
}

async fn fetch_health(client: &reqwest::Client, base_url: &str) -> Option<HealthInfo> {
    let resp = client
        .get(format!("{base_url}/health"))
        .timeout(Duration::from_millis(900))
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let body = resp.json::<HealthInfo>().await.ok()?;
    if body.status == "ok"
        && body
            .identity
            .as_deref()
            .is_none_or(|id| id == HEALTH_IDENTITY)
    {
        Some(body)
    } else {
        None
    }
}

async fn fetch_active_agent_streams(client: &reqwest::Client, base_url: &str) -> Option<usize> {
    let resp = client
        .get(format!("{base_url}/api/server/status"))
        .timeout(Duration::from_millis(900))
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    resp.json::<ServerStatusProbe>()
        .await
        .ok()
        .map(|status| status.active_agent_streams)
}

fn is_systemd_serve_active() -> bool {
    #[cfg(target_os = "linux")]
    {
        std::process::Command::new("systemctl")
            .args(["--user", "is-active", "--quiet", "mitsuro-serve.service"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

fn systemd_serve_binary_path() -> Option<PathBuf> {
    let path = dirs::home_dir()?
        .join(".local")
        .join("bin")
        .join(".mitsuro-current")
        .join("mitsuro");
    path.is_file().then_some(path)
}

fn binary_version(bin: &Path) -> Option<String> {
    let output = std::process::Command::new(bin)
        .arg("--version")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_cli_version_output(&stdout)
}

#[cfg(unix)]
async fn stop_pid_gracefully(pid: u32, timeout: Duration) -> bool {
    if pid <= 1 || pid > i32::MAX as u32 || pid == std::process::id() {
        return false;
    }
    // SAFETY: `pid` is bounded to valid positive i32 and is not our own PID.
    let rc = unsafe { libc::kill(pid as i32, libc::SIGTERM) };
    if rc != 0 {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::ESRCH) {
            return true;
        }
        return false;
    }

    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        // SAFETY: signal 0 probes process existence without delivering a signal.
        let alive = unsafe { libc::kill(pid as i32, 0) == 0 };
        if !alive {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    false
}

#[cfg(not(unix))]
async fn stop_pid_gracefully(_pid: u32, _timeout: Duration) -> bool {
    false
}

fn spawn_managed_server() -> Result<()> {
    let bin = find_mitsuro_binary();
    let mut cmd = std::process::Command::new(&bin);
    cmd.args(["serve", "--desktop-managed"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(open_autostart_stderr());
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

    #[test]
    fn compares_server_semver_versions_accurately() {
        assert!(is_server_version_older("0.10.1", "0.11.0"));
        assert!(is_server_version_older("0.9.23", "0.10.1"));
        assert!(is_server_version_older("v0.10.1", "0.11.0-rc.1"));
        assert!(!is_server_version_older("0.11.0", "0.11.0"));
        assert!(!is_server_version_older("0.11.1", "0.11.0"));
        assert!(!is_server_version_older("invalid", "0.11.0"));
    }

    #[test]
    fn extracts_version_from_cli_version_output() {
        assert_eq!(
            parse_cli_version_output("mitsuro 0.11.0\n"),
            Some("0.11.0".to_string())
        );
        assert_eq!(
            parse_cli_version_output("mitsuro v0.10.1 (abc1234)"),
            Some("0.10.1".to_string())
        );
        assert_eq!(parse_cli_version_output("no version here"), None);
    }

    #[test]
    fn detects_local_loopback_urls_only() {
        assert!(is_local_url("http://127.0.0.1:3000"));
        assert!(is_local_url("http://localhost:3000"));
        assert!(is_local_url("http://[::1]:3000"));
        assert!(!is_local_url("https://honey-1.example.ts.net:8443"));
        assert!(!is_local_url("http://100.85.217.56:3000"));
    }
}
