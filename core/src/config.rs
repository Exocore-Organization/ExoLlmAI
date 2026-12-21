use crate::Error;
use config::{Config as ConfigBuilder, Environment, File, FileFormat};
use dirs;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub server: ServerConfig,
    pub database: DatabaseConfig,
    pub encryption: EncryptionConfig,
    pub providers: HashMap<String, ProviderConfigEntry>,
    pub catalog: CatalogConfig,
    pub logging: LoggingConfig,
    pub rate_limit: RateLimitConfig,
    pub premium: PremiumConfig,
    pub features: FeatureFlags,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerConfig {
    pub host: String,
    pub port: u16,
    pub workers: Option<usize>,
    pub request_timeout_secs: u64,
    pub body_limit_mb: usize,
    pub cors_origins: Vec<String>,
    pub trusted_proxies: Vec<String>,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            host: "127.0.0.1".into(),
            port: 20087,
            workers: None,
            request_timeout_secs: 300,
            body_limit_mb: 50,
            cors_origins: vec!["*".into()],
            trusted_proxies: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DatabaseConfig {
    pub path: PathBuf,
    pub max_connections: u32,
    pub busy_timeout_ms: u32,
    pub wal_mode: bool,
    pub foreign_keys: bool,
}

impl Default for DatabaseConfig {
    fn default() -> Self {
        Self {
            path: app_data_dir().join("exollmai.sqlite"),
            max_connections: 10,
            busy_timeout_ms: 5000,
            wal_mode: true,
            foreign_keys: true,
        }
    }
}

/// User-owned directory for the database and its encryption key.
pub fn app_data_dir() -> PathBuf {
    #[cfg(target_os = "android")]
    {
        std::env::var_os("EXTERNAL_STORAGE")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/storage/emulated/0"))
            .join("exocore")
            .join("exollmai")
    }

    #[cfg(not(target_os = "android"))]
    {
        dirs::home_dir()
            .map(|home| home.join("exocore").join("exollmai"))
            .unwrap_or_else(|| {
                dirs::data_dir()
                    .unwrap_or_else(|| PathBuf::from("."))
                    .join("exocore")
                    .join("exollmai")
            })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct EncryptionConfig {
    pub master_key: Option<String>,
    pub key_derivation_iterations: u32,
    pub algorithm: String,
}

impl Default for EncryptionConfig {
    fn default() -> Self {
        Self {
            master_key: None,
            key_derivation_iterations: 100_000,
            algorithm: "AES-256-GCM".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ProviderConfigEntry {
    pub api_key: Option<String>,
    pub endpoint: Option<String>,
    pub organization: Option<String>,
    pub rate_limit: Option<RateLimitConfig>,
    pub models: Option<Vec<String>>,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct CatalogConfig {
    pub sync_interval_hours: u32,
    pub github_repo: Option<String>,
    pub signing_key: Option<String>,
    pub public_keys: Vec<String>,
    pub fallback_embedded: bool,
}

impl Default for CatalogConfig {
    fn default() -> Self {
        Self {
            sync_interval_hours: 6,
            github_repo: Some("Exocore-Organization/ExoLlmAI".into()),
            signing_key: None,
            public_keys: Vec::new(),
            fallback_embedded: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LoggingConfig {
    pub level: String,
    pub format: LogFormat,
    pub output: LogOutput,
    pub file_path: Option<PathBuf>,
    pub max_file_size_mb: u64,
    pub max_files: u32,
}

impl Default for LoggingConfig {
    fn default() -> Self {
        Self {
            level: "info".into(),
            format: LogFormat::Json,
            output: LogOutput::Stdout,
            file_path: None,
            max_file_size_mb: 100,
            max_files: 10,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogFormat {
    Json,
    Pretty,
    Compact,
}

impl Default for LogFormat {
    fn default() -> Self {
        Self::Json
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogOutput {
    Stdout,
    Stderr,
    File,
    Both,
}

impl Default for LogOutput {
    fn default() -> Self {
        Self::Stdout
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct RateLimitConfig {
    pub global_rpm: u32,
    pub global_rpd: u32,
    pub global_tpm: u32,
    pub global_tpd: u32,
    pub per_key_rpm: u32,
    pub per_key_rpd: u32,
    pub per_key_tpm: u32,
    pub per_key_tpd: u32,
    pub burst_allowance: f32,
}

impl Default for RateLimitConfig {
    fn default() -> Self {
        Self {
            global_rpm: 10_000,
            global_rpd: 1_000_000,
            global_tpm: 10_000_000,
            global_tpd: 100_000_000,
            per_key_rpm: 60,
            per_key_rpd: 1_000,
            per_key_tpm: 50_000,
            per_key_tpd: 1_000_000,
            burst_allowance: 1.5,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PremiumConfig {
    pub license_key: Option<String>,
    pub license_server_url: Option<String>,
    pub check_interval_hours: u32,
}

impl Default for PremiumConfig {
    fn default() -> Self {
        Self {
            license_key: None,
            license_server_url: Some("https://license.exollmai.dev".into()),
            check_interval_hours: 24,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct FeatureFlags {
    pub search: bool,
    pub decisions: bool,
    pub fusion: bool,
    pub video: bool,
    pub custom_models: bool,
    pub oidc: bool,
    pub url_tokens: bool,
    pub analytics: bool,
    pub backups: bool,
    pub compression: bool,
}

use std::collections::HashMap;

impl Config {
    pub fn load() -> Result<Self, Error> {
        let config_path = std::env::var("EXOLLMAPI_CONFIG")
            .ok()
            .map(PathBuf::from)
            .or_else(|| dirs::config_dir().map(|p| p.join("exollmapi").join("config.toml")));

        let mut builder = ConfigBuilder::builder()
            .add_source(File::from_str(
                include_str!("../default.toml"),
                FileFormat::Toml,
            ))
            .add_source(Environment::with_prefix("EXOLLMAPI").separator("__"));

        if let Some(path) = config_path {
            if path.exists() {
                builder = builder.add_source(File::from(path.clone()));
            }
        }

        let config = builder.build()?;
        config.try_deserialize().map_err(Error::Config)
    }

    pub fn load_from(path: &str) -> Result<Self, Error> {
        let builder = ConfigBuilder::builder()
            .add_source(File::from_str(
                include_str!("../default.toml"),
                FileFormat::Toml,
            ))
            .add_source(File::from(PathBuf::from(path)))
            .add_source(Environment::with_prefix("EXOLLMAPI").separator("__"));

        let config = builder.build()?;
        config.try_deserialize().map_err(Error::Config)
    }

    pub fn validate(&self) -> Result<(), Error> {
        if self.server.port == 0 {
            return Err(Error::Validation("Server port must be > 0".into()));
        }
        if self.encryption.key_derivation_iterations < 10000 {
            return Err(Error::Validation(
                "Key derivation iterations must be >= 10000".into(),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Config, DatabaseConfig, app_data_dir};
    use std::{fs, time::SystemTime};

    #[test]
    fn default_server_port_is_20087() {
        assert_eq!(Config::default().server.port, 20087);
    }

    #[test]
    fn default_database_uses_the_user_sqlite_data_directory() {
        assert_eq!(
            DatabaseConfig::default().path,
            app_data_dir().join("exollmai.sqlite")
        );
    }

    #[test]
    fn load_from_reads_an_explicit_path() {
        let nonce = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("exollmapi-config-{nonce}.toml"));
        fs::write(
            &path,
            "[server]\nport = 9137\n[database]\npath = '/tmp/exollmapi-config-test.sqlite'\n",
        )
        .unwrap();

        let config = Config::load_from(path.to_str().unwrap()).unwrap();
        let _ = fs::remove_file(path);

        assert_eq!(config.server.port, 9137);
        assert_eq!(
            config.database.path,
            std::path::PathBuf::from("/tmp/exollmapi-config-test.sqlite")
        );
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            server: ServerConfig {
                host: "127.0.0.1".into(),
                port: 20087,
                workers: None,
                request_timeout_secs: 300,
                body_limit_mb: 50,
                cors_origins: vec!["*".into()],
                trusted_proxies: vec![],
            },
            database: DatabaseConfig::default(),
            encryption: EncryptionConfig {
                master_key: None,
                key_derivation_iterations: 100000,
                algorithm: "AES-256-GCM".into(),
            },
            providers: HashMap::new(),
            catalog: CatalogConfig {
                sync_interval_hours: 6,
                github_repo: Some("Exocore-Organization/ExoLlmAI".into()),
                signing_key: None,
                public_keys: vec![],
                fallback_embedded: true,
            },
            logging: LoggingConfig {
                level: "info".into(),
                format: LogFormat::Json,
                output: LogOutput::Stdout,
                file_path: None,
                max_file_size_mb: 100,
                max_files: 10,
            },
            rate_limit: RateLimitConfig {
                global_rpm: 10000,
                global_rpd: 1000000,
                global_tpm: 10000000,
                global_tpd: 100000000,
                per_key_rpm: 60,
                per_key_rpd: 1000,
                per_key_tpm: 50000,
                per_key_tpd: 1000000,
                burst_allowance: 1.5,
            },
            premium: PremiumConfig {
                license_key: None,
                license_server_url: Some("https://license.exollmai.dev".into()),
                check_interval_hours: 24,
            },
            features: FeatureFlags::default(),
        }
    }
}
