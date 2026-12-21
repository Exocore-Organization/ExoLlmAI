//! Decision surface: dashboard + `/v1/decisions` & `/v1/systemone`.
//! Ported from `server/src/services/decision.ts` + `server/src/routes/decisions.ts`.

use crate::state::AppState;
use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, patch, post},
    Json, Router,
};
use exollmapi_core::wire::KeyStatus;
use exollmapi_db::repository::{self, CandidateKey};
use exollmapi_db::schema::MediaModelRow;
use reqwest::{
    header::{HeaderValue, AUTHORIZATION, CONTENT_TYPE},
    Client, RedirectPolicy,
};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};
use tracing::{error, warn};

pub const DECISION_MODALITY: &str = "decision";
const FETCH_TIMEOUT_MS: u64 = 30_000;
const RATE_LIMIT_COOLDOWN_MS: i64 = 60_000;
const BAD_KEY_COOLDOWN_MS: i64 = 60 * 60_000;
const NO_CREDIT_COOLDOWN_MS: i64 = 12 * 60 * 60_000;
const ESTIMATED_TOKENS: i64 = 500;
const MAX_RETRY_AFTER_MS: i64 = 24 * 60 * 60 * 1000;

const CLAIRIC_MODEL: &str = "@cf/cloudflare/clairic";
const DECISION_PLATFORMS: &[&str] = &[
    "nutrient", "tanod", "silvr", "google", "classifierdev", "halx", "aisense", "blockrun",
    "apinex", "beatapi", "cloudflare", "openrouter", "custom",
];

const CATALOG_DECISION_PLATFORMS: &[&str] = &[
    "nutrient", "tanod", "silvr", "google", "classifierdev", "halx", "aisense", "blockrun",
    "apinex", "beatapi", "cloudflare", "openrouter",
];

fn is_clairic(id: Option<&str>) -> bool {
    matches!(id, Some("@cf/cloudflare/clairic") | Some("@cf/cloudflare/clairic-flash"))
}

fn platform_is_catalog_decision(p: &str) -> bool {
    CATALOG_DECISION_PLATFORMS.contains(&p)
}

fn platform_is_any_decision(p: &str) -> bool {
    DECISION_PLATFORMS.contains(&p)
}

fn platform_is_catalog_decision(p: &str) -> bool {
    CATALOG_DECISION_PLATFORMS.contains(&p)
}

#[derive(Clone)]
struct DecisionRow {
    row_id: i64,
    platform: String,
    model_id: String,
    display_name: String,
    priority: i64,
    enabled: bool,
    quota_label: String,
    context_window: Option<i64>,
    key_id: Option<i64>,
}

impl DecisionRow {
    fn from_row(row: MediaModelRow) -> Self {
        let meta = row
            .meta_json
            .as_deref()
            .and_then(|m| serde_json::from_str::<Value>(m).ok())
            .unwrap_or(Value::Null);
        let context_window = meta.get("contextWindow").and_then(Value::as_i64);
        Self {
            row_id: row.id,
            platform: row.platform,
            model_id: row.model_id,
            display_name: row.display_name,
            priority: row.priority,
            enabled: row.enabled != 0,
            quota_label: row.quota_label,
            context_window,
            key_id: row.key_id,
        }
    }
}

struct AdapterResult {
    answers: Value,
    usage: Usage,
    model_version: Option<String>,
    truncated: Option<bool>,
}

struct Usage {
    input_tokens: i64,
    output_tokens: i64,
}

struct DecisionError {
    message: String,
    status: u16,
    code: Option<String>,
    retry_after_ms: Option<i64>,
}

struct RetryHintTracker {
    min_ms: Option<i64>,
    unknown: bool,
    attempts: u32,
}

impl RetryHintTracker {
    fn new() -> Self {
        Self { min_ms: None, unknown: false, attempts: 0 }
    }
    fn record(&mut self, status: u16, retry_after_ms: Option<i64>) {
        self.attempts += 1;
        if status != 429 || retry_after_ms.is_none() {
            self.unknown = true;
            return;
        }
        self.min_ms = self.min_ms.map_or(retry_after_ms, |m| Some(m.min(retry_after_ms.unwrap())));
    }
    fn retry_after_ms(&self) -> Option<i64> {
        if self.attempts == 0 || self.unknown { None } else { self.min_ms }
    }
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/v1/decisions", post(decide))
        .route("/v1/systemone", post(decide))
        .route("/v1/decisions/models", get(v1_models))
        .route("/api/decisions/models", get(list_models))
        .route("/api/decisions/models/:id", patch(patch_model))
        .route("/api/decisions/models/:id/test", post(test_model))
        .route("/api/decisions/try", post(try_decision))
}

fn error(status: StatusCode, message: impl Into<String>) -> Response {
    (status, Json(json!({ "error": { "message": message.into() } }))).into_response()
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn seconds_until_next_month() -> i64 {
    use chrono::{Datelike, TimeZone};
    let now = chrono::Utc::now();
    let next_month = if now.month() == 12 {
        chrono::Utc.with_ymd_and_hms(now.year() + 1, 1, 1, 0, 0, 0).unwrap()
    } else {
        chrono::Utc.with_ymd_and_hms(now.year(), now.month() + 1, 1, 0, 0, 0).unwrap()
    };
    ((next_month.timestamp_millis() - now.timestamp_millis()) / 1000).max(1)
}

fn retry_after_seconds(ms: i64) -> i64 {
    ((ms as f64 / 1000.0).ceil() as i64).max(1)
}

fn engines_for(state: &AppState) -> Vec<DecisionRow> {
    let pool = state.db.pool();
    match tokio::task::block_in_place(|| {
        repository::list_decision_models(pool).now_or_never()
    }) {
        Ok(Some(rows)) => {
            if !rows.is_empty() {
                return rows.into_iter().map(DecisionRow::from_row).collect();
            }
        }
        _ => {}
    }
    DECISION_PLATFORMS
        .iter()
        .enumerate()
        .map(|(index, platform)| DecisionRow {
            row_id: 0,
            platform: platform.to_string(),
            model_id: format!("{}-decision", platform),
            display_name: state
                .providers
                .get(*platform)
                .map(|d| d.name.to_string())
                .unwrap_or_else(|| platform.to_string()),
            priority: index as i64,
            enabled: true,
            quota_label: String::new(),
            context_window: None,
            key_id: None,
        })
        .collect()
}

/// Pure async wrapper around list_decision_models used by handlers.
async fn engines_for_state(state: &AppState) -> Vec<DecisionRow> {
    match repository::list_decision_models(state.db.pool()).await {
        Ok(rows) if !rows.is_empty() => rows.into_iter().map(DecisionRow::from_row).collect(),
        _ => DECISION_PLATFORMS
            .iter()
            .enumerate()
            .map(|(index, platform)| DecisionRow {
                row_id: 0,
                platform: platform.to_string(),
                model_id: format!("{}-decision", platform),
                display_name: state
                    .providers
                    .get(*platform)
                    .map(|d| d.name.to_string())
                    .unwrap_or_else(|| platform.to_string()),
                priority: index as i64,
                enabled: true,
                quota_label: String::new(),
                context_window: None,
                key_id: None,
            })
            .collect(),
    }
}

async fn list_keys_with_views(state: &AppState, engine: &DecisionRow) -> (Vec<Value>, i64, i64) {
    let keys = match state.db.list_keys().await {
        Ok(keys) => keys,
        Err(_) => Vec::new(),
    };
    let healthy = |k: &exollmapi_core::wire::ApiKey| {
        k.enabled && matches!(k.status, KeyStatus::Healthy | KeyStatus::Unknown)
    };
    let own: Vec<&exollmapi_core::wire::ApiKey> = keys
        .iter()
        .filter(|k| {
            if engine.platform == "custom" {
                k.id == engine.key_id.unwrap_or(0)
            } else {
                k.platform.as_str() == engine.platform
            }
        })
        .collect();
    let healthy_count = own.iter().filter(|k| healthy(k)).count() as i64;
    let views: Vec<Value> = own
        .iter()
        .map(|k| {
            json!({
                "id": k.id,
                "platform": k.platform,
                "label": k.label,
                "status": k.status,
                "enabled": k.enabled,
                "cooldowns": k.cooldowns,
            })
        })
        .collect();
    (views, own.len() as i64, healthy_count)
}

fn engine_view(
    engine: &DecisionRow,
    key_count: i64,
    healthy_key_count: i64,
    decisions_this_month: i64,
) -> Value {
    let meta = engine.context_window.map_or(json!({}), |w| json!({ "contextWindow": w }));
    json!({
        "id": engine.row_id,
        "platform": engine.platform,
        "modelId": engine.model_id,
        "displayName": engine.display_name,
        "priority": engine.priority,
        "enabled": engine.enabled,
        "quotaLabel": engine.quota_label,
        "contextWindow": engine.context_window,
        "keyCount": key_count,
        "healthyKeyCount": healthy_key_count,
        "decisionsThisMonth": decisions_this_month,
    })
}

async fn patch_model(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(body): Json<Value>,
) -> Response {
    let enabled = body.get("enabled").and_then(Value::as_bool);
    if enabled.is_none() {
        return error(StatusCode::BAD_REQUEST, "Provide enabled");
    }
    match repository::update_decision_model(state.db.pool(), id, enabled) {
        Ok(true) => {}
        Ok(false) => return error(StatusCode::NOT_FOUND, "Decision model not found"),
        Err(e) => return error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
    let engines = engines_for_state(&state).await;
    match engines.iter().find(|e| e.row_id == id) {
        Some(engine) => Json(engine_view(engine, 0, 0, 0)).into_response(),
        None => error(StatusCode::NOT_FOUND, "Decision model not found"),
    }
}

const TEST_DECISION: &str = "Ordered Tuesday, arrived Thursday. Packaging was clean and nothing was missing.";

async fn test_model(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Response {
    let engines = engines_for_state(&state).await;
    let engine = match engines.iter().find(|e| e.row_id == id) {
        Some(e) => e,
        None => return error(StatusCode::NOT_FOUND, "Decision model not found"),
    };
    let questions = serde_json::json!({
        "answer": {
            "type": "choice",
            "instructions": "Is this review positive or negative?",
            "criteria": { "positive": null, "negative": null },
        }
    });
    let body = serde_json::json!({
        "state": TEST_DECISION,
        "questions": questions,
    });
    let started = Instant::now();
    match run_decision(&state, body, Some(engine.row_id), None).await {
        Ok((result, lat)) => Json(json!({
            "success": true,
            "model": result.model,
            "provider": result.provider,
            "latencyMs": lat.as_millis() as i64,
            "answer": result.answers.get("answer").and_then(Value::as_object).and_then(|o| o.get("choice")).and_then(Value::as_str).unwrap_or(""),
        })).into_response(),
        Err(e) => {
            let status = StatusCode::from_u16(e.status).unwrap_or(StatusCode::BAD_GATEWAY);
            let mut json = json!({ "error": { "message": e.message, ...(e.code.as_ref().map(|c| json!({"code": c}))).unwrap_or(Value::Null) } });
            Json(json).into_response().with_status(status)
        }
    }
}

async fn try_decision(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> Response {
    let Some(state_text) = body.get("state").and_then(Value::as_str) else {
        return error(StatusCode::BAD_REQUEST, "Provide text, a question and at least two options");
    };
    let Some(question) = body.get("question").and_then(Value::as_str) else {
        return error(StatusCode::BAD_REQUEST, "Provide text, a question and at least two options");
    };
    let options = body.get("options").and_then(Value::as_array)
        .and_then(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>())
        .unwrap_or_default();
    if state_text.is_empty() || question.is_empty() || options.len() < 2 || options.len() > 20 {
        return error(StatusCode::BAD_REQUEST, "Provide text, a question and at least two options");
    }
    let criteria: Value = json!(options.iter().map(|o| (o.to_string(), json!(null))).collect::<HashMap<_, _>>());
    let model = body.get("model").and_then(Value::as_str);
    let body = serde_json::json!({
        "state": state_text,
        "questions": {
            "answer": {
                "type": "choice",
                "instructions": question,
                "criteria": criteria,
            }
        },
    });
    match run_decision(&state, body, None, model.map(|s| s.to_string())).await {
        Ok((result, _)) => Json(result).into_response(),
        Err(e) => {
            let status = StatusCode::from_u16(e.status).unwrap_or(StatusCode::BAD_GATEWAY);
            let mut json = json!({ "error": { "message": e.message, ...(e.code.as_ref().map(|c| json!({"code": c}))).unwrap_or(Value::Null) } });
            Json(json).into_response().with_status(status)
        }
    }
}

struct DecisionResponse {
    model: String,
    provider: String,
    answers: Value,
    usage: Usage,
    model_version: Option<String>,
    truncated: Option<bool>,
}

async fn decide(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> Response {
    let Some(state_val) = body.get("state") else {
        return error(StatusCode::BAD_REQUEST, "Invalid request: `state` is required");
    };
    let questions = body.get("questions").and_then(Value::as_object);
    let fields = body.get("fields").and_then(Value::as_object);
    if questions.is_none() && fields.is_none() {
        return error(StatusCode::BAD_REQUEST, "Send either questions or fields");
    }
    if fields.is_some() && !body.get("state").and_then(Value::as_str).is_some() {
        return error(StatusCode::BAD_REQUEST, "Extraction requires text state");
    }
    let model = body.get("model").and_then(Value::as_str);
    let started = Instant::now();
    match run_decision(&state, body, None, model.map(|s| s.to_string())).await {
        Ok((result, lat)) => {
            let mut out = json!({
                "object": "decision",
                "model": result.model,
                "provider": result.provider,
                "answers": result.answers,
                "usage": {
                    "input_tokens": result.usage.input_tokens,
                    "output_tokens": result.usage.output_tokens,
                },
                "latencyMs": lat.as_millis() as i64,
            });
            if let Some(v) = result.model_version {
                out.as_object_mut().unwrap().insert("model_version".to_string(), json!(v));
            }
            if let Some(v) = result.truncated {
                out.as_object_mut().unwrap().insert("truncated".to_string(), json!(v));
            }
            Json(out).into_response()
        }
        Err(e) => {
            let status = StatusCode::from_u16(e.status).unwrap_or(StatusCode::BAD_GATEWAY);
            let mut out = json!({
                "error": {
                    "message": format!("decision error: {}", e.message),
                    "type": if status == 400 { "invalid_request_error" } else if status == 429 { "rate_limit_error" } else { "server_error" },
                },
            });
            if let Some(code) = &e.code {
                out.get_mut("error").and_then(Value::as_object_mut).map(|o| o.insert("code".to_string(), json!(code)));
            }
            let mut response = Json(out).into_response();
            if let Some(rat) = e.retry_after_ms {
                if let Ok(value) = HeaderValue::from_str(&retry_after_seconds(rat).to_string()) {
                    response.headers_mut().insert("Retry-After", value);
                }
            }
            *response.status_mut() = status;
            response
        }
    }
}
    let keys = state.db.list_keys().await.unwrap_or_default();
    let engines = engines_for_state(&state).await;
    let data: Vec<Value> = engines
        .iter()
        .filter(|e| e.enabled)
        .map(|e| {
            let configured = keys.iter().any(|k| {
                k.platform == e.platform && k.enabled && k.status != KeyStatus::Invalid
            });
            let available = configured || keys.iter().any(|k| k.platform == e.platform && k.id == e.key_id.unwrap_or(0));
            json!({
                "id": e.model_id,
                "object": "decision_model",
                "provider": e.platform,
                "name": e.display_name,
                "context_window": e.context_window,
                "available": available,
            })
        })
        .collect();
    Json(json!({ "object": "list", "data": data })).into_response()
}
    let engines = engines_for_state(&state).await;
    let keys = state.db.list_keys().await.unwrap_or_default();
    let month = repository::decision_month_counts_by_model(state.db.pool())
        .await
        .unwrap_or_default();
    let month: HashMap<(String, String), i64> = month
        .into_iter()
        .map(|(platform, model_id, count)| ((platform, model_id), count))
        .collect();
    let healthy = |k: &exollmapi_core::wire::ApiKey| {
        k.enabled && matches!(k.status, KeyStatus::Healthy | KeyStatus::Unknown)
    };
    let views: Vec<Value> = engines
        .iter()
        .map(|engine| {
            let own: Vec<_> = keys
                .iter()
                .filter(|k| {
                    if engine.platform == "custom" {
                        k.id == engine.key_id.unwrap_or(0)
                    } else {
                        k.platform.as_str() == engine.platform
                    }
                })
                .collect();
            let searches = month.get(&(engine.platform.clone(), engine.model_id.clone())).copied().unwrap_or(0);
            engine_view(
                engine,
                own.len() as i64,
                own.iter().filter(|k| healthy(k)).count() as i64,
                searches,
            )
        })
        .collect();
    Json(Value::Array(views)).into_response()
}