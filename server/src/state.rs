use exollmapi_core::{Config, Error};
use exollmapi_db::Database;
use exollmapi_providers::ProviderRegistry;
use exollmapi_router::Router;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<Config>,
    pub db: Arc<Database>,
    pub router: Arc<Router>,
    pub providers: Arc<ProviderRegistry>,
    pub budget_reservations: Arc<Mutex<HashMap<i64, (u32, u64)>>>,
    /// Volatile snapshot for undoing a clear-all action. It is intentionally
    /// not persisted and is discarded when the server process exits.
    pub undo_key_clear: Arc<tokio::sync::Mutex<Option<Vec<exollmapi_db::schema::ApiKeyRow>>>>,
    pub started_at: std::time::Instant,
}

impl AppState {
    pub async fn new() -> Result<Self, Error> {
        let config = Config::load().unwrap_or_default();
        Self::new_with_config(config).await
    }

    pub async fn new_with_config(config: Config) -> Result<Self, Error> {
        let db = Database::new(&config.database).await?;
        exollmapi_db::run_migrations(db.pool()).await?;

        let scorer = Arc::new(exollmapi_router::ModelScorer::new(
            exollmapi_router::ScoringConfig::default(),
        ));
        let router = Arc::new(exollmapi_router::Router::new(scorer));
        let providers = Arc::new(ProviderRegistry::new());

        Ok(Self {
            config: Arc::new(config),
            db: Arc::new(db),
            router,
            providers,
            budget_reservations: Arc::new(Mutex::new(HashMap::new())),
            undo_key_clear: Arc::new(tokio::sync::Mutex::new(None)),
            started_at: std::time::Instant::now(),
        })
    }

    pub fn uptime_secs(&self) -> u64 {
        self.started_at.elapsed().as_secs()
    }
}
