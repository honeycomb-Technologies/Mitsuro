//! Processes tool - Manage background processes, listening ports, and readiness checks

use std::time::{Duration, Instant};

use async_trait::async_trait;
use netstat2::{get_sockets_info, AddressFamilyFlags, ProtocolFlags, ProtocolSocketInfo, TcpState};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::net::TcpStream;

use crate::process::{ProcessInfo, ProcessStatus};
use crate::tools::registry::Tool;
use crate::tools::{parse_params, ToolContext, ToolResult};

pub struct ProcessesTool;

const MODEL_OUTPUT_TAIL_CHARS: usize = 8_000;
const MAX_WAIT_READY_SECS: u64 = 30;
const DEFAULT_WAIT_READY_SECS: u64 = 10;

fn bounded_output_for_model(output: String, already_truncated: bool) -> (String, bool) {
    if output.chars().count() <= MODEL_OUTPUT_TAIL_CHARS {
        return (output, already_truncated);
    }

    let mut recent = output
        .chars()
        .rev()
        .take(MODEL_OUTPUT_TAIL_CHARS)
        .collect::<Vec<_>>();
    recent.reverse();
    (recent.into_iter().collect(), true)
}

fn process_error(process: &ProcessInfo) -> Option<&str> {
    match &process.status {
        ProcessStatus::Failed { error, .. } => Some(error.as_str()),
        _ => None,
    }
}

fn process_exit_code(process: &ProcessInfo) -> Option<i32> {
    match process.status {
        ProcessStatus::Completed { exit_code, .. } => Some(exit_code),
        _ => None,
    }
}

#[derive(Deserialize)]
struct Params {
    action: String,
    #[serde(default)]
    process_id: Option<String>,
    #[serde(default)]
    port: Option<u16>,
    #[serde(default)]
    pattern: Option<String>,
    #[serde(default)]
    timeout_secs: Option<u64>,
}

#[async_trait]
impl Tool for ProcessesTool {
    fn name(&self) -> &str {
        "processes"
    }

    fn description(&self) -> &str {
        "Manage background processes and inspect local ports. Actions: list, status, kill, ports (list listening TCP ports with PIDs), wait_ready (wait for a process output pattern or localhost TCP port to become ready)."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["list", "kill", "status", "ports", "wait_ready"],
                    "description": "Action to perform"
                },
                "process_id": {
                    "type": "string",
                    "description": "Process ID (required for kill/status; optional for wait_ready)"
                },
                "port": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 65535,
                    "description": "Local TCP port to check for action='wait_ready'"
                },
                "pattern": {
                    "type": "string",
                    "description": "Output substring to wait for in process logs for action='wait_ready'"
                },
                "timeout_secs": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 30,
                    "description": "Maximum seconds to wait in action='wait_ready' (default 10, max 30)"
                }
            },
            "required": ["action"],
            "additionalProperties": false
        })
    }

    async fn execute(&self, params: Value, ctx: &ToolContext) -> ToolResult {
        let params = match parse_params::<Params>(params) {
            Ok(p) => p,
            Err(e) => return e,
        };

        if params.action == "ports" {
            return list_listening_ports().await;
        }

        let Some(registry) = &ctx.process_registry else {
            return ToolResult::error("Process registry not available");
        };

        // Delegated runtimes receive a task-scoped process owner while normal
        // parent sessions retain user-scoped process isolation.
        let user_id = ctx.effective_process_owner_id();

        match params.action.as_str() {
            "list" => {
                let processes = match user_id {
                    Some(uid) => registry.list_for_user(uid).await,
                    None => registry.list().await,
                };
                let output: Vec<Value> = processes
                    .iter()
                    .map(|p| {
                        json!({
                            "id": p.id,
                            "command": p.command,
                            "description": p.description,
                            "status": p.display_status(),
                            "duration_seconds": p.duration().as_secs(),
                            "pid": p.pid,
                            "error": process_error(p),
                            "exit_code": process_exit_code(p),
                        })
                    })
                    .collect();

                ToolResult::success_data(json!({
                    "processes": output,
                    "count": processes.len()
                }))
            }
            "kill" => {
                let Some(id) = params.process_id else {
                    return ToolResult::invalid_parameters("process_id required for kill");
                };

                let result = match user_id {
                    Some(uid) => registry.kill_for_user(uid, &id).await,
                    None => registry.kill(&id).await,
                };

                match result {
                    Ok(_) => ToolResult::success_data(json!({
                        "success": true,
                        "message": "Process killed",
                        "process_id": id
                    })),
                    Err(e) => ToolResult::error(e.to_string()),
                }
            }
            "status" => {
                let Some(id) = params.process_id else {
                    return ToolResult::invalid_parameters("process_id required for status");
                };

                let process = match user_id {
                    Some(uid) => registry.get_for_user(uid, &id).await,
                    None => registry.get(&id).await,
                };

                match process {
                    Some(p) => {
                        let output = match user_id {
                            Some(uid) => registry.output_for_user(uid, &id).await,
                            None => registry.output(&id).await,
                        }
                        .unwrap_or_default();
                        let (output_tail, output_truncated) =
                            bounded_output_for_model(output.0, output.1);
                        ToolResult::success_data(json!({
                            "id": p.id,
                            "status": p.display_status(),
                            "command": p.command,
                            "duration_seconds": p.duration().as_secs(),
                            "error": process_error(&p),
                            "exit_code": process_exit_code(&p),
                            "output_tail": output_tail,
                            "output_truncated": output_truncated,
                        }))
                    }
                    None => ToolResult::error("Process not found"),
                }
            }
            "wait_ready" => {
                wait_for_ready(
                    registry,
                    user_id,
                    params.process_id.as_deref(),
                    params.port,
                    params.pattern.as_deref(),
                    params
                        .timeout_secs
                        .unwrap_or(DEFAULT_WAIT_READY_SECS)
                        .clamp(1, MAX_WAIT_READY_SECS),
                )
                .await
            }
            _ => ToolResult::invalid_parameters(
                "Unknown action. Use 'list', 'kill', 'status', 'ports', or 'wait_ready'",
            ),
        }
    }
}

async fn list_listening_ports() -> ToolResult {
    let result = tokio::task::spawn_blocking(|| {
        let af_flags = AddressFamilyFlags::IPV4 | AddressFamilyFlags::IPV6;
        let proto_flags = ProtocolFlags::TCP;
        let sockets = get_sockets_info(af_flags, proto_flags)?;
        let mut ports: Vec<Value> = sockets
            .into_iter()
            .filter_map(|si| match si.protocol_socket_info {
                ProtocolSocketInfo::Tcp(tcp) if tcp.state == TcpState::Listen => Some(json!({
                    "port": tcp.local_port,
                    "address": tcp.local_addr.to_string(),
                    "pids": si.associated_pids,
                    "protocol": "tcp",
                })),
                _ => None,
            })
            .collect();
        ports.sort_by_key(|entry| entry["port"].as_u64().unwrap_or(0));
        Ok::<Vec<Value>, netstat2::error::Error>(ports)
    })
    .await;

    match result {
        Ok(Ok(ports)) => ToolResult::success_data(json!({
            "ports": ports,
            "count": ports.len(),
        })),
        Ok(Err(err)) => ToolResult::error(format!("failed to inspect listening ports: {err}")),
        Err(err) => ToolResult::error(format!("port inspection task failed: {err}")),
    }
}

async fn wait_for_ready(
    registry: &crate::process::ProcessRegistry,
    user_id: Option<&str>,
    process_id: Option<&str>,
    port: Option<u16>,
    pattern: Option<&str>,
    timeout_secs: u64,
) -> ToolResult {
    if port.is_none() && pattern.is_none() {
        return ToolResult::invalid_parameters(
            "'wait_ready' requires at least 'port' or 'pattern'",
        );
    }
    if pattern.is_some() && process_id.is_none() {
        return ToolResult::invalid_parameters("'wait_ready' with 'pattern' requires 'process_id'");
    }

    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    let started = Instant::now();
    loop {
        if let Some(pid) = process_id {
            let process = match user_id {
                Some(uid) => registry.get_for_user(uid, pid).await,
                None => registry.get(pid).await,
            };
            let Some(info) = process else {
                return ToolResult::error_with_code("process_not_found", "Process not found");
            };
            let output = match user_id {
                Some(uid) => registry.output_for_user(uid, pid).await,
                None => registry.output(pid).await,
            }
            .unwrap_or_default();

            // Always check whether the readiness pattern already appeared in the
            // process output BEFORE treating completion as a premature exit. Fast
            // commands (e.g. renders/builds) often print their readiness marker
            // and exit 0 inside a single poll interval.
            if let Some(needle) = pattern {
                if output.0.contains(needle) {
                    return ToolResult::success_data(json!({
                        "ready": true,
                        "matched": "pattern",
                        "process_id": pid,
                        "status": info.display_status(),
                        "exit_code": process_exit_code(&info),
                        "elapsed_ms": started.elapsed().as_millis() as u64,
                    }));
                }
            }

            if !info.is_active() {
                let (tail, truncated) = bounded_output_for_model(output.0, output.1);
                return ToolResult::error_with_details(
                    "process_exited_before_ready",
                    format!(
                        "Process exited with status '{}' before ready",
                        info.display_status()
                    ),
                    Some(json!({
                        "process_id": pid,
                        "status": info.display_status(),
                        "exit_code": process_exit_code(&info),
                        "output_tail": tail,
                        "output_truncated": truncated,
                    })),
                    None,
                );
            }
        }

        if let Some(target_port) = port {
            let addr = format!("127.0.0.1:{target_port}");
            if tokio::time::timeout(Duration::from_millis(200), TcpStream::connect(&addr))
                .await
                .is_ok_and(|res| res.is_ok())
            {
                return ToolResult::success_data(json!({
                    "ready": true,
                    "matched": "port",
                    "port": target_port,
                    "process_id": process_id,
                    "elapsed_ms": started.elapsed().as_millis() as u64,
                }));
            }
        }

        if Instant::now() >= deadline {
            return ToolResult::error_with_details(
                "wait_ready_timeout",
                format!("Timed out after {timeout_secs}s waiting for readiness"),
                Some(json!({
                    "ready": false,
                    "port": port,
                    "pattern": pattern,
                    "process_id": process_id,
                })),
                None,
            );
        }

        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::{bounded_output_for_model, wait_for_ready, MODEL_OUTPUT_TAIL_CHARS};
    use crate::process::ProcessRegistry;

    #[test]
    fn model_output_tail_is_bounded_without_splitting_unicode() {
        let output = format!("old:{}recent", "🦀".repeat(MODEL_OUTPUT_TAIL_CHARS));
        let (tail, truncated) = bounded_output_for_model(output, false);

        assert!(truncated);
        assert_eq!(tail.chars().count(), MODEL_OUTPUT_TAIL_CHARS);
        assert!(tail.ends_with("recent"));
    }

    #[tokio::test]
    async fn wait_ready_matches_pattern_even_after_clean_process_exit() {
        let registry = ProcessRegistry::new();
        let pid = registry
            .spawn(
                "echo DISTRICT_FILM frames=47".to_string(),
                std::env::temp_dir(),
                None,
            )
            .await
            .expect("spawn test process");

        // Wait until the process has already exited cleanly before calling wait_for_ready.
        for _ in 0..40 {
            if let Some(info) = registry.get(&pid).await {
                if !info.is_active() {
                    break;
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }

        let res = wait_for_ready(&registry, None, Some(&pid), None, Some("DISTRICT_FILM"), 2).await;
        assert!(
            !res.is_error,
            "matched output before exit must succeed: {}",
            res.output
        );
        assert!(res.output.contains("\"ready\":true"));
        assert!(res.output.contains("\"matched\":\"pattern\""));
    }
}
