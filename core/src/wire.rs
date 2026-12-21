//! OpenAI-compatible wire types and catalog/admin DTOs.
//! Mirrors `shared/types.ts` field-for-field.

use crate::platform::Platform;
use serde::{Deserialize, Serialize};
use serde_json::Value;

// ---- Platform & Model Types ----

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProxyMode {
    Forward,
    FetchRelay,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportModelEntry {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub supports_tools: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub supports_vision: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewKey {
    pub key_name: String,
    pub key_value: String,
    pub detected_platform: Option<String>,
    pub prefix: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub models: Option<Vec<ImportModelEntry>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_duplicate: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportKey {
    pub key_name: String,
    pub key_value: String,
    pub platform: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub models: Option<Vec<ImportModelEntry>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewResponse {
    pub keys: Vec<PreviewKey>,
    pub total: usize,
    pub skipped: Vec<String>,
    pub duplicates: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportSelectedResponse {
    pub imported: usize,
    pub skipped: Vec<String>,
    pub errors: Vec<ImportError>,
    pub total: usize,
    pub models_registered: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportError {
    pub key: String,
    pub error: String,
}

/// A catalog model row (`models` table) as exposed by the admin API.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Model {
    pub id: i64,
    pub platform: Platform,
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
    pub enabled: bool,
    pub supports_vision: bool,
    pub supports_tools: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub endpoint_scope: Option<String>,
}

// ---- Quirks ----

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum QuirkSeverity {
    Info,
    Warning,
    Blocker,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Quirk {
    pub slug: String,
    pub title: String,
    pub body: String,
    pub severity: QuirkSeverity,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuirkTarget {
    pub platform: Option<Platform>,
    pub model_glob: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelListRow {
    pub platform: String,
    pub model_id: String,
    pub display_name: String,
    pub context_window: Option<i64>,
    pub enabled: i64,
    pub available: i64,
}

// ---- Keys ----

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyStatus {
    Healthy,
    RateLimited,
    Invalid,
    Error,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiKeyModel {
    pub id: i64,
    pub kind: String,
    pub model_id: String,
    pub display_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub family: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiKeyCooldown {
    pub model_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    pub expires_at_ms: i64,
    pub remaining_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyVerificationBasis {
    ModelsOnly,
    InferenceVerified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum KeyCheckUnavailableReason {
    Forbidden,
    Quota,
}

/// An `api_keys` row as exposed by the admin API.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiKey {
    pub id: i64,
    pub platform: Platform,
    pub label: String,
    pub masked_key: String,
    pub base_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group_label: Option<String>,
    pub status: KeyStatus,
    pub enabled: bool,
    pub keyless: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_optional: Option<bool>,
    pub exportable: bool,
    pub created_at: String,
    pub last_checked_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_healthy_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verification_basis: Option<KeyVerificationBasis>,
    pub last_health_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_scope: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub monthly_request_cap: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub monthly_token_cap: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub monthly_usage: Option<MonthlyUsage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub masked_proxy_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub models: Option<Vec<ApiKeyModel>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cooldowns: Option<Vec<ApiKeyCooldown>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_discovery: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_health_check: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub models_available: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_check_unavailable: Option<KeyCheckUnavailableReason>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MonthlyUsage {
    pub requests: i64,
    pub tokens: i64,
    pub resets_at: String,
}

// ---- Fallback Config ----

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FallbackEntry {
    pub model_id: i64,
    pub platform: Platform,
    pub display_name: String,
    pub intelligence_rank: i64,
    pub speed_rank: i64,
    pub priority: i64,
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub canonical_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group_label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UnifyOverrides {
    #[serde(default)]
    pub merges: Vec<UnifyMerge>,
    #[serde(default)]
    pub splits: Vec<UnifySplit>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnifyMerge {
    pub into: String,
    pub keys: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnifySplit {
    pub member: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group_key: Option<String>,
}

// ---- OpenAI-Compatible Types ----

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatToolCallFunction {
    pub name: String,
    pub arguments: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatToolCall {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub function: ChatToolCallFunction,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thought_signature: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatToolFunctionDefinition {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parameters: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strict: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatToolDefinition {
    #[serde(rename = "type")]
    pub kind: String,
    pub function: ChatToolFunctionDefinition,
}

/// `ChatContent` accepts a string, null, or an array of typed blocks. Kept as
/// `Value` so provider-specific shapes pass through untouched.
pub type ChatContent = Option<Value>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: ChatContent,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<ChatToolCall>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_content: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub partial: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct StreamOptions {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub include_usage: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ChatCompletionRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default)]
    pub messages: Vec<ChatMessage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stream: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stream_options: Option<StreamOptions>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top_p: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<ChatToolDefinition>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_choice: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parallel_tool_calls: Option<bool>,
    /// Any extra sampling parameters are preserved for pass-through.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatCompletionChoice {
    pub index: i64,
    pub message: ChatMessage,
    pub finish_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub logprobs: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TokenUsage {
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    pub total_tokens: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completion_tokens_details: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt_tokens_details: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub estimated: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatCompletionResponse {
    pub id: String,
    pub object: String,
    pub created: i64,
    pub model: String,
    pub choices: Vec<ChatCompletionChoice>,
    pub usage: TokenUsage,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub _routed_via: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub safeguard_results: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatCompletionChunk {
    pub id: String,
    pub object: String,
    pub created: i64,
    pub model: String,
    pub choices: Vec<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage: Option<TokenUsage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub safeguard_results: Option<Value>,
}

// ---- Provider Quota Observability ----

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum QuotaMetric {
    Requests,
    Tokens,
    Credits,
    Neurons,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuotaResetStrategy {
    FixedCalendar,
    RollingWindow,
    TokenBucket,
    ProviderReported,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuotaObservationSource {
    Header,
    QuotaApi,
    ErrorBody,
    LocalUsage,
    Documentation,
    Probe,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderQuotaState {
    pub platform: Platform,
    pub key_id: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_label: Option<String>,
    pub quota_pool_key: String,
    pub metric: QuotaMetric,
    pub limit: Option<i64>,
    pub remaining: Option<i64>,
    pub reset_at: Option<String>,
    pub reset_strategy: QuotaResetStrategy,
    pub source: QuotaObservationSource,
    pub confidence: f64,
    pub notes: Option<String>,
    pub observed_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderQuotaObservation {
    #[serde(flatten)]
    pub state: ProviderQuotaState,
    pub id: String,
    pub status_code: Option<i64>,
    pub retry_after_ms: Option<i64>,
    pub provider_account_id: Option<String>,
    pub model_id: Option<String>,
    pub endpoint: Option<String>,
    pub raw_json: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaOutlookPool {
    pub platform: Platform,
    pub pool: String,
    pub limit: Option<i64>,
    pub remaining: Option<i64>,
    pub remaining_pct: Option<f64>,
    pub observed_at: Option<String>,
    pub reset_at: Option<String>,
    pub recent_request_count: i64,
    pub rate_per_min: f64,
    pub unavailable_reason: Option<String>,
    pub estimated_exhaustion_at: Option<String>,
    pub status: String,
    pub warning: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaOutlookResponse {
    pub generated_at: String,
    pub observation_window_minutes: i64,
    pub minimum_requests: i64,
    pub pools: Vec<QuotaOutlookPool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelTestResult {
    pub success: bool,
    pub model_id: String,
    pub latency_ms: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_request_roundtrip_keeps_extras() {
        let json = serde_json::json!({
            "model": "groq/llama-3.3-70b",
            "messages": [{"role": "user", "content": "hi"}],
            "seed": 42
        });
        let req: ChatCompletionRequest = serde_json::from_value(json).unwrap();
        assert_eq!(req.messages.len(), 1);
        assert!(req.extra.contains_key("seed"));
    }
}
