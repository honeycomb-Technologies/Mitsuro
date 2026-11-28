//! Persistent `/ws/sync` client for Mitsuro Rune Desktop.
//!
//! Maintains a single auto-reconnecting WebSocket connection to `mitsuro-server`:
//! - Sends `Hello` on connect to obtain `WorkspaceContinuityResponse`.
//! - Tracks the active session / new-thread draft subscription and re-subscribes
//!   automatically after reconnects with `(generation, sequence)` replay cursors.
//! - Debounces outbound live composer draft updates (~50 ms; immediate on clear)
//!   so remote surfaces see typing live without flooding frames.

use std::time::Duration;

use futures::{SinkExt, StreamExt};
use mitsuro_protocol::{SyncClientMessage, SyncServerMessage};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

const DRAFT_DEBOUNCE_MS: u64 = 50;
const RECONNECT_MIN_DELAY: Duration = Duration::from_millis(500);
const RECONNECT_MAX_DELAY: Duration = Duration::from_secs(5);

#[derive(Debug, Clone)]
pub enum SyncCommand {
    /// Connect (or reconnect) to a new HTTP base URL (e.g. `http://127.0.0.1:4193`).
    SetServerUrl(String),
    /// Subscribe to an existing session (and optionally focus it for workspace continuity).
    SubscribeSession {
        session_id: String,
        after_generation: u64,
        after_sequence: u64,
        focus: bool,
    },
    /// Subscribe to a pre-creation draft key (when no session is selected yet).
    SubscribeDraft { draft_key: String },
    /// Queue an outbound live draft update (debounced; empty text flushes immediately).
    UpdateDraft {
        draft_key: String,
        session_id: Option<String>,
        text: String,
        cursor_offset: Option<u32>,
    },
    /// Advance the tracked stream cursor for the currently subscribed session.
    NoteStreamCursor {
        session_id: String,
        generation: u64,
        sequence: u64,
    },
}

#[derive(Clone)]
struct PendingDraft {
    draft_key: String,
    session_id: Option<String>,
    text: String,
    cursor_offset: Option<u32>,
}

#[derive(Clone)]
enum ActiveTarget {
    Session {
        session_id: String,
        generation: u64,
        sequence: u64,
        focus: bool,
    },
    Draft {
        draft_key: String,
    },
}

pub fn spawn_sync_client(
    client_id: String,
    surface: String,
    incoming_tx: mpsc::UnboundedSender<SyncServerMessage>,
) -> mpsc::UnboundedSender<SyncCommand> {
    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<SyncCommand>();

    tokio::spawn(async move {
        let mut base_url: Option<String>;
        let mut active_target: Option<ActiveTarget> = None;
        let mut pending_draft: Option<PendingDraft> = None;
        let mut local_seq: u64 = 0;

        // Wait until we have a server URL.
        loop {
            let Some(cmd) = cmd_rx.recv().await else {
                return;
            };
            match cmd {
                SyncCommand::SetServerUrl(url) => {
                    base_url = Some(url);
                    break;
                }
                SyncCommand::SubscribeSession {
                    session_id,
                    after_generation,
                    after_sequence,
                    focus,
                } => {
                    active_target = Some(ActiveTarget::Session {
                        session_id,
                        generation: after_generation,
                        sequence: after_sequence,
                        focus,
                    });
                }
                SyncCommand::SubscribeDraft { draft_key } => {
                    active_target = Some(ActiveTarget::Draft { draft_key });
                }
                SyncCommand::UpdateDraft {
                    draft_key,
                    session_id,
                    text,
                    cursor_offset,
                } => {
                    pending_draft = Some(PendingDraft {
                        draft_key,
                        session_id,
                        text,
                        cursor_offset,
                    });
                }
                SyncCommand::NoteStreamCursor { .. } => {}
            }
        }

        let mut backoff = RECONNECT_MIN_DELAY;

        loop {
            let Some(ref http_url) = base_url else {
                tokio::time::sleep(RECONNECT_MIN_DELAY).await;
                continue;
            };
            let ws_url = http_to_ws_sync_url(http_url);

            let Ok((ws_stream, _)) = tokio_tungstenite::connect_async(&ws_url).await else {
                // Drain commands while waiting to reconnect so URL changes apply immediately.
                let sleep = tokio::time::sleep(backoff);
                tokio::pin!(sleep);
                let mut url_changed = false;
                loop {
                    tokio::select! {
                        biased;
                        maybe_cmd = cmd_rx.recv() => match maybe_cmd {
                            None => return,
                            Some(SyncCommand::SetServerUrl(url)) => {
                                base_url = Some(url);
                                url_changed = true;
                                break;
                            }
                            Some(SyncCommand::SubscribeSession { session_id, after_generation, after_sequence, focus }) => {
                                active_target = Some(ActiveTarget::Session {
                                    session_id,
                                    generation: after_generation,
                                    sequence: after_sequence,
                                    focus,
                                });
                            }
                            Some(SyncCommand::SubscribeDraft { draft_key }) => {
                                active_target = Some(ActiveTarget::Draft { draft_key });
                            }
                            Some(SyncCommand::UpdateDraft { draft_key, session_id, text, cursor_offset }) => {
                                pending_draft = Some(PendingDraft { draft_key, session_id, text, cursor_offset });
                            }
                            Some(SyncCommand::NoteStreamCursor { session_id, generation, sequence }) => {
                                if let Some(ActiveTarget::Session { session_id: ref sid, generation: ref mut g, sequence: ref mut s, .. }) = active_target {
                                    if sid == &session_id {
                                        *g = generation;
                                        *s = sequence;
                                    }
                                }
                            }
                        },
                        _ = &mut sleep => break,
                    }
                }
                backoff = if url_changed {
                    RECONNECT_MIN_DELAY
                } else {
                    (backoff * 2).min(RECONNECT_MAX_DELAY)
                };
                continue;
            };

            backoff = RECONNECT_MIN_DELAY;
            let (mut ws_sink, mut ws_read) = ws_stream.split();

            // 1. Send Hello.
            let hello = SyncClientMessage::Hello {
                client_id: client_id.clone(),
                surface: surface.clone(),
                working_dir: None,
            };
            if !send_ws_msg(&mut ws_sink, &hello).await {
                continue;
            }

            // 2. Restore active subscription if one was already chosen before (re)connect.
            if let Some(ref target) = active_target {
                let msg = target_to_subscribe_msg(target);
                if !send_ws_msg(&mut ws_sink, &msg).await {
                    continue;
                }
            }

            // 3. Flush any queued draft right after subscribing.
            if let Some(draft) = pending_draft.take() {
                local_seq = local_seq.wrapping_add(1);
                let msg = SyncClientMessage::UpdateDraft {
                    draft_key: draft.draft_key,
                    session_id: draft.session_id,
                    text: draft.text,
                    cursor_offset: draft.cursor_offset,
                    base_revision: 0,
                    local_seq,
                };
                if !send_ws_msg(&mut ws_sink, &msg).await {
                    continue;
                }
            }

            let mut draft_deadline: Option<tokio::time::Instant> = None;

            loop {
                tokio::select! {
                    biased;
                    maybe_cmd = cmd_rx.recv() => {
                        let Some(cmd) = maybe_cmd else {
                            let _ = ws_sink.close().await;
                            return;
                        };
                        match cmd {
                            SyncCommand::SetServerUrl(url) => {
                                if base_url.as_deref() != Some(url.as_str()) {
                                    base_url = Some(url);
                                    let _ = ws_sink.close().await;
                                    break;
                                }
                            }
                            SyncCommand::SubscribeSession {
                                session_id,
                                after_generation,
                                after_sequence,
                                focus,
                            } => {
                                // Flush pending draft for the previous context before switching.
                                if let Some(draft) = pending_draft.take() {
                                    draft_deadline = None;
                                    local_seq = local_seq.wrapping_add(1);
                                    let _ = send_ws_msg(
                                        &mut ws_sink,
                                        &SyncClientMessage::UpdateDraft {
                                            draft_key: draft.draft_key,
                                            session_id: draft.session_id,
                                            text: draft.text,
                                            cursor_offset: draft.cursor_offset,
                                            base_revision: 0,
                                            local_seq,
                                        },
                                    )
                                    .await;
                                }
                                if let Some(prev) = active_target.take() {
                                    if let Some(unsub) = target_to_unsubscribe_msg(&prev, Some(&session_id)) {
                                        let _ = send_ws_msg(&mut ws_sink, &unsub).await;
                                    }
                                }
                                let next = ActiveTarget::Session {
                                    session_id,
                                    generation: after_generation,
                                    sequence: after_sequence,
                                    focus,
                                };
                                let sub = target_to_subscribe_msg(&next);
                                active_target = Some(next);
                                if !send_ws_msg(&mut ws_sink, &sub).await {
                                    break;
                                }
                            }
                            SyncCommand::SubscribeDraft { draft_key } => {
                                if let Some(prev) = active_target.take() {
                                    if let Some(unsub) = target_to_unsubscribe_msg(&prev, Some(&draft_key)) {
                                        let _ = send_ws_msg(&mut ws_sink, &unsub).await;
                                    }
                                }
                                let next = ActiveTarget::Draft { draft_key };
                                let sub = target_to_subscribe_msg(&next);
                                active_target = Some(next);
                                if !send_ws_msg(&mut ws_sink, &sub).await {
                                    break;
                                }
                            }
                            SyncCommand::UpdateDraft {
                                draft_key,
                                session_id,
                                text,
                                cursor_offset,
                            } => {
                                let immediate = text.is_empty();
                                pending_draft = Some(PendingDraft {
                                    draft_key,
                                    session_id,
                                    text,
                                    cursor_offset,
                                });
                                if immediate {
                                    draft_deadline = None;
                                    if let Some(draft) = pending_draft.take() {
                                        local_seq = local_seq.wrapping_add(1);
                                        let msg = SyncClientMessage::UpdateDraft {
                                            draft_key: draft.draft_key,
                                            session_id: draft.session_id,
                                            text: draft.text,
                                            cursor_offset: draft.cursor_offset,
                                            base_revision: 0,
                                            local_seq,
                                        };
                                        if !send_ws_msg(&mut ws_sink, &msg).await {
                                            break;
                                        }
                                    }
                                } else {
                                    draft_deadline = Some(
                                        tokio::time::Instant::now()
                                            + Duration::from_millis(DRAFT_DEBOUNCE_MS),
                                    );
                                }
                            }
                            SyncCommand::NoteStreamCursor {
                                session_id,
                                generation,
                                sequence,
                            } => {
                                if let Some(ActiveTarget::Session {
                                    session_id: ref sid,
                                    generation: ref mut g,
                                    sequence: ref mut s,
                                    ..
                                }) = active_target
                                {
                                    if sid == &session_id
                                        && (generation > *g
                                            || (generation == *g && sequence > *s))
                                    {
                                        *g = generation;
                                        *s = sequence;
                                    }
                                }
                            }
                        }
                    }
                    _ = async {
                        match draft_deadline {
                            Some(deadline) => tokio::time::sleep_until(deadline).await,
                            None => std::future::pending::<()>().await,
                        }
                    } => {
                        draft_deadline = None;
                        if let Some(draft) = pending_draft.take() {
                            local_seq = local_seq.wrapping_add(1);
                            let msg = SyncClientMessage::UpdateDraft {
                                draft_key: draft.draft_key,
                                session_id: draft.session_id,
                                text: draft.text,
                                cursor_offset: draft.cursor_offset,
                                base_revision: 0,
                                local_seq,
                            };
                            if !send_ws_msg(&mut ws_sink, &msg).await {
                                break;
                            }
                        }
                    }
                    maybe_frame = ws_read.next() => {
                        let Some(Ok(frame)) = maybe_frame else {
                            break;
                        };
                        match frame {
                            Message::Text(raw) => {
                                if let Ok(msg) = serde_json::from_str::<SyncServerMessage>(&raw) {
                                    if let SyncServerMessage::AgentEvent {
                                        ref session_id,
                                        generation,
                                        sequence,
                                        ..
                                    } = msg
                                    {
                                        if let Some(ActiveTarget::Session {
                                            session_id: ref sid,
                                            generation: ref mut g,
                                            sequence: ref mut s,
                                            ..
                                        }) = active_target
                                        {
                                            if sid == session_id {
                                                *g = generation;
                                                *s = sequence;
                                            }
                                        }
                                    }
                                    if incoming_tx.send(msg).is_err() {
                                        return;
                                    }
                                }
                            }
                            Message::Ping(payload) => {
                                let _ = ws_sink.send(Message::Pong(payload)).await;
                            }
                            Message::Close(_) => break,
                            _ => {}
                        }
                    }
                }
            }

            tokio::time::sleep(backoff).await;
            backoff = (backoff * 2).min(RECONNECT_MAX_DELAY);
        }
    });

    cmd_tx
}

fn target_to_subscribe_msg(target: &ActiveTarget) -> SyncClientMessage {
    match target {
        ActiveTarget::Session {
            session_id,
            generation,
            sequence,
            focus,
        } => SyncClientMessage::SubscribeSession {
            session_id: session_id.clone(),
            after_generation: *generation,
            after_sequence: *sequence,
            focus: *focus,
        },
        ActiveTarget::Draft { draft_key } => SyncClientMessage::SubscribeDraft {
            draft_key: draft_key.clone(),
        },
    }
}

fn target_to_unsubscribe_msg(
    prev: &ActiveTarget,
    next_key: Option<&str>,
) -> Option<SyncClientMessage> {
    match prev {
        ActiveTarget::Session { session_id, .. } => {
            if next_key == Some(session_id.as_str()) {
                return None;
            }
            Some(SyncClientMessage::UnsubscribeSession {
                session_id: session_id.clone(),
            })
        }
        ActiveTarget::Draft { draft_key } => {
            if next_key == Some(draft_key.as_str()) {
                return None;
            }
            Some(SyncClientMessage::UnsubscribeDraft {
                draft_key: draft_key.clone(),
            })
        }
    }
}

async fn send_ws_msg<S>(sink: &mut S, msg: &SyncClientMessage) -> bool
where
    S: futures::Sink<Message> + Unpin,
{
    let Ok(payload) = serde_json::to_string(msg) else {
        return true;
    };
    sink.send(Message::Text(payload)).await.is_ok()
}

pub fn http_to_ws_sync_url(http_base: &str) -> String {
    let trimmed = http_base.trim().trim_end_matches('/');
    if let Some(rest) = trimmed.strip_prefix("https://") {
        format!("wss://{rest}/ws/sync")
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        format!("ws://{rest}/ws/sync")
    } else {
        format!("ws://{trimmed}/ws/sync")
    }
}
