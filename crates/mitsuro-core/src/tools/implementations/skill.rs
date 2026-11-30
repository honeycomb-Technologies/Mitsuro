//! Skill tool - Invoke skills to get specialized instructions

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::skills::{SkillPermission, SkillWriteScope};
use crate::tools::registry::{DelegationPolicy, DelegationSurface, PermissionMode, Tool};
use crate::tools::{parse_params, ToolContext, ToolResult};

pub struct SkillTool;

#[derive(Deserialize)]
struct Params {
    /// Operation: read (default), list, create, update, patch, delete
    #[serde(default)]
    action: Option<String>,
    /// Name of the skill (required for read/create/update/patch/delete)
    #[serde(default)]
    skill: Option<String>,
    /// Optional: specific file within the skill to read or write
    #[serde(default)]
    file: Option<String>,
    /// Scope for create/update/delete ("global" default or "project")
    #[serde(default)]
    scope: Option<String>,
    /// Short discovery description (required for create; optional for update)
    #[serde(default)]
    description: Option<String>,
    /// Markdown body or auxiliary file content (for create/update)
    #[serde(default)]
    content: Option<String>,
    /// Exact text to replace (for patch)
    #[serde(default)]
    old_text: Option<String>,
    /// Replacement text (for patch)
    #[serde(default)]
    new_text: Option<String>,
}

#[async_trait]
impl Tool for SkillTool {
    fn name(&self) -> &str {
        "skill"
    }

    fn description(&self) -> &str {
        "Load, list, create, update, patch, or delete Agent Skills-compatible `SKILL.md` instruction packages. Use `action='create'` or `action='patch'` to codify repeatable workflows you discover so future sessions compound."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["read", "list", "create", "update", "patch", "delete"],
                    "description": "Operation to perform. Defaults to 'read'."
                },
                "skill": {
                    "type": "string",
                    "description": "Kebab-case skill name (e.g., 'git-commit', 'code-review'). Required except for action='list'."
                },
                "file": {
                    "type": "string",
                    "description": "Optional relative file inside the skill directory to read, write, or patch (e.g., 'CHECKLIST.md')"
                },
                "scope": {
                    "type": "string",
                    "enum": ["global", "project"],
                    "description": "Target scope for create/update/delete. Defaults to 'global' (~/.mitsuro/skills)."
                },
                "description": {
                    "type": "string",
                    "description": "Concise trigger description for SKILL.md frontmatter (required for create)"
                },
                "content": {
                    "type": "string",
                    "description": "Markdown instructions body (or auxiliary file content when `file` is set) for create/update"
                },
                "old_text": {
                    "type": "string",
                    "description": "Exact existing snippet to replace (for action='patch')"
                },
                "new_text": {
                    "type": "string",
                    "description": "Replacement text (for action='patch')"
                }
            },
            "additionalProperties": false
        })
    }

    async fn execute(&self, params: Value, ctx: &ToolContext) -> ToolResult {
        let params = match parse_params::<Params>(params) {
            Ok(p) => p,
            Err(e) => return e,
        };
        let action = params.action.as_deref().unwrap_or("read");

        let inherited_permission_mode = ctx
            .delegation_policy
            .as_ref()
            .map(|policy| policy.inherited_permission_mode)
            .unwrap_or(ctx.permission_mode);
        let mut governance = json!({
            "surface": DelegationSurface::Skill,
            "permission_mode": inherited_permission_mode,
            "delegation_policy": ctx
                .delegation_policy
                .as_ref()
                .map(DelegationPolicy::audit_json),
        });

        let Some(skills_manager) = &ctx.skills_manager else {
            return ToolResult::error_with_details(
                "tool_unavailable",
                "Skills manager not available",
                None,
                Some(governance),
            );
        };

        let mut manager = skills_manager.write().await;

        if action == "list" {
            let skills: Vec<Value> = manager
                .list_skills()
                .into_iter()
                .map(|s| {
                    json!({
                        "name": s.name,
                        "description": s.description,
                        "source": s.source,
                        "origin": s.origin,
                        "enabled": s.enabled,
                        "permission": s.permission,
                    })
                })
                .collect();
            return ToolResult::success_data_with(
                json!({ "skills": skills, "count": skills.len() }),
                Vec::new(),
                None,
                Some(governance),
            );
        }

        let Some(skill_name) = params.skill.as_deref().filter(|s| !s.trim().is_empty()) else {
            return ToolResult::invalid_parameters(format!(
                "'skill' name is required for action='{action}'"
            ));
        };

        match action {
            "create" | "update" => {
                if ctx.plan_mode {
                    return ToolResult::error_with_details(
                        "plan_mode_blocked",
                        "Cannot write skills while in Plan mode",
                        None,
                        Some(governance),
                    );
                }
                let scope = match params.scope.as_deref() {
                    Some(raw) => match SkillWriteScope::parse(raw) {
                        Ok(s) => s,
                        Err(e) => return ToolResult::invalid_parameters(e.to_string()),
                    },
                    None => SkillWriteScope::Global,
                };
                if ctx.user_id.is_some() && scope == SkillWriteScope::Global {
                    return ToolResult::error_with_details(
                        "forbidden_scope",
                        "Tenant-scoped sessions may only write project skills",
                        None,
                        Some(governance),
                    );
                }
                let Some(content) = params.content.as_deref() else {
                    return ToolResult::invalid_parameters(format!(
                        "'content' is required for action='{action}'"
                    ));
                };
                let extra_file = params.file.as_deref().map(|f| (f, content));
                let description = params.description.as_deref().unwrap_or_else(|| {
                    manager
                        .get_skill(skill_name)
                        .map(|s| s.description.as_str())
                        .unwrap_or("")
                });
                let description_owned = description.to_string();
                let allow_overwrite = action == "update";
                match manager.write_skill(
                    skill_name,
                    &description_owned,
                    content,
                    scope,
                    extra_file,
                    allow_overwrite,
                ) {
                    Ok(path) => {
                        if action == "create" {
                            let _ = manager.set_skill_enabled_in_scope(skill_name, true, scope);
                        }
                        ToolResult::success_data_with(
                            json!({
                                "action": action,
                                "skill": skill_name,
                                "scope": scope,
                                "path": path,
                            }),
                            Vec::new(),
                            None,
                            Some(governance),
                        )
                    }
                    Err(e) => ToolResult::error_with_details(
                        "skill_write_failed",
                        e.to_string(),
                        None,
                        Some(governance),
                    ),
                }
            }
            "patch" => {
                if ctx.plan_mode {
                    return ToolResult::error_with_details(
                        "plan_mode_blocked",
                        "Cannot patch skills while in Plan mode",
                        None,
                        Some(governance),
                    );
                }
                let Some(old_text) = params.old_text.as_deref() else {
                    return ToolResult::invalid_parameters("'old_text' is required for patch");
                };
                let Some(new_text) = params.new_text.as_deref() else {
                    return ToolResult::invalid_parameters("'new_text' is required for patch");
                };
                match manager.patch_skill(skill_name, old_text, new_text, params.file.as_deref()) {
                    Ok(path) => ToolResult::success_data_with(
                        json!({
                            "action": "patch",
                            "skill": skill_name,
                            "path": path,
                        }),
                        Vec::new(),
                        None,
                        Some(governance),
                    ),
                    Err(e) => ToolResult::error_with_details(
                        "skill_patch_failed",
                        e.to_string(),
                        None,
                        Some(governance),
                    ),
                }
            }
            "delete" => {
                if ctx.plan_mode {
                    return ToolResult::error_with_details(
                        "plan_mode_blocked",
                        "Cannot delete skills while in Plan mode",
                        None,
                        Some(governance),
                    );
                }
                let scope = match params.scope.as_deref() {
                    Some(raw) => match SkillWriteScope::parse(raw) {
                        Ok(s) => s,
                        Err(e) => return ToolResult::invalid_parameters(e.to_string()),
                    },
                    None => SkillWriteScope::Global,
                };
                if ctx.user_id.is_some() && scope == SkillWriteScope::Global {
                    return ToolResult::error_with_details(
                        "forbidden_scope",
                        "Tenant-scoped sessions may only delete project skills",
                        None,
                        Some(governance),
                    );
                }
                match manager.delete_skill(skill_name, scope) {
                    Ok(deleted) => ToolResult::success_data_with(
                        json!({
                            "action": "delete",
                            "skill": skill_name,
                            "scope": scope,
                            "deleted": deleted,
                        }),
                        Vec::new(),
                        None,
                        Some(governance),
                    ),
                    Err(e) => ToolResult::error_with_details(
                        "skill_delete_failed",
                        e.to_string(),
                        None,
                        Some(governance),
                    ),
                }
            }
            "read" => {
                let Some(skill) = manager.get_skill(skill_name).cloned() else {
                    return ToolResult::error_with_details(
                        "skill_not_found",
                        format!("Skill '{}' was not discovered", skill_name),
                        None,
                        Some(governance),
                    );
                };
                governance["skill"] = json!({
                    "name": &skill.name,
                    "source": skill.source,
                    "origin": &skill.origin,
                    "path": &skill.definition_path,
                    "enabled": skill.enabled,
                    "permission": skill.permission,
                });

                if !skill.enabled {
                    return ToolResult::error_with_details(
                        "skill_disabled",
                        format!("Skill '{}' is disabled by local policy", skill_name),
                        None,
                        Some(governance),
                    );
                }
                if skill.permission == SkillPermission::Deny {
                    return ToolResult::error_with_details(
                        "skill_permission_denied",
                        format!("Skill '{}' is denied by local policy", skill_name),
                        None,
                        Some(governance),
                    );
                }
                if skill.permission == SkillPermission::Ask
                    && inherited_permission_mode != PermissionMode::Supervised
                {
                    return ToolResult::error_with_details(
                        "skill_approval_required",
                        format!(
                            "Skill '{}' has ask policy and requires a supervised parent session or explicit user invocation",
                            skill_name
                        ),
                        None,
                        Some(governance),
                    );
                }

                // If a specific file is requested, load that
                if let Some(ref file) = params.file {
                    return match manager.load_file_from_skill(skill_name, file) {
                        Ok(content) => ToolResult::success_data_with(
                            json!({
                                "skill": skill_name,
                                "file": file,
                                "content": content,
                                "base_path": &skill.path,
                                "permission": skill.permission,
                            }),
                            Vec::new(),
                            None,
                            Some(governance),
                        ),
                        Err(e) => ToolResult::error_with_details(
                            "skill_file_load_failed",
                            format!("Failed to load {}: {}", file, e),
                            None,
                            Some(governance),
                        ),
                    };
                }

                // Load the main SKILL.md content
                match manager.load_skill_content(skill_name) {
                    Ok(content) => ToolResult::success_data_with(
                        json!({
                            "skill": skill_name,
                            "content": content,
                            "base_path": &skill.path,
                            "definition_path": &skill.definition_path,
                            "origin": &skill.origin,
                            "compatibility": &skill.compatibility,
                            "license": &skill.license,
                            "allowed_tools_advisory": &skill.allowed_tools,
                            "permission": skill.permission,
                        }),
                        Vec::new(),
                        None,
                        Some(governance),
                    ),
                    Err(e) => ToolResult::error_with_details(
                        "skill_not_found",
                        format!("Skill '{}' not found: {}", skill_name, e),
                        None,
                        Some(governance),
                    ),
                }
            }
            other => ToolResult::invalid_parameters(format!(
                "Unknown skill action '{other}'. Expected: read, list, create, update, patch, delete"
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::SkillTool;
    use crate::skills::{SkillPermission, SkillsManager};
    use crate::tools::registry::{PermissionMode, Tool, ToolContext};
    use std::sync::Arc;
    use tempfile::{tempdir, TempDir};
    use tokio::sync::RwLock;

    fn manager_with_demo_skill() -> (TempDir, Arc<RwLock<SkillsManager>>) {
        let root = tempdir().unwrap();
        let global = root.path().join("global");
        let skill_dir = global.join("demo-skill");
        std::fs::create_dir_all(&skill_dir).unwrap();
        std::fs::write(
            skill_dir.join("SKILL.md"),
            "---\nname: demo-skill\ndescription: Demo skill\n---\n\nUse this skill.\n",
        )
        .unwrap();
        let mut manager = SkillsManager::new(global, None);
        manager.set_skill_enabled("demo-skill", true).unwrap();
        (root, Arc::new(RwLock::new(manager)))
    }

    #[tokio::test]
    async fn skill_tool_returns_governance_metadata() {
        let (_root, manager) = manager_with_demo_skill();
        let ctx = ToolContext::default()
            .with_skills_manager(manager)
            .with_permission_mode(PermissionMode::Autonomous);

        let result = SkillTool
            .execute(serde_json::json!({"skill": "demo-skill"}), &ctx)
            .await;

        assert!(!result.is_error);
        let parsed: serde_json::Value = serde_json::from_str(&result.output).unwrap();
        assert_eq!(parsed["metadata"]["surface"], "skill");
        assert_eq!(parsed["metadata"]["permission_mode"], "autonomous");
        assert_eq!(parsed["data"]["skill"], "demo-skill");
    }

    #[tokio::test]
    async fn ask_policy_requires_supervised_parent_but_then_loads() {
        let (_root, manager) = manager_with_demo_skill();
        manager
            .write()
            .await
            .set_skill_permission("demo-skill", SkillPermission::Ask)
            .unwrap();
        let autonomous = ToolContext::default()
            .with_skills_manager(Arc::clone(&manager))
            .with_permission_mode(PermissionMode::Autonomous);
        let rejected = SkillTool
            .execute(serde_json::json!({"skill": "demo-skill"}), &autonomous)
            .await;
        assert!(rejected.is_error);
        let parsed: serde_json::Value = serde_json::from_str(&rejected.output).unwrap();
        assert_eq!(parsed["error"]["code"], "skill_approval_required");

        let supervised = ToolContext::default()
            .with_skills_manager(manager)
            .with_permission_mode(PermissionMode::Supervised);
        let accepted = SkillTool
            .execute(serde_json::json!({"skill": "demo-skill"}), &supervised)
            .await;
        assert!(!accepted.is_error);
    }

    #[tokio::test]
    async fn deny_and_disabled_policies_are_hard_blocks() {
        let (_root, manager) = manager_with_demo_skill();
        manager
            .write()
            .await
            .set_skill_permission("demo-skill", SkillPermission::Deny)
            .unwrap();
        let ctx = ToolContext::default()
            .with_skills_manager(Arc::clone(&manager))
            .with_permission_mode(PermissionMode::Supervised);
        let denied = SkillTool
            .execute(serde_json::json!({"skill": "demo-skill"}), &ctx)
            .await;
        let parsed: serde_json::Value = serde_json::from_str(&denied.output).unwrap();
        assert_eq!(parsed["error"]["code"], "skill_permission_denied");

        manager
            .write()
            .await
            .set_skill_permission("demo-skill", SkillPermission::Allow)
            .unwrap();
        manager
            .write()
            .await
            .set_skill_enabled("demo-skill", false)
            .unwrap();
        let disabled = SkillTool
            .execute(serde_json::json!({"skill": "demo-skill"}), &ctx)
            .await;
        let parsed: serde_json::Value = serde_json::from_str(&disabled.output).unwrap();
        assert_eq!(parsed["error"]["code"], "skill_disabled");
    }

    #[tokio::test]
    async fn skill_tool_can_create_patch_list_and_delete_skills() {
        let (_root, manager) = manager_with_demo_skill();
        let ctx = ToolContext::default()
            .with_skills_manager(Arc::clone(&manager))
            .with_permission_mode(PermissionMode::Autonomous);

        let created = SkillTool
            .execute(
                serde_json::json!({
                    "action": "create",
                    "skill": "rust-perf",
                    "description": "Profile Rust builds cleanly",
                    "content": "# Rust Perf\nAlways run with -j 4."
                }),
                &ctx,
            )
            .await;
        assert!(!created.is_error, "{}", created.output);

        let read_back = SkillTool
            .execute(serde_json::json!({"skill": "rust-perf"}), &ctx)
            .await;
        assert!(!read_back.is_error, "{}", read_back.output);
        assert!(read_back.output.contains("Always run with -j 4."));

        let patched = SkillTool
            .execute(
                serde_json::json!({
                    "action": "patch",
                    "skill": "rust-perf",
                    "old_text": "Always run with -j 4.",
                    "new_text": "Always run with -j 4 --offline."
                }),
                &ctx,
            )
            .await;
        assert!(!patched.is_error, "{}", patched.output);

        let listed = SkillTool
            .execute(serde_json::json!({"action": "list"}), &ctx)
            .await;
        assert!(!listed.is_error);
        assert!(listed.output.contains("rust-perf"));

        let deleted = SkillTool
            .execute(
                serde_json::json!({"action": "delete", "skill": "rust-perf"}),
                &ctx,
            )
            .await;
        assert!(!deleted.is_error, "{}", deleted.output);
    }
}
