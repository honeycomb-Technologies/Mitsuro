//! Cross-thread FTS5 search endpoint (`/api/threads/search`).

use axum::{
    extract::{Query, State},
    routing::get,
    Json, Router,
};
use serde::Deserialize;

use mitsuro_core::storage::{search_threads_fts, ThreadSearchQuery};
use mitsuro_protocol::{ThreadSearchHitDto, ThreadSearchResponse};

use super::session_access::{current_user_id, request_workspace_scope};
use crate::auth::CurrentUser;
use crate::error::AppError;
use crate::utils::workspace::resolve_optional_workspace_path;
use crate::AppState;

const DEFAULT_SEARCH_LIMIT: usize = 20;
const MAX_SEARCH_LIMIT: usize = 100;

pub fn router() -> Router<AppState> {
    Router::new().route("/search", get(search_threads))
}

#[derive(Debug, Deserialize)]
struct SearchThreadsParams {
    q: String,
    #[serde(default)]
    project_id: Option<String>,
    #[serde(default)]
    project_dir: Option<String>,
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

async fn search_threads(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Query(params): Query<SearchThreadsParams>,
) -> Result<Json<ThreadSearchResponse>, AppError> {
    let query_text = params.q.trim();
    if query_text.is_empty() {
        return Ok(Json(ThreadSearchResponse {
            query: String::new(),
            hits: Vec::new(),
        }));
    }

    let project_dir = match params.project_dir.as_deref().map(str::trim) {
        Some(raw) if !raw.is_empty() => {
            let scope = request_workspace_scope(&state, user.as_ref());
            resolve_optional_workspace_path(Some(raw), &scope.base_dir, &scope.allowed_root)?
        }
        _ => None,
    };

    let limit = params
        .limit
        .unwrap_or(DEFAULT_SEARCH_LIMIT)
        .clamp(1, MAX_SEARCH_LIMIT);

    let db = state.db_pool.get()?;
    let hits = search_threads_fts(
        &db,
        &ThreadSearchQuery {
            query: query_text,
            owner_user_id: current_user_id(user.as_ref()),
            project_id: params
                .project_id
                .as_deref()
                .filter(|s| !s.trim().is_empty()),
            project_dir: project_dir.as_deref(),
            session_id: params
                .session_id
                .as_deref()
                .filter(|s| !s.trim().is_empty()),
            limit,
        },
    )?
    .into_iter()
    .map(|hit| ThreadSearchHitDto {
        message_id: hit.message_id,
        session_id: hit.session_id,
        session_title: hit.session_title,
        project_id: hit.project_id,
        project_dir: hit.project_dir,
        role: hit.role,
        snippet: hit.snippet,
        created_at: hit.created_at,
        rank: hit.rank,
    })
    .collect();

    Ok(Json(ThreadSearchResponse {
        query: query_text.to_string(),
        hits,
    }))
}
