//! Async HTTP + SSE worker bridging `mitsuro-server` and Rune's `AppHandle`.

use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use mitsuro_protocol::{
    CreateProjectRequest, EnqueueInputRequest, ProjectListResponse, QueuedInputListResponse,
    ThreadSearchResponse, ThreadTaskListResponse,
};
use mitsuro_ui::{
    BrowseDirEntry, ChatTurn, ConnectionStatus, GitChangedFileView, GitStatusView, McpServerView,
    MemorySummaryView, MitsuroUiState, ModelOption, PendingApprovalView, PermissionModeUi,
    ProviderStatusView, ScheduleSummary, SkillSummaryView, ThinkingLevelUi, ThreadSummary,
    ToolCallStatus, TurnRole, UiCommand, WorkModeUi,
};
use rune::{AppHandle, TextEdit};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{Mutex, mpsc};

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
    #[serde(default)]
    model_key: Option<Value>,
    #[serde(default)]
    token_count: Option<usize>,
}

#[derive(Debug, Deserialize)]
struct WireBrowseEntry {
    name: String,
    path: String,
}

#[derive(Debug, Deserialize)]
struct WireBrowseResponse {
    current: String,
    #[serde(default)]
    parent: Option<String>,
    #[serde(default)]
    directories: Vec<WireBrowseEntry>,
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

#[derive(Debug, Deserialize)]
struct WireModel {
    #[serde(default)]
    key: Option<Value>,
    id: String,
    display_name: String,
    provider: String,
    #[serde(default)]
    provider_id: Option<Value>,
    #[serde(default)]
    context_window: usize,
    #[serde(default)]
    max_output: usize,
    #[serde(default)]
    supports_thinking: bool,
    #[serde(default)]
    reasoning_control: Option<String>,
    #[serde(default)]
    supported_reasoning_levels: Vec<String>,
    #[serde(default)]
    default_reasoning_level: Option<String>,
    #[serde(default)]
    reasoning_is_mandatory: bool,
    #[serde(default)]
    supports_fast_mode: bool,
}

#[derive(Debug, Deserialize)]
struct WireModelsList {
    #[serde(default)]
    models: Vec<WireModel>,
    #[serde(default)]
    default_model: Option<String>,
    #[serde(default)]
    default_model_key: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct WireProviderStatus {
    id: String,
    name: String,
    #[serde(default)]
    configured: bool,
    #[serde(default)]
    has_oauth: bool,
    #[serde(default)]
    supports_oauth: bool,
    #[serde(default)]
    is_local: bool,
    #[serde(default)]
    base_url: Option<String>,
    #[serde(default)]
    default_base_url: Option<String>,
    #[serde(default)]
    context_window: Option<usize>,
    #[serde(default)]
    has_api_key: bool,
    #[serde(default)]
    discovered_models: Option<usize>,
    #[serde(default)]
    connection_error: Option<String>,
}

#[derive(Debug, Deserialize)]
struct WireSkill {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    source: String,
    #[serde(default)]
    enabled: bool,
}

#[derive(Debug, Deserialize)]
struct WireMemory {
    id: String,
    #[serde(default)]
    memory_type: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    content: String,
    #[serde(default)]
    content_preview: Option<String>,
    #[serde(default)]
    updated_at: String,
}

#[derive(Debug, Deserialize)]
struct WireMemoryList {
    #[serde(default)]
    memories: Vec<WireMemory>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireMcpServer {
    name: String,
    #[serde(default)]
    server_type: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    connected: bool,
    #[serde(default)]
    tool_count: usize,
    #[serde(default)]
    error: Option<String>,
}

#[derive(Debug, Deserialize)]
struct WireGitStatus {
    #[serde(default)]
    in_repo: bool,
    #[serde(default)]
    branch: Option<String>,
}

#[derive(Debug, Deserialize)]
struct WireGitChangedFile {
    path: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    additions: usize,
    #[serde(default)]
    deletions: usize,
}

#[derive(Debug, Deserialize)]
struct WireGitChanges {
    #[serde(default)]
    in_repo: bool,
    #[serde(default)]
    files: Vec<WireGitChangedFile>,
}

struct ChatTurnParams {
    session_id: Option<String>,
    working_dir: Option<String>,
    model: Option<String>,
    model_key: Option<Value>,
    thinking: ThinkingLevelUi,
    work_mode: WorkModeUi,
    permission_mode: PermissionModeUi,
    fast_mode: bool,
}

/// Start the background Tokio runtime driving server discovery, workspace refresh,
/// model catalog, settings endpoints, git status, and live SSE streaming.
pub fn spawn_worker(handle: AppHandle<MitsuroUiState>) -> mpsc::UnboundedSender<UiCommand> {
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
                let current_session_id: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
                let mut current_working_dir: Option<String> = None;
                let mut current_model: Option<String> = None;
                let mut current_model_key: Option<Value> = None;
                let mut current_thinking = ThinkingLevelUi::Medium;
                let mut current_work_mode = WorkModeUi::Build;
                let mut current_permission = PermissionModeUi::Supervised;
                let mut current_fast_mode = false;
                let mut active_stream: Option<tokio::task::JoinHandle<()>> = None;

                while let Some(cmd) = rx.recv().await {
                    if let UiCommand::ConnectServer { ref server_url } = cmd {
                        let cleaned = server_url.trim().trim_end_matches('/').to_string();
                        base_url = Some(cleaned.clone());
                        handle.update(move |s, _| {
                            s.connection = ConnectionStatus::Connected {
                                server_url: cleaned.clone(),
                            };
                            s.server_url_input = TextEdit::new(&cleaned);
                            s.settings_notice = Some(format!("Connected to {cleaned}"));
                        });
                        if let Some(ref url) = base_url {
                            let catalog = refresh_models(&client, url, &handle, false).await;
                            sync_worker_model(
                                &catalog,
                                &mut current_model,
                                &mut current_model_key,
                                &mut current_thinking,
                            );
                            let default_dir = refresh_workspace(&client, url, &handle).await;
                            if current_working_dir.is_none() {
                                current_working_dir = default_dir;
                            }
                            refresh_settings_data(&client, url, &handle).await;
                            if let Some(ref wd) = current_working_dir {
                                refresh_git(&client, url, Some(wd.as_str()), &handle).await;
                            }
                            // Re-sync models once shortly after startup so any background
                            // catalog refresh launched by `mitsuro serve` appears automatically.
                            let sync_client = client.clone();
                            let sync_url = url.clone();
                            let sync_handle = handle.clone();
                            tokio::spawn(async move {
                                tokio::time::sleep(Duration::from_millis(1600)).await;
                                let _ =
                                    refresh_models(&sync_client, &sync_url, &sync_handle, false)
                                        .await;
                            });
                        }
                        continue;
                    }

                    if base_url.is_none() {
                        match resolve_or_autostart_server(&client).await {
                            Ok(url) => {
                                let connected_url = url.clone();
                                handle.update(move |s, _| {
                                    s.connection = ConnectionStatus::Connected {
                                        server_url: connected_url.clone(),
                                    };
                                    s.server_url_input = TextEdit::new(&connected_url);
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
                        UiCommand::ConnectServer { .. } => {}
                        UiCommand::RefreshWorkspace => {
                            let catalog = refresh_models(&client, url, &handle, false).await;
                            sync_worker_model(
                                &catalog,
                                &mut current_model,
                                &mut current_model_key,
                                &mut current_thinking,
                            );
                            let default_dir = refresh_workspace(&client, url, &handle).await;
                            if current_working_dir.is_none() {
                                current_working_dir = default_dir;
                            }
                            refresh_settings_data(&client, url, &handle).await;
                            if let Some(ref wd) = current_working_dir {
                                refresh_git(&client, url, Some(wd.as_str()), &handle).await;
                            }
                            // Re-sync models once shortly after startup so any background
                            // catalog refresh launched by `mitsuro serve` appears automatically.
                            let sync_client = client.clone();
                            let sync_url = url.clone();
                            let sync_handle = handle.clone();
                            tokio::spawn(async move {
                                tokio::time::sleep(Duration::from_millis(1600)).await;
                                let _ =
                                    refresh_models(&sync_client, &sync_url, &sync_handle, false)
                                        .await;
                            });
                        }
                        UiCommand::RefreshSettingsData => {
                            refresh_settings_data(&client, url, &handle).await;
                            let catalog = refresh_models(&client, url, &handle, false).await;
                            sync_worker_model(
                                &catalog,
                                &mut current_model,
                                &mut current_model_key,
                                &mut current_thinking,
                            );
                        }
                        UiCommand::RefreshModels => {
                            let catalog = refresh_models(&client, url, &handle, true).await;
                            sync_worker_model(
                                &catalog,
                                &mut current_model,
                                &mut current_model_key,
                                &mut current_thinking,
                            );
                        }
                        UiCommand::BrowseDirectory { path } => {
                            browse_directory(&client, url, path.as_deref(), &handle).await;
                        }
                        UiCommand::SelectDirectory { path } => {
                            let cleaned = path.trim().to_string();
                            if cleaned.is_empty() {
                                continue;
                            }
                            let name = folder_name_from_path(&cleaned);
                            let req = CreateProjectRequest {
                                name,
                                root_path: Some(cleaned.clone()),
                                default_branch: None,
                                settings: None,
                            };
                            match client
                                .post(format!("{url}/api/projects"))
                                .json(&req)
                                .send()
                                .await
                            {
                                Ok(resp)
                                    if resp.status().is_success()
                                        || resp.status().as_u16() == 409 =>
                                {
                                    current_working_dir = Some(cleaned.clone());
                                    let dir_for_ui = cleaned.clone();
                                    handle.update(move |s, _| {
                                        s.active_directory = Some(dir_for_ui.clone());
                                        s.expanded_folders.insert(dir_for_ui);
                                        s.folder_picker_open = false;
                                        s.folder_browse_error = None;
                                        s.status_banner = None;
                                    });
                                    let _ = refresh_workspace(&client, url, &handle).await;
                                    refresh_git(
                                        &client,
                                        url,
                                        current_working_dir.as_deref(),
                                        &handle,
                                    )
                                    .await;
                                }
                                Ok(resp) => {
                                    let status = resp.status();
                                    let err = extract_error_body(resp).await;
                                    let msg = format!("Could not add folder ({status}): {err}");
                                    let banner = msg.clone();
                                    handle.update(move |s, _| {
                                        s.folder_browse_error = Some(msg);
                                        s.status_banner = Some(banner);
                                    });
                                }
                                Err(err) => {
                                    let msg = format!("Could not add folder: {err}");
                                    let banner = msg.clone();
                                    handle.update(move |s, _| {
                                        s.folder_browse_error = Some(msg);
                                        s.status_banner = Some(banner);
                                    });
                                }
                            }
                        }
                        UiCommand::NewThreadInDirectory { directory } => {
                            *current_session_id.lock().await = None;
                            current_working_dir = directory;
                            refresh_git(&client, url, current_working_dir.as_deref(), &handle)
                                .await;
                        }
                        UiCommand::SelectProject { project_id } => {
                            current_working_dir =
                                lookup_project_root(&client, url, project_id.as_deref()).await;
                            let wd_ui = current_working_dir.clone();
                            handle.update(move |s, _| {
                                s.active_directory = wd_ui;
                            });
                            refresh_sessions(&client, url, &handle).await;
                            refresh_git(&client, url, current_working_dir.as_deref(), &handle)
                                .await;
                        }
                        UiCommand::CreateProject { name, root_path } => {
                            let req = CreateProjectRequest {
                                name,
                                root_path: root_path.clone(),
                                default_branch: None,
                                settings: None,
                            };
                            match client
                                .post(format!("{url}/api/projects"))
                                .json(&req)
                                .send()
                                .await
                            {
                                Ok(resp) if resp.status().is_success() => {
                                    if let Some(rp) = root_path {
                                        current_working_dir = Some(rp.clone());
                                        handle.update(move |s, _| {
                                            s.active_directory = Some(rp.clone());
                                            s.expanded_folders.insert(rp);
                                            s.status_banner = None;
                                        });
                                    } else {
                                        handle.update(|s, _| s.status_banner = None);
                                    }
                                    let _ = refresh_workspace(&client, url, &handle).await;
                                    refresh_git(
                                        &client,
                                        url,
                                        current_working_dir.as_deref(),
                                        &handle,
                                    )
                                    .await;
                                }
                                Ok(resp) => {
                                    let status = resp.status();
                                    let err = extract_error_body(resp).await;
                                    handle.update(move |s, _| {
                                        s.status_banner =
                                            Some(format!("Project creation failed ({status}): {err}"));
                                    });
                                }
                                Err(err) => {
                                    let msg = err.to_string();
                                    handle.update(move |s, _| {
                                        s.status_banner =
                                            Some(format!("Project creation failed: {msg}"));
                                    });
                                }
                            }
                        }
                        UiCommand::SelectThread { session_id } => {
                            *current_session_id.lock().await = Some(session_id.clone());
                            let (wd, model, key) =
                                hydrate_thread(&client, url, &session_id, &handle).await;
                            if let Some(m) = model {
                                current_model = Some(m.clone());
                                current_model_key =
                                    key.filter(|k| model_key_matches(&m, k));
                            }
                            if let Some(wd) = wd {
                                current_working_dir = Some(wd.clone());
                                refresh_git(&client, url, Some(wd.as_str()), &handle).await;
                            }
                        }
                        UiCommand::DeleteThread { session_id } => {
                            {
                                let mut sid_guard = current_session_id.lock().await;
                                if sid_guard.as_deref() == Some(session_id.as_str()) {
                                    *sid_guard = None;
                                }
                            }
                            match client
                                .delete(format!("{url}/api/sessions/{session_id}"))
                                .send()
                                .await
                            {
                                Ok(resp) if resp.status().is_success() => {
                                    handle.update(|s, _| s.status_banner = None);
                                }
                                Ok(resp) => {
                                    let status = resp.status();
                                    let err = extract_error_body(resp).await;
                                    handle.update(move |s, _| {
                                        s.status_banner = Some(format!(
                                            "Failed to delete thread ({status}): {err}"
                                        ));
                                    });
                                }
                                Err(err) => {
                                    let msg = err.to_string();
                                    handle.update(move |s, _| {
                                        s.status_banner =
                                            Some(format!("Failed to delete thread: {msg}"));
                                    });
                                }
                            }
                            refresh_sessions(&client, url, &handle).await;
                        }
                        UiCommand::NewThread { project_id } => {
                            *current_session_id.lock().await = None;
                            current_working_dir =
                                lookup_project_root(&client, url, project_id.as_deref()).await;
                            let wd_ui = current_working_dir.clone();
                            handle.update(move |s, _| {
                                s.active_directory = wd_ui;
                            });
                            refresh_git(&client, url, current_working_dir.as_deref(), &handle)
                                .await;
                        }
                        UiCommand::SelectModel {
                            model_id,
                            model_key,
                        } => {
                            let valid_key =
                                model_key.filter(|k| model_key_matches(&model_id, k));
                            current_model = Some(model_id.clone());
                            current_model_key = valid_key.clone();
                            let mut payload = json!({ "model": model_id });
                            if let Some(key) = valid_key {
                                payload["model_key"] = key;
                            }
                            match client
                                .put(format!("{url}/api/models/current"))
                                .json(&payload)
                                .send()
                                .await
                            {
                                Ok(resp) if resp.status().is_success() => {
                                    handle.update(|s, _| s.status_banner = None);
                                }
                                Ok(resp) => {
                                    let status = resp.status();
                                    let err = extract_error_body(resp).await;
                                    handle.update(move |s, _| {
                                        s.status_banner =
                                            Some(format!("Could not switch model ({status}): {err}"));
                                    });
                                }
                                Err(err) => {
                                    let msg = err.to_string();
                                    handle.update(move |s, _| {
                                        s.status_banner =
                                            Some(format!("Could not switch model: {msg}"));
                                    });
                                }
                            }
                        }
                        UiCommand::SetPermissionMode { mode } => {
                            current_permission = mode;
                        }
                        UiCommand::SetWorkMode { mode } => {
                            current_work_mode = mode;
                        }
                        UiCommand::SetThinkingLevel { level } => {
                            current_thinking = level;
                        }
                        UiCommand::SetFastMode { enabled } => {
                            current_fast_mode = enabled;
                        }
                        UiCommand::SearchThreads { query } => {
                            search_threads(&client, url, &query, &handle).await;
                        }
                        UiCommand::CancelStream { session_id } => {
                            if let Some(task) = active_stream.take() {
                                task.abort();
                            }
                            handle.update(|s, _| {
                                s.finish_stream();
                                s.pending_approval = None;
                            });
                            let resolved_sid = match session_id {
                                Some(sid) if !sid.trim().is_empty() => Some(sid),
                                _ => current_session_id.lock().await.clone(),
                            };
                            if let Some(sid) = resolved_sid {
                                let _ = client
                                    .post(format!("{url}/api/sessions/{sid}/cancel"))
                                    .timeout(Duration::from_secs(3))
                                    .send()
                                    .await;
                                refresh_sessions(&client, url, &handle).await;
                            }
                        }
                        UiCommand::ApproveTool {
                            session_id,
                            tool_call_id,
                            approved,
                        } => {
                            let resolved_sid = if session_id.trim().is_empty() {
                                current_session_id.lock().await.clone().unwrap_or_default()
                            } else {
                                session_id
                            };
                            if !resolved_sid.is_empty() {
                                let _ = client
                                    .post(format!("{url}/api/sessions/{resolved_sid}/tool-approval"))
                                    .json(&json!({
                                        "tool_call_id": tool_call_id,
                                        "approved": approved,
                                    }))
                                    .send()
                                    .await;
                            }
                        }
                        UiCommand::RunSchedule { schedule_id } => {
                            let _ = client
                                .post(format!("{url}/api/schedules/{schedule_id}/run"))
                                .send()
                                .await;
                            let _ = refresh_workspace(&client, url, &handle).await;
                        }
                        UiCommand::ToggleSchedulePause { schedule_id, pause } => {
                            let action = if pause { "pause" } else { "resume" };
                            let _ = client
                                .post(format!("{url}/api/schedules/{schedule_id}/{action}"))
                                .send()
                                .await;
                            refresh_schedules(&client, url, &handle).await;
                        }
                        UiCommand::SaveProviderKey {
                            provider_id,
                            api_key,
                        } => {
                            match client
                                .post(format!("{url}/api/credentials/{provider_id}"))
                                .json(&json!({ "api_key": api_key }))
                                .send()
                                .await
                            {
                                Ok(resp) if resp.status().is_success() => {
                                    handle.update(move |s, _| {
                                        s.settings_notice = Some(format!(
                                            "Saved API key for {provider_id} and refreshed models."
                                        ));
                                    });
                                    refresh_settings_data(&client, url, &handle).await;
                                    let catalog = refresh_models(&client, url, &handle, true).await;
                                    sync_worker_model(
                                        &catalog,
                                        &mut current_model,
                                        &mut current_model_key,
                                        &mut current_thinking,
                                    );
                                }
                                Ok(resp) => {
                                    let status = resp.status();
                                    let err_txt = extract_error_body(resp).await;
                                    handle.update(move |s, _| {
                                        s.settings_notice = Some(format!(
                                            "Failed saving key ({status}): {err_txt}"
                                        ));
                                    });
                                }
                                Err(err) => {
                                    let msg = err.to_string();
                                    handle.update(move |s, _| {
                                        s.settings_notice = Some(format!("Request error: {msg}"));
                                    });
                                }
                            }
                        }
                        UiCommand::SaveLocalProvider {
                            provider_id,
                            base_url,
                            api_key,
                            context_window,
                        } => {
                            let payload = json!({
                                "base_url": base_url,
                                "api_key": api_key,
                                "context_window": context_window,
                            });
                            match client
                                .post(format!("{url}/api/credentials/{provider_id}"))
                                .json(&payload)
                                .send()
                                .await
                            {
                                Ok(resp) if resp.status().is_success() => {
                                    let status_body = resp.json::<WireProviderStatus>().await.ok();
                                    let notice = match status_body {
                                        Some(st) if st.connection_error.is_some() => format!(
                                            "Saved {} endpoint, but daemon unreachable: {}",
                                            st.name,
                                            st.connection_error.unwrap_or_default()
                                        ),
                                        Some(st) => {
                                            let count = st.discovered_models.unwrap_or(0);
                                            format!(
                                                "Connected {} ({} model{} discovered).",
                                                st.name,
                                                count,
                                                if count == 1 { "" } else { "s" }
                                            )
                                        }
                                        None => format!("Saved local endpoint for {provider_id}."),
                                    };
                                    handle.update(move |s, _| {
                                        s.settings_notice = Some(notice);
                                    });
                                    refresh_settings_data(&client, url, &handle).await;
                                    let catalog = refresh_models(&client, url, &handle, false).await;
                                    sync_worker_model(
                                        &catalog,
                                        &mut current_model,
                                        &mut current_model_key,
                                        &mut current_thinking,
                                    );
                                }
                                Ok(resp) => {
                                    let status = resp.status();
                                    let err_txt = extract_error_body(resp).await;
                                    handle.update(move |s, _| {
                                        s.settings_notice = Some(format!(
                                            "Failed connecting {provider_id} ({status}): {err_txt}"
                                        ));
                                    });
                                }
                                Err(err) => {
                                    let msg = err.to_string();
                                    handle.update(move |s, _| {
                                        s.settings_notice = Some(format!("Request error: {msg}"));
                                    });
                                }
                            }
                        }
                        UiCommand::DeleteProviderKey { provider_id } => {
                            let _ = client
                                .delete(format!("{url}/api/credentials/{provider_id}"))
                                .send()
                                .await;
                            handle.update(move |s, _| {
                                s.settings_notice =
                                    Some(format!("Removed API key for {provider_id}."));
                            });
                            refresh_settings_data(&client, url, &handle).await;
                            let catalog = refresh_models(&client, url, &handle, true).await;
                            sync_worker_model(
                                &catalog,
                                &mut current_model,
                                &mut current_model_key,
                                &mut current_thinking,
                            );
                        }
                        UiCommand::StartProviderOAuth { provider_id } => {
                            let mut payload = json!({ "provider": provider_id });
                            if provider_id == "openai" {
                                payload["flow_type"] = json!("browser");
                            }
                            match client
                                .post(format!("{url}/api/auth/oauth/start"))
                                .json(&payload)
                                .send()
                                .await
                            {
                                Ok(resp) if resp.status().is_success() => {
                                    let body = resp.json::<Value>().await.ok();
                                    let paste_code = body
                                        .as_ref()
                                        .and_then(|v| v.get("paste_code"))
                                        .and_then(Value::as_bool)
                                        .unwrap_or(false);
                                    let auth_url = body
                                        .as_ref()
                                        .and_then(|v| v.get("auth_url"))
                                        .and_then(Value::as_str)
                                        .map(str::trim)
                                        .filter(|u| !u.is_empty())
                                        .map(ToOwned::to_owned);
                                    if let Some(ref open_url) = auth_url {
                                        let _ = std::process::Command::new("xdg-open")
                                            .arg(open_url)
                                            .spawn();
                                    }
                                    if paste_code {
                                        let pid_ui = provider_id.clone();
                                        handle.update(move |s, _| {
                                            s.oauth_paste_provider_id = Some(pid_ui.clone());
                                            s.oauth_code_input = TextEdit::new("");
                                            s.settings_notice = Some(format!(
                                                "Browser opened for {pid_ui}. Complete login, copy the authorization code, and paste it below."
                                            ));
                                            s.status_banner = None;
                                        });
                                    } else {
                                        let pid_ui = provider_id.clone();
                                        handle.update(move |s, _| {
                                            s.oauth_paste_provider_id = None;
                                            s.settings_notice = Some(format!(
                                                "Browser sign-in opened for {pid_ui}. Complete login in your browser…"
                                            ));
                                            s.status_banner = None;
                                        });
                                        // Poll OAuth completion in the background and auto-refresh providers + models.
                                        let poll_client = client.clone();
                                        let poll_url = url.clone();
                                        let poll_handle = handle.clone();
                                        let poll_pid = provider_id.clone();
                                        tokio::spawn(async move {
                                            for _ in 0..90 {
                                                tokio::time::sleep(Duration::from_secs(2)).await;
                                                let Ok(r) = poll_client
                                                    .get(format!(
                                                        "{poll_url}/api/auth/oauth/status/{poll_pid}"
                                                    ))
                                                    .send()
                                                    .await
                                                else {
                                                    break;
                                                };
                                                if !r.status().is_success() {
                                                    break;
                                                }
                                                let Ok(st) = r.json::<Value>().await else {
                                                    break;
                                                };
                                                let active = st
                                                    .get("flow_active")
                                                    .and_then(Value::as_bool)
                                                    .unwrap_or(false);
                                                if !active {
                                                    let has_tok = st
                                                        .get("has_token")
                                                        .and_then(Value::as_bool)
                                                        .unwrap_or(false);
                                                    let completed = st
                                                        .get("completed")
                                                        .and_then(Value::as_bool)
                                                        .unwrap_or(false);
                                                    let err_msg = st
                                                        .get("error")
                                                        .and_then(Value::as_str)
                                                        .map(ToOwned::to_owned);
                                                    refresh_settings_data(
                                                        &poll_client,
                                                        &poll_url,
                                                        &poll_handle,
                                                    )
                                                    .await;
                                                    let _ = refresh_models(
                                                        &poll_client,
                                                        &poll_url,
                                                        &poll_handle,
                                                        true,
                                                    )
                                                    .await;
                                                    let msg = if let Some(err) = err_msg {
                                                        err
                                                    } else if completed || has_tok {
                                                        format!(
                                                            "✓ Signed in to {poll_pid}! Credentials saved and live models refreshed."
                                                        )
                                                    } else {
                                                        format!(
                                                            "OAuth flow for {poll_pid} ended without a token. Try again."
                                                        )
                                                    };
                                                    poll_handle.update(move |s, _| {
                                                        s.settings_notice = Some(msg);
                                                    });
                                                    break;
                                                }
                                            }
                                        });
                                    }
                                }
                                Ok(resp) => {
                                    let status = resp.status();
                                    let err = extract_error_body(resp).await;
                                    handle.update(move |s, _| {
                                        s.settings_notice = Some(format!(
                                            "OAuth sign-in failed for {provider_id} ({status}): {err}"
                                        ));
                                    });
                                }
                                Err(err) => {
                                    let msg = err.to_string();
                                    handle.update(move |s, _| {
                                        s.settings_notice = Some(format!(
                                            "OAuth sign-in request failed for {provider_id}: {msg}"
                                        ));
                                    });
                                }
                            }
                        }
                        UiCommand::SubmitOAuthCode { provider_id, code } => {
                            let (clean_code, state_part) = match code.split_once('#') {
                                Some((c, st)) => {
                                    (c.trim().to_string(), Some(st.trim().to_string()))
                                }
                                None => (code.trim().to_string(), None),
                            };
                            let mut payload = json!({
                                "provider": provider_id,
                                "code": clean_code,
                            });
                            if let Some(st) = state_part.filter(|s| !s.is_empty()) {
                                payload["state"] = json!(st);
                            }
                            match client
                                .post(format!("{url}/api/auth/oauth/exchange"))
                                .json(&payload)
                                .send()
                                .await
                            {
                                Ok(resp) if resp.status().is_success() => {
                                    let pid_ui = provider_id.clone();
                                    handle.update(move |s, _| {
                                        s.oauth_paste_provider_id = None;
                                        s.oauth_code_input = TextEdit::new("");
                                        s.settings_notice = Some(format!(
                                            "Signed in to {pid_ui} and refreshed live models."
                                        ));
                                        s.status_banner = None;
                                    });
                                    refresh_settings_data(&client, url, &handle).await;
                                    let catalog = refresh_models(&client, url, &handle, true).await;
                                    sync_worker_model(
                                        &catalog,
                                        &mut current_model,
                                        &mut current_model_key,
                                        &mut current_thinking,
                                    );
                                }
                                Ok(resp) => {
                                    let status = resp.status();
                                    let err = extract_error_body(resp).await;
                                    handle.update(move |s, _| {
                                        s.settings_notice = Some(format!(
                                            "Code exchange failed for {provider_id} ({status}): {err}"
                                        ));
                                    });
                                }
                                Err(err) => {
                                    let msg = err.to_string();
                                    handle.update(move |s, _| {
                                        s.settings_notice = Some(format!(
                                            "Code exchange request failed for {provider_id}: {msg}"
                                        ));
                                    });
                                }
                            }
                        }
                        UiCommand::RefreshSkills => {
                            let _ = client
                                .post(format!("{url}/api/skills/refresh"))
                                .send()
                                .await;
                            refresh_settings_data(&client, url, &handle).await;
                        }
                        UiCommand::RefreshGit => {
                            refresh_git(&client, url, current_working_dir.as_deref(), &handle)
                                .await;
                        }
                        UiCommand::SendMessage { prompt } => {
                            let stream_running = active_stream
                                .as_ref()
                                .is_some_and(|task| !task.is_finished());
                            let active_sid = current_session_id.lock().await.clone();

                            if stream_running {
                                if let Some(ref sid) = active_sid {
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
                            let shared_sid = Arc::clone(&current_session_id);
                            let safe_key = current_model.as_deref().and_then(|m| {
                                current_model_key
                                    .as_ref()
                                    .filter(|k| model_key_matches(m, k))
                                    .cloned()
                            });
                            let params = ChatTurnParams {
                                session_id: active_sid,
                                working_dir: current_working_dir.clone(),
                                model: current_model.clone(),
                                model_key: safe_key,
                                thinking: current_thinking,
                                work_mode: current_work_mode,
                                permission_mode: current_permission,
                                fast_mode: current_fast_mode,
                            };

                            active_stream = Some(tokio::spawn(async move {
                                stream_chat_turn(&c, &u, params, prompt, shared_sid, &h).await;
                            }));
                        }
                    }
                }
            });
        })
        .ok();

    tx
}

struct ModelCatalogSnapshot {
    options: Vec<ModelOption>,
    default_model: Option<String>,
    default_key: Option<Value>,
}

fn model_key_matches(model_id: &str, key: &Value) -> bool {
    key.get("model_id").and_then(Value::as_str) == Some(model_id)
}

fn sync_worker_model(
    catalog: &ModelCatalogSnapshot,
    current_model: &mut Option<String>,
    current_model_key: &mut Option<Value>,
    current_thinking: &mut ThinkingLevelUi,
) {
    let mut model_changed = false;
    if let Some(ref cur_id) = *current_model {
        if let Some(opt) = catalog.options.iter().find(|o| o.id == *cur_id) {
            let valid = current_model_key
                .as_ref()
                .is_some_and(|k| model_key_matches(cur_id, k));
            if !valid {
                *current_model_key = opt.key.clone();
            }
            *current_thinking = MitsuroUiState::normalize_thinking_for_model(*current_thinking, opt);
            return;
        }
        // Current model is no longer in the configured catalog — fall back to catalog default.
        if catalog.default_model.is_some() {
            *current_model = catalog.default_model.clone();
            *current_model_key = catalog.default_key.clone();
            model_changed = true;
        }
    } else if catalog.default_model.is_some() {
        *current_model = catalog.default_model.clone();
        *current_model_key = catalog.default_key.clone();
        model_changed = true;
    }

    if let Some(ref cur_id) = *current_model {
        if current_model_key
            .as_ref()
            .is_some_and(|k| !model_key_matches(cur_id, k))
        {
            *current_model_key = None;
        }
        if let Some(opt) = catalog.options.iter().find(|o| o.id == *cur_id) {
            if model_changed {
                if let Some(default) = opt.default_reasoning_level {
                    *current_thinking = MitsuroUiState::normalize_thinking_for_model(default, opt);
                    return;
                }
            }
            *current_thinking = MitsuroUiState::normalize_thinking_for_model(*current_thinking, opt);
        }
    }
}

fn folder_name_from_path(path: &str) -> String {
    let trimmed = path.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return "/".to_string();
    }
    std::path::Path::new(trimmed)
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| trimmed.to_string())
}

async fn extract_error_body(resp: reqwest::Response) -> String {
    let raw = resp.text().await.unwrap_or_default();
    if let Ok(json) = serde_json::from_str::<Value>(&raw) {
        if let Some(msg) = json
            .get("error")
            .or_else(|| json.get("message"))
            .and_then(Value::as_str)
        {
            return msg.to_string();
        }
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        "Request rejected by server".to_string()
    } else {
        trimmed.chars().take(200).collect()
    }
}

async fn browse_directory(
    client: &reqwest::Client,
    base_url: &str,
    path: Option<&str>,
    handle: &AppHandle<MitsuroUiState>,
) {
    let mut req = client.get(format!("{base_url}/api/files/browse"));
    if let Some(p) = path.map(str::trim).filter(|p| !p.is_empty()) {
        req = req.query(&[("path", p)]);
    }
    match req.send().await {
        Ok(resp) if resp.status().is_success() => match resp.json::<WireBrowseResponse>().await {
            Ok(data) => {
                let entries = data
                    .directories
                    .into_iter()
                    .map(|d| BrowseDirEntry {
                        name: d.name,
                        path: d.path,
                    })
                    .collect();
                handle.update(move |s, _| {
                    s.folder_browse_current = data.current;
                    s.folder_browse_parent = data.parent;
                    s.folder_browse_entries = entries;
                    s.folder_browse_error = None;
                });
            }
            Err(err) => {
                let msg = format!("Failed to decode folder list: {err}");
                handle.update(move |s, _| s.folder_browse_error = Some(msg));
            }
        },
        Ok(resp) => {
            let status = resp.status();
            let err = extract_error_body(resp).await;
            let msg = format!("Browse failed ({status}): {err}");
            handle.update(move |s, _| s.folder_browse_error = Some(msg));
        }
        Err(err) => {
            let msg = format!("Browse failed: {err}");
            handle.update(move |s, _| s.folder_browse_error = Some(msg));
        }
    }
}

async fn refresh_models(
    client: &reqwest::Client,
    base_url: &str,
    handle: &AppHandle<MitsuroUiState>,
    force_live: bool,
) -> ModelCatalogSnapshot {
    let empty = ModelCatalogSnapshot {
        options: Vec::new(),
        default_model: None,
        default_key: None,
    };
    let resp = if force_live {
        match client
            .post(format!("{base_url}/api/models/refresh"))
            .send()
            .await
        {
            Ok(resp) if resp.status().is_success() => resp,
            _ => {
                let Ok(resp) = client.get(format!("{base_url}/api/models")).send().await else {
                    return empty;
                };
                resp
            }
        }
    } else {
        let Ok(resp) = client.get(format!("{base_url}/api/models")).send().await else {
            return empty;
        };
        resp
    };
    if !resp.status().is_success() {
        return empty;
    }
    let Ok(list) = resp.json::<WireModelsList>().await else {
        return empty;
    };

    let options: Vec<ModelOption> = list
        .models
        .into_iter()
        .map(|m| {
            let provider_id = m
                .provider_id
                .as_ref()
                .and_then(|v| v.as_str().map(ToOwned::to_owned))
                .unwrap_or_else(|| m.provider.to_ascii_lowercase());
            let levels = m
                .supported_reasoning_levels
                .iter()
                .filter(|lvl| !lvl.trim().eq_ignore_ascii_case("ultra"))
                .filter_map(|lvl| ThinkingLevelUi::from_wire(lvl))
                .collect();
            let default_reasoning_level = m
                .default_reasoning_level
                .as_deref()
                .filter(|lvl| !lvl.trim().eq_ignore_ascii_case("ultra"))
                .and_then(ThinkingLevelUi::from_wire);
            let reasoning_output_only = m
                .reasoning_control
                .as_deref()
                .is_some_and(|ctrl| ctrl.trim().eq_ignore_ascii_case("output_only"));
            ModelOption {
                id: m.id,
                display_name: m.display_name,
                provider: m.provider,
                provider_id,
                key: m.key,
                context_window: m.context_window,
                max_output: m.max_output,
                supports_thinking: m.supports_thinking,
                supported_reasoning_levels: levels,
                default_reasoning_level,
                reasoning_is_mandatory: m.reasoning_is_mandatory,
                reasoning_output_only,
                supports_fast_mode: m.supports_fast_mode,
            }
        })
        .collect();

    // Always resolve (default_model, default_key) as a matched pair from the catalog so
    // we never send a `model` ID paired with a different `model_key` (which triggers 400).
    let matched_default = list
        .default_model_key
        .as_ref()
        .and_then(|dk| {
            let key_mid = dk.get("model_id").and_then(Value::as_str);
            options
                .iter()
                .find(|opt| opt.key.as_ref() == Some(dk) || key_mid == Some(opt.id.as_str()))
        })
        .or_else(|| {
            list.default_model
                .as_deref()
                .and_then(|dm| options.iter().find(|opt| opt.id == dm))
        })
        .or_else(|| options.first());

    let (default_model, default_key) = if let Some(opt) = matched_default {
        (Some(opt.id.clone()), opt.key.clone())
    } else {
        let dm = list.default_model;
        let dk = list.default_model_key.filter(|k| {
            dm.as_deref()
                .is_some_and(|m| model_key_matches(m, k))
        });
        (dm, dk)
    };

    let options_ui = options.clone();
    let dm_ui = default_model.clone();
    let dk_ui = default_key.clone();
    handle.update(move |s, _| {
        s.models = options_ui;
        let active_valid = s
            .active_model
            .as_deref()
            .and_then(|cur| s.models.iter().find(|opt| opt.id == cur))
            .map(|opt| opt.key.clone());
        match active_valid {
            Some(matched_key) => {
                let key_ok = s.active_model.as_deref().is_some_and(|cur| {
                    s.active_model_key
                        .as_ref()
                        .is_some_and(|k| model_key_matches(cur, k))
                });
                if !key_ok {
                    s.active_model_key = matched_key;
                }
            }
            None => {
                if dm_ui.is_some() || s.active_model.is_none() {
                    s.active_model = dm_ui;
                    s.active_model_key = dk_ui;
                    if let Some(default) = s
                        .selected_model_option()
                        .and_then(|opt| opt.default_reasoning_level)
                    {
                        s.thinking_level = default;
                    }
                }
            }
        }
        let _ = s.reconcile_thinking_level();
    });

    ModelCatalogSnapshot {
        options,
        default_model,
        default_key,
    }
}

async fn refresh_settings_data(
    client: &reqwest::Client,
    base_url: &str,
    handle: &AppHandle<MitsuroUiState>,
) {
    let (creds_res, skills_res, mem_res, mcp_res) = tokio::join!(
        client.get(format!("{base_url}/api/credentials")).send(),
        client.get(format!("{base_url}/api/skills")).send(),
        client
            .get(format!("{base_url}/api/memories"))
            .query(&[("include_content", "true")])
            .send(),
        client.get(format!("{base_url}/api/mcp")).send(),
    );

    if let Ok(resp) = creds_res {
        if resp.status().is_success() {
            if let Ok(list) = resp.json::<Vec<WireProviderStatus>>().await {
                let providers = list
                    .into_iter()
                    .map(|p| ProviderStatusView {
                        id: p.id,
                        name: p.name,
                        configured: p.configured,
                        has_oauth: p.has_oauth,
                        supports_oauth: p.supports_oauth,
                        is_local: p.is_local,
                        base_url: p.base_url,
                        default_base_url: p.default_base_url,
                        context_window: p.context_window,
                        has_api_key: p.has_api_key,
                    })
                    .collect();
                handle.update(move |s, _| s.providers = providers);
            }
        }
    }

    if let Ok(resp) = skills_res {
        if resp.status().is_success() {
            if let Ok(list) = resp.json::<Vec<WireSkill>>().await {
                let skills = list
                    .into_iter()
                    .map(|sk| SkillSummaryView {
                        name: sk.name,
                        description: sk.description,
                        source: sk.source,
                        enabled: sk.enabled,
                    })
                    .collect();
                handle.update(move |s, _| s.skills = skills);
            }
        }
    }

    if let Ok(resp) = mem_res {
        if resp.status().is_success() {
            if let Ok(list) = resp.json::<WireMemoryList>().await {
                let memories = list
                    .memories
                    .into_iter()
                    .map(|mem| {
                        let preview = mem
                            .content_preview
                            .filter(|p| !p.trim().is_empty())
                            .unwrap_or_else(|| mem.content.chars().take(240).collect());
                        MemorySummaryView {
                            id: mem.id,
                            memory_type: mem.memory_type,
                            title: mem.title,
                            preview,
                            updated_at: compact_timestamp(&mem.updated_at),
                        }
                    })
                    .collect();
                handle.update(move |s, _| s.memories = memories);
            }
        }
    }

    if let Ok(resp) = mcp_res {
        if resp.status().is_success() {
            if let Ok(list) = resp.json::<Vec<WireMcpServer>>().await {
                let servers = list
                    .into_iter()
                    .map(|srv| McpServerView {
                        name: srv.name,
                        server_type: srv.server_type,
                        status: srv.status,
                        connected: srv.connected,
                        tool_count: srv.tool_count,
                        error: srv.error,
                    })
                    .collect();
                handle.update(move |s, _| s.mcp_servers = servers);
            }
        }
    }
}

async fn refresh_git(
    client: &reqwest::Client,
    base_url: &str,
    path: Option<&str>,
    handle: &AppHandle<MitsuroUiState>,
) {
    let mut status_req = client.get(format!("{base_url}/api/git/status"));
    let mut changes_req = client.get(format!("{base_url}/api/git/changes"));
    if let Some(p) = path {
        status_req = status_req.query(&[("path", p)]);
        changes_req = changes_req.query(&[("path", p)]);
    }

    let (status_res, changes_res) = tokio::join!(status_req.send(), changes_req.send());
    let mut view = GitStatusView::default();

    if let Ok(resp) = status_res {
        if resp.status().is_success() {
            if let Ok(st) = resp.json::<WireGitStatus>().await {
                view.in_repo = st.in_repo;
                view.branch = st.branch;
            }
        }
    }

    if let Ok(resp) = changes_res {
        if resp.status().is_success() {
            if let Ok(ch) = resp.json::<WireGitChanges>().await {
                view.in_repo |= ch.in_repo;
                view.files = ch
                    .files
                    .into_iter()
                    .map(|f| GitChangedFileView {
                        path: f.path,
                        status: f.status,
                        additions: f.additions,
                        deletions: f.deletions,
                    })
                    .collect();
            }
        }
    }

    handle.update(move |s, _| s.git = view);
}

async fn refresh_workspace(
    client: &reqwest::Client,
    base_url: &str,
    handle: &AppHandle<MitsuroUiState>,
) -> Option<String> {
    let (projects_res, sessions_res, schedules_res) = tokio::join!(
        client.get(format!("{base_url}/api/projects")).send(),
        client.get(format!("{base_url}/api/sessions")).send(),
        client.get(format!("{base_url}/api/schedules")).send(),
    );

    let mut fetched_projects = None;
    if let Ok(resp) = projects_res {
        if resp.status().is_success() {
            if let Ok(list) = resp.json::<ProjectListResponse>().await {
                fetched_projects = Some(list.projects);
            }
        }
    }

    let mut fetched_threads = None;
    if let Ok(resp) = sessions_res {
        if resp.status().is_success() {
            if let Ok(list) = resp.json::<Vec<WireSession>>().await {
                fetched_threads = Some(map_sessions(list));
            }
        }
    }

    let mut fetched_schedules = None;
    if let Ok(resp) = schedules_res {
        if resp.status().is_success() {
            if let Ok(list) = resp.json::<WireScheduleList>().await {
                fetched_schedules = Some(map_schedules(list.schedules));
            }
        }
    }

    let default_dir = fetched_threads
        .as_ref()
        .and_then(|threads| {
            threads
                .iter()
                .find_map(|t| t.working_dir.clone().or_else(|| t.project_dir.clone()))
        })
        .or_else(|| {
            fetched_projects
                .as_ref()
                .and_then(|projects| projects.iter().find_map(|p| p.root_path.clone()))
        });

    handle.update(move |s, _| {
        if let Some(projects) = fetched_projects {
            s.projects = projects;
        }
        if let Some(threads) = fetched_threads {
            s.threads = threads;
        }
        if let Some(schedules) = fetched_schedules {
            s.schedules = schedules;
        }
        // Auto-expand the first folder group on initial load so threads are immediately visible.
        let first_folder = s
            .folder_groups()
            .into_iter()
            .next()
            .map(|g| (g.key, g.root_path));
        if let Some((first_key, first_root)) = first_folder {
            if s.expanded_folders.is_empty() {
                s.expanded_folders.insert(first_key);
            }
            if s.active_directory.is_none() {
                s.active_directory = first_root;
            }
        }
    });

    default_dir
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
) -> (Option<String>, Option<String>, Option<Value>) {
    let (session_res, tasks_res, queue_res) = tokio::join!(
        client.get(format!("{base_url}/api/sessions/{session_id}")).send(),
        client
            .get(format!("{base_url}/api/sessions/{session_id}/tasks"))
            .send(),
        client
            .get(format!("{base_url}/api/sessions/{session_id}/queue"))
            .send(),
    );

    let mut resolved_wd: Option<String> = None;
    let mut resolved_model: Option<String> = None;
    let mut resolved_key: Option<Value> = None;

    if let Ok(resp) = session_res {
        if resp.status().is_success() {
            if let Ok(detail) = resp.json::<WireSessionWithMessages>().await {
                let turns = messages_to_turns(&detail.messages);
                let model = detail.session.model.clone();
                let model_key = detail.session.model_key.clone();
                let sid = detail.session.id;
                let tokens = detail.session.token_count.unwrap_or(0);
                resolved_wd = detail.session.working_dir.or(detail.session.project_dir);
                resolved_model = model.clone();
                resolved_key = model_key.clone();
                let wd_ui = resolved_wd.clone();
                handle.update(move |s, _| {
                    s.active_thread_id = Some(sid);
                    if let Some(ref wd) = wd_ui {
                        s.active_directory = Some(wd.clone());
                        s.expanded_folders.insert(wd.clone());
                    }
                    if let Some(m) = model {
                        let synced_key = model_key
                            .filter(|k| model_key_matches(&m, k))
                            .or_else(|| {
                                s.models
                                    .iter()
                                    .find(|opt| opt.id == m)
                                    .and_then(|opt| opt.key.clone())
                            });
                        s.active_model = Some(m);
                        s.active_model_key = synced_key;
                    }
                    s.token_count = tokens;
                    s.turns = turns;
                    s.is_streaming = false;
                    s.pending_approval = None;
                    s.status_banner = None;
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

    (resolved_wd, resolved_model, resolved_key)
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
    params: ChatTurnParams,
    prompt: String,
    shared_session_id: Arc<Mutex<Option<String>>>,
    handle: &AppHandle<MitsuroUiState>,
) {
    let mut body = json!({
        "message": prompt,
        "permission_mode": params.permission_mode.as_wire_str(),
        "mode": params.work_mode.as_wire_str(),
        "session_type": "code",
        "thinking_enabled": params.thinking.as_wire_str(),
        "fast_mode": params.fast_mode,
    });
    if let Some(ref sid) = params.session_id {
        body["session_id"] = json!(sid);
    }
    if let Some(ref wd) = params.working_dir {
        body["working_dir"] = json!(wd);
        body["project_dir"] = json!(wd);
        body["workspace_mode"] = json!("selected");
    }
    if let Some(ref model) = params.model {
        body["model"] = json!(model);
        if let Some(ref key) = params.model_key {
            if model_key_matches(model, key) {
                body["model_key"] = key.clone();
            }
        }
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
        let text = extract_error_body(response).await;
        let msg = format!("Server returned {status}: {text}");
        handle.update(move |s, _| {
            s.finish_stream();
            s.status_banner = Some(msg);
        });
        return;
    }

    let header_sid = response
        .headers()
        .get("x-session-id")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let mut active_sid = header_sid.or(params.session_id);
    if let Some(ref sid_owned) = active_sid {
        *shared_session_id.lock().await = Some(sid_owned.clone());
        let sid_ui = sid_owned.clone();
        handle.update(move |s, _| {
            s.active_thread_id = Some(sid_ui);
        });
    }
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
                *shared_session_id.lock().await = Some(sid_owned.clone());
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
            if let Some(delta) = event
                .get("thinking")
                .or_else(|| event.get("delta"))
                .and_then(Value::as_str)
            {
                let text = delta.to_string();
                handle.update(move |s, _| s.push_thinking_delta(&text));
            }
        }
        "usage" => {
            if let Some(total) = event
                .get("total_tokens")
                .or_else(|| event.get("prompt_tokens"))
                .and_then(Value::as_u64)
            {
                handle.update(move |s, _| s.token_count = total as usize);
            }
        }
        "tool_call_start" | "tool_executing" => {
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
            let label = if kind == "tool_executing" {
                "running…"
            } else {
                "preparing…"
            };
            handle.update(move |s, _| {
                s.upsert_tool_call(id, name, ToolCallStatus::Running, label.to_string());
            });
        }
        "tool_approved" | "tool_denied" => {
            handle.update(|s, _| s.pending_approval = None);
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
            token_count: s.token_count,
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

    #[test]
    fn model_key_matching_prevents_mismatched_400_payloads() {
        let key_sonnet = json!({ "provider": "anthropic", "model_id": "claude-sonnet-5-5" });
        let key_opus = json!({ "provider": "anthropic", "model_id": "claude-opus-5-5" });
        assert!(model_key_matches("claude-sonnet-5-5", &key_sonnet));
        assert!(!model_key_matches("claude-sonnet-5-5", &key_opus));

        let catalog = ModelCatalogSnapshot {
            options: vec![ModelOption {
                id: "claude-sonnet-5-5".to_string(),
                display_name: "Claude Sonnet 5.5".to_string(),
                provider: "Anthropic".to_string(),
                provider_id: "anthropic".to_string(),
                key: Some(key_sonnet.clone()),
                context_window: 200_000,
                max_output: 64_000,
                supports_thinking: true,
                supported_reasoning_levels: vec![
                    ThinkingLevelUi::Low,
                    ThinkingLevelUi::Medium,
                    ThinkingLevelUi::High,
                ],
                default_reasoning_level: Some(ThinkingLevelUi::High),
                reasoning_is_mandatory: true,
                reasoning_output_only: false,
                supports_fast_mode: false,
            }],
            default_model: Some("claude-sonnet-5-5".to_string()),
            default_key: Some(key_sonnet.clone()),
        };

        // Mismatched worker key is corrected to the catalog's matching key, and
        // mandatory reasoning clamps Off -> model default (High).
        let mut cur_m = Some("claude-sonnet-5-5".to_string());
        let mut cur_k = Some(key_opus.clone());
        let mut cur_t = ThinkingLevelUi::Off;
        sync_worker_model(&catalog, &mut cur_m, &mut cur_k, &mut cur_t);
        assert_eq!(cur_m.as_deref(), Some("claude-sonnet-5-5"));
        assert_eq!(cur_k, Some(key_sonnet.clone()));
        assert_eq!(cur_t, ThinkingLevelUi::High);

        // Stale model not in configured providers falls back cleanly to matched default pair
        // and adopts the fallback model's default thinking level.
        let mut stale_m = Some("gpt-6.2-sol".to_string());
        let mut stale_k = Some(key_opus);
        let mut stale_t = ThinkingLevelUi::Low;
        sync_worker_model(&catalog, &mut stale_m, &mut stale_k, &mut stale_t);
        assert_eq!(stale_m.as_deref(), Some("claude-sonnet-5-5"));
        assert_eq!(stale_k, Some(key_sonnet));
        assert_eq!(stale_t, ThinkingLevelUi::High);

        assert_eq!(folder_name_from_path("/home/burgess/Work/Mitsuro/"), "Mitsuro");
        assert_eq!(folder_name_from_path("/"), "/");
    }
}
