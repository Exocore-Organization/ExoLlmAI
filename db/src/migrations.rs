use exollmapi_core::Result;
use sqlx::SqlitePool;
use tracing::{info, warn};

pub struct Migration {
    pub version: i64,
    pub name: String,
    pub up_sql: String,
    pub down_sql: String,
}

pub struct MigrationManager {
    pool: SqlitePool,
    migrations: Vec<Migration>,
}

impl MigrationManager {
    pub fn new(pool: SqlitePool) -> Self {
        Self {
            pool,
            migrations: Self::builtin_migrations(),
        }
    }

    pub async fn run(&self) -> Result<()> {
        info!("Running database migrations");

        self.ensure_migrations_table().await?;

        let applied = self.get_applied_migrations().await?;
        let pending: Vec<_> = self
            .migrations
            .iter()
            .filter(|m| !applied.contains(&m.version))
            .collect();

        for migration in pending {
            info!(
                "Applying migration {}: {}",
                migration.version, migration.name
            );
            self.apply_migration(migration).await?;
        }

        info!("All migrations applied");
        Ok(())
    }

    pub async fn rollback(&self, target_version: i64) -> Result<()> {
        warn!("Rolling back to version {}", target_version);

        let applied = self.get_applied_migrations().await?;
        let to_rollback: Vec<_> = self
            .migrations
            .iter()
            .filter(|m| applied.contains(&m.version) && m.version > target_version)
            .rev()
            .collect();

        for migration in to_rollback {
            info!(
                "Rolling back migration {}: {}",
                migration.version, migration.name
            );
            self.revert_migration(migration).await?;
        }

        Ok(())
    }

    pub async fn status(&self) -> Result<Vec<MigrationStatus>> {
        let applied = self.get_applied_migrations().await?;
        Ok(self
            .migrations
            .iter()
            .map(|m| MigrationStatus {
                version: m.version,
                name: m.name.clone(),
                applied: applied.contains(&m.version),
            })
            .collect())
    }

    async fn ensure_migrations_table(&self) -> Result<()> {
        sqlx::query(
            r#"
            CREATE TABLE IF NOT EXISTS _migrations (
                version INTEGER PRIMARY KEY,
                name TEXT NOT NULL,
                applied_at TEXT NOT NULL DEFAULT (datetime('now'))
            )
            "#,
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn get_applied_migrations(&self) -> Result<Vec<i64>> {
        let rows = sqlx::query_scalar("SELECT version FROM _migrations ORDER BY version")
            .fetch_all(&self.pool)
            .await?;
        Ok(rows)
    }

    async fn apply_migration(&self, migration: &Migration) -> Result<()> {
        let mut tx = self.pool.begin().await?;

        // `raw_sql` executes the whole script (multi-statement, triggers with
        // BEGIN..END bodies) exactly like the original migration runner.
        sqlx::raw_sql(&migration.up_sql).execute(&mut *tx).await?;

        sqlx::query("INSERT INTO _migrations (version, name) VALUES (?, ?)")
            .bind(migration.version)
            .bind(&migration.name)
            .execute(&mut *tx)
            .await?;

        tx.commit().await?;
        Ok(())
    }

    async fn revert_migration(&self, migration: &Migration) -> Result<()> {
        let mut tx = self.pool.begin().await?;

        sqlx::raw_sql(&migration.down_sql).execute(&mut *tx).await?;

        sqlx::query("DELETE FROM _migrations WHERE version = ?")
            .bind(migration.version)
            .execute(&mut *tx)
            .await?;

        tx.commit().await?;
        Ok(())
    }

    fn builtin_migrations() -> Vec<Migration> {
        vec![
            Migration {
                version: 1,
                name: "initial_schema".into(),
                up_sql: include_str!("migrations/001_initial_schema.sql").into(),
                down_sql: include_str!("migrations/001_initial_schema_down.sql").into(),
            },
            Migration {
                version: 2,
                name: "add_catalog_table".into(),
                up_sql: include_str!("migrations/002_catalog.sql").into(),
                down_sql: include_str!("migrations/002_catalog_down.sql").into(),
            },
            Migration {
                version: 3,
                name: "add_keys_table".into(),
                up_sql: include_str!("migrations/003_keys.sql").into(),
                down_sql: include_str!("migrations/003_keys_down.sql").into(),
            },
            Migration {
                version: 4,
                name: "add_fallback_chains".into(),
                up_sql: include_str!("migrations/004_fallback_chains.sql").into(),
                down_sql: include_str!("migrations/004_fallback_chains_down.sql").into(),
            },
            Migration {
                version: 5,
                name: "add_analytics_tables".into(),
                up_sql: include_str!("migrations/005_analytics.sql").into(),
                down_sql: include_str!("migrations/005_analytics_down.sql").into(),
            },
            Migration {
                version: 6,
                name: "add_logs_table".into(),
                up_sql: include_str!("migrations/006_logs.sql").into(),
                down_sql: include_str!("migrations/006_logs_down.sql").into(),
            },
            Migration {
                version: 7,
                name: "add_custom_models".into(),
                up_sql: include_str!("migrations/007_custom_models.sql").into(),
                down_sql: include_str!("migrations/007_custom_models_down.sql").into(),
            },
            Migration {
                version: 8,
                name: "add_sessions_table".into(),
                up_sql: include_str!("migrations/008_sessions.sql").into(),
                down_sql: include_str!("migrations/008_sessions_down.sql").into(),
            },
            Migration {
                version: 9,
                name: "add_rate_limit_counters".into(),
                up_sql: include_str!("migrations/009_rate_limits.sql").into(),
                down_sql: include_str!("migrations/009_rate_limits_down.sql").into(),
            },
            Migration {
                version: 10,
                name: "add_budget_tables".into(),
                up_sql: include_str!("migrations/010_budget.sql").into(),
                down_sql: include_str!("migrations/010_budget_down.sql").into(),
            },
            Migration {
                version: 11,
                name: "original_schema".into(),
                up_sql: include_str!("migrations/011_original_schema.sql").into(),
                down_sql: include_str!("migrations/011_original_schema_down.sql").into(),
            },
        ]
    }
}

#[derive(Debug, Clone)]
pub struct MigrationStatus {
    pub version: i64,
    pub name: String,
    pub applied: bool,
}

pub async fn run_migrations(pool: &SqlitePool) -> Result<()> {
    let manager = MigrationManager::new(pool.clone());
    manager.run().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Database;

    #[tokio::test]
    async fn test_migrations() {
        let db = Database::new_in_memory().await.unwrap();
        run_migrations(db.pool()).await.unwrap();

        let manager = MigrationManager::new(db.pool().clone());
        let status = manager.status().await.unwrap();

        assert_eq!(status.len(), 11);
        assert!(status.iter().all(|s| s.applied));
    }

    #[tokio::test]
    async fn test_rollback() {
        let db = Database::new_in_memory().await.unwrap();
        run_migrations(db.pool()).await.unwrap();

        let manager = MigrationManager::new(db.pool().clone());
        manager.rollback(5).await.unwrap();

        let status = manager.status().await.unwrap();
        assert!(status.iter().take(5).all(|s| s.applied));
        assert!(status.iter().skip(5).all(|s| !s.applied));
    }
}
