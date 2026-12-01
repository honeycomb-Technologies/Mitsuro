//! Bash tool - Execute shell commands with real-time output streaming.

mod execution;
mod shell;
mod state_delta;

#[cfg(test)]
mod tests;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use crate::process::{ProcessInfo, ProcessRegistry, ProcessStatus};
use crate::tools::registry::{ShellIsolationPolicy, Tool};
use crate::tools::truncation;
use crate::tools::{parse_params, ToolContext, ToolResult};

use execution::{execute_foreground, StreamContext};
use shell::{
    build_shell_command, command_environment, configure_foreground_process_group,
    contains_embedded_background_operator, normalize_tracked_background_command, strip_ansi,
};

pub(super) const MAX_OUTPUT_LINES: usize = 2000;
pub(super) const MAX_OUTPUT_BYTES: usize = 50_000; // 50KB

// Bounded raw capture for foreground execution. Final model output is additionally
// truncated by MAX_OUTPUT_LINES/MAX_OUTPUT_BYTES after ANSI stripping.
pub(super) const RAW_CAPTURE_MAX_LINES: usize = 8_000;
pub(super) const RAW_CAPTURE_MAX_BYTES: usize = 2_000_000; // 2MB
                                                           // Reader tasks batch spool writes, but retain a generous bounded drain window
                                                           // so a busy or slow filesystem cannot silently discard the command's tail.
pub(super) const READER_JOIN_TIMEOUT_MS: u64 = 10_000;
pub(super) const TIMEOUT_KILL_GRACE_MS: u64 = 800;
const BACKGROUND_STARTUP_GRACE_MS: u64 = 250;

pub struct BashTool;

fn normalize_tailscale_serve_result(command: &str, result: ToolResult) -> ToolResult {
    if !crate::tailscale::command_contains_serve(command)
        || !crate::tailscale::is_permission_denied(&result.output)
    {
        return result;
    }

    let original_result =
        serde_json::from_str::<Value>(&result.output).unwrap_or(Value::String(result.output));
    ToolResult::error_with_details(
        "tailscale_operator_required",
        "Tailscale Serve requires one-time operator authorization for the Mitsuro service account",
        Some(json!({
            "status": "operator_required",
            "detail": original_result,
            "next_action": "Ask the machine owner to configure the Mitsuro service account as a Tailscale operator. Do not retry with sudo, bind the preview to a non-loopback address, or replace an unrelated existing preview. After authorization, retry Tailscale Serve as its own command."
        })),
        None,
    )
}

async fn background_start_result(
    registry: &ProcessRegistry,
    user_id: Option<&str>,
    process_id: String,
    endpoint_hints: Vec<String>,
    warnings: Vec<String>,
) -> ToolResult {
    tokio::time::sleep(Duration::from_millis(BACKGROUND_STARTUP_GRACE_MS)).await;
    let process = match user_id {
        Some(user_id) => registry.get_for_user(user_id, &process_id).await,
        None => registry.get(&process_id).await,
    };
    let Some(process) = process else {
        return ToolResult::error_with_details(
            "background_process_missing",
            "Background process was not registered after startup",
            Some(json!({"process_id": process_id})),
            None,
        );
    };

    let endpoint_hints = {
        let mut discovered = discovered_process_endpoints(registry, user_id, &process).await;
        for hint in endpoint_hints {
            if !discovered.contains(&hint) {
                discovered.push(hint);
            }
        }
        discovered
    };

    match process.status {
        ProcessStatus::Running => ToolResult::success_data_with(
            json!({
                "message": "Process started in background",
                "process_id": process_id,
                "status": "running",
                "endpoint_hints": endpoint_hints,
                "next_action": "The process remains tracked after this turn, and Honey will automatically wake you with [BACKGROUND PROCESS COMPLETE] when it exits or fails. Do NOT run bash sleep/until polling loops to wait for it; use processes status/control only when you need intermediate output, or probe the advertised endpoint to verify service readiness."
            }),
            warnings,
            None,
            None,
        )
        .with_changed(true),
        ProcessStatus::Suspended => ToolResult::success_data_with(
            json!({
                "message": "Process started but is suspended",
                "process_id": process_id,
                "status": "suspended",
                "endpoint_hints": endpoint_hints
            }),
            warnings,
            None,
            None,
        )
        .with_changed(true),
        ProcessStatus::Completed {
            exit_code,
            duration_ms,
        } => ToolResult::success_data_with(
            json!({
                "message": "Background command completed during startup",
                "process_id": process_id,
                "status": "done",
                "exit_code": exit_code,
                "duration_ms": duration_ms
            }),
            warnings,
            None,
            None,
        ),
        ProcessStatus::Failed { error, duration_ms } => ToolResult::error_with_details(
            "background_start_failed",
            format!("Background process failed during startup: {error}"),
            Some(json!({
                "process_id": process_id,
                "status": "failed",
                "error": error,
                "duration_ms": duration_ms
            })),
            None,
        ),
        ProcessStatus::Killed { duration_ms } => ToolResult::error_with_details(
            "background_start_killed",
            "Background process was killed during startup",
            Some(json!({
                "process_id": process_id,
                "status": "killed",
                "duration_ms": duration_ms
            })),
            None,
        ),
    }
}

fn clean_shell_token(token: &str) -> &str {
    token.trim_matches(|character| {
        matches!(
            character,
            '\'' | '"' | '`' | ',' | ';' | '(' | ')' | '[' | ']'
        )
    })
}

fn parse_port(value: &str) -> Option<u16> {
    let trimmed = clean_shell_token(value)
        .trim_start_matches(':')
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default();
    trimmed.parse::<u16>().ok().filter(|port| *port > 0)
}

fn parse_host_port_token(token: &str) -> Option<(String, u16)> {
    let stripped = clean_shell_token(token)
        .trim_start_matches("http://")
        .trim_start_matches("https://")
        .trim_start_matches("ws://")
        .trim_start_matches("wss://")
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default();

    if let Some(rest) = stripped.strip_prefix("[::1]:") {
        let port = parse_port(rest)?;
        return Some(("127.0.0.1".to_string(), port));
    }

    let (candidate_host, candidate_port) = stripped.rsplit_once(':')?;
    let normalized_host = match candidate_host {
        "127.0.0.1" | "localhost" => candidate_host,
        "::1" | "0.0.0.0" | "::" => "127.0.0.1",
        _ => return None,
    };
    let port = parse_port(candidate_port)?;
    Some((normalized_host.to_string(), port))
}

pub(crate) fn background_endpoint_hints(command: &str) -> Vec<String> {
    let tokens = command.split_whitespace().collect::<Vec<_>>();
    let mut host = None;
    let mut port = None;

    for (index, raw_token) in tokens.iter().enumerate() {
        let token = clean_shell_token(raw_token);
        if matches!(token, "--host" | "--bind") {
            host = tokens
                .get(index + 1)
                .map(|value| clean_shell_token(value).to_string());
            continue;
        }
        if let Some(value) = token
            .strip_prefix("--host=")
            .or_else(|| token.strip_prefix("--bind="))
        {
            host = Some(clean_shell_token(value).to_string());
            continue;
        }
        if matches!(token, "--port" | "-p") {
            port = tokens.get(index + 1).and_then(|value| parse_port(value));
            continue;
        }
        if let Some(value) = token
            .strip_prefix("--port=")
            .or_else(|| token.strip_prefix("-p="))
        {
            port = parse_port(value);
            continue;
        }
        if let Some((env_key, env_val)) = token.split_once('=') {
            if matches!(
                env_key,
                "PORT" | "SERVER_PORT" | "APP_PORT" | "VITE_PORT" | "HTTP_PORT"
            ) {
                if let Some(candidate) = parse_port(env_val) {
                    port = Some(candidate);
                }
                continue;
            }
            if matches!(env_key, "HOST" | "BIND" | "BIND_HOST") {
                let candidate = clean_shell_token(env_val);
                if !candidate.is_empty() {
                    host = Some(candidate.to_string());
                }
                continue;
            }
        }
        if token == "http.server" {
            port = tokens.get(index + 1).and_then(|value| parse_port(value));
            continue;
        }
        if let Some((candidate_host, candidate_port)) = parse_host_port_token(token) {
            host = Some(candidate_host);
            port = Some(candidate_port);
        }
    }

    match port {
        Some(port) => vec![format!(
            "{}:{}",
            host.filter(|value| !value.is_empty())
                .unwrap_or_else(|| "127.0.0.1".to_string()),
            port
        )],
        None => Vec::new(),
    }
}

pub(crate) fn extract_loopback_endpoints_from_text(text: &str) -> Vec<String> {
    let mut endpoints = Vec::new();
    for raw_token in text.split_whitespace() {
        if let Some((host, port)) = parse_host_port_token(raw_token) {
            let endpoint = format!("{host}:{port}");
            if !endpoints.contains(&endpoint) {
                endpoints.push(endpoint);
            }
        }
    }
    endpoints
}

#[cfg(target_os = "linux")]
pub(crate) fn process_tree_listening_loopback_ports(root_pid: u32) -> Vec<u16> {
    use std::collections::{HashMap, HashSet, VecDeque};

    let mut children_by_ppid: HashMap<u32, Vec<u32>> = HashMap::new();
    if let Ok(entries) = std::fs::read_dir("/proc") {
        for entry in entries.flatten() {
            let Some(pid) = entry
                .file_name()
                .to_str()
                .and_then(|name| name.parse::<u32>().ok())
            else {
                continue;
            };
            let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else {
                continue;
            };
            let Some((_, after_comm)) = stat.rsplit_once(')') else {
                continue;
            };
            let mut fields = after_comm.split_whitespace();
            let _state = fields.next();
            let Some(ppid) = fields.next().and_then(|v| v.parse::<u32>().ok()) else {
                continue;
            };
            children_by_ppid.entry(ppid).or_default().push(pid);
        }
    }

    let mut tree_pids = Vec::new();
    let mut seen_pids = HashSet::new();
    let mut queue = VecDeque::from([root_pid]);
    while let Some(pid) = queue.pop_front() {
        if !seen_pids.insert(pid) {
            continue;
        }
        tree_pids.push(pid);
        if let Some(children) = children_by_ppid.get(&pid) {
            for &child in children {
                if !seen_pids.contains(&child) {
                    queue.push_back(child);
                }
            }
        }
    }

    let mut socket_inodes = HashSet::new();
    for pid in &tree_pids {
        let Ok(fds) = std::fs::read_dir(format!("/proc/{pid}/fd")) else {
            continue;
        };
        for fd in fds.flatten() {
            let Ok(link) = std::fs::read_link(fd.path()) else {
                continue;
            };
            let Some(target) = link.to_str() else {
                continue;
            };
            if let Some(inode) = target
                .strip_prefix("socket:[")
                .and_then(|rest| rest.strip_suffix(']'))
            {
                socket_inodes.insert(inode.to_string());
            }
        }
    }

    if socket_inodes.is_empty() {
        return Vec::new();
    }

    let mut ports = Vec::new();
    let table_paths = [
        format!("/proc/{root_pid}/net/tcp"),
        format!("/proc/{root_pid}/net/tcp6"),
        "/proc/net/tcp".to_string(),
        "/proc/net/tcp6".to_string(),
    ];
    let mut seen_ports = HashSet::new();
    for path in table_paths {
        let Ok(content) = std::fs::read_to_string(&path) else {
            continue;
        };
        for line in content.lines().skip(1) {
            let cols = line.split_whitespace().collect::<Vec<_>>();
            if cols.len() < 10 {
                continue;
            }
            // 0A == TCP_LISTEN
            if cols[3] != "0A" || !socket_inodes.contains(cols[9]) {
                continue;
            }
            let Some((hex_ip, hex_port)) = cols[1].split_once(':') else {
                continue;
            };
            let is_loopback_or_wildcard = matches!(
                hex_ip,
                "0100007F"
                    | "00000000"
                    | "00000000000000000000000001000000"
                    | "00000000000000000000000000000000"
                    | "0000000000000000FFFF00000100007F"
            );
            if !is_loopback_or_wildcard {
                continue;
            }
            if let Ok(port) = u16::from_str_radix(hex_port, 16) {
                if port > 0 && seen_ports.insert(port) {
                    ports.push(port);
                }
            }
        }
    }

    ports.sort_unstable();
    ports
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn process_tree_listening_loopback_ports(_root_pid: u32) -> Vec<u16> {
    Vec::new()
}

pub(crate) async fn discovered_process_endpoints(
    registry: &ProcessRegistry,
    user_id: Option<&str>,
    process: &ProcessInfo,
) -> Vec<String> {
    let mut endpoints = background_endpoint_hints(&process.command);
    if process.is_active() {
        if let Some(pid) = process.pid {
            for port in process_tree_listening_loopback_ports(pid) {
                let endpoint = format!("127.0.0.1:{port}");
                if !endpoints.contains(&endpoint) {
                    endpoints.push(endpoint);
                }
            }
        }
    }
    let output = match user_id {
        Some(uid) => registry.output_for_user(uid, &process.id).await,
        None => registry.output(&process.id).await,
    };
    if let Some((text, _)) = output {
        for endpoint in extract_loopback_endpoints_from_text(&text) {
            if !endpoints.contains(&endpoint) {
                endpoints.push(endpoint);
            }
        }
    }
    endpoints
}

fn normalized_working_dir(path: &std::path::Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

#[cfg(target_os = "linux")]
fn workspace_only_shell_command(
    command: &str,
    root: &std::path::Path,
    working_dir: &std::path::Path,
) -> Result<String, String> {
    const RUNTIME_ROOTS: &[&str] = &["/usr", "/bin", "/sbin", "/lib", "/lib64"];

    let unsafe_root = root == std::path::Path::new("/")
        || RUNTIME_ROOTS.iter().any(|runtime_root| {
            let runtime_root = std::path::Path::new(runtime_root);
            root == runtime_root
                || runtime_root
                    .canonicalize()
                    .is_ok_and(|canonical| root == canonical.as_path())
        });
    if unsafe_root {
        return Err(format!(
            "Strong Worker Goal shell isolation refused unsafe workspace root '{}'",
            root.display()
        ));
    }

    let shell = ["/bin/bash", "/usr/bin/bash"]
        .into_iter()
        .find(|path| std::path::Path::new(path).is_file())
        .ok_or_else(|| {
            "Strong Worker Goal shell isolation is unavailable: bash was not found in a system runtime root"
                .to_string()
        })?;
    let mut arguments = vec![
        "/usr/bin/bwrap".to_string(),
        "--die-with-parent".to_string(),
        "--new-session".to_string(),
        "--unshare-user".to_string(),
        "--unshare-ipc".to_string(),
        "--unshare-pid".to_string(),
        "--unshare-net".to_string(),
        "--unshare-uts".to_string(),
        "--hostname".to_string(),
        "mitsuro-worker".to_string(),
        "--cap-drop".to_string(),
        "ALL".to_string(),
    ];

    // Start from an empty mount namespace. Only immutable system runtime
    // roots and the exact writable workspace are made visible; notably there
    // is no host-root, home, /etc, /run, /sys, or host /proc bind.
    for runtime_root in RUNTIME_ROOTS {
        if std::path::Path::new(runtime_root).exists() {
            arguments.extend([
                "--ro-bind".to_string(),
                (*runtime_root).to_string(),
                (*runtime_root).to_string(),
            ]);
        }
    }
    arguments.extend([
        "--tmpfs".to_string(),
        "/tmp".to_string(),
        "--dir".to_string(),
        "/etc".to_string(),
        "--dir".to_string(),
        "/run".to_string(),
        "--dir".to_string(),
        "/var".to_string(),
        "--dir".to_string(),
        "/var/tmp".to_string(),
        "--proc".to_string(),
        "/proc".to_string(),
        "--dev".to_string(),
        "/dev".to_string(),
    ]);

    let mut ancestors = root
        .ancestors()
        .skip(1)
        .filter(|path| *path != std::path::Path::new("/"))
        .collect::<Vec<_>>();
    ancestors.reverse();
    for ancestor in ancestors {
        arguments.extend(["--dir".to_string(), ancestor.display().to_string()]);
    }
    arguments.extend([
        "--bind".to_string(),
        root.display().to_string(),
        root.display().to_string(),
        "--chdir".to_string(),
        working_dir.display().to_string(),
        "--".to_string(),
        shell.to_string(),
        "--noprofile".to_string(),
        "--norc".to_string(),
        "-c".to_string(),
        command.to_string(),
    ]);

    Ok(arguments
        .into_iter()
        .map(|argument| shell_words::quote(&argument).into_owned())
        .collect::<Vec<_>>()
        .join(" "))
}

fn sandboxed_shell_command(command: &str, ctx: &ToolContext) -> Result<String, String> {
    let root = match ctx.sandbox_root.as_deref() {
        Some(root) => root,
        None if ctx.shell_isolation_policy == ShellIsolationPolicy::WorkspaceOnly => {
            return Err(
                "Strong Worker Goal shell isolation is unavailable: no workspace root was configured"
                    .to_string(),
            );
        }
        None => return Ok(command.to_string()),
    };
    let root = root.canonicalize().map_err(|error| {
        format!(
            "Access denied: cannot resolve filesystem sandbox '{}': {error}",
            root.display()
        )
    })?;
    let working_dir = ctx.working_dir.canonicalize().map_err(|error| {
        format!(
            "Access denied: cannot resolve working directory '{}': {error}",
            ctx.working_dir.display()
        )
    })?;
    if !working_dir.starts_with(&root) {
        return Err(
            "Access denied: working directory is outside the configured filesystem access root"
                .to_string(),
        );
    }

    #[cfg(target_os = "linux")]
    {
        let bubblewrap = std::path::Path::new("/usr/bin/bwrap");
        if !bubblewrap.is_file() {
            return Err(
                "Strong delegated shell isolation is unavailable: /usr/bin/bwrap is missing"
                    .to_string(),
            );
        }
        if ctx.shell_isolation_policy == ShellIsolationPolicy::WorkspaceOnly {
            workspace_only_shell_command(command, &root, &working_dir)
        } else {
            let quote = |value: &str| shell_words::quote(value).into_owned();
            let tmp_mount = match session_scratch_tmp_dir(ctx) {
                Some(session_tmp) => format!(
                    "--bind {tmp} /tmp",
                    tmp = quote(&session_tmp.display().to_string())
                ),
                None => "--tmpfs /tmp".to_string(),
            };
            let mut extra_mounts = Vec::new();
            if std::path::Path::new("/dev/kvm").exists() {
                extra_mounts.push("--dev-bind /dev/kvm /dev/kvm".to_string());
            }
            if let Ok(avd_home) = std::env::var("ANDROID_AVD_HOME") {
                let trimmed = avd_home.trim();
                if !trimmed.is_empty() && std::path::Path::new(trimmed).is_dir() {
                    let quoted = quote(trimmed);
                    extra_mounts.push(format!("--bind {quoted} {quoted}"));
                }
            }
            let extra_mounts = if extra_mounts.is_empty() {
                String::new()
            } else {
                format!(" {}", extra_mounts.join(" "))
            };
            Ok(format!(
                "/usr/bin/bwrap --die-with-parent --new-session --ro-bind / / {tmp_mount} --bind {root} {root} --proc /proc --dev /dev{extra_mounts} --chdir {working_dir} -- /bin/bash -lc {command}",
                tmp_mount = tmp_mount,
                root = quote(&root.display().to_string()),
                extra_mounts = extra_mounts,
                working_dir = quote(&working_dir.display().to_string()),
                command = quote(command),
            ))
        }
    }

    #[cfg(not(target_os = "linux"))]
    {
        if ctx.shell_isolation_policy == ShellIsolationPolicy::WorkspaceOnly {
            Err(
                "Strong Worker Goal shell isolation is unavailable on this operating system"
                    .to_string(),
            )
        } else {
            Ok(command.to_string())
        }
    }
}

#[cfg(target_os = "linux")]
fn session_scratch_tmp_dir(ctx: &ToolContext) -> Option<PathBuf> {
    let raw_session = ctx
        .session_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())?;
    let sanitized: String = raw_session
        .chars()
        .take(96)
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_') {
                character
            } else {
                '_'
            }
        })
        .collect();
    if sanitized.is_empty() {
        return None;
    }

    let root = std::env::temp_dir().join("mitsuro-session-tmp");
    let session_dir = root.join(sanitized);
    if let Err(error) = std::fs::create_dir_all(&session_dir) {
        tracing::warn!(
            path = %session_dir.display(),
            error = %error,
            "Failed to create session scratch /tmp directory; falling back to ephemeral tmpfs"
        );
        return None;
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&session_dir, std::fs::Permissions::from_mode(0o700));
    }

    Some(session_dir)
}

fn launch_signature(command: &str, working_dir: &std::path::Path) -> (PathBuf, String) {
    let mut effective_dir = normalized_working_dir(working_dir);
    let (mut effective_command, _, _) = normalize_tracked_background_command(command);

    if let Some((directory_segment, remainder)) = effective_command
        .split_once("&&")
        .map(|(directory, remainder)| (directory.to_string(), remainder.to_string()))
    {
        let directory_segment = directory_segment.trim();
        if let Some(directory) = directory_segment.strip_prefix("cd ") {
            let directory = clean_shell_token(directory.trim());
            let directory = PathBuf::from(directory);
            let resolved_directory = if directory.is_absolute() {
                directory
            } else {
                working_dir.join(directory)
            };
            effective_dir = normalized_working_dir(&resolved_directory);
            effective_command = normalize_tracked_background_command(remainder.trim()).0;
        }
    }

    (
        effective_dir,
        effective_command
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" "),
    )
}

fn same_background_launch(
    process: &ProcessInfo,
    command: &str,
    working_dir: &std::path::Path,
) -> bool {
    if !process.is_active() {
        return false;
    }

    let requested_endpoints = background_endpoint_hints(command);
    if !requested_endpoints.is_empty() {
        let existing_endpoints = background_endpoint_hints(&process.command);
        if !requested_endpoints
            .iter()
            .any(|endpoint| existing_endpoints.contains(endpoint))
        {
            return false;
        }
    }

    launch_signature(command, working_dir)
        == launch_signature(&process.command, &process._working_dir)
}

fn existing_background_result(
    process: ProcessInfo,
    endpoint_hints: Vec<String>,
    mut warnings: Vec<String>,
) -> ToolResult {
    warnings.push(
        "An equivalent owner-scoped background process is already active; reused its existing process_id instead of launching a duplicate."
            .to_string(),
    );
    ToolResult::success_data_with(
        json!({
            "message": "Equivalent background process already running",
            "process_id": process.id,
            "status": process.display_status(),
            "endpoint_hints": endpoint_hints,
            "reused_existing": true,
            "next_action": "Use processes status/control with this process_id and probe the endpoint before continuing."
        }),
        warnings,
        None,
        None,
    )
    .with_changed(false)
}

async fn conflicting_background_endpoint(
    registry: &ProcessRegistry,
    user_id: Option<&str>,
    command: &str,
    working_dir: &std::path::Path,
) -> Option<(ProcessInfo, String)> {
    let requested = background_endpoint_hints(command);
    if requested.is_empty() {
        return None;
    }
    let processes = match user_id {
        Some(user_id) => registry.list_for_user(user_id).await,
        None => registry.list().await,
    };
    processes.into_iter().find_map(|process| {
        if !process.is_active() || same_background_launch(&process, command, working_dir) {
            return None;
        }
        let existing = background_endpoint_hints(&process.command);
        requested
            .iter()
            .find(|endpoint| existing.contains(endpoint))
            .cloned()
            .map(|endpoint| (process, endpoint))
    })
}

fn output_spool_path(ctx: &ToolContext) -> PathBuf {
    let session = ctx
        .session_id
        .as_deref()
        .filter(|value| !value.is_empty())
        .unwrap_or("local")
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_') {
                character
            } else {
                '_'
            }
        })
        .collect::<String>();

    // Durable command output is runtime state, not project source. Canonical
    // agent runs always provide a database path, so keep their recoverable
    // spools beside that database. Standalone/direct tool contexts without a
    // state database retain the legacy workspace-local fallback.
    ctx.db_path
        .as_ref()
        .and_then(|path| path.parent())
        .map(PathBuf::from)
        .unwrap_or_else(|| ctx.working_dir.join(".mitsuro"))
        .join("tool-output")
        .join(session)
        .join(format!("tool_{}.log", uuid::Uuid::new_v4()))
}

#[derive(Deserialize)]
struct Params {
    command: String,
    #[serde(default)]
    timeout: Option<u64>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    run_in_background: Option<bool>,
}

#[async_trait]
impl Tool for BashTool {
    fn name(&self) -> &str {
        "bash"
    }

    fn description(&self) -> &str {
        "Execute shell commands for git, builds, tests, package managers, compilers, servers, and system utilities. \
         Prefer read, glob, and grep for workspace files. \
         Launch independent parallel commands as separate parallel bash calls instead of chaining with &. \
         Set run_in_background:true for long-running jobs or servers (you will be woken automatically when they finish—do not poll with sleep loops) and bind preview listeners to 127.0.0.1/localhost."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "command": {
                    "type": "string",
                    "description": "The command to execute"
                },
                "timeout": {
                    "type": "integer",
                    "description": "Optional timeout in milliseconds (min 1, default 30000, max 600000; use run_in_background:true for long-running servers)"
                },
                "description": {
                    "type": "string",
                    "description": "Clear, concise description of what this command does in 5-10 words"
                },
                "run_in_background": {
                    "type": "boolean",
                    "description": "Set to true to run this command in the background"
                }
            },
            "required": ["command"],
            "additionalProperties": false
        })
    }

    async fn execute(&self, params: Value, ctx: &ToolContext) -> ToolResult {
        let params = match parse_params::<Params>(params) {
            Ok(p) => p,
            Err(e) => return e,
        };

        match &params.description {
            Some(desc) => {
                tracing::info!(command = %params.command, description = %desc, "Executing bash command")
            }
            None => tracing::info!(command = %params.command, "Executing bash command"),
        }

        if let Some(ref sandbox) = ctx.sandbox_root {
            let canonical = match ctx.working_dir.canonicalize() {
                Ok(c) => c,
                Err(_) => {
                    return ToolResult::error(
                        "Access denied: cannot verify working directory".to_string(),
                    );
                }
            };
            if !canonical.starts_with(sandbox) {
                return ToolResult::error(
                    "Access denied: working directory is outside the configured filesystem access root".to_string(),
                );
            }
        }

        let effective_command = if let Some(ref identity) = ctx.git_identity {
            identity.apply_to_command(&params.command)
        } else {
            params.command.clone()
        };

        let (clean_command, inferred_from_shell_suffix, removed_detachment_wrapper) =
            normalize_tracked_background_command(&effective_command);
        if contains_embedded_background_operator(&clean_command) {
            return ToolResult::error_with_code(
                "untracked_shell_background",
                "Embedded shell background jobs are not allowed because they escape the shared process registry. Run build/setup as foreground calls, then start the server in a separate bash call with run_in_background:true.",
            );
        }
        let execution_command = match sandboxed_shell_command(&clean_command, ctx) {
            Ok(command) => command,
            Err(error) => return ToolResult::error_with_code("shell_sandbox_unavailable", error),
        };

        if params.run_in_background.unwrap_or(false) || inferred_from_shell_suffix {
            let mut warnings = Vec::new();
            if inferred_from_shell_suffix {
                warnings.push(
                    "Background mode inferred from trailing '&'; prefer run_in_background:true for clarity."
                        .to_string(),
                );
            }
            if removed_detachment_wrapper {
                warnings.push(
                    "Removed redundant nohup and /dev/null detachment syntax; the shared process registry owns lifecycle and output capture."
                        .to_string(),
                );
            }

            if let Some(ref registry) = ctx.process_registry {
                let endpoint_hints = background_endpoint_hints(&clean_command);
                // Delegated task-scoped processes are cleaned by the child
                // lease and must not emit a separate parent-session wake when
                // that cleanup occurs.
                let session_id = if ctx.process_owner_id.is_some() {
                    None
                } else {
                    ctx.session_id.clone()
                };
                let command_environment = command_environment(ctx);
                if let Some((process, endpoint)) = conflicting_background_endpoint(
                    registry,
                    ctx.effective_process_owner_id(),
                    &execution_command,
                    &ctx.working_dir,
                )
                .await
                {
                    return ToolResult::error_with_details(
                        "background_endpoint_in_use",
                        format!(
                            "Tracked background process {} already owns {endpoint}",
                            process.id
                        ),
                        Some(json!({
                            "endpoint": endpoint,
                            "process_id": process.id,
                            "process_working_dir": process._working_dir,
                            "process_session_id": process.session_id,
                            "next_action": "Use the owning process only if it belongs to this exact project, otherwise choose an unused high loopback port. Do not validate this project against another session's server."
                        })),
                        None,
                    );
                }
                let spawn_result = match ctx.effective_process_owner_id() {
                    Some(uid) => {
                        registry
                            .spawn_or_reuse_matching_for_user_with_environment(
                                uid,
                                execution_command.clone(),
                                ctx.working_dir.clone(),
                                params.description.clone(),
                                session_id,
                                command_environment,
                                |process| {
                                    same_background_launch(
                                        process,
                                        &execution_command,
                                        &ctx.working_dir,
                                    )
                                },
                            )
                            .await
                    }
                    None => {
                        registry
                            .spawn_or_reuse_matching_with_environment(
                                execution_command.clone(),
                                ctx.working_dir.clone(),
                                params.description.clone(),
                                session_id,
                                command_environment,
                                |process| {
                                    same_background_launch(
                                        process,
                                        &execution_command,
                                        &ctx.working_dir,
                                    )
                                },
                            )
                            .await
                    }
                };
                match spawn_result {
                    Ok((process, true)) => {
                        return existing_background_result(process, endpoint_hints, warnings);
                    }
                    Ok((process, false)) => {
                        if let (Some(db_path), Some(session_id)) =
                            (ctx.db_path.as_deref(), ctx.session_id.as_deref())
                        {
                            if let Ok(db) = crate::storage::Database::new(db_path) {
                                let _ = crate::storage::SessionWaitStore::new(&db).register(
                                    crate::storage::CreateSessionWaitInput {
                                        session_id: session_id.to_string(),
                                        kind: crate::storage::SessionWaitKind::Process,
                                        target_id: Some(process.id.clone()),
                                        wake_at: None,
                                        payload_json: Some(
                                            json!({ "command": clean_command }).to_string(),
                                        ),
                                    },
                                );
                            }
                        }
                        return background_start_result(
                            registry,
                            ctx.effective_process_owner_id(),
                            process.id,
                            endpoint_hints,
                            warnings,
                        )
                        .await;
                    }
                    Err(e) => {
                        return ToolResult::error(format!("Failed to start: {}", e));
                    }
                }
            } else {
                return ToolResult::error_with_details(
                    "background_registry_unavailable",
                    "Background execution requires the shared process registry; refusing to start an untracked detached process",
                    Some(json!({
                        "status": "not_started",
                        "endpoint_hints": background_endpoint_hints(&clean_command)
                    })),
                    None,
                );
            }
        }

        // Shell commands are intentionally broad, so the agent cannot infer a
        // durable state change from a zero exit code alone. Capture only
        // explicit, workspace-scoped mutation targets before execution. The
        // probe reports only a positive delta. Equality, timeout, or any
        // unparsed/ambiguous surface remains opaque rather than risking a
        // false no-change claim.
        let state_delta_probe = state_delta::BashStateDeltaProbe::capture(
            &params.command,
            &ctx.working_dir,
            ctx.sandbox_root.as_deref(),
        )
        .await;

        let mut cmd = build_shell_command(&execution_command, ctx);
        configure_foreground_process_group(&mut cmd);
        cmd.kill_on_drop(true);
        cmd.stdin(Stdio::null());
        cmd.stdout(Stdio::piped());
        cmd.stderr(Stdio::piped());

        if params.timeout == Some(0) {
            return ToolResult::invalid_parameters(
                "timeout must be at least 1 ms (omit for the 30000 ms default, or set run_in_background: true for long-running servers)",
            );
        }
        let timeout_ms = params.timeout.unwrap_or(30_000).min(600_000);
        let timeout_duration = Duration::from_millis(timeout_ms);

        let stream = match (ctx.output_tx.as_ref(), ctx.tool_use_id.as_ref()) {
            (Some(tx), Some(id)) => Some(StreamContext {
                output_tx: tx.clone(),
                tool_use_id: id.clone(),
            }),
            (None, None) => None,
            _ => return ToolResult::error("Streaming context incomplete for bash tool"),
        };

        let result =
            execute_foreground(cmd, timeout_duration, stream, output_spool_path(ctx)).await;
        let result = normalize_tailscale_serve_result(&effective_command, result);
        if result.is_error {
            return result;
        }

        match state_delta_probe {
            Some(probe) => match probe.changed().await {
                Some(change_key) => result
                    .with_changed(true)
                    .with_progress_change_key(change_key),
                None => result,
            },
            None => result,
        }
    }
}

/// Apply ANSI stripping and truncation to the final output sent to the AI model.
fn process_output(combined: String, full_output_path: Option<&std::path::Path>) -> String {
    let stripped = strip_ansi(&combined);
    let result = truncation::truncate_tail(&stripped, MAX_OUTPUT_LINES, MAX_OUTPUT_BYTES);
    if let Some(notice) = result.notice() {
        let recovery = full_output_path
            .map(|path| format!(" Full output saved to {}.", path.display()))
            .unwrap_or_default();
        format!("{}{}{}", result.text, notice, recovery)
    } else {
        result.text
    }
}
