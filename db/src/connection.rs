use exollmapi_core::{Result, config::DatabaseConfig, crypto::MasterKey};
use sqlx::{SqlitePool, sqlite::SqlitePoolOptions};
use std::path::PathBuf;
use std::sync::Arc;
use tracing::{info, warn};

pub type DbPool = SqlitePool;

#[derive(Clone)]
pub struct Database {
    pool: SqlitePool,
    master_key: Arc<MasterKey>,
}

impl std::fmt::Debug for Database {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Database")
            .field("pool", &self.pool)
            .finish()
    }
}

impl Database {
    pub async fn new(config: &DatabaseConfig) -> Result<Self> {
        let path = &config.path;

        migrate_legacy_database(path).await?;

        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }

        let database_url = format!("sqlite://{}?mode=rwc", path.display());
        let key_path = PathBuf::from(format!("{}.key", path.display()));
        let master_key = Arc::new(MasterKey::load_or_create(&key_path)?);

        let pool = SqlitePoolOptions::new()
            .max_connections(config.max_connections)
            .acquire_timeout(std::time::Duration::from_millis(
                config.busy_timeout_ms as u64,
            ))
            .connect(&database_url)
            .await?;

        let db = Self { pool, master_key };
        db.configure_pragmas(&config).await?;
        db.enable_wal_mode(config.wal_mode).await?;

        info!("Database connected: {}", path.display());
        Ok(db)
    }

    pub async fn new_in_memory() -> Result<Self> {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await?;

        let master_key = Arc::new(MasterKey::from_env()?);
        let db = Self { pool, master_key };
        db.configure_pragmas(&DatabaseConfig::default()).await?;
        Ok(db)
    }

    async fn configure_pragmas(&self, config: &DatabaseConfig) -> Result<()> {
        let mut conn = self.pool.acquire().await?;

        sqlx::query("PRAGMA foreign_keys = ON")
            .execute(&mut *conn)
            .await?;

        sqlx::query(&format!(
            "PRAGMA busy_timeout = {}",
            config.busy_timeout_ms as i64
        ))
        .execute(&mut *conn)
        .await?;

        sqlx::query("PRAGMA journal_mode = WAL")
            .execute(&mut *conn)
            .await?;

        sqlx::query("PRAGMA synchronous = NORMAL")
            .execute(&mut *conn)
            .await?;

        sqlx::query("PRAGMA cache_size = -32768")
            .execute(&mut *conn)
            .await?;

        sqlx::query("PRAGMA temp_store = MEMORY")
            .execute(&mut *conn)
            .await?;

        Ok(())
    }

    async fn enable_wal_mode(&self, enable: bool) -> Result<()> {
        if !enable {
            return Ok(());
        }

        let mut conn = self.pool.acquire().await?;
        sqlx::query("PRAGMA journal_mode = WAL")
            .execute(&mut *conn)
            .await?;
        Ok(())
    }

    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    pub fn master_key(&self) -> &MasterKey {
        &self.master_key
    }

    pub async fn close(&self) {
        self.pool.close().await;
        info!("Database connection closed");
    }

    pub async fn health_check(&self) -> Result<()> {
        sqlx::query("SELECT 1").execute(&self.pool).await?;
        Ok(())
    }

    pub async fn vacuum(&self) -> Result<()> {
        warn!("Running VACUUM - this may take a while");
        sqlx::query("VACUUM").execute(&self.pool).await?;
        info!("VACUUM completed");
        Ok(())
    }

    pub async fn backup(&self, dest_path: &PathBuf) -> Result<()> {
        let mut conn = self.pool.acquire().await?;
        let backup_sql = format!("VACUUM INTO '{}'", dest_path.display());
        sqlx::query(&backup_sql).execute(&mut *conn).await?;
        info!("Database backed up to: {}", dest_path.display());
        Ok(())
    }
}

async fn migrate_legacy_database(target: &std::path::Path) -> Result<()> {
    let default_path = DatabaseConfig::default().path;
    if target != default_path || target.exists() {
        return Ok(());
    }

    let legacy = PathBuf::from("data/exollmapi.sqlite");
    if !legacy.is_file() {
        return Ok(());
    }

    if let Some(parent) = target.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    // SQLite's online backup incorporates committed WAL entries safely even if
    // the old database is still open in another process.
    let legacy_url = format!("sqlite://{}?mode=ro", legacy.display());
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect(&legacy_url)
        .await?;
    let target_sql = target.to_string_lossy().replace('\'', "''");
    sqlx::query(&format!("VACUUM INTO '{target_sql}'"))
        .execute(&pool)
        .await?;
    pool.close().await;
    let old_key = PathBuf::from(format!("{}.key", legacy.display()));
    if old_key.is_file() {
        tokio::fs::copy(old_key, format!("{}.key", target.display())).await?;
    }
    info!(from = %legacy.display(), to = %target.display(), "Migrated legacy database to user data directory");
    Ok(())
}

impl Drop for Database {
    fn drop(&mut self) {
        // Pool is closed automatically when dropped
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use exollmapi_core::config::DatabaseConfig;

    #[tokio::test]
    async fn test_in_memory_db() {
        let db = Database::new_in_memory().await.unwrap();
        db.health_check().await.unwrap();
    }

    #[tokio::test]
    async fn test_file_db() {
        let temp_dir = tempfile::tempdir().unwrap();
        let db_path = temp_dir.path().join("test.db");

        let config = DatabaseConfig {
            path: db_path.clone(),
            ..Default::default()
        };

        let db = Database::new(&config).await.unwrap();
        db.health_check().await.unwrap();
        assert!(db_path.exists());
    }
}
#[cfg(test)]
mod file_tests {
    use super::*;
    use exollmapi_core::config::DatabaseConfig;

    #[tokio::test]
    async fn test_file_migrations_with_pool() {
        let temp_dir = tempfile::tempdir().unwrap();
        let config = DatabaseConfig {
            path: temp_dir.path().join("data/exollmapi.sqlite"),
            max_connections: 10,
            busy_timeout_ms: 5000,
            wal_mode: true,
            foreign_keys: true,
        };
        let db = Database::new(&config).await.unwrap();
        crate::run_migrations(db.pool()).await.unwrap();
        // Run twice to check idempotency
        crate::run_migrations(db.pool()).await.unwrap();
    }
}
