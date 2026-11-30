//! API routes

use axum::{middleware, Router};

use crate::{auth, AppState};

pub(crate) mod browser;
pub(crate) mod chat;
mod credentials;
pub(crate) mod device_pairing;
pub(crate) mod files;
mod git;
mod hooks;
mod mcp;
mod memories;
mod models;
pub mod oauth;
mod ports;
mod preview_settings;
mod processes;
mod projects;
mod push;
mod reports;
mod schedules;
mod server;
pub(crate) mod session_access;
pub(crate) mod sessions;
mod skills;
mod sse;
pub(crate) mod terminals;
#[cfg(test)]
pub(crate) mod test_support;
mod threads;
mod tools;

/// Build the API router with all endpoints
pub fn api_router() -> Router<AppState> {
    let shared_extensibility = Router::new()
        .nest("/mcp", mcp::router())
        .nest("/skills", skills::router())
        .route_layer(middleware::from_fn(
            auth::shared_extensibility_admin_middleware,
        ));

    Router::new()
        .nest("/browser", browser::router())
        .nest("/projects", projects::router())
        .nest("/threads", threads::router())
        .nest("/sessions", sessions::router())
        .nest("/chat", chat::router())
        .nest("/models", models::router())
        .nest("/tools", tools::router())
        .nest("/git", git::router())
        .nest("/files", files::router())
        .nest("/credentials", credentials::router())
        .nest("/memories", memories::router())
        .nest("/processes", processes::router())
        .nest("/ports", ports::router())
        .nest("/settings/preview", preview_settings::router())
        .nest("/hooks", hooks::router())
        .nest("/push", push::router())
        .nest("/reports", reports::router())
        .nest("/schedules", schedules::router())
        .nest("/server", server::router())
        .route(
            "/device-session",
            axum::routing::get(device_pairing::device_session),
        )
        .nest("/device-pairing", device_pairing::owner_router())
        .route(
            "/stream-ticket",
            axum::routing::post(device_pairing::stream_ticket),
        )
        .nest("/terminals", terminals::router())
        .nest("/auth/oauth", oauth::router())
        .merge(shared_extensibility)
}

/// Minimal HTTP surface for disposable provider/orchestration evaluation.
///
/// Global credentials are intentionally resolved by `AppState`, but mutation
/// surfaces for credentials, plugins, hooks, MCP, push, schedules, remote
/// access, and server settings are absent from this router.
pub(crate) fn evaluation_api_router() -> Router<AppState> {
    Router::new()
        .nest("/sessions", sessions::router())
        .nest("/chat", chat::router())
        .nest("/models", models::router())
        .nest("/tools", tools::router())
        .nest("/processes", processes::router())
}
