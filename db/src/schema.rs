//! Row types mirroring the original SQLite schema (tables from migrations 001..057).
//! Timestamps are kept as TEXT exactly like the original stores them.

use serde::{Deserialize, Serialize};
use sqlx::FromRow;

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct ModelRow {
    pub id: i64,
    pub platform: String,
    pub model_id: String,
    pub display_name: String,
    pub intelligence_rank: i64,
    pub speed_rank: i64,
    pub size_label: String,
    pub rpm_limit: Option<i64>,
    pub rpd_limit: Option<i64>,
    pub tpm_limit: Option<i64>,
    pub tpd_limit: Option<i64>,
    pub monthly_token_budget: String,
    pub context_window: Option<i64>,
    pub enabled: i64,
    pub supports_vision: i64,
    pub key_id: Option<i64>,
    pub supports_tools: i64,
    pub paid_input_per_m: Option<f64>,
    pub paid_output_per_m: Option<f64>,
    pub source: String,
    pub endpoint_scope: String,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct ApiKeyRow {
    pub id: i64,
    pub platform: String,
    pub label: String,
    pub encrypted_key: String,
    pub iv: String,
    pub auth_tag: String,
    pub status: String,
    pub enabled: i64,
    pub created_at: String,
    pub last_checked_at: Option<String>,
    pub base_url: Option<String>,
    pub last_health_error: Option<String>,
    pub model_scope_json: Option<String>,
    pub proxy_encrypted: Option<String>,
    pub proxy_iv: Option<String>,
    pub proxy_auth_tag: Option<String>,
    pub monthly_request_cap: i64,
    pub monthly_token_cap: i64,
    pub group_label: Option<String>,
    pub last_healthy_at: Option<String>,
    pub verification_basis: Option<String>,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct RequestRow {
    pub id: i64,
    pub platform: String,
    pub model_id: String,
    pub key_id: Option<i64>,
    pub status: String,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub latency_ms: i64,
    pub error: Option<String>,
    pub created_at: String,
    pub requested_model: Option<String>,
    pub ttfb_ms: Option<i64>,
    pub client_agent: Option<String>,
    pub client_ip: Option<String>,
    pub client_user_agent: Option<String>,
    pub served_model: Option<String>,
    pub model_db_id: Option<i64>,
    pub caller: Option<String>,
    pub request_type: String,
    pub failure_attribution: Option<String>,
    pub media_model_db_id: Option<i64>,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct RequestAttemptRow {
    pub id: i64,
    pub request_id: i64,
    pub ordinal: i64,
    pub platform: String,
    pub model_id: String,
    pub key_ordinal: i64,
    pub outcome: String,
    pub start_offset_ms: i64,
    pub duration_ms: i64,
    pub error_summary: Option<String>,
    pub key_label: Option<String>,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct SettingRow {
    pub key: String,
    pub value: String,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct UserRow {
    pub id: i64,
    pub email: String,
    pub password_hash: String,
    pub created_at: String,
    pub has_local_password: i64,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct SessionRow {
    pub token_hash: String,
    pub user_id: i64,
    pub expires_at_ms: i64,
    pub created_at: String,
    pub auth_source: String,
    pub reauthenticated_at_ms: Option<i64>,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct ProfileRow {
    pub id: i64,
    pub name: String,
    pub emoji: String,
    pub color: String,
    #[sqlx(rename = "type")]
    #[serde(rename = "type")]
    pub profile_type: String,
    pub is_favorite: i64,
    pub sort_order: i64,
    pub auto_sort: Option<String>,
    pub layout_config: Option<String>,
    pub created_at: String,
    pub routing_strategy: Option<String>,
    pub auto_include_new_models: i64,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct ProfileModelRow {
    pub id: i64,
    pub profile_id: i64,
    pub model_db_id: i64,
    pub priority: i64,
    pub enabled: i64,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct FallbackConfigRow {
    pub id: i64,
    pub model_db_id: i64,
    pub priority: i64,
    pub enabled: i64,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct EmbeddingModelRow {
    pub id: i64,
    pub family: String,
    pub platform: String,
    pub model_id: String,
    pub display_name: String,
    pub dimensions: i64,
    pub max_input_tokens: Option<i64>,
    pub priority: i64,
    pub enabled: i64,
    pub quota_label: String,
    pub key_id: Option<i64>,
    pub rpm_limit: Option<i64>,
    pub rpd_limit: Option<i64>,
    pub tpm_limit: Option<i64>,
    pub tpd_limit: Option<i64>,
    pub input_type: Option<String>,
    pub source: String,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct MediaModelRow {
    pub id: i64,
    pub platform: String,
    pub model_id: String,
    pub display_name: String,
    pub modality: String,
    pub priority: i64,
    pub enabled: i64,
    pub quota_label: String,
    pub key_id: Option<i64>,
    pub meta_json: Option<String>,
    pub endpoint_scope: String,
    pub source: String,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct QuirkRow {
    pub id: i64,
    pub slug: String,
    pub title: String,
    pub body: String,
    pub severity: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct QuirkTargetRow {
    pub id: i64,
    pub quirk_id: i64,
    pub platform: Option<String>,
    pub model_glob: Option<String>,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct RateLimitCooldownRow {
    pub platform: String,
    pub model_id: String,
    pub key_id: i64,
    pub expires_at_ms: i64,
    pub created_at: String,
    pub source: String,
    pub set_at_ms: Option<i64>,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct ModelOverrideRow {
    pub platform: String,
    pub model_id: String,
    pub overrides_json: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct CatalogModelTombstoneRow {
    pub kind: String,
    pub platform: String,
    pub model_id: String,
    pub created_at: String,
    pub source: String,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct CustomModelTombstoneRow {
    pub endpoint_scope: String,
    pub model_id: String,
    pub created_at: String,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct ClientProfileRow {
    pub id: i64,
    pub name: String,
    pub token_hash: String,
    pub encrypted_key: String,
    pub iv: String,
    pub auth_tag: String,
    pub system_prompt: Option<String>,
    pub enabled: i64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct UrlTokenRow {
    pub id: i64,
    pub token_hash: String,
    pub label: String,
    pub token_prefix: String,
    pub created_at: String,
    pub last_used_at: Option<String>,
    pub revoked_at: Option<String>,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct ResponseCacheRow {
    pub cache_key: String,
    pub body_json: String,
    pub platform: String,
    pub model_id: String,
    pub key_id: Option<i64>,
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    pub hit_count: i64,
    pub created_at_ms: i64,
    pub last_hit_at_ms: Option<i64>,
    pub expires_at_ms: i64,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct IdempotencyClaimRow {
    pub id: i64,
    pub key_hash: String,
    pub request_fingerprint: String,
    pub response_status: i64,
    pub response_body: String,
    pub execution_id: Option<String>,
    pub created_at_ms: i64,
    pub expires_at_ms: i64,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct ServerLogRow {
    pub id: i64,
    pub level: Option<String>,
    pub source: Option<String>,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub event: Option<String>,
    pub request_id: Option<String>,
    pub message: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct BackupRow {
    pub id: i64,
    pub filename: String,
    pub filepath: Option<String>,
    pub filesize: i64,
    pub is_full: i64,
    pub source: String,
    pub created_at: String,
    pub tables_json: String,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct PlaygroundConversationRow {
    pub id: i64,
    pub title: String,
    pub messages_json: String,
    pub model: Option<String>,
    pub system_prompt: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct SearchRequestRow {
    pub id: i64,
    pub created_at: String,
    pub engine_id: String,
    pub platform: String,
    pub key_id: Option<i64>,
    pub status: String,
    pub latency_ms: i64,
    pub result_count: i64,
    pub client_agent: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct DecisionRequestRow {
    pub id: i64,
    pub created_at: String,
    pub model_id: String,
    pub platform: String,
    pub key_id: Option<i64>,
    pub status: String,
    pub latency_ms: i64,
    pub question_count: i64,
    pub input_tokens: i64,
    pub client_agent: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct ModelProbeStatusRow {
    pub platform: String,
    pub model_id: String,
    pub endpoint_scope: Option<String>,
    pub key_id: i64,
    pub status: String,
    pub last_probed_at: Option<String>,
    pub last_error: Option<String>,
    pub latency_ms: Option<i64>,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct ProviderQuotaStateRow {
    pub platform: String,
    pub key_id: i64,
    pub quota_pool_key: String,
    pub metric: String,
    pub limit_value: Option<i64>,
    pub remaining_value: Option<i64>,
    pub reset_at: Option<String>,
    pub reset_strategy: String,
    pub source: String,
    pub confidence: f64,
    pub notes: Option<String>,
    pub observed_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct ProviderQuotaObservationRow {
    pub id: String,
    pub platform: String,
    pub key_id: i64,
    pub provider_account_id: Option<String>,
    pub model_id: Option<String>,
    pub quota_pool_key: String,
    pub metric: String,
    pub status_code: Option<i64>,
    pub limit_value: Option<i64>,
    pub remaining_value: Option<i64>,
    pub reset_at: Option<String>,
    pub retry_after_ms: Option<i64>,
    pub reset_strategy: String,
    pub source: String,
    pub confidence: f64,
    pub notes: Option<String>,
    pub raw_json: Option<String>,
    pub endpoint: Option<String>,
    pub observed_at: String,
    pub created_at: String,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct CloudflareNeuronUsageRow {
    pub day: String,
    pub account_id: String,
    pub model_id: String,
    pub calls: i64,
    pub settled_calls: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub neurons: f64,
    pub remote_neurons: Option<f64>,
    pub remote_checked_at_ms: Option<i64>,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct KeyMonthlyUsageRow {
    pub key_id: i64,
    pub month: String,
    pub requests: i64,
    pub tokens: i64,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct ModelMonthlyUsageRow {
    pub platform: String,
    pub model_id: String,
    pub month: String,
    pub tokens: i64,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct UserOidcIdentityRow {
    pub id: i64,
    pub user_id: i64,
    pub issuer: String,
    pub subject: String,
    pub email: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct RequestHourlyRow {
    pub hour: String,
    pub total_requests: i64,
    pub success_count: i64,
    pub error_count: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct RateLimitUsageRow {
    pub id: i64,
    pub platform: String,
    pub model_id: String,
    pub key_id: i64,
    pub kind: String,
    pub tokens: i64,
    pub created_at_ms: i64,
    pub created_at: String,
}
