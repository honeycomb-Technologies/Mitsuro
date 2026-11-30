//! Mitsuro Server
//!
//! Self-hosted API server for chat, tools, sessions, and local workspace access.
//! This is a library crate — the server is started via `start_server()`.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::{
    extract::{DefaultBodyLimit, State},
    http::Method,
    middleware,
    routing::get,
    Json, Router,
};
use serde::Serialize;
use tokio::sync::{Mutex, OwnedMutexGuard, RwLock};
use tower_http::{
    cors::{AllowOrigin, Any, CorsLayer},
    trace::TraceLayer,
};

use mitsuro_core::agent::{
    AgentCancellation, LoggingHook, PlanModeHook, SafetyHook, UserHookManager, UserPostToolHook,
    UserPreToolHook,
};
use mitsuro_core::ai::client::AiClient;
use mitsuro_core::ai::models::{create_model_registry, SharedModelRegistry};
use mitsuro_core::mcp::McpManager;
use mitsuro_core::paths;
use mitsuro_core::process::ProcessRegistry;
use mitsuro_core::skills::SkillsManager;
use mitsuro_core::storage::credentials::CredentialStore;
use mitsuro_core::storage::{Database, DatabasePool};
use mitsuro_core::tools::{register_agent_tool, register_all_tools, ToolRegistry};

use self::ai_bootstrap::{
    create_ai_client, create_ai_client_for_key, create_ai_client_for_model, initialize_models,
    spawn_model_catalog_refresh,
};

type SessionGuard = Arc<Mutex<()>>;
const SESSION_LOCK_MAX_ENTRIES: usize = 1000;
const SESSION_LOCK_MAX_AGE: Duration = Duration::from_secs(3600);
mod agent_streams;
mod ai_bootstrap;
mod child_wake;
mod control_leases;
mod process_wake;
mod wait_wake;
type SessionLockMap = HashMap<String, (SessionGuard, Instant)>;
type SessionInputMap =
    HashMap<String, tokio::sync::mpsc::UnboundedSender<mitsuro_core::agent::LoopInput>>;
type SessionPresenceMap = presence::SessionPresenceMap;
pub mod auth;
pub(crate) mod device_access;
pub mod error;
pub mod notifications;
pub(crate) mod oauth_flow;
pub mod presence;
pub mod push;
pub mod remote_access;
pub mod routes;
pub mod scheduler;
pub mod sync_hub;
pub mod types;
pub mod utils;
pub mod ws;

pub(crate) const DEFAULT_MAX_REQUEST_BODY_BYTES: usize = 100 * 1024 * 1024;
/// Compatibility version for the server's shared HTTP/SSE/WebSocket contract.
pub const API_PROTOCOL_VERSION: u16 = 1;

#[derive(Debug, Clone, Copy)]
struct ServerHttpPolicy {
    allow_any_browser_origin: bool,
    max_request_body_bytes: usize,
}

impl Default for ServerHttpPolicy {
    fn default() -> Self {
        Self {
            allow_any_browser_origin: false,
            max_request_body_bytes: DEFAULT_MAX_REQUEST_BODY_BYTES,
        }
    }
}

impl ServerHttpPolicy {
    fn cors_layer(self) -> CorsLayer {
        let cors = CorsLayer::new()
            .allow_methods([
                Method::GET,
                Method::POST,
                Method::PATCH,
                Method::PUT,
                Method::DELETE,
            ])
            .allow_headers(Any);

        if self.allow_any_browser_origin {
            cors.allow_origin(Any)
        } else {
            cors.allow_origin(AllowOrigin::predicate(|origin, _request_parts| {
                origin
                    .to_str()
                    .ok()
                    .is_some_and(crate::auth::is_trusted_cors_origin)
            }))
        }
    }
}

/// Configuration for starting the server.
pub struct ServerConfig {
    /// Port to listen on (default: 3000).
    pub port: u16,
    /// Working directory for file/tools APIs.
    pub working_dir: PathBuf,
    /// Optional explicit database path for isolated previews and evaluations.
    /// Production callers normally leave this unset and use `~/.mitsuro/mitsuro.db`.
    pub database_path: Option<PathBuf>,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            port: 3000,
            working_dir: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
            database_path: None,
        }
    }
}

/// Shared application state.
#[derive(Clone)]
pub struct AppState {
    pub server_port: u16,
    pub db_path: Arc<PathBuf>,
    /// Shared SQLite connection pool (avoids per-request migration/WAL overhead).
    pub db_pool: DatabasePool,
    pub working_dir: Arc<PathBuf>,
    pub ai_client: Option<Arc<AiClient>>,
    pub tool_registry: Arc<ToolRegistry>,
    pub process_registry: Arc<ProcessRegistry>,
    pub model_registry: SharedModelRegistry,
    pub credential_store: Arc<RwLock<CredentialStore>>,
    pub mcp_manager: Arc<McpManager>,
    pub hook_manager: Arc<RwLock<UserHookManager>>,
    pub skills_manager: Arc<RwLock<SkillsManager>>,
    pub cancellation: AgentCancellation,
    /// Per-session locks to prevent concurrent agentic loops on the same session.
    pub session_locks: Arc<RwLock<SessionLockMap>>,
    /// Active orchestrator input channels for tool approvals / cancellation.
    pub session_inputs: Arc<RwLock<SessionInputMap>>,
    /// Presence registry for active viewers/controllers per session.
    pub session_presence: Arc<RwLock<SessionPresenceMap>>,
    /// Ephemeral, opaque mutation authority for interactive Code Agents.
    pub(crate) session_control_leases: Arc<RwLock<control_leases::SessionControlLeaseRegistry>>,
    /// Bounded canonical live/replay events for interactive Code Agent views.
    pub(crate) agent_streams: Arc<RwLock<agent_streams::AgentStreamHub>>,
    /// Real-time cross-surface sync hub (live drafts, messages, stream fan-out, presence).
    pub(crate) sync_hub: Arc<sync_hub::SyncHub>,
    /// Cached remote-access authority configuration.
    pub remote_access: Arc<RwLock<remote_access::RemoteAccessConfig>>,
    pub(crate) device_access: Arc<device_access::DeviceAccessRuntime>,
    /// Count of currently active agent SSE streams.
    pub active_agent_streams: Arc<AtomicUsize>,
    /// Peak observed RSS bytes for this server process.
    pub peak_rss_bytes: Arc<AtomicU64>,
    /// Peak observed virtual bytes for this server process.
    pub peak_virtual_bytes: Arc<AtomicU64>,
    /// Push notification service (None if VAPID init failed).
    pub push_service: Option<Arc<push::PushService>>,
    /// Active OAuth flows keyed by provider storage key.
    pub oauth_flows: Arc<Mutex<HashMap<String, oauth_flow::OAuthFlowState>>>,
    /// In-process background scheduler for recurring/scheduled threads.
    pub scheduler: Arc<scheduler::SchedulerService>,
    /// Server-owned persistent PTY terminal manager (consolidated off process globals).
    pub(crate) terminal_manager: Arc<routes::terminals::TerminalManager>,
    /// Server-owned Atlas Chromium browser runtime (consolidated off process globals).
    pub(crate) browser_runtime: Arc<routes::browser::AtlasRuntime>,
    /// Scoped, expiring capability grants for multi-file HTML previews and binary downloads.
    pub(crate) file_preview_grants: Arc<routes::files::FilePreviewGrantStore>,
}

impl AppState {
    /// Gracefully tear down live runtime handles owned by this server instance.
    pub async fn shutdown(&self) {
        self.sync_hub.flush_dirty_drafts(&self.db_pool).await;
        self.terminal_manager.shutdown_all().await;
        self.browser_runtime.shutdown_all().await;
    }
    async fn session_lock(&self, session_id: &str) -> Arc<Mutex<()>> {
        let mut locks = self.session_locks.write().await;
        if locks.len() > SESSION_LOCK_MAX_ENTRIES {
            locks.retain(|_, (lock, created_at)| {
                created_at.elapsed() < SESSION_LOCK_MAX_AGE || Arc::strong_count(lock) > 1
            });
        }
        let (lock, _) = locks
            .entry(session_id.to_string())
            .or_insert_with(|| (Arc::new(Mutex::new(())), Instant::now()));
        Arc::clone(lock)
    }

    /// Acquire the canonical per-session mutation lock without waiting.
    /// Chat, autonomous runs, and manual compaction all share this guard.
    pub(crate) async fn try_lock_session(&self, session_id: &str) -> Option<OwnedMutexGuard<()>> {
        self.session_lock(session_id).await.try_lock_owned().ok()
    }

    /// Wait for the canonical session mutation lock. Internal wake/recovery
    /// paths use this only after a live input handoff is unavailable, then
    /// re-check their durable work while holding the guard.
    pub(crate) async fn lock_session(&self, session_id: &str) -> OwnedMutexGuard<()> {
        self.session_lock(session_id).await.lock_owned().await
    }

    /// Resolve a fresh AI client using the current credential store and requested model.
    pub async fn resolve_ai_client(&self, requested_model: Option<&str>) -> Option<Arc<AiClient>> {
        self.resolve_ai_client_for_user(requested_model, None).await
    }

    pub async fn resolve_ai_client_for_user(
        &self,
        requested_model: Option<&str>,
        user_id: Option<&str>,
    ) -> Option<Arc<AiClient>> {
        let credentials = self.credential_store.read().await.clone();
        let client = create_ai_client_for_model(
            &credentials,
            &self.model_registry,
            self.db_path.as_ref().as_path(),
            requested_model,
            user_id,
        )
        .await
        .map(Arc::new)?;
        self.ensure_agent_tool_registered(client.clone()).await;
        Some(client)
    }

    /// Resolve a fresh AI client from an exact provider-aware model identity.
    ///
    /// `user_id` is accepted for signature parity with the legacy-slug path
    /// but is intentionally unused here: an exact `ModelKey` needs no
    /// per-user selection, and provider credentials are server-owned by
    /// design (one self-hosted trust domain, one credential store). True
    /// per-user credential partitioning is a product architecture decision,
    /// not a route-level change.
    pub async fn resolve_ai_client_for_key_for_user(
        &self,
        key: &mitsuro_core::ai::models::ModelKey,
        _user_id: Option<&str>,
    ) -> Option<Arc<AiClient>> {
        let credentials = self.credential_store.read().await.clone();
        let client = create_ai_client_for_key(&credentials, &self.model_registry, key)
            .await
            .map(Arc::new)?;
        self.ensure_agent_tool_registered(client.clone()).await;
        Some(client)
    }

    async fn ensure_agent_tool_registered(&self, client: Arc<AiClient>) {
        if self.tool_registry.get("spawn_agent").await.is_some() {
            return;
        }

        register_agent_tool(&self.tool_registry, client, self.cancellation.clone()).await;
        tracing::info!("Registered spawn_agent sub-agent tool");
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ServerRuntimeMode {
    Standard,
    DesktopManaged,
    LocalOneShot,
    IsolatedEvaluation,
}

impl ServerRuntimeMode {
    /// Only long-lived daemon modes may claim work on behalf of other sessions.
    pub(crate) fn is_authoritative(self) -> bool {
        matches!(self, Self::Standard | Self::DesktopManaged)
    }
}

async fn initialize_mcp_manager(
    mode: ServerRuntimeMode,
    working_dir: &std::path::Path,
    tool_registry: &ToolRegistry,
) -> Arc<McpManager> {
    let manager = Arc::new(McpManager::new(working_dir.to_path_buf()));
    if matches!(mode, ServerRuntimeMode::IsolatedEvaluation) {
        tracing::info!(
            working_dir = %working_dir.display(),
            "Skipping cwd-scoped MCP bootstrap in isolated evaluation mode"
        );
        return manager;
    }

    if let Err(error) = manager.load_config().await {
        tracing::warn!(error = %error, "Failed to load MCP config");
    } else if let Err(error) = manager.connect_all().await {
        tracing::warn!(error = %error, "Failed to connect MCP servers");
    }
    mitsuro_core::mcp::tool::register_mcp_tools(Arc::clone(&manager), tool_registry).await;
    manager
}

fn initialize_remote_access(
    mode: ServerRuntimeMode,
    db_path: &std::path::Path,
) -> anyhow::Result<remote_access::RemoteAccessConfig> {
    match mode {
        ServerRuntimeMode::Standard => remote_access::RemoteAccessConfig::load_or_create(db_path),
        ServerRuntimeMode::DesktopManaged => {
            remote_access::RemoteAccessConfig::load_persisted_readonly(db_path)
        }
        ServerRuntimeMode::LocalOneShot | ServerRuntimeMode::IsolatedEvaluation => {
            Ok(remote_access::RemoteAccessConfig::disabled_ephemeral())
        }
    }
}

/// Build the shared agent/tool/scheduler state used by the HTTP server.
pub(crate) async fn build_app_state(
    config: &ServerConfig,
    mode: ServerRuntimeMode,
    database_path: Option<PathBuf>,
) -> anyhow::Result<AppState> {
    let isolated_evaluation = matches!(mode, ServerRuntimeMode::IsolatedEvaluation);
    let db_path = database_path.unwrap_or_else(|| paths::config_dir().join("mitsuro.db"));
    let db_pool = DatabasePool::new(&db_path)?;
    if mode.is_authoritative() {
        reconcile_transient_agent_states(&db_path)?;
    }

    let credential_store_inner = CredentialStore::load().unwrap_or_default();
    let credential_store = Arc::new(RwLock::new(credential_store_inner.clone()));
    let model_registry = create_model_registry();
    initialize_models(&model_registry, &db_path).await;
    let ai_client = create_ai_client(&credential_store_inner, &model_registry, &db_path)
        .await
        .map(Arc::new);

    let process_registry = Arc::new(ProcessRegistry::new());
    let cancellation = AgentCancellation::new();
    // Completion wake is installed after AppState is fully built (see below).

    // Load user hooks from database
    let mut hook_manager_inner = UserHookManager::new();
    if let Ok(db) = Database::new(&db_path) {
        if let Err(e) = hook_manager_inner.load(&db) {
            tracing::warn!("Failed to load hooks: {}", e);
        }
    }
    let hook_manager = Arc::new(RwLock::new(hook_manager_inner));

    // Build tool registry with full hook chain (matches TUI's init_tool_registry)
    let mut tool_registry_inner = ToolRegistry::new();
    tool_registry_inner.add_pre_hook(Arc::new(SafetyHook::new()));
    tool_registry_inner.add_pre_hook(Arc::new(PlanModeHook::new()));
    tool_registry_inner.add_post_hook(Arc::new(LoggingHook::new()));
    tool_registry_inner.add_pre_hook(Arc::new(UserPreToolHook::new(hook_manager.clone())));
    tool_registry_inner.add_post_hook(Arc::new(UserPostToolHook::new(hook_manager.clone())));
    let terminal_manager = Arc::new(routes::terminals::TerminalManager::production());
    let browser_runtime = Arc::new(routes::browser::AtlasRuntime::default());

    let tool_registry = Arc::new(tool_registry_inner);
    register_all_tools(&tool_registry).await;
    routes::browser::register_tool(&tool_registry, Arc::clone(&browser_runtime)).await;

    // Register unified agent tool (explore, plan, verify, build) if AI client is available
    if let Some(ref client) = ai_client {
        register_agent_tool(&tool_registry, client.clone(), cancellation.clone()).await;
        tracing::info!("Registered unified agent sub-agent tool");
    }

    let mcp_manager = initialize_mcp_manager(mode, &config.working_dir, &tool_registry).await;
    let tool_count = tool_registry.get_ai_tools_all().await.len();
    tracing::info!("Tool registry initialized with {} tools", tool_count);

    let push_service = if !mode.is_authoritative() {
        None
    } else {
        match push::PushService::init(&paths::vapid_key_path(), Arc::new(db_path.clone())) {
            Ok(svc) => {
                tracing::info!("Web Push service initialized");
                Some(Arc::new(svc))
            }
            Err(e) => {
                tracing::warn!("Push notifications unavailable: {}", e);
                None
            }
        }
    };
    if let Some(service) = push_service.clone() {
        tokio::spawn(async move {
            service.recover_notification_intents().await;
        });
    }
    let remote_access = Arc::new(RwLock::new(initialize_remote_access(mode, &db_path)?));
    let scheduler = scheduler::SchedulerService::new();

    let mut skills = if isolated_evaluation {
        SkillsManager::new(config.working_dir.join(".mitsuro/evaluation-skills"), None)
    } else {
        SkillsManager::with_defaults(&config.working_dir)
    };
    skills.refresh();

    let state = AppState {
        server_port: config.port,
        db_path: Arc::new(db_path),
        db_pool,
        working_dir: Arc::new(config.working_dir.clone()),
        ai_client,
        tool_registry,
        process_registry: Arc::clone(&process_registry),
        model_registry,
        credential_store,
        mcp_manager,
        hook_manager,
        skills_manager: Arc::new(RwLock::new(skills)),
        cancellation,
        session_locks: Arc::new(RwLock::new(HashMap::new())),
        session_inputs: Arc::new(RwLock::new(HashMap::new())),
        session_presence: Arc::new(RwLock::new(HashMap::new())),
        session_control_leases: Arc::new(RwLock::new(
            control_leases::SessionControlLeaseRegistry::default(),
        )),
        agent_streams: Arc::new(RwLock::new(agent_streams::AgentStreamHub::default())),
        sync_hub: Arc::new(sync_hub::SyncHub::default()),
        remote_access,
        device_access: Default::default(),
        active_agent_streams: Arc::new(AtomicUsize::new(0)),
        peak_rss_bytes: Arc::new(AtomicU64::new(0)),
        peak_virtual_bytes: Arc::new(AtomicU64::new(0)),
        push_service,
        oauth_flows: Arc::new(Mutex::new(HashMap::new())),
        scheduler,
        terminal_manager,
        browser_runtime,
        file_preview_grants: Arc::new(routes::files::FilePreviewGrantStore::default()),
    };

    if mode != ServerRuntimeMode::LocalOneShot {
        // Detached bash jobs wake their parent session on terminal status so the
        // agent does not thrash on gh/process status polls.
        process_wake::install_process_completion_wake(process_registry, state.clone()).await;
        // Background child agents wake the parent the same way (no status thrash).
        child_wake::install_child_completion_wake(
            state.tool_registry.child_agent_registry(),
            state.clone(),
        )
        .await;

        spawn_model_catalog_refresh(
            state.model_registry.clone(),
            state.credential_store.clone(),
            state.db_path.clone(),
        );
    }
    if mode.is_authoritative() {
        state.scheduler.start(state.clone());
    }

    Ok(state)
}

/// Build the Axum router with all API routes.
pub async fn build_router(config: &ServerConfig) -> anyhow::Result<(Router, AppState)> {
    build_router_with_runtime_mode(config, ServerRuntimeMode::Standard).await
}

async fn build_router_with_runtime_mode(
    config: &ServerConfig,
    mode: ServerRuntimeMode,
) -> anyhow::Result<(Router, AppState)> {
    let restricted = !mode.is_authoritative();
    let http_policy = ServerHttpPolicy::default();
    let state = build_app_state(config, mode, config.database_path.clone()).await?;

    let cors = http_policy.cors_layer();

    let protected_routes = if restricted {
        Router::new().nest("/api", routes::evaluation_api_router())
    } else {
        Router::new()
            .route("/ws/terminal", get(ws::terminal::handler))
            .route("/ws/sync", get(ws::sync::handler))
            .nest("/api", routes::api_router())
    }
    .layer(middleware::from_fn_with_state(
        state.clone(),
        auth::auth_middleware,
    ));

    let public_routes = Router::new()
        .route("/", get(root_landing))
        .route("/health", get(health));
    let public_routes = if restricted {
        public_routes
    } else {
        public_routes
            .merge(routes::oauth::callback_router())
            .merge(routes::device_pairing::public_router())
            .merge(routes::files::public_view_router())
    };

    let app = public_routes
        .merge(protected_routes)
        .layer(cors)
        .layer(TraceLayer::new_for_http())
        // Allow large request bodies for image uploads (up to 100MB)
        .layer(DefaultBodyLimit::max(http_policy.max_request_body_bytes))
        .with_state(state.clone());

    Ok((app, state))
}

fn reconcile_transient_agent_states(db_path: &std::path::Path) -> anyhow::Result<()> {
    let session_manager = mitsuro_core::SessionManager::new(Database::new(db_path)?);
    let repaired = session_manager.reset_transient_agent_states()?;
    let cleared_recovery = session_manager.clear_stale_transient_recovery_states()?;
    let recovered_workflows = mitsuro_core::workflow::WorkflowManager::new(db_path.to_path_buf())?
        .recover_interrupted_attempts()?;
    if repaired > 0 {
        tracing::info!(
            repaired_sessions = repaired,
            "Cleared transient agent execution states during server startup"
        );
    }
    if cleared_recovery > 0 {
        tracing::info!(
            cleared_sessions = cleared_recovery,
            "Cleared stale non-resumable recovery state during server startup"
        );
    }
    if recovered_workflows > 0 {
        tracing::info!(
            recovered_goals = recovered_workflows,
            "Paused interrupted durable Goal attempts during server startup"
        );
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct ProcessMemorySample {
    pub rss_bytes: Option<u64>,
    pub virtual_bytes: Option<u64>,
}

pub(crate) fn read_process_memory_status() -> ProcessMemorySample {
    let Ok(status) = std::fs::read_to_string("/proc/self/status") else {
        return ProcessMemorySample::default();
    };

    let mut rss_bytes = None;
    let mut virtual_bytes = None;

    for line in status.lines() {
        if line.starts_with("VmRSS:") {
            rss_bytes = parse_proc_status_kib_line(line).map(|value| value * 1024);
        } else if line.starts_with("VmSize:") {
            virtual_bytes = parse_proc_status_kib_line(line).map(|value| value * 1024);
        }
    }

    ProcessMemorySample {
        rss_bytes,
        virtual_bytes,
    }
}

pub(crate) fn observe_process_memory(state: &AppState) -> ProcessMemorySample {
    let sample = read_process_memory_status();
    if let Some(rss_bytes) = sample.rss_bytes {
        state.peak_rss_bytes.fetch_max(rss_bytes, Ordering::Relaxed);
    }
    if let Some(virtual_bytes) = sample.virtual_bytes {
        state
            .peak_virtual_bytes
            .fetch_max(virtual_bytes, Ordering::Relaxed);
    }
    sample
}

fn parse_proc_status_kib_line(line: &str) -> Option<u64> {
    line.split_whitespace().nth(1)?.parse::<u64>().ok()
}

/// Start the Mitsuro server and block until shutdown.
pub async fn start_server(config: ServerConfig) -> anyhow::Result<()> {
    let addr: SocketAddr = format!("0.0.0.0:{}", config.port).parse()?;
    let listener = tokio::net::TcpListener::bind(addr).await?;
    start_server_with_listener(config, listener).await
}

/// Start the Mitsuro server from a pre-bound listener.
pub async fn start_server_with_listener(
    config: ServerConfig,
    listener: tokio::net::TcpListener,
) -> anyhow::Result<()> {
    start_server_with_listener_mode(config, listener, ServerRuntimeMode::Standard).await
}

/// Start the canonical server from a pre-bound listener and drain in-flight
/// HTTP work after the supplied process shutdown signal resolves.
pub async fn start_server_with_listener_and_shutdown<F>(
    config: ServerConfig,
    listener: tokio::net::TcpListener,
    shutdown: F,
) -> anyhow::Result<()>
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    let local_addr = listener.local_addr()?;
    let (app, state) = build_router_with_runtime_mode(&config, ServerRuntimeMode::Standard).await?;
    let queue_worker = routes::chat::queue_dispatch::start(state.clone());
    let draft_flusher = state.sync_hub.start_flush_worker(state.db_pool.clone());

    tracing::info!(
        bind_address = %local_addr,
        local_url = %format!("http://localhost:{}", local_addr.port()),
        "Mitsuro server listening"
    );

    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown)
    .await?;
    drop(queue_worker);
    drop(draft_flusher);
    state.shutdown().await;

    Ok(())
}

/// Start a desktop-managed companion that keeps the full HTTP API with
/// ephemeral local-only remote-access defaults.
pub async fn start_desktop_managed_server_with_listener_and_shutdown<F>(
    config: ServerConfig,
    listener: tokio::net::TcpListener,
    shutdown: F,
) -> anyhow::Result<()>
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    let local_addr = listener.local_addr()?;
    let (app, state) =
        build_router_with_runtime_mode(&config, ServerRuntimeMode::DesktopManaged).await?;
    let queue_worker = routes::chat::queue_dispatch::start(state.clone());
    let draft_flusher = state.sync_hub.start_flush_worker(state.db_pool.clone());

    tracing::info!(
        bind_address = %local_addr,
        local_url = %format!("http://localhost:{}", local_addr.port()),
        "Mitsuro server listening"
    );

    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown)
    .await?;
    drop(queue_worker);
    drop(draft_flusher);
    state.shutdown().await;

    Ok(())
}

/// Serve a single local CLI turn without claiming daemon work. The caller
/// reserves shared DB ownership before resolving the working directory.
pub async fn start_local_oneshot_with_listener_and_shutdown<F>(
    config: ServerConfig,
    listener: tokio::net::TcpListener,
    shutdown: F,
) -> anyhow::Result<()>
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    anyhow::ensure!(
        listener.local_addr()?.ip().is_loopback(),
        "one-shot listener must be loopback"
    );
    let (app, state) =
        build_router_with_runtime_mode(&config, ServerRuntimeMode::LocalOneShot).await?;
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown)
    .await?;
    state.shutdown().await;
    Ok(())
}

/// Start a server for disposable candidate evaluation.
///
/// Keeps the normal HTTP agent runtime and credential catalog while disabling
/// persistent remote-access state, background scheduler ticks, and project MCP
/// auto-connect.
pub async fn start_isolated_server_with_listener(
    config: ServerConfig,
    listener: tokio::net::TcpListener,
) -> anyhow::Result<()> {
    start_server_with_listener_mode(config, listener, ServerRuntimeMode::IsolatedEvaluation).await
}

async fn start_server_with_listener_mode(
    config: ServerConfig,
    listener: tokio::net::TcpListener,
    mode: ServerRuntimeMode,
) -> anyhow::Result<()> {
    let local_addr = listener.local_addr()?;
    let (app, state) = build_router_with_runtime_mode(&config, mode).await?;
    let _draft_flusher = mode
        .is_authoritative()
        .then(|| state.sync_hub.start_flush_worker(state.db_pool.clone()));
    let _queue_worker = mode
        .is_authoritative()
        .then(|| routes::chat::queue_dispatch::start(state));

    tracing::info!(
        bind_address = %local_addr,
        local_url = %format!("http://localhost:{}", local_addr.port()),
        "Mitsuro server listening"
    );

    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await?;

    Ok(())
}

async fn root_landing() -> axum::response::Html<String> {
    let version = env!("CARGO_PKG_VERSION");
    axum::response::Html(format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>Mitsuro Server</title>\
         <style>body{{font-family:system-ui,-apple-system,sans-serif;background:#121215;color:#ececf1;\
         display:flex;align-items:center;justify-content:center;min-height:100vh;margin:0;padding:24px}}\
         main{{max-width:440px;background:#1b1b20;border:1px solid #2b2b33;border-radius:16px;padding:24px}}\
         h1{{margin:0 0 8px;font-size:20px}}p{{margin:0 0 12px;color:#a5a5b5;line-height:1.5;font-size:14px}}\
         code{{background:#26262e;padding:2px 6px;border-radius:6px;color:#ececf1}}</style></head>\
         <body><main><h1>Mitsuro Server v{version}</h1>\
         <p>This Mitsuro server is online and ready for Mitsuro Mobile, Desktop, and TUI clients.</p>\
         <p>Connect from the Mitsuro app using this URL and your remote access token from \
         <strong>Settings &rarr; Connection</strong> on Desktop.</p>\
         <p>Health check: <code>/health</code></p></main></body></html>"
    ))
}

async fn health(State(state): State<AppState>) -> Json<HealthResponse> {
    let chat_available = state.ai_client.is_some();
    let tools_available = !state.tool_registry.get_ai_tools_all().await.is_empty();

    Json(HealthResponse {
        status: "ok".to_string(),
        identity: mitsuro_core::server_instance::HEALTH_IDENTITY.to_string(),
        pid: std::process::id(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        api_protocol: API_PROTOCOL_VERSION,
        capabilities: HashMap::from([
            ("agent_streams".to_string(), 1),
            ("browser_sessions".to_string(), 1),
            ("live_sync".to_string(), 1),
            ("terminal_sessions".to_string(), 2),
        ]),
        features: HashMap::from([
            ("chat".to_string(), chat_available),
            ("tools".to_string(), tools_available),
        ]),
    })
}

#[derive(Serialize)]
struct HealthResponse {
    status: String,
    identity: String,
    pid: u32,
    version: String,
    api_protocol: u16,
    capabilities: HashMap<String, u16>,
    features: HashMap<String, bool>,
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;

    use mitsuro_core::tools::registry::ToolRegistry;

    use super::*;

    #[test]
    fn only_daemon_modes_claim_background_work() {
        assert!(!ServerRuntimeMode::LocalOneShot.is_authoritative());
        assert!(!ServerRuntimeMode::IsolatedEvaluation.is_authoritative());
        assert!(ServerRuntimeMode::DesktopManaged.is_authoritative());
        assert!(ServerRuntimeMode::Standard.is_authoritative());
    }

    #[test]
    fn health_payload_carries_canonical_server_identity_and_process_pid() {
        let response = HealthResponse {
            status: "ok".to_string(),
            identity: mitsuro_core::server_instance::HEALTH_IDENTITY.to_string(),
            pid: std::process::id(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            api_protocol: API_PROTOCOL_VERSION,
            capabilities: HashMap::from([
                ("agent_streams".to_string(), 1),
                ("browser_sessions".to_string(), 1),
                ("terminal_sessions".to_string(), 2),
            ]),
            features: HashMap::new(),
        };
        let value = serde_json::to_value(response).expect("health response JSON");
        assert_eq!(
            value["identity"],
            mitsuro_core::server_instance::HEALTH_IDENTITY
        );
        assert_eq!(value["pid"], std::process::id());
        assert_eq!(value["api_protocol"], API_PROTOCOL_VERSION);
        assert_eq!(value["capabilities"]["terminal_sessions"], 2);
    }

    #[tokio::test]
    async fn isolated_evaluation_does_not_load_cwd_mcp_config() {
        let temp = TempDir::new().expect("temporary root should exist");
        fs::write(
            temp.path().join(".mcp.json"),
            r#"{
                "mcpServers": {
                    "wrong-project": {
                        "type": "url",
                        "url": "http://127.0.0.1:9/mcp"
                    }
                }
            }"#,
        )
        .expect("MCP config should be written");
        let registry = ToolRegistry::new();

        let manager = initialize_mcp_manager(
            ServerRuntimeMode::IsolatedEvaluation,
            temp.path(),
            &registry,
        )
        .await;

        assert!(manager.list_servers().await.is_empty());
        assert!(registry
            .get_ai_tools_all()
            .await
            .iter()
            .all(|tool| !tool.name.starts_with("mcp__")));
    }

    #[test]
    fn desktop_managed_remote_access_is_ephemeral_and_does_not_write_preferences() {
        use mitsuro_core::storage::Preferences;

        let temp = TempDir::new().expect("temporary root should exist");
        let db_path = temp.path().join("mitsuro.db");
        let _db = Database::new(&db_path).expect("test database should initialize");

        let config = initialize_remote_access(ServerRuntimeMode::DesktopManaged, &db_path)
            .expect("desktop-managed placeholder should initialize");

        assert!(!config.enabled);
        assert!(config.token.is_empty());
        let preferences =
            Preferences::new(Database::new(&db_path).expect("test database should reopen"));
        assert!(preferences.get("server_remote_access_enabled").is_none());
        assert!(preferences.get("server_remote_access_token").is_none());
    }

    #[test]
    fn desktop_managed_honors_persisted_enabled_remote_access_readonly() {
        use mitsuro_core::storage::Preferences;

        let temp = TempDir::new().expect("temporary root should exist");
        let db_path = temp.path().join("mitsuro.db");
        let db = Database::new(&db_path).expect("test database should initialize");
        let prefs = Preferences::new(db);
        prefs
            .set("server_remote_access_enabled", "true")
            .expect("enable remote access");
        prefs
            .set("server_remote_access_token", "mitsuro_remote_saved123")
            .expect("save token");

        let config = initialize_remote_access(ServerRuntimeMode::DesktopManaged, &db_path)
            .expect("desktop-managed should honor persisted remote access");

        assert!(config.enabled);
        assert_eq!(config.token, "mitsuro_remote_saved123");
    }
}
