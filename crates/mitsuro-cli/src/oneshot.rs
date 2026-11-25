//! Server-backed one-shot CLI execution (`mitsuro "prompt"`, `mitsuro -p`, `--resume`).
//!
//! Connects to a running `mitsuro serve` instance (or auto-starts a detached
//! loopback `mitsuro serve --desktop-managed` daemon unless `--local` is set),
//! streams SSE events cleanly to stdout/stderr, and supports `--json` NDJSON
//! output for scripting and automation.

use std::io::{self, IsTerminal, Read, Write};
use std::path::PathBuf;
use std::process::Stdio;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use futures::StreamExt;
use serde_json::{json, Value};

use mitsuro_core::paths;
use mitsuro_core::server_instance;
use mitsuro_core::storage::{Database, ProjectStore, SessionManager};
use mitsuro_protocol::ProjectListResponse;

/// Sentinel value produced by `--resume` with no explicit session ID.
pub const RESUME_LATEST_SENTINEL: &str = "__latest__";

#[derive(Debug, Clone)]
pub struct OneShotOptions {
    pub prompt: String,
    pub working_dir: PathBuf,
    pub project: Option<String>,
    pub resume_session_id: Option<String>,
    pub model: Option<String>,
    pub yolo: bool,
    pub local_only: bool,
    pub server_url: Option<String>,
    pub json_output: bool,
}

/// Resolve the prompt from positional args and/or piped stdin.
pub fn resolve_prompt(explicit_prompt: Option<String>, print_mode: bool) -> Result<Option<String>> {
    let mut stdin_text = String::new();
    let stdin_piped = !io::stdin().is_terminal();
    if stdin_piped && (explicit_prompt.is_some() || print_mode) {
        io::stdin()
            .read_to_string(&mut stdin_text)
            .context("reading piped stdin")?;
    }
    let stdin_trimmed = stdin_text.trim();
    match (explicit_prompt, stdin_trimmed.is_empty()) {
        (Some(prompt), true) => Ok(Some(prompt)),
        (Some(prompt), false) => Ok(Some(format!("{prompt}\n\n{stdin_trimmed}"))),
        (None, false) => Ok(Some(stdin_trimmed.to_string())),
        (None, true) => {
            if print_mode {
                anyhow::bail!("--print (-p) requires a prompt argument or piped stdin");
            }
            Ok(None)
        }
    }
}

/// Execute a one-shot prompt, preferring the running/auto-started `mitsuro serve`
/// server unless `--local` is explicitly requested.
pub async fn run(opts: OneShotOptions) -> Result<()> {
    if !opts.local_only {
        match resolve_or_autostart_server(opts.server_url.as_deref()).await {
            Ok(base_url) => return run_against_server(&base_url, &opts).await,
            Err(err) => {
                if opts.server_url.is_some() {
                    return Err(err);
                }
                eprintln!("mitsuro: server unavailable ({err}), falling back to --local mode");
            }
        }
    }

    run_local_fallback(&opts).await
}

async fn resolve_or_autostart_server(explicit_url: Option<&str>) -> Result<String> {
    if let Some(url) = explicit_url.map(str::trim).filter(|u| !u.is_empty()) {
        return Ok(url.trim_end_matches('/').to_string());
    }
    if let Ok(env_url) = mitsuro_core::identity::env_var("MITSURO_SERVER_URL") {
        let trimmed = env_url.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.trim_end_matches('/').to_string());
        }
    }
    if let Some(instance) = server_instance::detect_running_server().await {
        return Ok(format!("http://127.0.0.1:{}", instance.port));
    }

    // Auto-start a detached local loopback `mitsuro serve --desktop-managed`
    let exe = std::env::current_exe().context("resolving current mitsuro executable")?;
    let mut cmd = std::process::Command::new(exe);
    cmd.args(["serve", "--desktop-managed"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd.spawn()
        .context("auto-starting background `mitsuro serve --desktop-managed`")?;

    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if let Some(instance) = server_instance::detect_running_server().await {
            return Ok(format!("http://127.0.0.1:{}", instance.port));
        }
        tokio::time::sleep(Duration::from_millis(120)).await;
    }

    Err(anyhow!(
        "timed out waiting for auto-started mitsuro server to become healthy"
    ))
}

async fn run_against_server(base_url: &str, opts: &OneShotOptions) -> Result<()> {
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .build()?;

    let mut effective_dir = opts.working_dir.clone();
    if let Some(ref project_query) = opts.project {
        if let Ok(resp) = client.get(format!("{base_url}/api/projects")).send().await {
            if resp.status().is_success() {
                if let Ok(list) = resp.json::<ProjectListResponse>().await {
                    let needle = project_query.trim().to_ascii_lowercase();
                    if let Some(found) = list.projects.iter().find(|p| {
                        p.id.eq_ignore_ascii_case(&needle) || p.name.to_ascii_lowercase() == needle
                    }) {
                        if let Some(ref root) = found.root_path {
                            effective_dir = PathBuf::from(root);
                        }
                    }
                }
            }
        }
    }

    let working_dir_str = effective_dir.to_string_lossy().to_string();

    // Resolve `--resume` session ID if requested.
    let session_id = match opts.resume_session_id.as_deref() {
        Some(RESUME_LATEST_SENTINEL) => {
            find_latest_server_session(&client, base_url, &working_dir_str).await?
        }
        Some(explicit) => Some(explicit.to_string()),
        None => None,
    };

    let permission_mode = if opts.yolo {
        "autonomous"
    } else {
        "supervised"
    };

    let mut body = json!({
        "message": opts.prompt,
        "working_dir": working_dir_str,
        "project_dir": working_dir_str,
        "permission_mode": permission_mode,
        "session_type": "code",
    });
    if let Some(ref sid) = session_id {
        body["session_id"] = json!(sid);
    }
    if let Some(ref model) = opts.model {
        body["model"] = json!(model);
    }

    let response = client
        .post(format!("{base_url}/api/chat"))
        .header("accept", "text/event-stream")
        .json(&body)
        .send()
        .await
        .with_context(|| format!("connecting to Mitsuro server at {base_url}"))?;

    if !response.status().is_success() {
        let status = response.status();
        let text = response.text().await.unwrap_or_default();
        anyhow::bail!("Server returned {status}: {text}");
    }

    let mut active_session_id = session_id;
    let mut stream = response.bytes_stream();
    let mut buffer = String::new();
    let mut stdout = io::stdout();
    let mut stderr = io::stderr();
    let mut printed_text = false;
    let mut stream_error: Option<String> = None;

    let ctrl_c = tokio::signal::ctrl_c();
    tokio::pin!(ctrl_c);

    loop {
        tokio::select! {
            _ = &mut ctrl_c => {
                if let Some(ref sid) = active_session_id {
                    let _ = client
                        .post(format!("{base_url}/api/sessions/{sid}/cancel"))
                        .send()
                        .await;
                }
                if !opts.json_output && printed_text {
                    let _ = writeln!(stdout);
                }
                anyhow::bail!("Interrupted by Ctrl+C");
            }
            next = stream.next() => {
                let Some(chunk) = next else { break };
                let bytes = chunk.context("reading SSE stream")?;
                buffer.push_str(&String::from_utf8_lossy(&bytes));

                while let Some(pos) = buffer.find('\n') {
                    let line = buffer[..pos].trim_end_matches('\r').to_string();
                    buffer.drain(..=pos);
                    let Some(payload) = line.strip_prefix("data:") else {
                        continue;
                    };
                    let payload = payload.trim();
                    if payload.is_empty() || payload == "[DONE]" {
                        continue;
                    }
                    let Ok(event) = serde_json::from_str::<Value>(payload) else {
                        continue;
                    };
                    if let Some(sid) = event.get("session_id").and_then(Value::as_str) {
                        active_session_id = Some(sid.to_string());
                    }

                    if opts.json_output {
                        let _ = writeln!(stdout, "{payload}");
                        let _ = stdout.flush();
                        continue;
                    }

                    let kind = event.get("type").and_then(Value::as_str).unwrap_or("");
                    match kind {
                        "text_delta" | "text_delta_with_citations" => {
                            if let Some(delta) = event.get("delta").and_then(Value::as_str) {
                                let _ = write!(stdout, "{delta}");
                                let _ = stdout.flush();
                                printed_text = true;
                            }
                        }
                        "tool_call_start" => {
                            if let Some(name) = event.get("name").and_then(Value::as_str) {
                                let _ = writeln!(stderr, "[tool] {name}");
                            }
                        }
                        "tool_approval_required" => {
                            let name = event.get("name").and_then(Value::as_str).unwrap_or("tool");
                            let _ = writeln!(
                                stderr,
                                "[approval required] {name} (re-run with --yolo for autonomous one-shot execution)"
                            );
                        }
                        "error" => {
                            let msg = event
                                .get("error")
                                .and_then(Value::as_str)
                                .unwrap_or("unknown server error")
                                .to_string();
                            stream_error = Some(msg);
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    if !opts.json_output && printed_text {
        let _ = writeln!(stdout);
        let _ = stdout.flush();
    }

    if let Some(err) = stream_error {
        anyhow::bail!("{err}");
    }
    Ok(())
}

async fn find_latest_server_session(
    client: &reqwest::Client,
    base_url: &str,
    working_dir: &str,
) -> Result<Option<String>> {
    let resp = client
        .get(format!("{base_url}/api/sessions"))
        .query(&[("working_dir", working_dir)])
        .send()
        .await
        .context("querying recent sessions for --resume")?;
    if !resp.status().is_success() {
        return Ok(None);
    }
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    let first_id = body
        .as_array()
        .and_then(|arr| arr.first())
        .and_then(|item| item.get("id"))
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    Ok(first_id)
}

async fn run_local_fallback(opts: &OneShotOptions) -> Result<()> {
    // In `--local` mode, spin up an ephemeral in-process loopback server bound
    // to port 0 so CLI one-shot shares the exact same canonical server pipeline
    // without requiring an external daemon.
    let mut working_dir = opts.working_dir.clone();
    if let Some(ref project_query) = opts.project {
        let db_path = paths::config_dir().join("mitsuro.db");
        if let Ok(db) = Database::new(&db_path) {
            if let Ok(projects) = ProjectStore::new(&db).list_for_owner(None) {
                let needle = project_query.trim().to_ascii_lowercase();
                if let Some(found) = projects.iter().find(|p| {
                    p.id.eq_ignore_ascii_case(&needle) || p.name.to_ascii_lowercase() == needle
                }) {
                    if let Some(ref root) = found.root_path {
                        working_dir = PathBuf::from(root);
                    }
                }
            }
        }
    }

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
    let config = mitsuro_server::ServerConfig {
        port,
        working_dir: working_dir.clone(),
        database_path: None,
    };

    let server_handle = tokio::spawn(async move {
        let _ = mitsuro_server::start_desktop_managed_server_with_listener_and_shutdown(
            config,
            listener,
            async move {
                let _ = shutdown_rx.await;
            },
        )
        .await;
    });

    let base_url = format!("http://127.0.0.1:{port}");
    let client = reqwest::Client::new();
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if client
            .get(format!("{base_url}/health"))
            .send()
            .await
            .is_ok_and(|r| r.status().is_success())
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let mut local_opts = opts.clone();
    local_opts.working_dir = working_dir;
    let outcome = run_against_server(&base_url, &local_opts).await;
    let _ = shutdown_tx.send(());
    let _ = server_handle.await;
    outcome
}

/// Resolve an initial session ID for TUI `--resume` directly from local SQLite.
pub fn resolve_local_resume_session(
    resume_arg: &str,
    working_dir: &std::path::Path,
) -> Option<String> {
    if resume_arg != RESUME_LATEST_SENTINEL {
        return Some(resume_arg.to_string());
    }
    let db_path = paths::config_dir().join("mitsuro.db");
    let db = Database::new(&db_path).ok()?;
    let manager = SessionManager::new(db);
    let dir_str = working_dir.to_string_lossy();
    manager
        .list_sessions(Some(&dir_str))
        .ok()
        .and_then(|list| list.into_iter().next())
        .or_else(|| manager.list_sessions(None).ok()?.into_iter().next())
        .map(|s| s.id)
}
