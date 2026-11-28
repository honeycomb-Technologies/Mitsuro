//! Runtime Anthropic prompt-cache keepalive runner and session registry.
//!
//! Covers both pause regimes where a 5-minute Anthropic ephemeral cache can go cold:
//! 1. In-turn pauses (long tool execution or supervised approval waits) via the
//!    scoped RAII `CacheKeepaliveGuard`, which cancels automatically on drop.
//! 2. Between-turn pauses (`AwaitingInput` / `Completed`) via the bounded
//!    per-session `PromptCacheKeepaliveRegistry`, which cancels immediately when
//!    the next turn starts and stops cleanly after `policy.max_warmups`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use tokio_util::sync::CancellationToken;
use tracing::{debug, warn};

use crate::ai::client::config::{
    evaluate_cache_warming, CacheWarmingDecision, CacheWarmingPolicy, CacheWarmingState,
    CallOptions,
};
use crate::ai::client::AiClient;
use crate::ai::types::ModelMessage;

const MAX_CONCURRENT_SESSION_KEEPALIVES: usize = 64;

/// Immutable request prefix snapshot needed to warm an Anthropic prompt cache.
#[derive(Clone)]
pub struct CacheKeepaliveSnapshot {
    pub ai_client: Arc<AiClient>,
    pub messages: Vec<ModelMessage>,
    pub options: CallOptions,
    pub cached_prompt_tokens: usize,
    pub last_activity: Instant,
}

impl CacheKeepaliveSnapshot {
    pub fn new(
        ai_client: Arc<AiClient>,
        messages: Vec<ModelMessage>,
        options: CallOptions,
        cached_prompt_tokens: usize,
    ) -> Self {
        Self {
            ai_client,
            messages,
            options,
            cached_prompt_tokens,
            last_activity: Instant::now(),
        }
    }

    fn is_eligible(&self, policy: CacheWarmingPolicy) -> bool {
        let state = CacheWarmingState {
            cached_prompt_tokens: self.cached_prompt_tokens,
            warmups_used: 0,
        };
        !matches!(
            evaluate_cache_warming(
                self.ai_client.provider_id(),
                self.ai_client.config().api_format,
                &self.ai_client.config().model,
                &self.options,
                state,
                Duration::ZERO,
                policy,
            ),
            CacheWarmingDecision::Skip(_)
        )
    }
}

/// Scoped RAII guard that keeps a prompt cache warm while a long tool or
/// supervised approval wait is in flight, and cancels immediately on drop.
pub struct CacheKeepaliveGuard {
    cancel: CancellationToken,
}

impl CacheKeepaliveGuard {
    pub fn start_default(snapshot: CacheKeepaliveSnapshot) -> Option<Self> {
        Self::start(snapshot, CacheWarmingPolicy::default())
    }

    pub fn start(snapshot: CacheKeepaliveSnapshot, policy: CacheWarmingPolicy) -> Option<Self> {
        if !snapshot.is_eligible(policy) {
            return None;
        }
        let cancel = CancellationToken::new();
        spawn_keepalive_loop(None, snapshot, policy, cancel.clone());
        Some(Self { cancel })
    }
}

impl Drop for CacheKeepaliveGuard {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

struct ArmedSessionEntry {
    armed_at: Instant,
    cancel: CancellationToken,
}

/// Bounded per-session registry for between-turn cache keepalives (`AwaitingInput`
/// and `Completed` pause windows).
pub struct PromptCacheKeepaliveRegistry {
    policy: CacheWarmingPolicy,
    entries: Mutex<HashMap<String, ArmedSessionEntry>>,
}

impl Default for PromptCacheKeepaliveRegistry {
    fn default() -> Self {
        Self::new(CacheWarmingPolicy::default())
    }
}

impl PromptCacheKeepaliveRegistry {
    pub fn new(policy: CacheWarmingPolicy) -> Self {
        Self {
            policy,
            entries: Mutex::new(HashMap::new()),
        }
    }

    /// Arm (or replace) an idle cache keepalive for `session_id` if economically
    /// eligible. Returns `true` if a keepalive loop was armed.
    pub fn arm(&self, session_id: &str, snapshot: CacheKeepaliveSnapshot) -> bool {
        self.cancel(session_id);
        if !snapshot.is_eligible(self.policy) {
            return false;
        }

        let cancel = CancellationToken::new();
        {
            let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            entries.retain(|_, entry| !entry.cancel.is_cancelled());
            if entries.len() >= MAX_CONCURRENT_SESSION_KEEPALIVES {
                if let Some(oldest_key) = entries
                    .iter()
                    .min_by_key(|(_, entry)| entry.armed_at)
                    .map(|(key, _)| key.clone())
                {
                    if let Some(evicted) = entries.remove(&oldest_key) {
                        evicted.cancel.cancel();
                    }
                }
            }
            entries.insert(
                session_id.to_string(),
                ArmedSessionEntry {
                    armed_at: Instant::now(),
                    cancel: cancel.clone(),
                },
            );
        }

        spawn_keepalive_loop(Some(session_id.to_string()), snapshot, self.policy, cancel);
        true
    }

    /// Cancel any armed keepalive for `session_id` (called as soon as a new turn
    /// starts, cancels, or errors).
    pub fn cancel(&self, session_id: &str) {
        let removed = {
            let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            entries.remove(session_id)
        };
        if let Some(entry) = removed {
            entry.cancel.cancel();
        }
    }

    #[cfg(test)]
    fn active_count(&self) -> usize {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        entries.retain(|_, entry| !entry.cancel.is_cancelled());
        entries.len()
    }
}

fn global_registry() -> &'static PromptCacheKeepaliveRegistry {
    static REGISTRY: OnceLock<PromptCacheKeepaliveRegistry> = OnceLock::new();
    REGISTRY.get_or_init(PromptCacheKeepaliveRegistry::default)
}

/// Arm a between-turn cache keepalive for `session_id` on the process registry.
pub fn arm_session_cache_keepalive(session_id: &str, snapshot: CacheKeepaliveSnapshot) -> bool {
    global_registry().arm(session_id, snapshot)
}

/// Cancel any armed between-turn cache keepalive for `session_id`.
pub fn cancel_session_cache_keepalive(session_id: &str) {
    global_registry().cancel(session_id);
}

fn spawn_keepalive_loop(
    session_id: Option<String>,
    snapshot: CacheKeepaliveSnapshot,
    policy: CacheWarmingPolicy,
    cancel: CancellationToken,
) {
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        return;
    };

    handle.spawn(async move {
        let mut state = CacheWarmingState {
            cached_prompt_tokens: snapshot.cached_prompt_tokens,
            warmups_used: 0,
        };
        let mut last_activity = snapshot.last_activity;

        loop {
            let decision = evaluate_cache_warming(
                snapshot.ai_client.provider_id(),
                snapshot.ai_client.config().api_format,
                &snapshot.ai_client.config().model,
                &snapshot.options,
                state,
                last_activity.elapsed(),
                policy,
            );

            match decision {
                CacheWarmingDecision::Skip(reason) => {
                    debug!(
                        session_id = session_id.as_deref().unwrap_or("in_turn"),
                        ?reason,
                        warmups_used = state.warmups_used,
                        "Stopping prompt-cache keepalive loop"
                    );
                    break;
                }
                CacheWarmingDecision::Wait { remaining } => {
                    tokio::select! {
                        _ = cancel.cancelled() => break,
                        _ = tokio::time::sleep(remaining) => {}
                    }
                }
                CacheWarmingDecision::WarmNow {
                    estimated_savings_usd,
                    estimated_keepalive_cost_usd,
                } => {
                    if cancel.is_cancelled() {
                        break;
                    }
                    let warm_future = snapshot
                        .ai_client
                        .warm_anthropic_prompt_cache(&snapshot.messages, &snapshot.options);
                    let result = tokio::select! {
                        _ = cancel.cancelled() => break,
                        res = warm_future => res,
                    };

                    match result {
                        Ok(usage) => {
                            state.record_warmup_sent();
                            last_activity = Instant::now();
                            debug!(
                                session_id = session_id.as_deref().unwrap_or("in_turn"),
                                warmups_used = state.warmups_used,
                                estimated_savings_usd,
                                estimated_keepalive_cost_usd,
                                cache_read_tokens =
                                    usage.as_ref().map_or(0, |u| u.cache_read_input_tokens),
                                "Anthropic prompt-cache keepalive succeeded"
                            );
                        }
                        Err(error) => {
                            warn!(
                                session_id = session_id.as_deref().unwrap_or("in_turn"),
                                %error,
                                "Anthropic prompt-cache keepalive failed; stopping warmup loop"
                            );
                            break;
                        }
                    }
                }
            }
        }

        cancel.cancel();
    });
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use serde_json::{json, Value};
    use tiny_http::{Header, Response, Server};

    use super::*;
    use crate::ai::client::{AiClientConfig, CallOptions, PromptCacheRetention};
    use crate::ai::models::ApiFormat;
    use crate::ai::providers::{AuthHeader, ProviderId, ReasoningControl};
    use crate::ai::types::{AiTool, Content, ModelMessage, Role};

    fn test_anthropic_client(base_url: String) -> Arc<AiClient> {
        Arc::new(AiClient::new(
            AiClientConfig {
                model: "claude-sonnet-5-5".to_string(),
                max_tokens: 4096,
                base_url: Some(base_url),
                auth_header: AuthHeader::XApiKey,
                provider_id: ProviderId::Anthropic,
                api_format: ApiFormat::Anthropic,
                custom_headers: Default::default(),
            },
            "sk-ant-test-key".to_string(),
        ))
    }

    fn test_messages_and_options() -> (Vec<ModelMessage>, CallOptions) {
        let messages = vec![
            ModelMessage {
                role: Role::System,
                content: vec![Content::text(
                    "[PROJECT INSTRUCTIONS - AGENTS.md]\nUse cargo test.".to_string(),
                )],
            },
            ModelMessage {
                role: Role::User,
                content: vec![Content::text("Audit the cache path".to_string())],
            },
            ModelMessage {
                role: Role::Assistant,
                content: vec![Content::text("I audited the cache path.".to_string())],
            },
        ];
        let options = CallOptions {
            enable_caching: true,
            prompt_cache_retention: PromptCacheRetention::Standard,
            reasoning_control: Some(ReasoningControl::AnthropicAdaptive),
            tools: Some(vec![AiTool {
                name: "read".to_string(),
                description: "Read a file".to_string(),
                input_schema: json!({"type": "object"}),
                prompt: None,
            }]),
            ..Default::default()
        };
        (messages, options)
    }

    #[test]
    fn keepalive_body_matches_streaming_prefix_with_single_output_token() {
        let client = test_anthropic_client("http://127.0.0.1:1".to_string());
        let (messages, options) = test_messages_and_options();

        let (stream_body, _, _) =
            client.build_anthropic_messages_body(&messages, &options, None, true);
        let (warm_body, _, _) =
            client.build_anthropic_messages_body(&messages, &options, Some(1), false);

        assert_eq!(warm_body["model"], stream_body["model"]);
        assert_eq!(warm_body["system"], stream_body["system"]);
        assert_eq!(warm_body["tools"], stream_body["tools"]);
        assert_eq!(warm_body["cache_control"], stream_body["cache_control"]);
        assert_eq!(warm_body["max_tokens"], json!(1));
        assert_eq!(warm_body["stream"], json!(false));

        // Original conversation ends with assistant, so keepalive appends a tiny
        // trailing user turn without modifying any earlier cached messages.
        let stream_msgs = stream_body["messages"].as_array().unwrap();
        let warm_msgs = warm_body["messages"].as_array().unwrap();
        assert_eq!(warm_msgs.len(), stream_msgs.len() + 1);
        assert_eq!(&warm_msgs[..stream_msgs.len()], stream_msgs.as_slice());
        assert_eq!(warm_msgs.last().unwrap()["role"], json!("user"));
    }

    #[tokio::test]
    async fn registry_warms_loopback_anthropic_cache_up_to_max_warmups_and_stops() {
        let server = Arc::new(Server::http("127.0.0.1:0").expect("bind loopback"));
        let url = format!("http://{}/v1/messages", server.server_addr());
        let hits = Arc::new(AtomicUsize::new(0));
        let captured = Arc::new(Mutex::new(Vec::<Value>::new()));

        let server_handle = {
            let server = Arc::clone(&server);
            let hits = Arc::clone(&hits);
            let captured = Arc::clone(&captured);
            std::thread::spawn(move || {
                while let Ok(Some(mut req)) = server.recv_timeout(Duration::from_millis(600)) {
                    let mut body = String::new();
                    let _ = req.as_reader().read_to_string(&mut body);
                    if let Ok(parsed) = serde_json::from_str::<Value>(&body) {
                        captured.lock().unwrap().push(parsed);
                    }
                    hits.fetch_add(1, Ordering::SeqCst);
                    let resp_body = json!({
                        "id": "msg_warm",
                        "type": "message",
                        "role": "assistant",
                        "content": [{"type": "text", "text": "."}],
                        "usage": {
                            "input_tokens": 10,
                            "output_tokens": 1,
                            "cache_read_input_tokens": 60000
                        }
                    })
                    .to_string();
                    let response = Response::from_string(resp_body).with_header(
                        Header::from_bytes("Content-Type", "application/json").unwrap(),
                    );
                    let _ = req.respond(response);
                }
            })
        };

        let policy = CacheWarmingPolicy {
            warmup_after: Duration::from_millis(40),
            min_savings_usd: 0.05,
            max_warmups: 2,
        };
        let registry = PromptCacheKeepaliveRegistry::new(policy);
        let client = test_anthropic_client(url);
        let (messages, options) = test_messages_and_options();
        let snapshot = CacheKeepaliveSnapshot::new(client, messages, options, 60_000);

        assert!(registry.arm("session-warm-1", snapshot));
        tokio::time::sleep(Duration::from_millis(300)).await;

        assert_eq!(hits.load(Ordering::SeqCst), 2);
        assert_eq!(registry.active_count(), 0);
        let bodies = captured.lock().unwrap();
        assert_eq!(bodies.len(), 2);
        assert_eq!(bodies[0]["max_tokens"], json!(1));
        assert_eq!(bodies[0]["stream"], json!(false));

        let _ = server_handle.join();
    }

    #[tokio::test]
    async fn cancelling_session_or_dropping_guard_prevents_keepalive_request() {
        let server = Arc::new(Server::http("127.0.0.1:0").expect("bind loopback"));
        let url = format!("http://{}/v1/messages", server.server_addr());
        let hits = Arc::new(AtomicUsize::new(0));

        let server_handle = {
            let server = Arc::clone(&server);
            let hits = Arc::clone(&hits);
            std::thread::spawn(move || {
                if let Ok(Some(req)) = server.recv_timeout(Duration::from_millis(220)) {
                    hits.fetch_add(1, Ordering::SeqCst);
                    let _ = req.respond(Response::from_string("{}"));
                }
            })
        };

        let policy = CacheWarmingPolicy {
            warmup_after: Duration::from_millis(120),
            min_savings_usd: 0.05,
            max_warmups: 2,
        };
        let registry = PromptCacheKeepaliveRegistry::new(policy);
        let client = test_anthropic_client(url);
        let (messages, options) = test_messages_and_options();
        let snapshot = CacheKeepaliveSnapshot::new(client, messages, options, 60_000);

        assert!(registry.arm("session-cancel", snapshot.clone()));
        let guard = CacheKeepaliveGuard::start(snapshot, policy).expect("guard armed");

        tokio::time::sleep(Duration::from_millis(20)).await;
        registry.cancel("session-cancel");
        drop(guard);

        tokio::time::sleep(Duration::from_millis(220)).await;
        assert_eq!(hits.load(Ordering::SeqCst), 0);

        let _ = server_handle.join();
    }
}
