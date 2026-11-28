//! Lightweight bounded SQLite connection pool.
//!
//! Avoids re-running migrations and WAL pragma negotiation on every HTTP
//! request while preserving SQLite WAL concurrency and foreign-key enforcement.

use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::Result;

use super::Database;

const DEFAULT_MAX_IDLE_CONNECTIONS: usize = 8;

#[derive(Clone)]
pub struct DatabasePool {
    inner: Arc<DatabasePoolInner>,
}

struct DatabasePoolInner {
    path: PathBuf,
    max_idle: usize,
    idle: Mutex<Vec<Database>>,
}

impl DatabasePool {
    /// Open and migrate the database once, then initialize a reusable pool.
    pub fn new(path: impl AsRef<Path>) -> Result<Self> {
        Self::with_max_idle(path, DEFAULT_MAX_IDLE_CONNECTIONS)
    }

    /// Open and migrate the database once, with an explicit idle pool capacity.
    pub fn with_max_idle(path: impl AsRef<Path>, max_idle: usize) -> Result<Self> {
        let path = path.as_ref().to_path_buf();
        let initial = Database::new(&path)?;
        let mut idle = Vec::with_capacity(max_idle.max(1));
        if max_idle > 0 {
            idle.push(initial);
        }
        Ok(Self {
            inner: Arc::new(DatabasePoolInner {
                path,
                max_idle,
                idle: Mutex::new(idle),
            }),
        })
    }

    /// Checkout a pooled database connection. Returns to the pool on drop.
    pub fn get(&self) -> Result<PooledDatabase> {
        let existing = self
            .inner
            .idle
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .pop();

        let db = match existing {
            Some(db) => db,
            None => Database::open_configured(&self.inner.path)?,
        };

        Ok(PooledDatabase {
            pool: Arc::clone(&self.inner),
            db: Some(db),
        })
    }

    /// Return an owned `Database` connection back to this pool if capacity allows.
    pub fn return_db(&self, db: Database) {
        if self.inner.max_idle == 0 {
            return;
        }
        let mut idle = self
            .inner
            .idle
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if idle.len() < self.inner.max_idle {
            idle.push(db);
        }
    }

    /// Execute an operation with a pooled `SessionManager` and return its
    /// underlying SQLite connection to the pool when done.
    pub fn with_session_manager<T>(
        &self,
        f: impl FnOnce(&crate::storage::SessionManager) -> Result<T>,
    ) -> Result<T> {
        let db = self.get()?.into_inner();
        let manager = crate::storage::SessionManager::new(db);
        let result = f(&manager);
        self.return_db(manager.into_db());
        result
    }

    pub fn path(&self) -> &Path {
        &self.inner.path
    }

    #[cfg(test)]
    pub(crate) fn idle_count(&self) -> usize {
        self.inner
            .idle
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len()
    }
}

/// RAII handle to a checked-out SQLite connection.
pub struct PooledDatabase {
    pool: Arc<DatabasePoolInner>,
    db: Option<Database>,
}

impl PooledDatabase {
    /// Consume this guard and return the owned `Database` without returning it
    /// to the pool (for legacy APIs that take `Database` by value).
    pub fn into_inner(mut self) -> Database {
        self.db
            .take()
            .expect("PooledDatabase always holds a Database until drop")
    }
}

impl Deref for PooledDatabase {
    type Target = Database;

    fn deref(&self) -> &Self::Target {
        self.db
            .as_ref()
            .expect("PooledDatabase always holds a Database until drop")
    }
}

impl Drop for PooledDatabase {
    fn drop(&mut self) {
        let Some(db) = self.db.take() else {
            return;
        };
        if self.pool.max_idle == 0 {
            return;
        }
        let mut idle = self
            .pool
            .idle
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if idle.len() < self.pool.max_idle {
            idle.push(db);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn pool_reuses_and_bounds_idle_connections() {
        let temp = TempDir::new().expect("temp dir");
        let db_path = temp.path().join("pooled.db");
        let pool = DatabasePool::with_max_idle(&db_path, 2).expect("pool init");
        assert_eq!(pool.idle_count(), 1);

        let c1 = pool.get().expect("conn 1");
        assert_eq!(pool.idle_count(), 0);
        let c2 = pool.get().expect("conn 2");
        let c3 = pool.get().expect("conn 3");

        let fk: i32 = c2
            .conn()
            .query_row("PRAGMA foreign_keys", [], |row| row.get(0))
            .expect("fk pragma");
        assert_eq!(fk, 1);

        drop(c1);
        drop(c2);
        drop(c3);
        assert_eq!(pool.idle_count(), 2);
    }
}
