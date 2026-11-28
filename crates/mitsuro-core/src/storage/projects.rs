//! First-class `projects` storage for the unified `Projects -> Threads` model.

use std::path::Path;

use anyhow::{bail, ensure, Context, Result};
use chrono::Utc;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use super::database::Database;

/// Reserved ID for the machine-wide System project (threads not pinned to a repo).
pub const SYSTEM_PROJECT_ID: &str = "system";

// Every caller binds the viewer (including the ownerless local scope) as ?1.
const VISIBLE_PROJECTS: &str =
    "SELECT p.id, p.name, p.root_path, p.default_branch, p.settings_json,
       p.owner_user_id, p.is_system, p.created_at, p.updated_at,
       (SELECT COUNT(*) FROM sessions s WHERE s.project_id = p.id
           AND s.archived_at IS NULL AND s.user_id IS ?1)
       FROM projects p WHERE (p.is_system = 1 OR p.owner_user_id IS ?1)";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub root_path: Option<String>,
    pub default_branch: Option<String>,
    pub settings: Value,
    pub owner_user_id: Option<String>,
    pub is_system: bool,
    pub thread_count: usize,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CreateProjectInput {
    pub name: String,
    pub root_path: Option<String>,
    pub default_branch: Option<String>,
    pub settings: Option<Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UpdateProjectInput {
    pub name: Option<String>,
    pub root_path: Option<Option<String>>,
    pub default_branch: Option<Option<String>>,
    pub settings: Option<Value>,
}

pub struct ProjectStore<'a> {
    db: &'a Database,
}

impl<'a> ProjectStore<'a> {
    pub fn new(db: &'a Database) -> Self {
        Self { db }
    }

    /// Guarantee the built-in `system` project exists.
    pub fn ensure_system_project(&self) -> Result<Project> {
        let now = Utc::now().to_rfc3339();
        self.db.conn().execute(
            "INSERT OR IGNORE INTO projects (
                id, name, root_path, default_branch, settings_json,
                owner_user_id, is_system, created_at, updated_at
             ) VALUES (?1, 'System', NULL, NULL, '{}', NULL, 1, ?2, ?2)",
            params![SYSTEM_PROJECT_ID, now],
        )?;
        self.get(SYSTEM_PROJECT_ID, None)?
            .context("built-in system project should exist")
    }

    pub fn create(
        &self,
        owner_user_id: Option<&str>,
        input: CreateProjectInput,
    ) -> Result<Project> {
        let name = input.name.trim();
        ensure!(!name.is_empty(), "Project name must not be empty");
        let root_path = normalize_optional_path(input.root_path.as_deref());
        let default_branch = normalize_optional_trimmed(input.default_branch.as_deref());
        let settings = input.settings.unwrap_or_else(|| json!({}));
        ensure!(
            settings.is_object(),
            "Project settings must be a JSON object"
        );
        let settings_json = serde_json::to_string(&settings)?;

        if let Some(ref path) = root_path {
            if let Some(existing) = self.get_by_root_path(owner_user_id, path)? {
                return Ok(existing);
            }
        }

        let id = Uuid::new_v4().to_string();
        let now = Utc::now().to_rfc3339();
        self.db.conn().execute(
            "INSERT INTO projects (
                id, name, root_path, default_branch, settings_json,
                owner_user_id, is_system, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, ?7, ?7)",
            params![
                id,
                name,
                root_path,
                default_branch,
                settings_json,
                owner_user_id,
                now
            ],
        )?;

        self.get(&id, owner_user_id)?
            .context("created project should be readable")
    }

    /// Find or create a project for a filesystem path under `owner_user_id`.
    pub fn get_or_create_for_path(
        &self,
        owner_user_id: Option<&str>,
        root_path: &str,
    ) -> Result<Project> {
        let trimmed = root_path.trim();
        ensure!(!trimmed.is_empty(), "Project root_path must not be empty");
        if let Some(existing) = self.get_by_root_path(owner_user_id, trimmed)? {
            return Ok(existing);
        }
        let derived_name = derive_project_name(trimmed);
        self.create(
            owner_user_id,
            CreateProjectInput {
                name: derived_name,
                root_path: Some(trimmed.to_string()),
                default_branch: None,
                settings: None,
            },
        )
    }

    pub fn get(&self, id: &str, owner_user_id: Option<&str>) -> Result<Option<Project>> {
        self.db
            .conn()
            .query_row(
                &format!("{VISIBLE_PROJECTS} AND p.id = ?2"),
                params![owner_user_id, id],
                map_project_row,
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn get_by_root_path(
        &self,
        owner_user_id: Option<&str>,
        root_path: &str,
    ) -> Result<Option<Project>> {
        self.db
            .conn()
            .query_row(
                &format!(
                    "{VISIBLE_PROJECTS} AND p.owner_user_id IS ?1 AND p.root_path = ?2 LIMIT 1"
                ),
                params![owner_user_id, root_path.trim()],
                map_project_row,
            )
            .optional()
            .map_err(Into::into)
    }

    /// List projects visible to `owner_user_id`, placing the built-in `System`
    /// project first followed by most recently updated user projects.
    pub fn list_for_owner(&self, owner_user_id: Option<&str>) -> Result<Vec<Project>> {
        let _ = self.ensure_system_project()?;
        let mut stmt = self.db.conn().prepare(&format!(
            "{VISIBLE_PROJECTS} ORDER BY p.is_system DESC, p.updated_at DESC, p.name ASC"
        ))?;
        let rows = stmt
            .query_map(params![owner_user_id], map_project_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn update(
        &self,
        id: &str,
        owner_user_id: Option<&str>,
        input: UpdateProjectInput,
    ) -> Result<Option<Project>> {
        let Some(existing) = self.get(id, owner_user_id)? else {
            return Ok(None);
        };
        if existing.is_system {
            bail!("Built-in system project cannot be modified");
        }

        let name = match input.name {
            Some(new_name) => {
                let trimmed = new_name.trim().to_string();
                ensure!(!trimmed.is_empty(), "Project name must not be empty");
                trimmed
            }
            None => existing.name,
        };
        let root_path = match input.root_path {
            Some(override_path) => normalize_optional_path(override_path.as_deref()),
            None => existing.root_path,
        };
        let default_branch = match input.default_branch {
            Some(override_branch) => normalize_optional_trimmed(override_branch.as_deref()),
            None => existing.default_branch,
        };
        let settings = match input.settings {
            Some(value) => {
                ensure!(value.is_object(), "Project settings must be a JSON object");
                value
            }
            None => existing.settings,
        };
        let settings_json = serde_json::to_string(&settings)?;
        let now = Utc::now().to_rfc3339();

        self.db.conn().execute(
            "UPDATE projects
                SET name = ?1,
                    root_path = ?2,
                    default_branch = ?3,
                    settings_json = ?4,
                    updated_at = ?5
              WHERE id = ?6
                AND is_system = 0
                AND ((?7 IS NULL AND owner_user_id IS NULL) OR owner_user_id = ?7)",
            params![
                name,
                root_path,
                default_branch,
                settings_json,
                now,
                id,
                owner_user_id
            ],
        )?;

        self.get(id, owner_user_id)
    }

    pub fn delete(&self, id: &str, owner_user_id: Option<&str>) -> Result<bool> {
        if id == SYSTEM_PROJECT_ID {
            bail!("Built-in system project cannot be deleted");
        }
        let Some(existing) = self.get(id, owner_user_id)? else {
            return Ok(false);
        };
        if existing.is_system {
            bail!("Built-in system project cannot be deleted");
        }
        let changed = self.db.conn().execute(
            "DELETE FROM projects
              WHERE id = ?1
                AND is_system = 0
                AND ((?2 IS NULL AND owner_user_id IS NULL) OR owner_user_id = ?2)",
            params![id, owner_user_id],
        )?;
        Ok(changed > 0)
    }
}

fn map_project_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Project> {
    let settings_raw: String = row.get(4)?;
    let settings = serde_json::from_str(&settings_raw).unwrap_or_else(|_| json!({}));
    let is_system: i64 = row.get(6)?;
    let thread_count: i64 = row.get(9)?;
    Ok(Project {
        id: row.get(0)?,
        name: row.get(1)?,
        root_path: row.get(2)?,
        default_branch: row.get(3)?,
        settings,
        owner_user_id: row.get(5)?,
        is_system: is_system != 0,
        thread_count: thread_count.max(0) as usize,
        created_at: row.get(7)?,
        updated_at: row.get(8)?,
    })
}

fn normalize_optional_path(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

fn normalize_optional_trimmed(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

pub(crate) fn derive_project_name(root_path: &str) -> String {
    Path::new(root_path)
        .file_name()
        .and_then(|name| name.to_str())
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or(root_path)
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn system_project_count_uses_the_viewer_in_list_and_detail() {
        use crate::storage::SessionManager;
        let dir = TempDir::new().unwrap();
        let manager = SessionManager::new(Database::new(&dir.path().join("scope.db")).unwrap());
        let store = ProjectStore::new(manager.db());
        for (owner, expected) in [(None, 1), (Some("a"), 2), (Some("b"), 3)] {
            if let Some(id) = owner {
                manager
                    .db()
                    .conn()
                    .execute(
                        "INSERT INTO users (id,email,license_tier) VALUES (?1,?1,'free')",
                        [id],
                    )
                    .unwrap();
            }
            for _ in 0..expected {
                let sid = manager
                    .create_session_for_user("scope", None, None, owner)
                    .unwrap();
                manager
                    .db()
                    .conn()
                    .execute("UPDATE sessions SET project_id='system' WHERE id=?1", [sid])
                    .unwrap();
            }
        }
        for (viewer, expected) in [(None, 1), (Some("a"), 2), (Some("b"), 3)] {
            assert_eq!(
                store
                    .get(SYSTEM_PROJECT_ID, viewer)
                    .unwrap()
                    .unwrap()
                    .thread_count,
                expected
            );
            assert_eq!(
                store.list_for_owner(viewer).unwrap()[0].thread_count,
                expected
            );
        }
    }

    #[test]
    fn project_crud_respects_system_and_owner_isolation() {
        let temp = TempDir::new().expect("temp dir");
        let db = Database::new(&temp.path().join("projects.db")).expect("db");
        let store = ProjectStore::new(&db);

        let initial = store.list_for_owner(None).expect("list");
        assert!(initial
            .iter()
            .any(|p| p.id == SYSTEM_PROJECT_ID && p.is_system));

        let created = store
            .create(
                Some("alice"),
                CreateProjectInput {
                    name: "Mitsuro".to_string(),
                    root_path: Some("/work/Mitsuro".to_string()),
                    default_branch: Some("main".to_string()),
                    settings: Some(json!({"lint": true})),
                },
            )
            .expect("create");
        assert_eq!(created.name, "Mitsuro");
        assert_eq!(created.root_path.as_deref(), Some("/work/Mitsuro"));
        assert!(!created.is_system);

        // Idempotent get_or_create_for_path
        let fetched = store
            .get_or_create_for_path(Some("alice"), "/work/Mitsuro")
            .expect("get_or_create");
        assert_eq!(fetched.id, created.id);

        // Owner isolation
        assert!(store.get(&created.id, Some("bob")).expect("get").is_none());
        assert!(store.get(&created.id, None).expect("get").is_none());

        // Update
        let updated = store
            .update(
                &created.id,
                Some("alice"),
                UpdateProjectInput {
                    name: Some("Mitsuro Core".to_string()),
                    default_branch: Some(Some("redesign/hermes-amp".to_string())),
                    ..Default::default()
                },
            )
            .expect("update")
            .expect("present");
        assert_eq!(updated.name, "Mitsuro Core");
        assert_eq!(
            updated.default_branch.as_deref(),
            Some("redesign/hermes-amp")
        );

        // Cannot delete or edit built-in system project
        assert!(store.delete(SYSTEM_PROJECT_ID, Some("alice")).is_err());
        assert!(store
            .update(
                SYSTEM_PROJECT_ID,
                Some("alice"),
                UpdateProjectInput {
                    name: Some("Renamed".to_string()),
                    ..Default::default()
                }
            )
            .is_err());

        assert!(store.delete(&created.id, Some("alice")).expect("delete"));
        assert!(store
            .get(&created.id, Some("alice"))
            .expect("get")
            .is_none());
    }
}
