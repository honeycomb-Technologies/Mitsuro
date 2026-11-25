//! Async HTTP + SSE worker bridging `mitsuro-server` and Rune's `AppHandle`.

use std::time::Duration;

use futures::StreamExt;
use mitsuro_protocol::{
    EnqueueInputRequest, ProjectListResponse, QueuedInputListResponse, ThreadSearchResponse,
    ThreadTaskListResponse,
};
use mitsuro_ui::{
    ChatTurn, ConnectionStatus, MitsuroUiState, PendingApprovalView, PermissionModeUi,
    ScheduleSummary, ThreadSummary, ToolCallStatus, TurnRole, UiCommand,
};
use rune::AppHandle;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::server::resolve_or_autostart_server;

#[derive(Debug, Deserialize)]
struct WireSession {
    id: String,
    title: String,
    #[serde(default)]
    agent_state: String,
    #[serde(default)]
    updated_at: String,
    #[serde(default)]
    working_dir: Option<String>,
    #[serde(default)]
    project_dir: Option<String>,
    #[serde(default)]
    model: Option<String>,
}

#[derive(Debug, Deserialize)]
struct WireMessage {
    role: String,
    content: Value,
}

#[derive(Debug, Deserialize)]
struct WireSessionWithMessages {
    session: WireSession,
    #[serde(default)]
    messages: Vec<WireMessage>,
}

#[derive(Debug, Deserialize)]
struct WireSchedule {
    id: String,
    name: String,
    #[serde(default)]
    prompt: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    next_run_at: Option<String>,
}

#[derive(Debug, Deserialize)]
struct WireScheduleList {
    #[serde(default)]
    schedules: Vec<WireSchedule>,
}

/// Start the background Tokio runtime driving server discovery, workspace refresh,
/// and live SSE streaming. Returns the command sender wired into `MitsuroUiState`.
pub fn spawn_worker(
    handle: AppHandle<MitsuroUiState>,
) -> mpsc::UnboundedSender<UiCommand> {
    let (tx, mut rx) = mpsc::unbounded_channel::<UiCommand>();

    std::thread::Builder::new()
        .name("mitsuro-desktop-net".to_string())
        .spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
            else {
                return;
            };

            rt.block_on(async move {
                let client = reqwest::Client::builder()
                    .connect_timeout(Duration::from_secs(10))
                    .build()
                    .unwrap_or_else(|_| reqwest::Client::new());

                let mut base_url: Option<String> = None;
                let mut current_session_id: Option<String> = None;
                let mut current_working_dir: Option<String> = None;
                let mut current_permission = PermissionModeUi::Supervised;
                let mut active_stream: Option<tokio::task::JoinHandle<()>> = None;

                while let Some(cmd) = rx.recv().await {
                    if base_url.is_none() {
                        match resolve_or_autostart_server(&client).await {
                            Ok(url) => {
                                let connected_url = url.clone();
                                handle.update(move |s, _| {
                                    s.connection = ConnectionStatus::Connected {
                                        server_url: connected_url,
                                    };
                                    s.status_banner = None;
                                });
                                base_url = Some(url);
                            }
                            Err(err) => {
                                let msg = err.to_string();
                                handle.update(move |s, _| {
                                    s.connection = ConnectionStatus::Disconnected {
                                        reason: msg.clone(),
                                    };
                                    s.status_banner = Some(msg);
                                });
                                continue;
                            }
                        }
                    }

                    let Some(ref url) = base_url else {
                        continue;
                    };

                    match cmd {
                        UiCommand::RefreshWorkspace => {
                            refresh_workspace(&client, url, &handle).await;
                        }
                        UiCommand::SelectProject { project_id } => {
                            current_working_dir =
                                lookup_project_root(&client, url, project_id.as_deref()).await;
                            refresh_sessions(&client, url, &handle).await;
                        }
                        UiCommand::SelectThread { session_id } => {
                            current_session_id = Some(session_id.clone());
                            hydrate_thread(&client, url, &session_id, &handle).await;
                        }
                        UiCommand::NewThread { project_id } => {
                            current_session_id = None;
                            current_working_dir =
                                lookup_project_root(&client, url, project_id.as_deref()).await;
                        }
                        UiCommand::SetPermissionMode { mode } => {
                            current_permission = mode;
                        }
                        UiCommand::SearchThreads { query } => {
                            search_threads(&client, url, &query, &handle).await;
                        }
                        UiCommand::CancelStream { session_id } => {
                            if let Some(task) = active_stream.take() {
                                task.abort();
                            }
                            let _ = client
                                .post(format!("{url}/api/sessions/{session_id}/cancel"))
                                .send()
                                .await;
                            handle.update(|s, _| s.finish_stream());
                        }
                        UiCommand::ApproveTool {
                            session_id,
                            tool_call_id,
                            approved,
                        } => {
                            let _ = client
                                .post(format!("{url}/api/sessions/{session_id}/tool-approval"))
                                .json(&json!({
                                    "tool_call_id": tool_call_id,
                                    "approved": approved,
                                }))
                                .send()
                                .await;
                        }
                        UiCommand::RunSchedule { schedule_id } => {
                            let _ = client
                                .post(format!("{url}/api/schedules/{schedule_id}/run"))
                                .send()
                                .await;
                            refresh_workspace(&client, url, &handle).await;
                        }
                        UiCommand::ToggleSchedulePause { schedule_id, pause } => {
                            let action = if pause { "pause" } else { "resume" };
                            let _ = client
                                .post(format!("{url}/api/schedules/{schedule_id}/{action}"))
                                .send()
                                .await;
                            refresh_schedules(&client, url, &handle).await;
                        }
                        UiCommand::SendMessage { prompt } => {
                            let stream_running = active_stream
                                .as_ref()
                                .is_some_and(|task| !task.is_finished());

                            if stream_running {
                                if let Some(ref sid) = current_session_id {
                                    let req = EnqueueInputRequest {
                                        content: Value::String(prompt),
                                        client_turn_id: None,
                                    };
                                    let _ = client
                                        .post(format!("{url}/api/sessions/{sid}/queue"))
                                        .json(&req)
                                        .send()
                                        .await;
                                    refresh_queue(&client, url, sid, &handle).await;
                                }
                                continue;
                            }

                            let c = client.clone();
                            let u = url.clone();
                            let h = handle.clone();
                            let sid = current_session_id.clone();
                            let wdir = current_working_dir.clone();
                            let perm = current_permission;

                            active_stream = Some(tokio::spawn(async move {
                                stream_chat_turn(&c, &u, sid, wdir, perm, prompt, &h).await;
                            }));
                        }
                    }
                }
            });
        })
        .ok();

    tx
}

async fn refresh_workspace(
    client: &reqwest::Client,
    base_url: &str,
    handle: &AppHandle<MitsuroUiState>,
) {
    let (projects_res, sessions_res, schedules_res) = tokio::join!(
        client.get(format!("{base_url}/api/projects")).send(),
        client.get(format!("{base_url}/api/sessions")).send(),
        client.get(format!("{base_url}/api/schedules")).send(),
    );

    if let Ok(resp) = projects_res {
        if resp.status().is_success() {
            if let Ok(list) = resp.json::<ProjectListResponse>().await {
                handle.update(move |s, _| {
                    if s.selected_project_id.is_none() {
                        s.selected_project_id = list.projects.first().map(|p| p.id.clone());
                    }
                    s.projects = list.projects;
                });
            }
        }
    }

    if let Ok(resp) = sessions_res {
        if resp.status().is_success() {
            if let Ok(list) = resp.json::<Vec<WireSession>>().await {
                let threads = map_sessions(list);
                handle.update(move |s, _| {
                    s.threads = threads;
                });
            }
        }
    }

    if let Ok(resp) = schedules_res {
        if resp.status().is_success() {
            if let Ok(list) = resp.json::<WireScheduleList>().await {
                let schedules = map_schedules(list.schedules);
                handle.update(move |s, _| {
                    s.schedules = schedules;
                });
            }
        }
    }
}

async fn refresh_sessions(
    client: &reqwest::Client,
    base_url: &str,
    handle: &AppHandle<MitsuroUiState>,
) {
    if let Ok(resp) = client.get(format!("{base_url}/api/sessions")).send().await {
        if resp.status().is_success() {
            if let Ok(list) = resp.json::<Vec<WireSession>>().await {
                let threads = map_sessions(list);
                handle.update(move |s, _| s.threads = threads);
            }
        }
    }
}

async fn refresh_schedules(
    client: &reqwest::Client,
    base_url: &str,
    handle: &AppHandle<MitsuroUiState>,
) {
    if let Ok(resp) = client.get(format!("{base_url}/api/schedules")).send().await {
        if resp.status().is_success() {
            if let Ok(list) = resp.json::<WireScheduleList>().await {
                let schedules = map_schedules(list.schedules);
                handle.update(move |s, _| s.schedules = schedules);
            }
        }
    }
}

async fn refresh_queue(
    client: &reqwest::Client,
    base_url: &str,
    session_id: &str,
    handle: &AppHandle<MitsuroUiState>,
) {
    if let Ok(resp) = client
        .get(format!("{base_url}/api/sessions/{session_id}/queue"))
        .send()
        .await
    {
        if resp.status().is_success() {
            if let Ok(list) = resp.json::<QueuedInputListResponse>().await {
                handle.update(move |s, _| s.queued_inputs = list.items);
            }
        }
    }
}

async fn lookup_project_root(
    client: &reqwest::Client,
    base_url: &str,
    project_id: Option<&str>,
) -> Option<String> {
    let pid = project_id?;
    let resp = client.get(format!("{base_url}/api/projects")).send().await.ok()?;
    let list = resp.json::<ProjectListResponse>().await.ok()?;
    list.projects
        .into_iter()
        .find(|p| p.id == pid)
        .and_then(|p| p.root_path)
}

async fn hydrate_thread(
    client: &reqwest::Client,
    base_url: &str,
    session_id: &str,
    handle: &AppHandle<MitsuroUiState>,
) {
    let (session_res, tasks_res, queue_res) = tokio::join!(
        client.get(format!("{base_url}/api/sessions/{session_id}")).send(),
        client
            .get(format!("{base_url}/api/sessions/{session_id}/tasks"))
            .send(),
        client
            .get(format!("{base_url}/api/sessions/{session_id}/queue"))
            .send(),
    );

    if let Ok(resp) = session_res {
        if resp.status().is_success() {
            if let Ok(detail) = resp.json::<WireSessionWithMessages>().await {
                let turns = messages_to_turns(&detail.messages);
                let model = detail.session.model;
                let sid = detail.session.id;
                handle.update(move |s, _| {
                    s.active_thread_id = Some(sid);
                    s.active_model = model;
                    s.turns = turns;
                    s.is_streaming = false;
                    s.pending_approval = None;
                });
            }
        }
    }

    if let Ok(resp) = tasks_res {
        if resp.status().is_success() {
            if let Ok(list) = resp.json::<ThreadTaskListResponse>().await {
                handle.update(move |s, _| s.tasks = list.tasks);
            }
        }
    }

    if let Ok(resp) = queue_res {
        if resp.status().is_success() {
            if let Ok(list) = resp.json::<QueuedInputListResponse>().await {
                handle.update(move |s, _| s.queued_inputs = list.items);
            }
        }
    }
}

async fn search_threads(
    client: &reqwest::Client,
    base_url: &str,
    query: &str,
    handle: &AppHandle<MitsuroUiState>,
) {
    if query.trim().is_empty() {
        handle.update(|s, _| s.search_hits.clear());
        return;
    }
    let Ok(resp) = client
        .get(format!("{base_url}/api/threads/search"))
        .query(&[("q", query), ("limit", "25")])
        .send()
        .await
    else {
        return;
    };
    if resp.status().is_success() {
        if let Ok(found) = resp.json::<ThreadSearchResponse>().await {
            handle.update(move |s, _| s.search_hits = found.hits);
        }
    }
}

async fn stream_chat_turn(
    client: &reqwest::Client,
    base_url: &str,
    session_id: Option<String>,
    working_dir: Option<String>,
    permission_mode: PermissionModeUi,
    prompt: String,
    handle: &AppHandle<MitsuroUiState>,
) {
    let mut body = json!({
        "message": prompt,
        "permission_mode": permission_mode.as_wire_str(),
        "session_type": "code",
    });
    if let Some(ref sid) = session_id {
        body["session_id"] = json!(sid);
    }
    if let Some(ref wd) = working_dir {
        body["working_dir"] = json!(wd);
        body["project_dir"] = json!(wd);
    }

    let response = match client
        .post(format!("{base_url}/api/chat"))
        .header("accept", "text/event-stream")
        .json(&body)
        .send()
        .await
    {
        Ok(resp) => resp,
        Err(err) => {
            let msg = format!("Chat connection failed: {err}");
            handle.update(move |s, _| {
                s.finish_stream();
                s.status_banner = Some(msg);
            });
            return;
        }
    };

    if !response.status().is_success() {
        let status = response.status();
        let text = response.text().await.unwrap_or_default();
        let msg = format!("Server returned {status}: {text}");
        handle.update(move |s, _| {
            s.finish_stream();
            s.status_banner = Some(msg);
        });
        return;
    }

    let mut active_sid = session_id;
    let mut stream = response.bytes_stream();
    let mut buffer = String::new();

    while let Some(chunk) = stream.next().await {
        let Ok(bytes) = chunk else { break };
        buffer.push_str(&String::from_utf8_lossy(&bytes));

        while let Some(pos) = buffer.find('\n') {
            let line = buffer[..pos].trim_end_matches('\r').to_string();
            buffer.drain(..=pos);

            let Some(event) = parse_sse_data_line(&line) else {
                continue;
            };
            if let Some(sid) = event.get("session_id").and_then(Value::as_str) {
                let sid_owned = sid.to_string();
                active_sid = Some(sid_owned.clone());
                handle.update(move |s, _| {
                    s.active_thread_id = Some(sid_owned);
                });
            }
            apply_sse_event(&event, active_sid.as_deref(), handle);
        }
    }

    handle.update(|s, _| s.finish_stream());
    refresh_sessions(client, base_url, handle).await;
    if let Some(ref sid) = active_sid {
        refresh_queue(client, base_url, sid, handle).await;
    }
}

/// Parse one SSE line (`data: { ... }`) into a JSON event value.
pub fn parse_sse_data_line(line: &str) -> Option<Value> {
    let payload = line.strip_prefix("data:")?.trim();
    if payload.is_empty() || payload == "[DONE]" {
        return None;
    }
    serde_json::from_str::<Value>(payload).ok()
}

fn apply_sse_event(
    event: &Value,
    active_session_id: Option<&str>,
    handle: &AppHandle<MitsuroUiState>,
) {
    let kind = event.get("type").and_then(Value::as_str).unwrap_or("");
    match kind {
        "text_delta" | "text_delta_with_citations" => {
            if let Some(delta) = event.get("delta").and_then(Value::as_str) {
                let text = delta.to_string();
                handle.update(move |s, _| s.push_text_delta(&text));
            }
        }
        "thinking_delta" => {
            if let Some(delta) = event.get("delta").and_then(Value::as_str) {
                let text = delta.to_string();
                handle.update(move |s, _| s.push_thinking_delta(&text));
            }
        }
        "tool_call_start" => {
            let id = event
                .get("id")
                .or_else(|| event.get("tool_call_id"))
                .and_then(Value::as_str)
                .unwrap_or("tool")
                .to_string();
            let name = event
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("tool")
                .to_string();
            handle.update(move |s, _| {
                s.upsert_tool_call(id, name, ToolCallStatus::Running, "executing…".to_string());
            });
        }
        "tool_call_complete" | "tool_result" => {
            let id = event
                .get("id")
                .or_else(|| event.get("tool_call_id"))
                .and_then(Value::as_str)
                .unwrap_or("tool")
                .to_string();
            let name = event
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("tool")
                .to_string();
            let is_err = event
                .get("is_error")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let status = if is_err {
                ToolCallStatus::Failed
            } else {
                ToolCallStatus::Completed
            };
            let summary = event
                .get("output")
                .and_then(Value::as_str)
                .map(|s| s.lines().next().unwrap_or("").chars().take(80).collect())
                .unwrap_or_else(|| if is_err { "failed" } else { "completed" }.to_string());
            handle.update(move |s, _| {
                s.upsert_tool_call(id, name, status, summary);
            });
        }
        "tool_approval_required" => {
            let session_id = event
                .get("session_id")
                .and_then(Value::as_str)
                .or(active_session_id)
                .unwrap_or("")
                .to_string();
            let tool_call_id = event
                .get("tool_call_id")
                .or_else(|| event.get("id"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let tool_name = event
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("tool")
                .to_string();
            let summary = event
                .get("arguments")
                .map(|v| v.to_string().chars().take(120).collect())
                .unwrap_or_else(|| "Confirm tool execution".to_string());
            handle.update(move |s, _| {
                s.pending_approval = Some(PendingApprovalView {
                    session_id,
                    tool_call_id,
                    tool_name,
                    summary,
                });
            });
        }
        "error" => {
            let msg = event
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("Unknown streaming error")
                .to_string();
            handle.update(move |s, _| {
                s.finish_stream();
                s.status_banner = Some(msg);
            });
        }
        "finish" | "done" => {
            handle.update(|s, _| s.finish_stream());
        }
        _ => {}
    }
}

fn map_sessions(list: Vec<WireSession>) -> Vec<ThreadSummary> {
    list.into_iter()
        .map(|s| ThreadSummary {
            id: s.id,
            title: s.title,
            project_dir: s.project_dir,
            working_dir: s.working_dir,
            agent_state: s.agent_state,
            updated_at: compact_timestamp(&s.updated_at),
            model: s.model,
        })
        .collect()
}

fn map_schedules(list: Vec<WireSchedule>) -> Vec<ScheduleSummary> {
    list.into_iter()
        .map(|s| ScheduleSummary {
            id: s.id,
            name: s.name,
            prompt: s.prompt,
            status: s.status,
            next_run_at: s.next_run_at,
        })
        .collect()
}

fn messages_to_turns(messages: &[WireMessage]) -> Vec<ChatTurn> {
    messages
        .iter()
        .enumerate()
        .filter_map(|(idx, msg)| {
            let role = match msg.role.as_str() {
                "user" => TurnRole::User,
                "assistant" => TurnRole::Assistant,
                _ => return None,
            };
            let markdown = extract_message_markdown(&msg.content);
            if markdown.trim().is_empty() {
                return None;
            }
            Some(ChatTurn {
                id: format!("hist-{idx}"),
                role,
                markdown,
                thinking: None,
                tools: Vec::new(),
                is_streaming: false,
            })
        })
        .collect()
}

pub fn extract_message_markdown(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|block| {
                let kind = block.get("type").and_then(Value::as_str).unwrap_or("");
                if kind == "text" {
                    block.get("text").and_then(Value::as_str).map(ToOwned::to_owned)
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
            .join("\n\n"),
        _ => String::new(),
    }
}

fn compact_timestamp(raw: &str) -> String {
    if raw.len() >= 16 {
        raw[5..16].replace('T', " ")
    } else {
        raw.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sse_lines_and_extracts_multiblock_messages() {
        let ev = parse_sse_data_line(r#"data: {"type":"text_delta","delta":"hello"}"#)
            .expect("valid SSE JSON");
        assert_eq!(ev["type"], "text_delta");
        assert_eq!(ev["delta"], "hello");
        assert!(parse_sse_data_line("data: [DONE]").is_none());
        assert!(parse_sse_data_line(": keep-alive").is_none());

        let blocks = json!([
            {"type": "thinking", "thinking": "internal"},
            {"type": "text", "text": "Part one"},
            {"type": "text", "text": "Part two"}
        ]);
        assert_eq!(extract_message_markdown(&blocks), "Part one\n\nPart two");
    }
}
