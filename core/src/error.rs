use thiserror::Error;

#[derive(Error, Debug)]
pub enum Error {
    #[error("Configuration error: {0}")]
    Config(#[from] config::ConfigError),

    #[error("Serialization error: {0}")]
    Serde(#[from] serde_json::Error),

    #[error("HTTP error: {0}")]
    Http(#[from] reqwest::Error),

    #[error("Database error: {0}")]
    Database(#[from] sqlx::Error),

    #[error("Crypto error: {0}")]
    Crypto(String),

    #[error("Provider error: {provider} - {message}")]
    Provider { provider: String, message: String },

    #[error("Routing error: {0}")]
    Routing(String),

    #[error("Rate limit exceeded: {0}")]
    RateLimit(String),

    #[error("Quota exceeded: {0}")]
    Quota(String),

    #[error("Model unavailable: {0}")]
    ModelUnavailable(String),

    #[error("Invalid request: {0}")]
    InvalidRequest(String),

    #[error("Authentication failed: {0}")]
    Auth(String),

    #[error("Not found: {0}")]
    NotFound(String),

    #[error("Internal error: {0}")]
    Internal(String),

    #[error("No vision model: {0}")]
    NoVisionModel(String),

    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),

    #[error("UTF-8 error: {0}")]
    Utf8(#[from] std::str::Utf8Error),

    #[error("Base64 error: {0}")]
    Base64(#[from] base64::DecodeError),

    #[error("Hex error: {0}")]
    Hex(#[from] hex::FromHexError),

    #[error("Time error: {0}")]
    Time(#[from] time::Error),

    #[error("UUID error: {0}")]
    Uuid(#[from] uuid::Error),

    #[error("Bcrypt error: {0}")]
    Bcrypt(#[from] bcrypt::BcryptError),

    #[error("Argon2 error: {0}")]
    Argon2(#[from] argon2::Error),

    #[error("Keyring error: {0}")]
    Keyring(#[from] keyring::Error),

    #[error("Migration error: {0}")]
    Migration(String),

    #[error("Validation error: {0}")]
    Validation(String),

    #[error("Timeout: {0}")]
    Timeout(String),

    #[error("Circuit breaker open: {0}")]
    CircuitBreaker(String),
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn provider(provider: impl Into<String>, message: impl Into<String>) -> Self {
        Self::Provider {
            provider: provider.into(),
            message: message.into(),
        }
    }

    pub fn routing(msg: impl Into<String>) -> Self {
        Self::Routing(msg.into())
    }

    pub fn internal(msg: impl Into<String>) -> Self {
        Self::Internal(msg.into())
    }

    pub fn validation(msg: impl Into<String>) -> Self {
        Self::Validation(msg.into())
    }

    pub fn not_found(msg: impl Into<String>) -> Self {
        Self::NotFound(msg.into())
    }

    pub fn is_retryable(&self) -> bool {
        matches!(
            self,
            Self::Http(_)
                | Self::Provider { .. }
                | Self::RateLimit(_)
                | Self::Timeout(_)
                | Self::CircuitBreaker(_)
                | Self::Database(_)
        )
    }

    pub fn status_code(&self) -> u16 {
        match self {
            Self::InvalidRequest(_) | Self::Validation(_) => 400,
            Self::Auth(_) => 401,
            Self::RateLimit(_) => 429,
            Self::Quota(_) => 402,
            Self::NotFound(_) => 404,
            Self::NoVisionModel(_) => 422,
            Self::ModelUnavailable(_) => 503,
            Self::CircuitBreaker(_) => 503,
            Self::Provider { .. } => 502,
            _ => 500,
        }
    }
}
