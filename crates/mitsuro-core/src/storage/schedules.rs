//! Durable scheduled background thread store.
//!
//! Replaces the standalone Hive daemon + controller/worker machinery with a
//! direct SQLite table owned by `mitsuro-server`'s in-process scheduler.

use anyhow::{anyhow, Context, Result};
use chrono::{DateTime, Utc};
use rusqlite::{params, OptionalExtension, Row, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::scheduler::{canonical_timestamp, parse_timezone, DstPolicy, RecurrenceV1};
use crate::storage::Database;
use crate::SessionManager;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct ScheduledOccurrence {
    pub session_id: String,
    pub schedule: Schedule,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleStatus {
    Enabled,
    Paused,
    Completed,
    Cancelled,
}

impl ScheduleStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Enabled => "enabled",
            Self::Paused => "paused",
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "enabled" => Some(Self::Enabled),
            "paused" => Some(Self::Paused),
            "completed" => Some(Self::Completed),
            "cancelled" => Some(Self::Cancelled),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Schedule {
    pub id: String,
    pub owner_user_id: Option<String>,
    pub title: String,
    pub prompt: String,
    pub project_dir: Option<String>,
    pub recurrence: RecurrenceV1,
    pub timezone: String,
    #[serde(default)]
    pub dst_policy: DstPolicy,
    pub status: ScheduleStatus,
    pub model: Option<String>,
    pub next_fire_at: Option<String>,
    pub last_fired_at: Option<String>,
    pub last_session_id: Option<String>,
    pub last_error: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateScheduleInput {
    pub title: String,
    pub prompt: String,
    #[serde(default)]
    pub project_dir: Option<String>,
    pub recurrence: RecurrenceV1,
    #[serde(default = "default_timezone")]
    pub timezone: String,
    #[serde(default)]
    pub dst_policy: DstPolicy,
    #[serde(default)]
    pub model: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct UpdateScheduleInput {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub prompt: Option<String>,
    #[serde(default)]
    pub project_dir: Option<Option<String>>,
    #[serde(default)]
    pub recurrence: Option<RecurrenceV1>,
    #[serde(default)]
    pub timezone: Option<String>,
    #[serde(default)]
    pub dst_policy: Option<DstPolicy>,
    #[serde(default)]
    pub model: Option<Option<String>>,
}

fn default_timezone() -> String {
    "UTC".to_string()
}

const COLUMNS: &str = "id, owner_user_id, title, prompt, project_dir, recurrence_json, timezone, dst_policy_json, status, model, next_fire_at, last_fired_at, last_session_id, last_error, created_at, updated_at";

pub struct ScheduleStore {
    manager: SessionManager,
}

impl ScheduleStore {
    pub fn new(db: Database) -> Self {
        Self {
            manager: SessionManager::new(db),
        }
    }

    pub fn create(
        &self,
        owner_user_id: Option<&str>,
        input: CreateScheduleInput,
        allowed_root: &Path,
        base: &Path,
    ) -> Result<Schedule> {
        let root = allowed_root.canonicalize()?;
        let base = base.canonicalize()?;
        let working = checked_directory(
            &root,
            input.project_dir.as_deref().map(Path::new).unwrap_or(&base),
        )?;
        let title = input.title.trim();
        let prompt = input.prompt.trim();
        if title.is_empty() {
            return Err(anyhow!("schedule title must not be empty"));
        }
        if prompt.is_empty() {
            return Err(anyhow!("schedule prompt must not be empty"));
        }
        let tz = parse_timezone(&input.timezone)?;
        input.recurrence.validate()?;

        let now = Utc::now();
        let next_fire_at = input
            .recurrence
            .next_after(tz, now, input.dst_policy)?
            .map(canonical_timestamp);
        let status = if next_fire_at.is_some() {
            ScheduleStatus::Enabled
        } else {
            ScheduleStatus::Completed
        };
        let now_str = canonical_timestamp(now);
        let schedule = Schedule {
            id: Uuid::new_v4().to_string(),
            owner_user_id: owner_user_id.map(ToOwned::to_owned),
            title: title.to_string(),
            prompt: prompt.to_string(),
            project_dir: input
                .project_dir
                .map(|_| working.to_string_lossy().into_owned()),
            recurrence: input.recurrence,
            timezone: input.timezone,
            dst_policy: input.dst_policy,
            status,
            model: input.model.filter(|m| !m.trim().is_empty()),
            next_fire_at,
            last_fired_at: None,
            last_session_id: None,
            last_error: None,
            created_at: now_str.clone(),
            updated_at: now_str,
        };

        let recurrence_json = serde_json::to_string(&schedule.recurrence)?;
        let dst_policy_json = serde_json::to_string(&schedule.dst_policy)?;
        let tx = self.transaction()?;
        tx.execute(
            "INSERT INTO schedules (
                id, owner_user_id, title, prompt, project_dir, recurrence_json,
                timezone, dst_policy_json, status, model, next_fire_at,
                last_fired_at, last_session_id, last_error, created_at, updated_at
             ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16
             )",
            params![
                schedule.id,
                schedule.owner_user_id,
                schedule.title,
                schedule.prompt,
                schedule.project_dir,
                recurrence_json,
                schedule.timezone,
                dst_policy_json,
                schedule.status.as_str(),
                schedule.model,
                schedule.next_fire_at,
                schedule.last_fired_at,
                schedule.last_session_id,
                schedule.last_error,
                schedule.created_at,
                schedule.updated_at,
            ],
        )?;
        tx.execute(
            "INSERT INTO schedule_scopes(schedule_id, root, base) VALUES (?1, ?2, ?3)",
            params![
                schedule.id,
                root.to_str().context("non-UTF8 schedule root")?,
                base.to_str().context("non-UTF8 schedule base")?
            ],
        )?;
        tx.commit()?;
        Ok(schedule)
    }

    fn transaction(&self) -> Result<Transaction<'_>> {
        Ok(Transaction::new_unchecked(
            self.manager.db().conn(),
            TransactionBehavior::Immediate,
        )?)
    }

    pub fn working_dir(&self, schedule: &Schedule) -> Result<PathBuf> {
        let (root, base): (String, String) = self
            .manager
            .db()
            .conn()
            .query_row(
                "SELECT root, base FROM schedule_scopes WHERE schedule_id=?1",
                [&schedule.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .context("Schedule has no trusted workspace scope; recreate it")?;
        checked_directory(
            Path::new(&root),
            Path::new(schedule.project_dir.as_deref().unwrap_or(&base)),
        )
    }

    pub fn get(&self, id: &str, owner_user_id: Option<&str>) -> Result<Option<Schedule>> {
        let sql = format!("SELECT {COLUMNS} FROM schedules WHERE id = ?1 AND owner_user_id IS ?2");
        self.manager
            .db()
            .conn()
            .query_row(&sql, params![id, owner_user_id], map_schedule)
            .optional()
            .context("reading schedule")
    }

    pub fn list(&self, owner_user_id: Option<&str>, limit: usize) -> Result<Vec<Schedule>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let sql = format!(
            "SELECT {COLUMNS}
             FROM schedules
             WHERE owner_user_id IS ?1
             ORDER BY
                CASE status WHEN 'enabled' THEN 0 WHEN 'paused' THEN 1 ELSE 2 END ASC,
                COALESCE(next_fire_at, '9999-12-31T23:59:59.999999Z') ASC,
                updated_at DESC
             LIMIT ?2"
        );
        let mut stmt = self.manager.db().conn().prepare(&sql)?;
        let rows = stmt.query_map(params![owner_user_id, limit as i64], map_schedule)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .context("listing schedules")
    }

    pub fn update(
        &self,
        id: &str,
        owner_user_id: Option<&str>,
        input: UpdateScheduleInput,
    ) -> Result<Option<Schedule>> {
        let Some(mut schedule) = self.get(id, owner_user_id)? else {
            return Ok(None);
        };
        if let Some(title) = input.title {
            let trimmed = title.trim();
            if trimmed.is_empty() {
                return Err(anyhow!("schedule title must not be empty"));
            }
            schedule.title = trimmed.to_string();
        }
        if let Some(prompt) = input.prompt {
            let trimmed = prompt.trim();
            if trimmed.is_empty() {
                return Err(anyhow!("schedule prompt must not be empty"));
            }
            schedule.prompt = trimmed.to_string();
        }
        if let Some(project_dir) = input.project_dir {
            schedule.project_dir = project_dir.filter(|dir| !dir.trim().is_empty());
            let validated = self.working_dir(&schedule)?;
            if schedule.project_dir.is_some() {
                schedule.project_dir = Some(
                    validated
                        .to_str()
                        .context("non-UTF8 project directory")?
                        .to_owned(),
                );
            }
        }
        let mut recompute_next = false;
        if let Some(recurrence) = input.recurrence {
            recurrence.validate()?;
            schedule.recurrence = recurrence;
            recompute_next = true;
        }
        if let Some(timezone) = input.timezone {
            parse_timezone(&timezone)?;
            schedule.timezone = timezone;
            recompute_next = true;
        }
        if let Some(dst_policy) = input.dst_policy {
            schedule.dst_policy = dst_policy;
            recompute_next = true;
        }
        if let Some(model) = input.model {
            schedule.model = model.filter(|m| !m.trim().is_empty());
        }

        let now = Utc::now();
        if recompute_next && schedule.status == ScheduleStatus::Enabled {
            let tz = parse_timezone(&schedule.timezone)?;
            schedule.next_fire_at = schedule
                .recurrence
                .next_after(tz, now, schedule.dst_policy)?
                .map(canonical_timestamp);
            if schedule.next_fire_at.is_none() {
                schedule.status = ScheduleStatus::Completed;
            }
        }
        schedule.updated_at = canonical_timestamp(now);

        let recurrence_json = serde_json::to_string(&schedule.recurrence)?;
        let dst_policy_json = serde_json::to_string(&schedule.dst_policy)?;
        self.manager.db().conn().execute(
            "UPDATE schedules
             SET title = ?1, prompt = ?2, project_dir = ?3, recurrence_json = ?4,
                 timezone = ?5, dst_policy_json = ?6, status = ?7, model = ?8,
                 next_fire_at = ?9, updated_at = ?10
             WHERE id = ?11 AND owner_user_id IS ?12",
            params![
                schedule.title,
                schedule.prompt,
                schedule.project_dir,
                recurrence_json,
                schedule.timezone,
                dst_policy_json,
                schedule.status.as_str(),
                schedule.model,
                schedule.next_fire_at,
                schedule.updated_at,
                schedule.id,
                owner_user_id,
            ],
        )?;
        Ok(Some(schedule))
    }

    pub fn set_status(
        &self,
        id: &str,
        owner_user_id: Option<&str>,
        status: ScheduleStatus,
    ) -> Result<Option<Schedule>> {
        let Some(mut schedule) = self.get(id, owner_user_id)? else {
            return Ok(None);
        };
        let now = Utc::now();
        schedule.status = status;
        schedule.next_fire_at = match status {
            ScheduleStatus::Enabled => {
                let tz = parse_timezone(&schedule.timezone)?;
                let next = schedule
                    .recurrence
                    .next_after(tz, now, schedule.dst_policy)?
                    .map(canonical_timestamp);
                if next.is_none() {
                    schedule.status = ScheduleStatus::Completed;
                }
                next
            }
            ScheduleStatus::Paused | ScheduleStatus::Completed | ScheduleStatus::Cancelled => None,
        };
        schedule.updated_at = canonical_timestamp(now);

        self.manager.db().conn().execute(
            "UPDATE schedules
             SET status = ?1, next_fire_at = ?2, updated_at = ?3
             WHERE id = ?4 AND owner_user_id IS ?5",
            params![
                schedule.status.as_str(),
                schedule.next_fire_at,
                schedule.updated_at,
                id,
                owner_user_id,
            ],
        )?;
        Ok(Some(schedule))
    }

    pub fn delete(&self, id: &str, owner_user_id: Option<&str>) -> Result<bool> {
        let affected = self.manager.db().conn().execute(
            "DELETE FROM schedules WHERE id = ?1 AND owner_user_id IS ?2",
            params![id, owner_user_id],
        )?;
        Ok(affected > 0)
    }

    /// Atomically claim enabled schedules due at or before `now` and advance
    /// their `next_fire_at` cursor so concurrent ticks cannot double-fire.
    pub fn claim_due(&self, now: DateTime<Utc>, limit: usize) -> Result<Vec<Schedule>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let now_str = canonical_timestamp(now);
        let tx =
            Transaction::new_unchecked(self.manager.db().conn(), TransactionBehavior::Immediate)
                .context("beginning schedule claim transaction")?;
        let due = {
            let sql = format!(
                "SELECT {COLUMNS}
                 FROM schedules
                 WHERE status = 'enabled'
                   AND next_fire_at IS NOT NULL
                   AND next_fire_at <= ?1
                 ORDER BY next_fire_at ASC, id ASC
                 LIMIT ?2"
            );
            let mut stmt = tx.prepare(&sql)?;
            let rows = stmt.query_map(params![now_str, limit as i64], map_schedule)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };

        let mut claimed = Vec::with_capacity(due.len());
        for mut schedule in due {
            let next_fire_at = match parse_timezone(&schedule.timezone) {
                Ok(tz) => schedule
                    .recurrence
                    .next_after(tz, now, schedule.dst_policy)
                    .ok()
                    .flatten()
                    .map(canonical_timestamp),
                Err(_) => None,
            };
            let next_status = if next_fire_at.is_some() {
                ScheduleStatus::Enabled
            } else {
                ScheduleStatus::Completed
            };
            tx.execute(
                "UPDATE schedules
                 SET status = ?1, next_fire_at = ?2, last_fired_at = ?3, updated_at = ?3
                 WHERE id = ?4",
                params![next_status.as_str(), next_fire_at, now_str, schedule.id],
            )?;
            schedule.status = next_status;
            schedule.next_fire_at = next_fire_at;
            schedule.last_fired_at = Some(now_str.clone());
            schedule.updated_at = now_str.clone();
            claimed.push(schedule);
        }
        tx.commit()?;
        Ok(claimed)
    }

    pub fn record_run_outcome(
        &self,
        id: &str,
        session_id: Option<&str>,
        error: Option<&str>,
    ) -> Result<()> {
        let now_str = canonical_timestamp(Utc::now());
        self.manager.db().conn().execute(
            "UPDATE schedules
             SET last_session_id = COALESCE(?1, last_session_id),
                 last_error = ?2,
                 updated_at = ?3
             WHERE id = ?4",
            params![session_id, error, now_str, id],
        )?;
        Ok(())
    }
}

fn checked_directory(root: &Path, target: &Path) -> Result<PathBuf> {
    anyhow::ensure!(
        root.is_absolute() && target.is_absolute(),
        "schedule workspace must be absolute"
    );
    anyhow::ensure!(
        root.canonicalize()? == root,
        "schedule workspace root changed"
    );
    let canonical = target.canonicalize()?;
    anyhow::ensure!(
        canonical.is_dir() && canonical.starts_with(root),
        "schedule workspace outside trusted root or not a directory"
    );
    Ok(canonical)
}

fn map_schedule(row: &Row<'_>) -> rusqlite::Result<Schedule> {
    let recurrence_json: String = row.get(5)?;
    let recurrence: RecurrenceV1 = serde_json::from_str(&recurrence_json).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(5, rusqlite::types::Type::Text, Box::new(err))
    })?;
    let dst_policy_json: String = row.get(7)?;
    let dst_policy: DstPolicy = serde_json::from_str(&dst_policy_json).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(7, rusqlite::types::Type::Text, Box::new(err))
    })?;
    let status_str: String = row.get(8)?;
    let status = ScheduleStatus::parse(&status_str).ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(
            8,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("unknown schedule status: {status_str}"),
            )),
        )
    })?;

    Ok(Schedule {
        id: row.get(0)?,
        owner_user_id: row.get(1)?,
        title: row.get(2)?,
        prompt: row.get(3)?,
        project_dir: row.get(4)?,
        recurrence,
        timezone: row.get(6)?,
        dst_policy,
        status,
        model: row.get(9)?,
        next_fire_at: row.get(10)?,
        last_fired_at: row.get(11)?,
        last_session_id: row.get(12)?,
        last_error: row.get(13)?,
        created_at: row.get(14)?,
        updated_at: row.get(15)?,
    })
}

#[cfg(test)]
mod tests {
    use chrono::{Duration, NaiveDate, NaiveTime, Utc};
    use tempfile::TempDir;

    use super::*;

    fn test_store() -> (ScheduleStore, TempDir) {
        let dir = TempDir::new().expect("temp dir");
        let db = Database::new(&dir.path().join("schedules.db")).expect("db init");
        (ScheduleStore::new(db), dir)
    }

    #[test]
    fn create_list_update_pause_resume_and_delete_schedule() {
        let (store, dir) = test_store();
        let demo_dir = dir.path().join("demo");
        std::fs::create_dir_all(&demo_dir).expect("demo dir");
        let created = store
            .create(
                Some("alice"),
                CreateScheduleInput {
                    title: "Morning check".to_string(),
                    prompt: "Review git status and failing tests".to_string(),
                    project_dir: Some(demo_dir.to_string_lossy().into_owned()),
                    recurrence: RecurrenceV1::Daily {
                        start_date: NaiveDate::from_ymd_opt(2026, 1, 1).unwrap(),
                        time: NaiveTime::from_hms_opt(9, 0, 0).unwrap(),
                    },
                    timezone: "UTC".to_string(),
                    dst_policy: DstPolicy::default(),
                    model: None,
                },
                dir.path(),
                dir.path(),
            )
            .expect("create should succeed");

        assert_eq!(created.status, ScheduleStatus::Enabled);
        assert!(created.next_fire_at.is_some());
        assert_eq!(store.list(Some("alice"), 10).unwrap().len(), 1);
        assert_eq!(store.list(Some("bob"), 10).unwrap().len(), 0);

        let paused = store
            .set_status(&created.id, Some("alice"), ScheduleStatus::Paused)
            .unwrap()
            .expect("pause should return schedule");
        assert_eq!(paused.status, ScheduleStatus::Paused);
        assert!(paused.next_fire_at.is_none());

        let resumed = store
            .set_status(&created.id, Some("alice"), ScheduleStatus::Enabled)
            .unwrap()
            .expect("resume should return schedule");
        assert_eq!(resumed.status, ScheduleStatus::Enabled);
        assert!(resumed.next_fire_at.is_some());

        let updated = store
            .update(
                &created.id,
                Some("alice"),
                UpdateScheduleInput {
                    title: Some("Updated morning check".to_string()),
                    ..Default::default()
                },
            )
            .unwrap()
            .expect("update should return schedule");
        assert_eq!(updated.title, "Updated morning check");

        assert!(store.delete(&created.id, Some("alice")).unwrap());
        assert!(store.get(&created.id, Some("alice")).unwrap().is_none());
    }

    #[test]
    fn claim_due_fires_once_and_completes_one_shot_schedule() {
        let (store, dir) = test_store();
        let fire_at = Utc::now() + Duration::seconds(30);
        let created = store
            .create(
                None,
                CreateScheduleInput {
                    title: "One-shot deploy check".to_string(),
                    prompt: "Verify rollout health".to_string(),
                    project_dir: None,
                    recurrence: RecurrenceV1::Once { at: fire_at },
                    timezone: "UTC".to_string(),
                    dst_policy: DstPolicy::default(),
                    model: None,
                },
                dir.path(),
                dir.path(),
            )
            .expect("create one-shot");

        assert!(store.claim_due(Utc::now(), 10).unwrap().is_empty());

        let claimed = store.claim_due(fire_at + Duration::seconds(1), 10).unwrap();
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].id, created.id);
        assert_eq!(claimed[0].status, ScheduleStatus::Completed);
        assert!(claimed[0].next_fire_at.is_none());

        // Second claim at the same or later time must not double-fire.
        assert!(store
            .claim_due(fire_at + Duration::seconds(5), 10)
            .unwrap()
            .is_empty());
    }
}
