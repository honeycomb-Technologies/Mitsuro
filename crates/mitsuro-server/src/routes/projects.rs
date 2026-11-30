//! First-class project management API (`/api/projects`).

use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::get,
    Json, Router,
};

use mitsuro_core::storage::{
    CreateProjectInput, Project, ProjectStore, UpdateProjectInput, SYSTEM_PROJECT_ID,
};
use mitsuro_protocol::{
    CreateProjectRequest, ProjectDto, ProjectListResponse, UpdateProjectRequest,
};

use super::session_access::{current_user_id, request_workspace_scope};
use crate::auth::CurrentUser;
use crate::error::AppError;
use crate::utils::workspace::resolve_optional_workspace_path;
use crate::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/", get(list_projects).post(create_project))
        .route(
            "/:id",
            get(get_project)
                .patch(update_project)
                .delete(delete_project),
        )
}

fn to_dto(project: Project) -> ProjectDto {
    ProjectDto {
        id: project.id,
        name: project.name,
        root_path: project.root_path,
        default_branch: project.default_branch,
        settings: project.settings,
        is_system: project.is_system,
        thread_count: project.thread_count,
        created_at: project.created_at,
        updated_at: project.updated_at,
    }
}

fn resolve_project_root_path(
    state: &AppState,
    user: Option<&CurrentUser>,
    root_path: Option<String>,
) -> Result<Option<String>, AppError> {
    let Some(raw) = root_path else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let scope = request_workspace_scope(state, user);
    resolve_optional_workspace_path(Some(trimmed), &scope.base_dir, &scope.allowed_root)
}

async fn list_projects(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
) -> Result<Json<ProjectListResponse>, AppError> {
    let db = state.db_pool.get()?;
    let projects = ProjectStore::new(&db)
        .list_for_owner(current_user_id(user.as_ref()))?
        .into_iter()
        .map(to_dto)
        .collect();
    Ok(Json(ProjectListResponse { projects }))
}

async fn create_project(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Json(req): Json<CreateProjectRequest>,
) -> Result<(StatusCode, Json<ProjectDto>), AppError> {
    let root_path = resolve_project_root_path(&state, user.as_ref(), req.root_path)?;
    let mut resolved_default_branch = req.default_branch.clone();
    if let Some(ref dir) = root_path {
        let dir_path = std::path::PathBuf::from(dir);
        let default_branch_hint = resolved_default_branch.clone();
        if let Ok(Some(outcome)) = tokio::task::spawn_blocking(move || {
            mitsuro_core::git::ensure_project_git_repo(&dir_path, default_branch_hint.as_deref())
        })
        .await
        {
            if resolved_default_branch.is_none() {
                resolved_default_branch = Some(outcome.branch.clone());
            }
            if !outcome.already_initialized {
                state.sync_hub.emit_git_changed(
                    current_user_id(user.as_ref()).map(ToOwned::to_owned),
                    outcome.repo_root.display().to_string(),
                    Some(outcome.branch),
                    Some("project_init".to_string()),
                );
            }
        }
    }
    let db = state.db_pool.get()?;
    let project = ProjectStore::new(&db)
        .create(
            current_user_id(user.as_ref()),
            CreateProjectInput {
                name: req.name,
                root_path,
                default_branch: resolved_default_branch,
                settings: req.settings,
            },
        )
        .map_err(|err| AppError::BadRequest(err.to_string()))?;
    Ok((StatusCode::CREATED, Json(to_dto(project))))
}

async fn get_project(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Path(id): Path<String>,
) -> Result<Json<ProjectDto>, AppError> {
    let db = state.db_pool.get()?;
    let project = ProjectStore::new(&db)
        .get(&id, current_user_id(user.as_ref()))?
        .ok_or_else(|| AppError::NotFound(format!("Project {id} not found")))?;
    Ok(Json(to_dto(project)))
}

async fn update_project(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Path(id): Path<String>,
    Json(req): Json<UpdateProjectRequest>,
) -> Result<Json<ProjectDto>, AppError> {
    if id == SYSTEM_PROJECT_ID {
        return Err(AppError::BadRequest(
            "Built-in system project cannot be modified".to_string(),
        ));
    }
    let root_path = match req.root_path {
        Some(override_path) => Some(resolve_project_root_path(
            &state,
            user.as_ref(),
            override_path,
        )?),
        None => None,
    };
    let db = state.db_pool.get()?;
    let project = ProjectStore::new(&db)
        .update(
            &id,
            current_user_id(user.as_ref()),
            UpdateProjectInput {
                name: req.name,
                root_path,
                default_branch: req.default_branch,
                settings: req.settings,
            },
        )
        .map_err(|err| AppError::BadRequest(err.to_string()))?
        .ok_or_else(|| AppError::NotFound(format!("Project {id} not found")))?;
    Ok(Json(to_dto(project)))
}

async fn delete_project(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Path(id): Path<String>,
) -> Result<StatusCode, AppError> {
    if id == SYSTEM_PROJECT_ID {
        return Err(AppError::BadRequest(
            "Built-in system project cannot be deleted".to_string(),
        ));
    }
    let db = state.db_pool.get()?;
    let deleted = ProjectStore::new(&db)
        .delete(&id, current_user_id(user.as_ref()))
        .map_err(|err| AppError::BadRequest(err.to_string()))?;
    if !deleted {
        return Err(AppError::NotFound(format!("Project {id} not found")));
    }
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;

    use axum::{
        body::Body,
        extract::ConnectInfo,
        http::{Request, StatusCode},
    };
    use serde_json::{json, Value};
    use tempfile::TempDir;
    use tower::ServiceExt;

    use mitsuro_core::storage::{MessageStore, SessionManager};
    use mitsuro_protocol::{
        ProjectDto, ProjectListResponse, QueuedInputDto, QueuedInputListResponse,
        ThreadSearchResponse, ThreadTaskDto, ThreadTaskListResponse, ThreadTaskStatusDto,
        SYSTEM_PROJECT_ID,
    };

    use crate::{build_router, ServerConfig};

    fn loopback_request(
        mut req: Request<Body>,
        user_id: &str,
        workspace_dir: &std::path::Path,
    ) -> Request<Body> {
        req.headers_mut()
            .insert("X-User-Id", user_id.parse().expect("header"));
        req.headers_mut().insert(
            "X-Workspace-Dir",
            workspace_dir
                .to_string_lossy()
                .parse()
                .expect("workspace header"),
        );
        req.extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 42424))));
        req
    }

    async fn json_body(response: axum::response::Response) -> Value {
        let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
            .await
            .expect("body bytes");
        serde_json::from_slice(&bytes).expect("json body")
    }

    #[tokio::test]
    async fn unified_projects_search_queue_tasks_and_schedules_routes_work_end_to_end() {
        let temp = TempDir::new().expect("temp dir");
        let db_path = temp.path().join("mitsuro.db");
        let repo_dir = temp.path().join("demo-repo");
        std::fs::create_dir_all(&repo_dir).expect("repo dir");
        let user_id = "test-user";

        let config = ServerConfig {
            port: 0,
            working_dir: temp.path().to_path_buf(),
            database_path: Some(db_path.clone()),
        };
        let (app, state) = build_router(&config).await.expect("build router");
        {
            let db = state.db_pool.get().expect("db");
            db.conn()
                .execute(
                    "INSERT INTO users (id, email, license_tier) VALUES (?1, 'test@example.com', 'free')",
                    [user_id],
                )
                .expect("seed user");
        }
        let req = |r: Request<Body>| loopback_request(r, user_id, temp.path());

        // 1. Projects CRUD + built-in system project
        let list_res = app
            .clone()
            .oneshot(req(Request::builder()
                .uri("/api/projects")
                .body(Body::empty())
                .unwrap()))
            .await
            .unwrap();
        assert_eq!(list_res.status(), StatusCode::OK);
        let list: ProjectListResponse = serde_json::from_value(json_body(list_res).await).unwrap();
        assert!(list.projects.iter().any(|p| p.id == SYSTEM_PROJECT_ID));

        let create_res = app
            .clone()
            .oneshot(req(Request::builder()
                .method("POST")
                .uri("/api/projects")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "name": "Demo Repo",
                        "root_path": repo_dir.to_string_lossy(),
                        "default_branch": "main"
                    })
                    .to_string(),
                ))
                .unwrap()))
            .await
            .unwrap();
        assert_eq!(create_res.status(), StatusCode::CREATED);
        let project: ProjectDto = serde_json::from_value(json_body(create_res).await).unwrap();
        assert_eq!(project.name, "Demo Repo");

        // Cannot delete built-in system project
        let del_sys = app
            .clone()
            .oneshot(req(Request::builder()
                .method("DELETE")
                .uri("/api/projects/system")
                .body(Body::empty())
                .unwrap()))
            .await
            .unwrap();
        assert_eq!(del_sys.status(), StatusCode::BAD_REQUEST);

        // 2. Seed a thread + message and verify FTS5 `/api/threads/search`
        let session_id = {
            let db = state.db_pool.get().expect("db");
            let manager = SessionManager::new(db.into_inner());
            let sid = manager
                .create_session_for_user(
                    "Shader Work",
                    None,
                    Some(&repo_dir.to_string_lossy()),
                    Some(user_id),
                )
                .expect("create session");
            let msg_db = state.db_pool.get().expect("db");
            MessageStore::new(&msg_db)
                .save_message(
                    &sid,
                    "user",
                    &json!([{"type": "text", "text": "Build Liquid Glass SDF shader in rune-fx"}])
                        .to_string(),
                )
                .expect("save message");
            sid
        };

        let search_res = app
            .clone()
            .oneshot(req(Request::builder()
                .uri("/api/threads/search?q=Liquid+Glass+SDF")
                .body(Body::empty())
                .unwrap()))
            .await
            .unwrap();
        assert_eq!(search_res.status(), StatusCode::OK);
        let search: ThreadSearchResponse =
            serde_json::from_value(json_body(search_res).await).unwrap();
        assert_eq!(search.hits.len(), 1);
        assert_eq!(search.hits[0].session_id, session_id);

        // 3. Server-side follow-up queue `/api/sessions/:id/queue`
        let enqueue_req = json!({
            "content": "Now run clippy",
            "client_turn_id": "turn-abc"
        })
        .to_string();
        let q1 = app
            .clone()
            .oneshot(req(Request::builder()
                .method("POST")
                .uri(format!("/api/sessions/{session_id}/queue"))
                .header("content-type", "application/json")
                .body(Body::from(enqueue_req.clone()))
                .unwrap()))
            .await
            .unwrap();
        assert_eq!(q1.status(), StatusCode::CREATED);
        let item1: QueuedInputDto = serde_json::from_value(json_body(q1).await).unwrap();

        // Retry with same client_turn_id adopts same row idempotently
        let q2 = app
            .clone()
            .oneshot(req(Request::builder()
                .method("POST")
                .uri(format!("/api/sessions/{session_id}/queue"))
                .header("content-type", "application/json")
                .body(Body::from(enqueue_req))
                .unwrap()))
            .await
            .unwrap();
        let item2: QueuedInputDto = serde_json::from_value(json_body(q2).await).unwrap();
        assert_eq!(item1.id, item2.id);

        let q_list_res = app
            .clone()
            .oneshot(req(Request::builder()
                .uri(format!("/api/sessions/{session_id}/queue"))
                .body(Body::empty())
                .unwrap()))
            .await
            .unwrap();
        let q_list: QueuedInputListResponse =
            serde_json::from_value(json_body(q_list_res).await).unwrap();
        assert_eq!(q_list.items.len(), 1);

        let q_del = app
            .clone()
            .oneshot(req(Request::builder()
                .method("DELETE")
                .uri(format!("/api/sessions/{session_id}/queue/{}", item1.id))
                .body(Body::empty())
                .unwrap()))
            .await
            .unwrap();
        assert_eq!(q_del.status(), StatusCode::NO_CONTENT);

        // 4. Thread tasks `/api/sessions/:id/tasks`
        let t_create = app
            .clone()
            .oneshot(req(Request::builder()
                .method("POST")
                .uri(format!("/api/sessions/{session_id}/tasks"))
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({"title": "Compile workspace", "status": "in_progress"}).to_string(),
                ))
                .unwrap()))
            .await
            .unwrap();
        assert_eq!(t_create.status(), StatusCode::CREATED);
        let created_task: ThreadTaskDto =
            serde_json::from_value(json_body(t_create).await).unwrap();
        assert_eq!(created_task.status, ThreadTaskStatusDto::InProgress);

        let t_patch = app
            .clone()
            .oneshot(req(Request::builder()
                .method("PATCH")
                .uri(format!(
                    "/api/sessions/{session_id}/tasks/{}",
                    created_task.id
                ))
                .header("content-type", "application/json")
                .body(Body::from(json!({"status": "completed"}).to_string()))
                .unwrap()))
            .await
            .unwrap();
        assert_eq!(t_patch.status(), StatusCode::OK);
        let patched_task: ThreadTaskDto = serde_json::from_value(json_body(t_patch).await).unwrap();
        assert_eq!(patched_task.status, ThreadTaskStatusDto::Completed);

        let t_list_res = app
            .clone()
            .oneshot(req(Request::builder()
                .uri(format!("/api/sessions/{session_id}/tasks"))
                .body(Body::empty())
                .unwrap()))
            .await
            .unwrap();
        let t_list: ThreadTaskListResponse =
            serde_json::from_value(json_body(t_list_res).await).unwrap();
        assert_eq!(t_list.tasks.len(), 1);

        // 5. Verify Axum 0.7 `:id` path parameter fix on `/api/schedules/:id`
        let recurrence = mitsuro_core::scheduler::RecurrenceV1::Daily {
            start_date: chrono::NaiveDate::from_ymd_opt(2026, 1, 1).unwrap(),
            time: chrono::NaiveTime::from_hms_opt(9, 0, 0).unwrap(),
        };
        let s_create = app
            .clone()
            .oneshot(req(Request::builder()
                .method("POST")
                .uri("/api/schedules")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "title": "Nightly check",
                        "prompt": "Run cargo test",
                        "recurrence": recurrence,
                        "timezone": "UTC"
                    })
                    .to_string(),
                ))
                .unwrap()))
            .await
            .unwrap();
        assert_eq!(s_create.status(), StatusCode::CREATED);
        let schedule_id = json_body(s_create).await["id"]
            .as_str()
            .expect("schedule id")
            .to_string();

        let s_pause = app
            .clone()
            .oneshot(req(Request::builder()
                .method("POST")
                .uri(format!("/api/schedules/{schedule_id}/pause"))
                .body(Body::empty())
                .unwrap()))
            .await
            .unwrap();
        assert_eq!(s_pause.status(), StatusCode::OK);
        assert_eq!(json_body(s_pause).await["status"], "paused");

        state.shutdown().await;
    }
}
