//! Projects tool — list, inspect, create, update, and delete first-class projects.

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::storage::{
    CreateProjectInput, Database, ProjectStore, UpdateProjectInput, SYSTEM_PROJECT_ID,
};
use crate::tools::parse_params;
use crate::tools::registry::{Tool, ToolContext, ToolResult};

pub struct ProjectsTool;

#[derive(Deserialize)]
struct Params {
    action: String,
    #[serde(default)]
    project_id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    root_path: Option<String>,
    #[serde(default)]
    default_branch: Option<String>,
    #[serde(default)]
    settings: Option<Value>,
}

#[async_trait]
impl Tool for ProjectsTool {
    fn name(&self) -> &str {
        "projects"
    }

    fn description(&self) -> &str {
        "List, inspect, create, update, or delete Mitsuro projects in the unified Projects -> Threads workspace."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["list", "get", "create", "update", "delete"],
                    "description": "Operation to perform"
                },
                "project_id": {
                    "type": "string",
                    "description": "Project ID (required for get, update, delete)"
                },
                "name": {
                    "type": "string",
                    "description": "Project display name (required for create, optional for update)"
                },
                "root_path": {
                    "type": "string",
                    "description": "Filesystem root directory for the project"
                },
                "default_branch": {
                    "type": "string",
                    "description": "Default Git branch name (e.g. 'main')"
                },
                "settings": {
                    "type": "object",
                    "description": "Optional project settings JSON object"
                }
            },
            "required": ["action"],
            "additionalProperties": false
        })
    }

    async fn execute(&self, params: Value, ctx: &ToolContext) -> ToolResult {
        let params = match parse_params::<Params>(params) {
            Ok(p) => p,
            Err(e) => return e,
        };
        let Some(db_path) = ctx.db_path.as_deref() else {
            return ToolResult::error("projects tool requires database access");
        };
        let db = match Database::new(db_path) {
            Ok(db) => db,
            Err(err) => return ToolResult::error(format!("failed to open database: {err}")),
        };
        let store = ProjectStore::new(&db);
        let owner = ctx.user_id.as_deref();

        match params.action.as_str() {
            "list" => match store.list_for_owner(owner) {
                Ok(projects) => ToolResult::success_data(json!({
                    "projects": projects,
                    "count": projects.len(),
                })),
                Err(err) => ToolResult::error(format!("failed to list projects: {err}")),
            },
            "get" => {
                let Some(id) = params
                    .project_id
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                else {
                    return ToolResult::invalid_parameters("'get' requires project_id");
                };
                match store.get(id, owner) {
                    Ok(Some(project)) => ToolResult::success_data(json!({ "project": project })),
                    Ok(None) => ToolResult::error_with_code(
                        "project_not_found",
                        format!("Project '{id}' not found"),
                    ),
                    Err(err) => ToolResult::error(format!("failed to read project: {err}")),
                }
            }
            "create" => {
                if ctx.plan_mode {
                    return ToolResult::error_with_code(
                        "plan_mode_blocked",
                        "Cannot create projects while in Plan mode",
                    );
                }
                let Some(name) = params.name.filter(|s| !s.trim().is_empty()) else {
                    return ToolResult::invalid_parameters("'create' requires non-empty name");
                };
                let resolved_root = match resolve_optional_root(ctx, params.root_path.as_deref()) {
                    Ok(path) => path,
                    Err(err) => return ToolResult::error_with_code("invalid_path", err),
                };
                if let Some(ref root) = resolved_root {
                    let root_path = std::path::Path::new(root);
                    if root_path.is_dir() {
                        let _ = crate::git::ensure_project_git_repo(
                            root_path,
                            params.default_branch.as_deref(),
                        );
                    }
                }
                match store.create(
                    owner,
                    CreateProjectInput {
                        name,
                        root_path: resolved_root,
                        default_branch: params.default_branch,
                        settings: params.settings,
                    },
                ) {
                    Ok(project) => ToolResult::success_data(json!({ "project": project })),
                    Err(err) => ToolResult::error(format!("failed to create project: {err}")),
                }
            }
            "update" => {
                if ctx.plan_mode {
                    return ToolResult::error_with_code(
                        "plan_mode_blocked",
                        "Cannot update projects while in Plan mode",
                    );
                }
                let Some(id) = params
                    .project_id
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                else {
                    return ToolResult::invalid_parameters("'update' requires project_id");
                };
                if id == SYSTEM_PROJECT_ID {
                    return ToolResult::error_with_code(
                        "immutable_project",
                        "Built-in system project cannot be modified",
                    );
                }
                let resolved_root = match params.root_path.as_deref() {
                    Some(raw) => match resolve_optional_root(ctx, Some(raw)) {
                        Ok(path) => Some(path),
                        Err(err) => return ToolResult::error_with_code("invalid_path", err),
                    },
                    None => None,
                };
                match store.update(
                    id,
                    owner,
                    UpdateProjectInput {
                        name: params.name,
                        root_path: resolved_root,
                        default_branch: params.default_branch.map(Some),
                        settings: params.settings,
                    },
                ) {
                    Ok(Some(project)) => ToolResult::success_data(json!({ "project": project })),
                    Ok(None) => ToolResult::error_with_code(
                        "project_not_found",
                        format!("Project '{id}' not found"),
                    ),
                    Err(err) => ToolResult::error(format!("failed to update project: {err}")),
                }
            }
            "delete" => {
                if ctx.plan_mode {
                    return ToolResult::error_with_code(
                        "plan_mode_blocked",
                        "Cannot delete projects while in Plan mode",
                    );
                }
                let Some(id) = params
                    .project_id
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                else {
                    return ToolResult::invalid_parameters("'delete' requires project_id");
                };
                match store.delete(id, owner) {
                    Ok(true) => ToolResult::success_data(json!({ "deleted": true, "id": id })),
                    Ok(false) => ToolResult::error_with_code(
                        "project_not_found",
                        format!("Project '{id}' not found"),
                    ),
                    Err(err) => ToolResult::error(format!("failed to delete project: {err}")),
                }
            }
            other => ToolResult::invalid_parameters(format!(
                "Unknown action '{other}'. Expected: list, get, create, update, delete"
            )),
        }
    }
}

fn resolve_optional_root(ctx: &ToolContext, raw: Option<&str>) -> Result<Option<String>, String> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let resolved = ctx.sandboxed_resolve(raw)?;
    Ok(Some(resolved.to_string_lossy().to_string()))
}

#[cfg(test)]
mod tests {
    use super::ProjectsTool;
    use crate::tools::registry::{Tool, ToolContext};
    use serde_json::{json, Value};
    use tempfile::TempDir;

    #[tokio::test]
    async fn projects_tool_crud_works_and_protects_system_project() {
        let temp = TempDir::new().expect("temp");
        let db_path = temp.path().join("projects.db");
        let repo = temp.path().join("app");
        std::fs::create_dir_all(&repo).expect("repo");
        let ctx = ToolContext {
            working_dir: temp.path().to_path_buf(),
            db_path: Some(db_path),
            ..Default::default()
        };

        let list = ProjectsTool.execute(json!({"action": "list"}), &ctx).await;
        assert!(!list.is_error);
        let parsed: Value = serde_json::from_str(&list.output).unwrap();
        assert!(parsed["data"]["count"].as_u64().unwrap() >= 1);

        let created = ProjectsTool
            .execute(
                json!({
                    "action": "create",
                    "name": "App",
                    "root_path": repo.to_string_lossy(),
                    "default_branch": "main"
                }),
                &ctx,
            )
            .await;
        assert!(!created.is_error, "{}", created.output);
        let created_json: Value = serde_json::from_str(&created.output).unwrap();
        let id = created_json["data"]["project"]["id"]
            .as_str()
            .unwrap()
            .to_string();

        let del_sys = ProjectsTool
            .execute(json!({"action": "delete", "project_id": "system"}), &ctx)
            .await;
        assert!(del_sys.is_error);

        let del = ProjectsTool
            .execute(json!({"action": "delete", "project_id": id}), &ctx)
            .await;
        assert!(!del.is_error);
    }
}
