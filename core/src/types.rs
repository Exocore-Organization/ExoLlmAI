use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CatalogModel {
    pub id: String,
    pub name: String,
    pub provider: String,
    pub capabilities: Vec<Capability>,
    pub pricing: Pricing,
    pub context_window: u32,
    pub family: String,
    pub retired: Option<bool>,
    pub dimensions: Option<u32>,
    pub max_tokens: Option<u32>,
    pub similarity_metric: Option<String>,
    pub max_batch_size: Option<u32>,
    pub max_input_tokens: Option<u32>,
    pub deprecation_date: Option<String>,
}

impl Default for CatalogModel {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            provider: String::new(),
            capabilities: Vec::new(),
            pricing: Pricing::default(),
            context_window: 0,
            family: String::new(),
            retired: None,
            dimensions: None,
            max_tokens: None,
            similarity_metric: None,
            max_batch_size: None,
            max_input_tokens: None,
            deprecation_date: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type")]
pub enum Capability {
    Chat { params: Option<ChatParams> },
    Embeddings { params: Option<EmbeddingParams> },
    Image { params: Option<ImageParams> },
    Audio { params: Option<AudioParams> },
    Video { params: Option<VideoParams> },
    Search { params: Option<SearchParams> },
    Decision { params: Option<DecisionParams> },
    Moderation { params: Option<ModerationParams> },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ChatParams {
    pub supports_tools: Option<bool>,
    pub supports_parallel_tools: Option<bool>,
    pub supports_streaming: Option<bool>,
    pub supports_vision: Option<bool>,
    pub supports_system_prompt: Option<bool>,
    pub max_tool_calls: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EmbeddingParams {
    pub dimensions: Option<u32>,
    pub max_tokens: Option<u32>,
    pub similarity_metric: Option<String>,
    pub max_batch_size: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ImageParams {
    pub sizes: Vec<String>,
    pub qualities: Vec<String>,
    pub styles: Vec<String>,
    pub supports_edit: Option<bool>,
    pub supports_variation: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AudioParams {
    pub formats: Vec<String>,
    pub voices: Vec<String>,
    pub max_input_chars: Option<u32>,
    pub sample_rates: Vec<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VideoParams {
    pub max_duration: Option<u32>,
    pub resolutions: Vec<String>,
    pub frame_rates: Vec<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SearchParams {
    pub max_results: Option<u32>,
    pub supports_recency: Option<bool>,
    pub supports_safe_search: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DecisionParams {
    pub max_schema_depth: Option<u32>,
    pub supported_types: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ModerationParams {
    pub categories: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Pricing {
    pub input: f64,
    pub output: f64,
    pub currency: String,
    pub unit: String,
}

impl Default for Pricing {
    fn default() -> Self {
        Self {
            input: 0.0,
            output: 0.0,
            currency: "USD".into(),
            unit: "1M".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProviderConfig {
    pub id: String,
    pub name: String,
    pub models: Vec<String>,
    pub auth: AuthScheme,
    pub endpoints: EndpointMap,
    pub rate_limits: Option<RateLimitConfig>,
    pub quirks: Option<ProviderQuirks>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum AuthScheme {
    Bearer,
    ApiKey,
    Oidc,
    Custom { header: String, prefix: String },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EndpointMap {
    pub chat: Option<String>,
    pub completions: Option<String>,
    pub embeddings: Option<String>,
    pub images: Option<String>,
    pub audio: Option<String>,
    pub video: Option<String>,
    pub search: Option<String>,
    pub decisions: Option<String>,
    pub moderation: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RateLimitConfig {
    pub rpm: Option<u32>,
    pub rpd: Option<u32>,
    pub tpm: Option<u32>,
    pub tpd: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProviderQuirks {
    pub requires_organization_header: Option<bool>,
    pub supports_batch_embeddings: Option<bool>,
    pub uses_v1beta: Option<bool>,
    pub custom_error_format: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FallbackChain {
    pub id: String,
    pub name: String,
    pub models: Vec<String>,
    pub strategy: FallbackStrategy,
    pub conditions: Vec<FallbackCondition>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub enum FallbackStrategy {
    Sequential,
    RoundRobin,
    Latency,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FallbackCondition {
    #[serde(rename = "type")]
    pub condition_type: FallbackConditionType,
    pub retry_after_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub enum FallbackConditionType {
    Error,
    Timeout,
    RateLimit,
    ContentFilter,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToolDefinition {
    pub name: String,
    pub description: String,
    pub input_schema: serde_json::Value,
    pub output_schema: Option<serde_json::Value>,
    pub server: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SearchResult {
    pub title: String,
    pub url: String,
    pub snippet: String,
    pub published_at: Option<String>,
    pub favicon: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SearchRequest {
    pub query: String,
    pub engine_id: Option<String>,
    pub max_results: Option<u32>,
    pub recency_days: Option<u32>,
    pub safe_search: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SearchResponse {
    pub results: Vec<SearchResult>,
    pub engine_used: String,
    pub latency_ms: u64,
    pub query: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DecisionRequest {
    pub schema: serde_json::Value,
    pub input: String,
    pub model: Option<String>,
    pub temperature: Option<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DecisionResponse {
    pub result: serde_json::Value,
    pub usage: Usage,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Usage {
    pub prompt_tokens: u32,
    pub completion_tokens: u32,
    pub total_tokens: u32,
    pub cost_usd: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MediaResponse {
    pub urls: Vec<String>,
    pub metadata: MediaMetadata,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MediaMetadata {
    pub model: String,
    pub provider: String,
    pub latency_ms: u64,
    pub cost: Option<f64>,
    pub dimensions: Option<String>,
    pub duration: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FusionRequest {
    pub strategy: FusionStrategy,
    pub models: Vec<String>,
    pub weights: Option<Vec<f32>>,
    pub aggregator: Option<String>,
    pub rounds: Option<u32>,
    pub threshold: Option<f32>,
    pub input: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum FusionStrategy {
    Moa,
    Ensemble,
    Speculative,
    Cascade,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FusionResponse {
    pub result: String,
    pub individual_results: Vec<IndividualResult>,
    pub usage: Usage,
    pub latency_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct IndividualResult {
    pub model: String,
    pub content: String,
    pub latency_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AgentSetup {
    pub id: String,
    pub name: String,
    pub config_targets: Vec<ConfigTarget>,
    pub icon: String,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ConfigTarget {
    pub path: String,
    pub format: ConfigFormat,
    pub template: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum ConfigFormat {
    Json,
    Jsonc,
    Yaml,
    Toml,
    Env,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HealthCheck {
    pub status: HealthStatus,
    pub checks: Vec<HealthCheckDetail>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum HealthStatus {
    Healthy,
    Degraded,
    Unhealthy,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HealthCheckDetail {
    pub name: String,
    pub status: HealthStatus,
    pub message: Option<String>,
    pub latency_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LogEntry {
    pub id: String,
    pub timestamp: String,
    pub level: LogLevel,
    pub method: String,
    pub path: String,
    pub status_code: u16,
    pub latency_ms: u64,
    pub key_id: Option<String>,
    pub model: Option<String>,
    pub provider: Option<String>,
    pub request_id: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    Info,
    Warn,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct QuotaForecast {
    pub key_id: String,
    pub horizon_days: u32,
    pub projected_usage: ProjectedUsage,
    pub confidence_interval: ConfidenceInterval,
    pub alerts: Vec<QuotaAlert>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProjectedUsage {
    pub rpm: f64,
    pub rpd: f64,
    pub tpm: f64,
    pub tpd: f64,
    pub cost_per_day: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ConfidenceInterval {
    pub lower: ProjectedUsage,
    pub upper: ProjectedUsage,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct QuotaAlert {
    pub level: AlertLevel,
    pub dimension: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum AlertLevel {
    Info,
    Warning,
    Critical,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct KeyBudget {
    pub key_id: String,
    pub limits: BudgetLimits,
    pub usage: BudgetUsage,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BudgetLimits {
    pub rpm: Option<u32>,
    pub rpd: Option<u32>,
    pub tpm: Option<u32>,
    pub tpd: Option<u32>,
    pub cost_per_day: Option<f64>,
    pub cost_per_month: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BudgetUsage {
    pub rpm: u32,
    pub rpd: u32,
    pub tpm: u32,
    pub tpd: u32,
    pub cost_day: f64,
    pub cost_month: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ModelScore {
    pub model_id: String,
    pub score: f64,
    pub factors: ScoreFactors,
    pub penalty: f64,
    pub effective_score: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ScoreFactors {
    pub latency: f64,
    pub cost: f64,
    pub quality: f64,
    pub reliability: f64,
    pub throughput: f64,
    pub freshness: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RoutingContext {
    pub key_id: Option<String>,
    pub client_profile_id: Option<String>,
    pub session_id: Option<String>,
    pub priority: Option<RoutingPriority>,
    pub required_capabilities: Option<Vec<CapabilityType>>,
    pub fallback_chain_id: Option<String>,
    pub region: Option<String>,
}

impl Default for RoutingContext {
    fn default() -> Self {
        Self {
            key_id: None,
            client_profile_id: None,
            session_id: None,
            priority: None,
            required_capabilities: None,
            fallback_chain_id: None,
            region: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum RoutingPriority {
    Speed,
    Quality,
    Cost,
    Balanced,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum CapabilityType {
    Chat,
    Embeddings,
    Image,
    Audio,
    Video,
    Search,
    Decision,
    Moderation,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RoutingDecision {
    pub model_id: String,
    pub provider_id: String,
    pub fallback_chain: Option<Vec<String>>,
    pub score: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PremiumStatus {
    pub plan: PlanType,
    pub expires_at: Option<String>,
    pub features: Vec<String>,
    pub license_key: Option<String>,
    pub subscription_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum PlanType {
    Free,
    Premium,
}

impl Default for ConfigFormat {
    fn default() -> Self {
        ConfigFormat::Json
    }
}

impl Default for RoutingPriority {
    fn default() -> Self {
        RoutingPriority::Balanced
    }
}
