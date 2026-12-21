pub mod connection;
pub mod migrations;
pub mod repository;
pub mod schema;

pub use connection::{Database, DbPool};
pub use migrations::{Migration, MigrationManager, run_migrations};
pub use schema::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_database_creation() {
        let db = Database::new_in_memory().await.unwrap();
        db.health_check().await.unwrap();
    }
}
