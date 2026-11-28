//! HTTP routes for cross-surface workspace continuity and live composer drafts:
//! - `GET /api/sessions/continuity?working_dir=...`
//! - `GET /api/sessions/:id/draft`
//! - `PUT /api/sessions/:id/draft`
//! - `DELETE /api/sessions/:id/draft`

use axum::{
    extract::{Path, Query, State},
    http::HeaderMap,
    Json,
};
use mitsuro_protocol::{SessionDraftDto, UpdateDraftRequest, WorkspaceContinuityResponse};
use serde::Deserialize;

use super::{current_user_id, ensure_owned_session, open_session_manager};
use crate::auth::CurrentUser;
use crate::error::AppError;
use crate::sync_hub::{extract_client_origin, resolve_workspace_continuity};
use crate::AppState;

#[derive(Debug, Default, Deserialize)]
pub(super) struct ContinuityQuery {
    pub working_dir: Option<String>,
}

pub(super) async fn get_workspace_continuity(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Query(query): Query<ContinuityQuery>,
) -> Result<Json<WorkspaceContinuityResponse>, AppError> {
    let user_id = current_user_id(user.as_ref());
    let continuity =
        resolve_workspace_continuity(&state, user_id, query.working_dir.as_deref()).await?;
    Ok(Json(continuity))
}

pub(super) async fn get_session_draft(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Path(id): Path<String>,
) -> Result<Json<SessionDraftDto>, AppError> {
    {
        let session_manager = open_session_manager(&state)?;
        ensure_owned_session(&session_manager, &id, user.as_ref())?;
    }
    let user_id = current_user_id(user.as_ref());
    let draft = state
        .sync_hub
        .get_draft(&state.db_pool, &id, user_id)
        .await?
        .unwrap_or_else(|| SessionDraftDto {
            draft_key: id.clone(),
            session_id: Some(id),
            ..Default::default()
        });
    Ok(Json(draft))
}

pub(super) async fn put_session_draft(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(req): Json<UpdateDraftRequest>,
) -> Result<Json<SessionDraftDto>, AppError> {
    {
        let session_manager = open_session_manager(&state)?;
        ensure_owned_session(&session_manager, &id, user.as_ref())?;
    }
    let user_id = current_user_id(user.as_ref());
    let (hdr_cid, hdr_surf) = extract_client_origin(&headers);
    let client_id = req.client_id.or(hdr_cid);
    let surface = req.surface.or(hdr_surf);

    let draft = state
        .sync_hub
        .update_draft(
            &state.db_pool,
            &id,
            Some(&id),
            user_id,
            req.text,
            req.cursor_offset,
            client_id.as_deref(),
            surface.as_deref(),
            true,
        )
        .await?;
    Ok(Json(draft))
}

pub(super) async fn delete_session_draft(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<SessionDraftDto>, AppError> {
    {
        let session_manager = open_session_manager(&state)?;
        ensure_owned_session(&session_manager, &id, user.as_ref())?;
    }
    let user_id = current_user_id(user.as_ref());
    let (hdr_cid, hdr_surf) = extract_client_origin(&headers);

    let cleared = state
        .sync_hub
        .clear_draft(
            &state.db_pool,
            &id,
            Some(&id),
            user_id,
            hdr_cid.as_deref(),
            hdr_surf.as_deref(),
        )
        .await
        .unwrap_or_else(|| SessionDraftDto {
            draft_key: id.clone(),
            session_id: Some(id),
            ..Default::default()
        });
    Ok(Json(cleared))
}
