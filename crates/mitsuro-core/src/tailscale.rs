//! Tailscale integration for network access
//!
//! Detects Tailscale, resolves device URLs, and manages `tailscale serve`
//! for exposing the Mitsuro server with automatic HTTPS on the tailnet.
//!
//! Uses HTTPS port 8443 to avoid clashing with other services that may
//! already be using the default port 443 on the same machine.

use anyhow::{Context, Result};
use serde::Deserialize;
use std::process::Command;

/// Dedicated HTTPS port for Mitsuro on Tailscale.
/// Tailscale supports 443, 8443, and 10000. We use 8443 to avoid
/// clashing with other services on the default 443.
const TAILSCALE_HTTPS_PORT: u16 = 8443;

#[derive(Debug, Clone)]
pub struct TailscaleInfo {
    pub dns_name: String,
    pub tailnet_name: String,
    pub online: bool,
}

/// Outcome of attempting to configure Tailscale serve for Mitsuro.
#[derive(Debug, Clone)]
pub enum TailscaleServeSetup {
    NotInstalled,
    Offline,
    Configured { url: String },
    PermissionDenied { url: String, detail: String },
    Failed { detail: String },
}

/// Verified state of the local `tailscale serve` HTTPS:8443 mapping.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TailscaleServeState {
    /// HTTPS:8443 is actively proxying `/` to `target_port`.
    Active { target_port: u16 },
    /// Tailscale is installed, but HTTPS:8443 is not configured to proxy `/`.
    NotConfigured,
    /// `tailscale serve status --json` could not be queried or parsed.
    Unavailable(String),
}

#[derive(Deserialize)]
struct TailscaleStatus {
    #[serde(rename = "Self")]
    self_node: Option<SelfNode>,
    #[serde(rename = "CurrentTailnet")]
    current_tailnet: Option<TailnetInfo>,
}

#[derive(Deserialize)]
struct SelfNode {
    #[serde(rename = "DNSName")]
    dns_name: String,
    #[serde(rename = "Online")]
    online: bool,
}

#[derive(Deserialize)]
struct TailnetInfo {
    #[serde(rename = "Name")]
    name: String,
}

/// Check if the `tailscale` CLI is available on PATH.
pub fn is_installed() -> bool {
    which::which("tailscale").is_ok()
}

/// Get current Tailscale device info by running `tailscale status --json`.
pub fn device_info() -> Result<TailscaleInfo> {
    let output = Command::new("tailscale")
        .args(["status", "--json"])
        .output()
        .context("Failed to run `tailscale status --json`")?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        anyhow::bail!("tailscale status failed: {}", stderr.trim());
    }

    let status: TailscaleStatus =
        serde_json::from_slice(&output.stdout).context("Failed to parse tailscale status JSON")?;

    let self_node = status
        .self_node
        .context("No self node in tailscale status")?;

    let tailnet = status
        .current_tailnet
        .context("No tailnet info in tailscale status")?;

    // DNSName comes with trailing dot, strip it
    let dns_name = self_node.dns_name.trim_end_matches('.').to_string();

    Ok(TailscaleInfo {
        dns_name,
        tailnet_name: tailnet.name,
        online: self_node.online,
    })
}

/// Get the HTTPS URL for Mitsuro on the tailnet (port 8443).
pub fn device_url(_port: u16) -> Result<String> {
    let info = device_info()?;
    if !info.online {
        anyhow::bail!("Tailscale is installed but this device is offline");
    }
    Ok(format!(
        "https://{}:{}",
        info.dns_name, TAILSCALE_HTTPS_PORT
    ))
}

/// Run `tailscale serve --bg --https 8443 <port>` to expose on a dedicated HTTPS port.
///
/// Uses port 8443 so Mitsuro doesn't clash with other services on port 443.
pub fn serve(port: u16) -> Result<()> {
    let output = Command::new("tailscale")
        .args([
            "serve",
            "--bg",
            "--https",
            &TAILSCALE_HTTPS_PORT.to_string(),
            &port.to_string(),
        ])
        .output()
        .context("Failed to run `tailscale serve`")?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        anyhow::bail!("tailscale serve failed: {}", stderr.trim());
    }

    tracing::info!(
        "Tailscale serve configured: HTTPS:{} → localhost:{}",
        TAILSCALE_HTTPS_PORT,
        port
    );
    Ok(())
}

/// Stop `tailscale serve` for the mitsuro HTTPS port.
pub fn serve_stop(_port: u16) -> Result<()> {
    let output = Command::new("tailscale")
        .args(["serve", "--https", &TAILSCALE_HTTPS_PORT.to_string(), "off"])
        .output()
        .context("Failed to run `tailscale serve off`")?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        tracing::warn!("tailscale serve off failed: {}", stderr.trim());
    }

    Ok(())
}

/// Query `tailscale serve status --json` to verify whether HTTPS:8443 is
/// actively proxying `/` and which local port it targets.
pub fn active_serve_state() -> TailscaleServeState {
    let output = match Command::new("tailscale")
        .args(["serve", "status", "--json"])
        .output()
    {
        Ok(out) => out,
        Err(err) => return TailscaleServeState::Unavailable(err.to_string()),
    };

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return TailscaleServeState::Unavailable(if stderr.is_empty() {
            format!("tailscale serve status exited with {}", output.status)
        } else {
            stderr
        });
    }

    parse_serve_status_json(&String::from_utf8_lossy(&output.stdout))
}

/// Parse `tailscale serve status --json` output for our HTTPS:8443 proxy mapping.
pub fn parse_serve_status_json(raw: &str) -> TailscaleServeState {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "{}" {
        return TailscaleServeState::NotConfigured;
    }
    let parsed: serde_json::Value = match serde_json::from_str(trimmed) {
        Ok(value) => value,
        Err(err) => return TailscaleServeState::Unavailable(err.to_string()),
    };
    let Some(web) = parsed.get("Web").and_then(|v| v.as_object()) else {
        return TailscaleServeState::NotConfigured;
    };
    let suffix = format!(":{TAILSCALE_HTTPS_PORT}");
    for (host_port, config) in web {
        if !host_port.ends_with(&suffix) {
            continue;
        }
        let Some(proxy) = config
            .get("Handlers")
            .and_then(|h| h.get("/"))
            .and_then(|root| root.get("Proxy"))
            .and_then(|p| p.as_str())
        else {
            continue;
        };
        if let Some(port) = extract_proxy_port(proxy) {
            return TailscaleServeState::Active { target_port: port };
        }
    }
    TailscaleServeState::NotConfigured
}

fn extract_proxy_port(proxy: &str) -> Option<u16> {
    let trimmed = proxy.trim().trim_end_matches('/');
    if let Ok(port) = trimmed.parse::<u16>() {
        return Some(port);
    }
    let without_scheme = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("https://"))
        .unwrap_or(trimmed);
    let authority = without_scheme.split('/').next().unwrap_or(without_scheme);
    let (_, port_str) = authority.rsplit_once(':')?;
    port_str.parse::<u16>().ok()
}

/// Full Tailscale setup: detect, expose on port 8443, return URL.
pub fn setup_tailscale_serve(port: u16) -> TailscaleServeSetup {
    if !is_installed() {
        return TailscaleServeSetup::NotInstalled;
    }

    match device_info() {
        Ok(info) if !info.online => TailscaleServeSetup::Offline,
        Ok(info) => {
            let url = format!("https://{}:{}", info.dns_name, TAILSCALE_HTTPS_PORT);
            match serve(port) {
                Ok(_) => TailscaleServeSetup::Configured { url },
                Err(e) => {
                    let detail = e.to_string();
                    if is_permission_denied(&detail) {
                        TailscaleServeSetup::PermissionDenied { url, detail }
                    } else {
                        TailscaleServeSetup::Failed { detail }
                    }
                }
            }
        }
        Err(e) => TailscaleServeSetup::Failed {
            detail: format!("Tailscale detection failed: {}", e),
        },
    }
}

pub(crate) fn is_permission_denied(detail: &str) -> bool {
    let lower = detail.to_ascii_lowercase();
    lower.contains("access denied")
        || lower.contains("serve config denied")
        || lower.contains("--operator")
        || lower.contains("sudo tailscale serve")
        || lower.contains("must be root, or be an operator")
        || lower.contains("401 unauthorized")
}

pub(crate) fn command_contains_serve(command: &str) -> bool {
    let Ok(tokens) = shell_words::split(&command.to_ascii_lowercase()) else {
        return false;
    };

    tokens.iter().enumerate().any(|(index, token)| {
        std::path::Path::new(token)
            .file_name()
            .and_then(|name| name.to_str())
            == Some("tailscale")
            && tokens.get(index + 1).map(String::as_str) == Some("serve")
    })
}

#[cfg(test)]
mod tests {
    use super::{
        command_contains_serve, is_permission_denied, parse_serve_status_json, TailscaleServeState,
    };

    #[test]
    fn parses_tailscale_serve_status_json_for_port_8443() {
        let configured = r#"{
            "Web": {
                "honey-1.taila8563f.ts.net:5173": {
                    "Handlers": { "/": { "Proxy": "http://127.0.0.1:5173" } }
                },
                "honey-1.taila8563f.ts.net:8443": {
                    "Handlers": { "/": { "Proxy": "http://127.0.0.1:3000" } }
                }
            }
        }"#;
        assert_eq!(
            parse_serve_status_json(configured),
            TailscaleServeState::Active { target_port: 3000 }
        );

        let wrong_port = r#"{
            "Web": {
                "honey-1.taila8563f.ts.net:8443": {
                    "Handlers": { "/": { "Proxy": "http://localhost:3001" } }
                }
            }
        }"#;
        assert_eq!(
            parse_serve_status_json(wrong_port),
            TailscaleServeState::Active { target_port: 3001 }
        );

        let missing = r#"{
            "Web": {
                "honey-1.taila8563f.ts.net:5173": {
                    "Handlers": { "/": { "Proxy": "http://127.0.0.1:3000" } }
                }
            }
        }"#;
        assert_eq!(
            parse_serve_status_json(missing),
            TailscaleServeState::NotConfigured
        );
        assert_eq!(
            parse_serve_status_json("{}"),
            TailscaleServeState::NotConfigured
        );
    }

    #[test]
    fn detects_tailscale_permission_denied_messages() {
        assert!(is_permission_denied(
            "tailscale serve failed: Access denied: serve config denied"
        ));
        assert!(is_permission_denied(
            "use 'sudo tailscale set --operator=$USER' once"
        ));
        assert!(is_permission_denied(
            "sending serve config: 401 Unauthorized: must be root, or be an operator and able to run 'sudo tailscale' to serve a path"
        ));
        assert!(!is_permission_denied(
            "tailscale serve failed: connection timeout"
        ));
    }

    #[test]
    fn detects_tailscale_serve_in_compound_commands() {
        assert!(command_contains_serve(
            "echo before; tailscale serve --bg --https=9443 http://127.0.0.1:5180; echo after"
        ));
        assert!(command_contains_serve("/usr/bin/tailscale serve status"));
        assert!(!command_contains_serve("echo 'tailscale serve --bg 3000'"));
        assert!(!command_contains_serve("tailscale status"));
    }
}
