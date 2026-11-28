//! Live multi-tab PTY terminal host backed by `libghostty-vt`.
//!
//! Connects first to `mitsuro-server`'s persistent PTY API (`/api/terminals`,
//! `/api/terminals/:id/control`, `WS /api/terminals/:id/stream`) so terminal sessions
//! survive client reconnects and stay aligned with Honey/mobile. If the server PTY
//! endpoint is unreachable, falls back cleanly to a local `portable-pty` shell so
//! desktop always has a real interactive `libghostty-vt` terminal.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use futures::{SinkExt, StreamExt};
use mitsuro_ui::MitsuroUiState;
use portable_pty::{native_pty_system, CommandBuilder, MasterPty, PtySize};
use rune::AppHandle;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::mpsc;
use tokio_tungstenite::{connect_async, tungstenite::Message as WsMessage};
use uuid::Uuid;

use crate::ghostty::GhosttyVtTerminal;

enum PtyTabMsg {
    Input(Vec<u8>),
    Resize(u16, u16),
    Scroll(i32),
    Clear,
    Close,
}

#[derive(Clone)]
struct PtyTabEntry {
    tx: mpsc::UnboundedSender<PtyTabMsg>,
    working_dir: Option<String>,
    cols: u16,
    rows: u16,
}

/// Manages all open desktop PTY tabs.
pub struct TerminalHostManager {
    client_id: String,
    tabs: HashMap<String, PtyTabEntry>,
}

impl TerminalHostManager {
    pub fn new() -> Self {
        Self {
            client_id: format!("mitsuro-rune-{}", Uuid::new_v4().simple()),
            tabs: HashMap::new(),
        }
    }

    pub fn create_tab(
        &mut self,
        tab_id: String,
        working_dir: Option<String>,
        cols: u16,
        rows: u16,
        dark: bool,
        http: reqwest::Client,
        base_url: String,
        handle: AppHandle<MitsuroUiState>,
    ) {
        if let Some(prev) = self.tabs.remove(&tab_id) {
            let _ = prev.tx.send(PtyTabMsg::Close);
        }
        let (tx, rx) = mpsc::unbounded_channel();
        self.tabs.insert(
            tab_id.clone(),
            PtyTabEntry {
                tx,
                working_dir: working_dir.clone(),
                cols,
                rows,
            },
        );
        let client_id = self.client_id.clone();
        tokio::spawn(async move {
            run_terminal_tab(
                tab_id,
                working_dir,
                cols,
                rows,
                dark,
                client_id,
                http,
                base_url,
                handle,
                rx,
            )
            .await;
        });
    }

    pub fn reconnect_tab(
        &mut self,
        tab_id: String,
        dark: bool,
        http: reqwest::Client,
        base_url: String,
        handle: AppHandle<MitsuroUiState>,
    ) {
        let (wd, cols, rows) = self
            .tabs
            .get(&tab_id)
            .map(|e| (e.working_dir.clone(), e.cols, e.rows))
            .unwrap_or((None, 80, 24));
        self.create_tab(tab_id, wd, cols, rows, dark, http, base_url, handle);
    }

    pub fn send_input(&self, tab_id: &str, bytes: Vec<u8>) {
        if let Some(tab) = self.tabs.get(tab_id) {
            let _ = tab.tx.send(PtyTabMsg::Input(bytes));
        }
    }

    pub fn resize(&mut self, tab_id: &str, cols: u16, rows: u16) {
        if let Some(tab) = self.tabs.get_mut(tab_id) {
            tab.cols = cols;
            tab.rows = rows;
            let _ = tab.tx.send(PtyTabMsg::Resize(cols, rows));
        }
    }

    pub fn scroll(&self, tab_id: &str, delta_lines: i32) {
        if let Some(tab) = self.tabs.get(tab_id) {
            let _ = tab.tx.send(PtyTabMsg::Scroll(delta_lines));
        }
    }

    pub fn clear(&self, tab_id: &str) {
        if let Some(tab) = self.tabs.get(tab_id) {
            let _ = tab.tx.send(PtyTabMsg::Clear);
        }
    }

    pub fn close_tab(&mut self, tab_id: &str) {
        if let Some(tab) = self.tabs.remove(tab_id) {
            let _ = tab.tx.send(PtyTabMsg::Close);
        }
    }
}

pub fn open_external_ghostty(working_dir: Option<&str>) {
    let mut cmd = std::process::Command::new("ghostty");
    if let Some(dir) = working_dir.filter(|d| !d.trim().is_empty()) {
        cmd.arg(format!("--working-directory={dir}"));
    }
    let _ = cmd.spawn();
}

#[derive(Debug, Deserialize)]
struct WireTerminalDescriptor {
    id: String,
    stream_url: String,
}

#[derive(Debug, Deserialize)]
struct WireControlLease {
    lease_token: String,
}

#[derive(Debug, Deserialize)]
struct WireTakeControlResp {
    lease: WireControlLease,
}

#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum WireTerminalCommand {
    Input {
        lease_token: String,
        bytes: String,
    },
    Resize {
        lease_token: String,
        cols: u16,
        rows: u16,
    },
    Ping {
        lease_token: Option<String>,
    },
    Detach,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum WireTerminalEvent {
    Ready {
        #[allow(dead_code)]
        next_offset: u64,
    },
    Output {
        #[allow(dead_code)]
        offset: u64,
        bytes: String,
    },
    Gap {},
    Disconnected {
        reason: String,
    },
    ControlChanged {},
    CommandRejected {
        message: String,
    },
    Exited {
        exit_code: Option<i32>,
    },
    Pong,
}

#[allow(clippy::too_many_arguments)]
async fn run_terminal_tab(
    tab_id: String,
    working_dir: Option<String>,
    cols: u16,
    rows: u16,
    dark: bool,
    client_id: String,
    http: reqwest::Client,
    base_url: String,
    handle: AppHandle<MitsuroUiState>,
    mut rx: mpsc::UnboundedReceiver<PtyTabMsg>,
) {
    let mut vt = match GhosttyVtTerminal::new(cols, rows, dark) {
        Ok(vt) => vt,
        Err(err) => {
            update_tab_status(
                &handle,
                &tab_id,
                false,
                None,
                "libghostty-vt",
                Some(format!("Failed starting libghostty-vt: {err}")),
                None,
            );
            return;
        }
    };

    // 1. Try server-owned persistent PTY first (`/api/terminals`).
    if let Ok((term_id, lease_token, ws_url)) = create_server_pty(
        &http,
        &base_url,
        working_dir.as_deref(),
        cols,
        rows,
        &client_id,
    )
    .await
    {
        if run_server_pty_loop(
            &tab_id,
            &term_id,
            &lease_token,
            &ws_url,
            &http,
            &base_url,
            &handle,
            &mut vt,
            &mut rx,
        )
        .await
        {
            return;
        }
    }

    // 2. Seamless local `portable-pty` fallback powered by the exact same `libghostty-vt` engine.
    run_local_pty_loop(
        &tab_id,
        working_dir.as_deref(),
        cols,
        rows,
        &handle,
        &mut vt,
        &mut rx,
    )
    .await;
}

async fn create_server_pty(
    http: &reqwest::Client,
    base_url: &str,
    working_dir: Option<&str>,
    cols: u16,
    rows: u16,
    client_id: &str,
) -> anyhow::Result<(String, String, String)> {
    let mut body = json!({ "cols": cols, "rows": rows });
    if let Some(wd) = working_dir.filter(|d| !d.trim().is_empty()) {
        body["working_dir"] = json!(wd);
    }
    let resp = http
        .post(format!("{base_url}/api/terminals"))
        .json(&body)
        .send()
        .await?;
    if !resp.status().is_success() {
        anyhow::bail!("POST /api/terminals returned {}", resp.status());
    }
    let desc: WireTerminalDescriptor = resp.json().await?;

    let ctrl_resp = http
        .post(format!("{base_url}/api/terminals/{}/control", desc.id))
        .json(&json!({ "client_id": client_id }))
        .send()
        .await?;
    if !ctrl_resp.status().is_success() {
        anyhow::bail!(
            "POST /api/terminals/{}/control returned {}",
            desc.id,
            ctrl_resp.status()
        );
    }
    let ctrl: WireTakeControlResp = ctrl_resp.json().await?;

    let ws_base = base_url
        .replacen("https://", "wss://", 1)
        .replacen("http://", "ws://", 1);
    let stream_path = if desc.stream_url.starts_with('/') {
        desc.stream_url
    } else {
        format!("/api/terminals/{}/stream", desc.id)
    };
    let ws_url = format!("{ws_base}{stream_path}?after_offset=0");
    Ok((desc.id, ctrl.lease.lease_token, ws_url))
}

#[allow(clippy::too_many_arguments)]
async fn run_server_pty_loop(
    tab_id: &str,
    term_id: &str,
    lease_token: &str,
    ws_url: &str,
    http: &reqwest::Client,
    base_url: &str,
    handle: &AppHandle<MitsuroUiState>,
    vt: &mut GhosttyVtTerminal,
    rx: &mut mpsc::UnboundedReceiver<PtyTabMsg>,
) -> bool {
    let Ok((ws_stream, _)) = connect_async(ws_url).await else {
        return false;
    };
    update_tab_status(
        handle,
        tab_id,
        true,
        Some(term_id.to_string()),
        "libghostty-vt · Honey PTY",
        None,
        None,
    );

    let (mut ws_tx, mut ws_rx) = ws_stream.split();
    let mut heartbeat = tokio::time::interval(Duration::from_secs(6));
    let mut flush_tick = tokio::time::interval(Duration::from_millis(16));
    let mut dirty = true;
    let mut last_push = Instant::now() - Duration::from_secs(1);

    loop {
        tokio::select! {
            _ = heartbeat.tick() => {
                let ping = WireTerminalCommand::Ping { lease_token: Some(lease_token.to_string()) };
                if let Ok(txt) = serde_json::to_string(&ping) {
                    if ws_tx.send(WsMessage::Text(txt)).await.is_err() {
                        break;
                    }
                }
            }
            _ = flush_tick.tick(), if dirty && last_push.elapsed() >= Duration::from_millis(14) => {
                push_vt_snapshot(handle, tab_id, vt);
                dirty = false;
                last_push = Instant::now();
            }
            frame = ws_rx.next() => {
                let Some(Ok(msg)) = frame else {
                    update_tab_status(handle, tab_id, false, Some(term_id.to_string()), "libghostty-vt · Honey PTY", Some("Terminal stream disconnected".to_string()), None);
                    break;
                };
                if let WsMessage::Text(text) = msg {
                    if let Ok(ev) = serde_json::from_str::<WireTerminalEvent>(&text) {
                        match ev {
                            WireTerminalEvent::Output { bytes, .. } => {
                                if let Ok(raw) = BASE64.decode(bytes.as_bytes()) {
                                    if let Ok(reply) = vt.write(&raw) {
                                        if !reply.is_empty() {
                                            let cmd = WireTerminalCommand::Input {
                                                lease_token: lease_token.to_string(),
                                                bytes: BASE64.encode(&reply),
                                            };
                                            if let Ok(s) = serde_json::to_string(&cmd) {
                                                let _ = ws_tx.send(WsMessage::Text(s)).await;
                                            }
                                        }
                                    }
                                    dirty = true;
                                }
                            }
                            WireTerminalEvent::Exited { exit_code } => {
                                push_vt_snapshot(handle, tab_id, vt);
                                update_tab_status(handle, tab_id, false, Some(term_id.to_string()), "libghostty-vt · Honey PTY", None, exit_code);
                                break;
                            }
                            WireTerminalEvent::Disconnected { reason } => {
                                update_tab_status(handle, tab_id, false, Some(term_id.to_string()), "libghostty-vt · Honey PTY", Some(reason), None);
                                break;
                            }
                            WireTerminalEvent::CommandRejected { message } => {
                                update_tab_status(handle, tab_id, true, Some(term_id.to_string()), "libghostty-vt · Honey PTY", Some(message), None);
                            }
                            WireTerminalEvent::Ready { .. }
                            | WireTerminalEvent::Gap {}
                            | WireTerminalEvent::ControlChanged {}
                            | WireTerminalEvent::Pong => {}
                        }
                    }
                }
            }
            cmd = rx.recv() => {
                match cmd {
                    Some(PtyTabMsg::Input(bytes)) => {
                        let wire = WireTerminalCommand::Input {
                            lease_token: lease_token.to_string(),
                            bytes: BASE64.encode(&bytes),
                        };
                        if let Ok(txt) = serde_json::to_string(&wire) {
                            let _ = ws_tx.send(WsMessage::Text(txt)).await;
                        }
                    }
                    Some(PtyTabMsg::Resize(c, r)) => {
                        let _ = vt.resize(c, r);
                        dirty = true;
                        let wire = WireTerminalCommand::Resize {
                            lease_token: lease_token.to_string(),
                            cols: c,
                            rows: r,
                        };
                        if let Ok(txt) = serde_json::to_string(&wire) {
                            let _ = ws_tx.send(WsMessage::Text(txt)).await;
                        }
                    }
                    Some(PtyTabMsg::Scroll(delta)) => {
                        vt.scroll(delta);
                        push_vt_snapshot(handle, tab_id, vt);
                        dirty = false;
                    }
                    Some(PtyTabMsg::Clear) => {
                        let _ = vt.clear();
                        push_vt_snapshot(handle, tab_id, vt);
                        dirty = false;
                    }
                    Some(PtyTabMsg::Close) | None => {
                        let _ = ws_tx
                            .send(WsMessage::Text(
                                serde_json::to_string(&WireTerminalCommand::Detach).unwrap_or_default(),
                            ))
                            .await;
                        let _ = http
                            .delete(format!("{base_url}/api/terminals/{term_id}"))
                            .header("x-mitsuro-control-lease", lease_token)
                            .send()
                            .await;
                        break;
                    }
                }
            }
        }
    }
    true
}

async fn run_local_pty_loop(
    tab_id: &str,
    working_dir: Option<&str>,
    cols: u16,
    rows: u16,
    handle: &AppHandle<MitsuroUiState>,
    vt: &mut GhosttyVtTerminal,
    rx: &mut mpsc::UnboundedReceiver<PtyTabMsg>,
) {
    let pty_system = native_pty_system();
    let pair = match pty_system.openpty(PtySize {
        rows,
        cols,
        pixel_width: 0,
        pixel_height: 0,
    }) {
        Ok(pair) => pair,
        Err(err) => {
            update_tab_status(
                handle,
                tab_id,
                false,
                None,
                "libghostty-vt · Local PTY",
                Some(format!("Failed to open local PTY: {err}")),
                None,
            );
            return;
        }
    };

    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/bash".to_string());
    let mut cmd = CommandBuilder::new(&shell);
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    if let Some(dir) = working_dir.filter(|d| !d.trim().is_empty()) {
        cmd.cwd(dir);
    }
    let mut child = match pair.slave.spawn_command(cmd) {
        Ok(child) => child,
        Err(err) => {
            update_tab_status(
                handle,
                tab_id,
                false,
                None,
                "libghostty-vt · Local PTY",
                Some(format!("Failed spawning shell {shell}: {err}")),
                None,
            );
            return;
        }
    };
    drop(pair.slave);

    let Ok(mut reader) = pair.master.try_clone_reader() else {
        return;
    };
    let Ok(writer) = pair.master.take_writer() else {
        return;
    };
    let master: Arc<Mutex<Box<dyn MasterPty + Send>>> = Arc::new(Mutex::new(pair.master));
    let writer: Arc<Mutex<Box<dyn Write + Send>>> = Arc::new(Mutex::new(writer));

    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<Vec<u8>>();
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if out_tx.send(buf[..n].to_vec()).is_err() {
                        break;
                    }
                }
            }
        }
    });

    update_tab_status(
        handle,
        tab_id,
        true,
        None,
        "libghostty-vt · Local PTY",
        None,
        None,
    );

    let mut flush_tick = tokio::time::interval(Duration::from_millis(16));
    let mut dirty = true;
    let mut last_push = Instant::now() - Duration::from_secs(1);

    loop {
        tokio::select! {
            _ = flush_tick.tick(), if dirty && last_push.elapsed() >= Duration::from_millis(14) => {
                push_vt_snapshot(handle, tab_id, vt);
                dirty = false;
                last_push = Instant::now();
            }
            chunk = out_rx.recv() => {
                let Some(raw) = chunk else {
                    let code = child.wait().ok().map(|s| s.exit_code() as i32);
                    push_vt_snapshot(handle, tab_id, vt);
                    update_tab_status(handle, tab_id, false, None, "libghostty-vt · Local PTY", None, code);
                    break;
                };
                if let Ok(reply) = vt.write(&raw) {
                    if !reply.is_empty() {
                        if let Ok(mut w) = writer.lock() {
                            let _ = w.write_all(&reply);
                            let _ = w.flush();
                        }
                    }
                }
                dirty = true;
            }
            msg = rx.recv() => {
                match msg {
                    Some(PtyTabMsg::Input(bytes)) => {
                        if let Ok(mut w) = writer.lock() {
                            let _ = w.write_all(&bytes);
                            let _ = w.flush();
                        }
                    }
                    Some(PtyTabMsg::Resize(c, r)) => {
                        let _ = vt.resize(c, r);
                        if let Ok(m) = master.lock() {
                            let _ = m.resize(PtySize {
                                rows: r,
                                cols: c,
                                pixel_width: 0,
                                pixel_height: 0,
                            });
                        }
                        dirty = true;
                    }
                    Some(PtyTabMsg::Scroll(delta)) => {
                        vt.scroll(delta);
                        push_vt_snapshot(handle, tab_id, vt);
                        dirty = false;
                    }
                    Some(PtyTabMsg::Clear) => {
                        let _ = vt.clear();
                        push_vt_snapshot(handle, tab_id, vt);
                        dirty = false;
                    }
                    Some(PtyTabMsg::Close) | None => {
                        let _ = child.kill();
                        break;
                    }
                }
            }
        }
    }
}

fn push_vt_snapshot(handle: &AppHandle<MitsuroUiState>, tab_id: &str, vt: &mut GhosttyVtTerminal) {
    let Ok(snap) = vt.snapshot() else {
        return;
    };
    let id = tab_id.to_string();
    handle.update(move |s, _| {
        if let Some(tab) = s.terminal_tabs.iter_mut().find(|t| t.id == id) {
            if let Some(ref title) = snap.title {
                tab.label = title.clone();
            }
            tab.viewport = snap;
        }
    });
}

fn update_tab_status(
    handle: &AppHandle<MitsuroUiState>,
    tab_id: &str,
    connected: bool,
    server_id: Option<String>,
    backend_label: &str,
    error: Option<String>,
    exited_code: Option<i32>,
) {
    let id = tab_id.to_string();
    let backend = backend_label.to_string();
    handle.update(move |s, _| {
        if let Some(tab) = s.terminal_tabs.iter_mut().find(|t| t.id == id) {
            tab.connected = connected;
            if server_id.is_some() {
                tab.server_id = server_id;
            }
            tab.backend_label = backend;
            tab.error = error;
            tab.exited_code = exited_code;
        }
    });
}
