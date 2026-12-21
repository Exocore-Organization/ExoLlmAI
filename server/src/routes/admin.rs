//! Admin API — mirrors the original Express routers mounted under `/api`.
//! Covers the core surfaces first (keys, models, fallback, settings, profiles,
//! analytics, health, status, logs); remaining routers are added incrementally.

use crate::state::AppState;
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use exollmapi_core::{platform::Platform, wire::Model};
use exollmapi_providers::ProviderKind;
use serde_json::{Value, json};
use std::collections::HashMap;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/keys/providers", get(keys_providers))
        .route("/api/keys", get(list_keys).post(add_key))
        .route("/api/keys/:id", delete(delete_key))
        .route("/api/keys/:id/test", post(test_key))
        .route("/api/keys/:id/reveal", post(reveal_key))
        .route("/api/models", get(list_models).post(add_model))
        .route("/api/models/:id", delete(delete_model).patch(patch_model))
        .route("/api/fallback", get(get_fallback).put(put_fallback))
        .route("/api/settings", get(get_settings).put(put_settings))
        .route("/api/profiles", get(list_profiles).post(create_profile))
        .route("/api/profiles/:id", delete(delete_profile))
        .route(
            "/api/profiles/:id/models",
            get(profile_models).put(put_profile_models),
        )
        .route("/api/analytics/summary", get(analytics_summary))
        .route("/api/analytics/by-platform", get(analytics_by_platform))
        .route("/api/analytics/by-model", get(analytics_by_model))
        .route("/api/analytics/requests", get(analytics_requests))
        .route("/api/health", get(health))
        .route("/api/health/check-all", post(check_all_keys))
        .route("/api/health/check/:id", post(check_key))
        .route("/api/status", get(status))
        .route("/api/logs", get(logs))
}

fn error(status: StatusCode, message: impl Into<String>) -> (StatusCode, Json<Value>) {
    (
        status,
        Json(json!({ "error": { "message": message.into() } })),
    )
}

// ── keys ────────────────────────────────────────────────────────────────────

async fn keys_providers(State(state): State<AppState>) -> impl IntoResponse {
    let keys = state.db.list_keys().await.unwrap_or_default();
    let mut counts = std::collections::HashMap::new();
    for key in &keys {
        *counts
            .entry(key.platform.as_str().to_string())
            .or_insert(0i64) += 1;
    }

    let providers: Vec<Value> = state
        .providers
        .list()
        .iter()
        .map(|def| {
            json!({
                "platform": def.platform,
                "name": def.name,
                "kind": format!("{:?}", def.kind),
                "baseUrl": def.base_url,
                "keyless": def.keyless,
                "supportsChat": def.supports_chat,
                "keyCount": counts.get(def.platform).copied().unwrap_or(0),
                "hasProvider": true,
            })
        })
        .collect();

    Json(json!({ "providers": providers }))
}

async fn list_keys(State(state): State<AppState>) -> impl IntoResponse {
    match state.db.list_keys().await {
        Ok(keys) => Json(json!(keys)).into_response(),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn add_key(State(state): State<AppState>, Json(body): Json<Value>) -> impl IntoResponse {
    let platform = body
        .get("platform")
        .or_else(|| body.get("provider"))
        .and_then(Value::as_str)
        .unwrap_or("custom")
        .to_string();
    let label = body
        .get("label")
        .or_else(|| body.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let Some(secret) = body.get("key").and_then(Value::as_str) else {
        return error(StatusCode::BAD_REQUEST, "Missing 'key' field").into_response();
    };
    let base_url = body.get("baseUrl").and_then(Value::as_str);

    if platform != "custom" && Platform::from_str(&platform).is_none() {
        return error(
            StatusCode::BAD_REQUEST,
            format!("Unknown platform: {}", platform),
        )
        .into_response();
    }

    match state.db.add_key(&platform, &label, secret, base_url).await {
        Ok(id) => {
            let (valid, models_discovered) =
                crate::key_lifecycle::check_and_discover_key(&state, id, &platform, base_url).await;
            (
                StatusCode::CREATED,
                Json(json!({ "id": id, "platform": platform, "label": label, "checked": true, "valid": valid, "modelsDiscovered": models_discovered })),
            )
                .into_response()
        }
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn delete_key(State(state): State<AppState>, Path(id): Path<String>) -> impl IntoResponse {
    match state.db.delete_key(&id).await {
        Ok(true) => Json(json!({ "deleted": true, "id": id })).into_response(),
        Ok(false) => {
            error(StatusCode::NOT_FOUND, format!("Key '{}' not found", id)).into_response()
        }
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn reveal_key(State(state): State<AppState>, Path(id): Path<String>) -> impl IntoResponse {
    let Ok(numeric) = id.parse::<i64>() else {
        return error(StatusCode::BAD_REQUEST, "Invalid key id").into_response();
    };
    match state.db.reveal_key(numeric).await {
        Ok(Some(key)) => Json(json!({ "id": numeric, "key": key })).into_response(),
        Ok(None) => error(StatusCode::NOT_FOUND, "Key not found").into_response(),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn test_key(State(state): State<AppState>, Path(id): Path<String>) -> impl IntoResponse {
    let Ok(numeric) = id.parse::<i64>() else {
        return error(StatusCode::BAD_REQUEST, "Invalid key id").into_response();
    };

    let Ok(Some(secret)) = state.db.reveal_key(numeric).await else {
        return error(StatusCode::NOT_FOUND, "Key not found").into_response();
    };
    let keys = state.db.list_keys().await.unwrap_or_default();
    let Some(key) = keys.into_iter().find(|k| k.id == numeric) else {
        return error(StatusCode::NOT_FOUND, "Key not found").into_response();
    };

    let Some(def) = state.providers.get(key.platform.as_str()) else {
        return error(
            StatusCode::BAD_REQUEST,
            format!("Unknown platform: {}", key.platform),
        )
        .into_response();
    };

    match state.providers.validate_key(def, &secret).await {
        Ok(valid) => {
            let status = if valid {
                exollmapi_core::wire::KeyStatus::Healthy
            } else {
                exollmapi_core::wire::KeyStatus::Invalid
            };
            let _ =
                exollmapi_db::repository::update_key_status(&state.db, numeric, status, None).await;
            Json(json!({ "id": numeric, "valid": valid })).into_response()
        }
        Err(e) => {
            Json(json!({ "id": numeric, "valid": false, "error": e.to_string() })).into_response()
        }
    }
}

// ── models ──────────────────────────────────────────────────────────────────

async fn list_models(State(state): State<AppState>) -> impl IntoResponse {
    let models = state.db.list_models().await.unwrap_or_default();
    let keys = state.db.list_keys().await.unwrap_or_default();
    let mut key_counts: std::collections::HashMap<String, i64> = std::collections::HashMap::new();
    for key in &keys {
        *key_counts
            .entry(key.platform.as_str().to_string())
            .or_insert(0) += 1;
    }

    let result: Vec<Value> = models
        .iter()
        .map(|model| {
            let mut value = serde_json::to_value(model).unwrap_or(Value::Null);
            if let Some(obj) = value.as_object_mut() {
                let platform = model.platform.as_str();
                obj.insert("priority".into(), json!(model.intelligence_rank));
                obj.insert("fallbackEnabled".into(), json!(false));
                let source = match model.source.as_deref() {
                    Some("user") => "custom",
                    Some("discovered") => "discovered",
                    _ => "catalog",
                };
                obj.insert("source".into(), json!(source));
                obj.insert("keyLabel".into(), Value::Null);
                obj.insert(
                    "qualifiedModelId".into(),
                    json!(match &model.endpoint_scope {
                        Some(scope) if !scope.is_empty() => {
                            format!("{}::{}::{}", platform, scope, model.model_id)
                        }
                        _ => format!("{}/{}", platform, model.model_id),
                    }),
                );
                obj.insert(
                    "hasProvider".into(),
                    json!(state.providers.get(platform).is_some()),
                );
                obj.insert(
                    "keyCount".into(),
                    json!(key_counts.get(platform).copied().unwrap_or(0)),
                );
            }
            value
        })
        .collect();

    Json(json!(result))
}

fn model_from_body(body: &Value) -> Option<Model> {
    let platform = body
        .get("platform")
        .and_then(Value::as_str)
        .and_then(Platform::from_str)?;
    let model_id = body
        .get("modelId")
        .or_else(|| body.get("model_id"))
        .and_then(Value::as_str)?
        .to_string();
    let display_name = body
        .get("displayName")
        .or_else(|| body.get("display_name"))
        .and_then(Value::as_str)
        .unwrap_or(&model_id)
        .to_string();

    Some(Model {
        id: 0,
        platform,
        model_id,
        display_name,
        intelligence_rank: body
            .get("intelligenceRank")
            .or_else(|| body.get("intelligence_rank"))
            .and_then(Value::as_i64)
            .unwrap_or(100),
        speed_rank: body
            .get("speedRank")
            .or_else(|| body.get("speed_rank"))
            .and_then(Value::as_i64)
            .unwrap_or(100),
        size_label: body
            .get("sizeLabel")
            .or_else(|| body.get("size_label"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        rpm_limit: body.get("rpmLimit").and_then(Value::as_i64),
        rpd_limit: body.get("rpdLimit").and_then(Value::as_i64),
        tpm_limit: body.get("tpmLimit").and_then(Value::as_i64),
        tpd_limit: body.get("tpdLimit").and_then(Value::as_i64),
        monthly_token_budget: body
            .get("monthlyTokenBudget")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        context_window: body.get("contextWindow").and_then(Value::as_i64),
        enabled: body.get("enabled").and_then(Value::as_bool).unwrap_or(true),
        supports_vision: body
            .get("supportsVision")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        supports_tools: body
            .get("supportsTools")
            .and_then(Value::as_bool)
            .unwrap_or(true),
        source: Some("user".to_string()),
        key_id: body.get("keyId").and_then(Value::as_i64),
        endpoint_scope: body
            .get("endpointScope")
            .and_then(Value::as_str)
            .map(str::to_string),
    })
}

async fn add_model(State(state): State<AppState>, Json(body): Json<Value>) -> impl IntoResponse {
    let Some(model) = model_from_body(&body) else {
        return error(StatusCode::BAD_REQUEST, "Invalid model payload").into_response();
    };
    match state.db.upsert_model(&model).await {
        Ok(()) => match state.db.get_model(&model.model_id).await {
            Ok(Some(saved)) => (StatusCode::CREATED, Json(json!(saved))).into_response(),
            _ => Json(json!({ "created": true })).into_response(),
        },
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn patch_model(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    let Ok(numeric) = id.parse::<i64>() else {
        return error(StatusCode::BAD_REQUEST, "Invalid model id").into_response();
    };

    let pool = state.db.pool();
    if let Some(enabled) = body.get("enabled").and_then(Value::as_bool) {
        let _ = sqlx::query("UPDATE models SET enabled = ? WHERE id = ?")
            .bind(enabled as i64)
            .bind(numeric)
            .execute(pool)
            .await;
    }
    if let Some(rank) = body
        .get("intelligenceRank")
        .or_else(|| body.get("intelligence_rank"))
        .and_then(Value::as_i64)
    {
        let _ = sqlx::query("UPDATE models SET intelligence_rank = ? WHERE id = ?")
            .bind(rank)
            .bind(numeric)
            .execute(pool)
            .await;
    }
    if let Some(name) = body.get("displayName").and_then(Value::as_str) {
        let _ = sqlx::query("UPDATE models SET display_name = ? WHERE id = ?")
            .bind(name)
            .bind(numeric)
            .execute(pool)
            .await;
    }

    match state.db.get_model(&id).await {
        Ok(Some(model)) => Json(json!(model)).into_response(),
        Ok(None) => error(StatusCode::NOT_FOUND, "Model not found").into_response(),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn delete_model(State(state): State<AppState>, Path(id): Path<String>) -> impl IntoResponse {
    match state.db.delete_model(&id).await {
        Ok(true) => Json(json!({ "deleted": true, "id": id })).into_response(),
        Ok(false) => error(StatusCode::NOT_FOUND, "Model not found").into_response(),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

// ── fallback ────────────────────────────────────────────────────────────────

/// One catalog row as seen through a chain. Both chain queries map into this.
#[derive(Clone, sqlx::FromRow)]
struct FallbackCatalogRow {
    model_db_id: i64,
    chain_priority: Option<i64>,
    chain_enabled: Option<i64>,
    catalog_priority: Option<i64>,
    platform: String,
    model_id: String,
    display_name: String,
    intelligence_rank: i64,
    speed_rank: i64,
    size_label: String,
    rpm_limit: Option<i64>,
    rpd_limit: Option<i64>,
    tpm_limit: Option<i64>,
    tpd_limit: Option<i64>,
    context_window: Option<i64>,
    monthly_token_budget: String,
    supports_vision: i64,
    supports_tools: i64,
    key_id: Option<i64>,
    endpoint_scope: Option<String>,
    model_source: Option<String>,
    key_label: Option<String>,
    overrides_json: Option<String>,
    tombstone_source: Option<String>,
    tombstone_reason: Option<String>,
}

const FALLBACK_MODEL_COLUMNS: &str = "
           m.platform, m.model_id, m.display_name, m.intelligence_rank,
           m.speed_rank, m.size_label, m.rpm_limit, m.rpd_limit,
           m.tpm_limit, m.tpd_limit, m.context_window,
           m.monthly_token_budget, m.supports_vision, m.supports_tools,
           m.key_id, m.endpoint_scope, m.source AS model_source, ak.label AS key_label,
           mo.overrides_json,
           ts.source AS tombstone_source, ts.reason AS tombstone_reason";

const FALLBACK_MODEL_JOINS: &str = "
    LEFT JOIN api_keys ak ON ak.id = m.key_id
    LEFT JOIN model_overrides mo ON mo.platform = m.platform AND mo.model_id = m.model_id
    LEFT JOIN catalog_model_tombstones ts
      ON ts.kind = 'chat' AND ts.platform = m.platform AND ts.model_id = m.model_id";

/// Mirrors the original `endpointHandle`: a URL scope becomes a slug used in
/// qualified member ids (`custom:model#endpoint-slug`).
fn endpoint_handle(scope: &str) -> String {
    let without_scheme = scope
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(scope);
    let mut slug = String::new();
    let mut last_dash = false;
    for ch in without_scheme.chars() {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '.' {
            slug.push(ch);
            last_dash = false;
        } else if ch.is_ascii_uppercase() {
            slug.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash {
            slug.push('-');
            last_dash = true;
        }
    }
    let trimmed = slug.trim_matches(|c| c == '-' || c == '.');
    if trimmed.is_empty() {
        "endpoint".to_string()
    } else {
        trimmed.to_string()
    }
}

fn qualified_model_member_id(platform: &str, model_id: &str, scope: Option<&str>) -> Value {
    match scope.filter(|s| !s.is_empty()) {
        Some(scope) => json!(format!(
            "{}:{}#{}",
            platform,
            model_id,
            endpoint_handle(scope)
        )),
        None => Value::Null,
    }
}

const OVERRIDE_FIELD_NAMES: &[&str] = &[
    "displayName",
    "intelligenceRank",
    "speedRank",
    "sizeLabel",
    "rpmLimit",
    "rpdLimit",
    "tpmLimit",
    "tpdLimit",
    "monthlyTokenBudget",
    "contextWindow",
    "supportsVision",
    "supportsTools",
    "enabled",
];

fn override_field_names(overrides_json: Option<&str>) -> Vec<&'static str> {
    let Some(raw) = overrides_json.filter(|s| !s.trim().is_empty()) else {
        return Vec::new();
    };
    let Ok(parsed) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    OVERRIDE_FIELD_NAMES
        .iter()
        .copied()
        .filter(|name| parsed.get(*name).is_some())
        .collect()
}

async fn active_profile_id(pool: &sqlx::SqlitePool) -> Option<i64> {
    sqlx::query_scalar::<_, String>(
        "SELECT value FROM settings WHERE key = 'active_profile_id' LIMIT 1",
    )
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
    .and_then(|v| v.trim().parse().ok())
}

async fn get_fallback(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let pool = state.db.pool();

    // An explicit ?profile= pins the read to that chain.
    let mut active = active_profile_id(pool).await;
    if let Some(requested_raw) = params.get("profile") {
        let requested = requested_raw.trim().parse::<i64>().ok();
        let valid = match requested {
            Some(id) if id > 0 => {
                sqlx::query_scalar::<_, i64>("SELECT 1 FROM profiles WHERE id = ? LIMIT 1")
                    .bind(id)
                    .fetch_optional(pool)
                    .await
                    .map(|row| row.is_some())
                    .unwrap_or(false)
            }
            _ => false,
        };
        if !valid {
            return error(
                StatusCode::NOT_FOUND,
                format!("no such profile: {}", requested_raw),
            )
            .into_response();
        }
        active = requested;
    }

    // Key counts: enabled AND healthy/unknown, per platform.
    let key_counts: HashMap<String, i64> = sqlx::query_as(
        "SELECT platform, COUNT(*) FROM api_keys WHERE enabled = 1 AND status IN ('healthy', 'unknown') GROUP BY platform",
    )
    .fetch_all(pool)
    .await
    .unwrap_or_default()
    .into_iter()
    .collect();

    let rows_result: Result<Vec<FallbackCatalogRow>, sqlx::Error> = if let Some(profile_id) = active
    {
        sqlx::query_as(&format!(
            "SELECT m.id AS model_db_id, pm.priority AS chain_priority, pm.enabled AS chain_enabled,
                    fc.priority AS catalog_priority,
            {}
            FROM models m
            LEFT JOIN profile_models pm ON pm.profile_id = ? AND pm.model_db_id = m.id
            LEFT JOIN fallback_config fc ON fc.model_db_id = m.id
            {}
            WHERE m.enabled = 1",
            FALLBACK_MODEL_COLUMNS, FALLBACK_MODEL_JOINS
        ))
        .bind(profile_id)
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_as(&format!(
            "SELECT fc.model_db_id, fc.priority AS chain_priority, fc.enabled AS chain_enabled,
                    NULL AS catalog_priority,
            {}
            FROM fallback_config fc
            JOIN models m ON m.id = fc.model_db_id
            {}
            WHERE m.enabled = 1
            ORDER BY fc.priority ASC",
            FALLBACK_MODEL_COLUMNS, FALLBACK_MODEL_JOINS
        ))
        .fetch_all(pool)
        .await
    };

    let rows = match rows_result {
        Ok(rows) => rows,
        Err(e) => return error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };

    // Chain-scoped read: rows the chain names come first in stored order; the
    // rest follow in catalog order, numbered after the last stored one, off.
    let ordered: Vec<(i64, bool, FallbackCatalogRow)> = if active.is_some() {
        let mut in_chain: Vec<FallbackCatalogRow> = rows
            .iter()
            .filter(|r| r.chain_priority.is_some())
            .cloned()
            .collect();
        let mut rest: Vec<FallbackCatalogRow> = rows
            .iter()
            .filter(|r| r.chain_priority.is_none())
            .cloned()
            .collect();
        in_chain.sort_by_key(|r| (r.chain_priority.unwrap_or(0), r.model_db_id));
        rest.sort_by_key(|r| (r.catalog_priority.unwrap_or(i64::MAX), r.model_db_id));
        let max_stored = in_chain.last().and_then(|r| r.chain_priority).unwrap_or(0);
        let mut ordered: Vec<(i64, bool, FallbackCatalogRow)> = in_chain
            .into_iter()
            .map(|r| {
                (
                    r.chain_priority.unwrap_or(0),
                    r.chain_enabled.unwrap_or(0) == 1,
                    r,
                )
            })
            .collect();
        ordered.extend(
            rest.into_iter()
                .enumerate()
                .map(|(i, r)| (max_stored + 1 + i as i64, false, r)),
        );
        ordered
    } else {
        rows.into_iter()
            .map(|r| {
                let p = r.chain_priority.unwrap_or(0);
                let e = r.chain_enabled.unwrap_or(0) == 1;
                (p, e, r)
            })
            .collect()
    };

    let out: Vec<Value> = ordered
        .into_iter()
        .map(|(priority, enabled, r)| {
            let key_count = key_counts.get(&r.platform).copied().unwrap_or(0);
            let effective = crate::routes::admin_extra::effective_monthly_budget(
                &r.monthly_token_budget,
                r.tpd_limit,
            );
            let from_label = crate::routes::admin_extra::parse_budget_label(&r.monthly_token_budget);
            let source = if r.platform == "custom" || r.key_id.is_some() {
                "custom"
            } else if r.model_source.as_deref() == Some("discovered") {
                "discovered"
            } else {
                "catalog"
            };
            json!({
                "modelDbId": r.model_db_id,
                "groupKey": Value::Null,
                "canonicalId": Value::Null,
                "groupLabel": Value::Null,
                "priority": priority,
                "effectivePriority": priority,
                "penalty": 0,
                "rateLimitHits": 0,
                "enabled": enabled,
                "platform": r.platform,
                "modelId": r.model_id,
                "displayName": r.display_name,
                "intelligenceRank": r.intelligence_rank,
                "speedRank": r.speed_rank,
                "sizeLabel": r.size_label,
                "rpmLimit": r.rpm_limit,
                "rpdLimit": r.rpd_limit,
                "tpmLimit": r.tpm_limit,
                "tpdLimit": r.tpd_limit,
                "contextWindow": r.context_window,
                "monthlyTokenBudget": r.monthly_token_budget,
                "monthlyTokenBudgetTokens": effective * std::cmp::max(1, key_count),
                "monthlyTokenBudgetDerived": from_label == 0 && effective > 0,
                "supportsVision": r.supports_vision == 1,
                "supportsTools": r.supports_tools == 1,
                "source": source,
                "keyId": r.key_id,
                "keyLabel": r.key_label,
                "endpointScope": r.endpoint_scope.clone().filter(|s| !s.is_empty()),
                "qualifiedModelId": qualified_model_member_id(
                    &r.platform,
                    &r.model_id,
                    r.endpoint_scope.as_deref(),
                ),
                "hasOverrides": r.overrides_json.as_deref().map(|s| !s.trim().is_empty()).unwrap_or(false),
                "overrideFields": override_field_names(r.overrides_json.as_deref()),
                "retiredUpstream": r.tombstone_source.as_deref() == Some("upstream_eol"),
                "retiredReason": if r.tombstone_source.as_deref() == Some("upstream_eol") {
                    r.tombstone_reason.clone()
                } else {
                    None
                },
                "keyCount": key_count,
            })
        })
        .collect();

    Json(json!(out)).into_response()
}

async fn put_fallback(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
    Json(body): Json<Value>,
) -> Response {
    // The original PUT takes an array of {modelDbId, priority, enabled}. The
    // legacy {modelIds: [..]} shape is still accepted: ids get priorities 1..n
    // and are enabled.
    struct Entry {
        model_db_id: i64,
        priority: i64,
        enabled: bool,
    }
    let entries: Vec<Entry> = if let Some(items) = body.as_array() {
        let mut entries = Vec::new();
        for item in items {
            let Some(model_db_id) = item.get("modelDbId").and_then(Value::as_i64) else {
                return error(
                    StatusCode::BAD_REQUEST,
                    "Each entry needs modelDbId, priority and enabled",
                )
                .into_response();
            };
            entries.push(Entry {
                model_db_id,
                priority: item.get("priority").and_then(Value::as_i64).unwrap_or(0),
                enabled: item
                    .get("enabled")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            });
        }
        entries
    } else if let Some(ids) = body
        .get("modelIds")
        .or_else(|| body.get("models"))
        .and_then(Value::as_array)
    {
        ids.iter()
            .enumerate()
            .filter_map(|(i, v)| {
                v.as_i64().map(|id| Entry {
                    model_db_id: id,
                    priority: i as i64 + 1,
                    enabled: true,
                })
            })
            .collect()
    } else {
        Vec::new()
    };

    let pool = state.db.pool();
    let mut active = active_profile_id(pool).await;
    if let Some(requested_raw) = params.get("profile") {
        let requested = requested_raw.trim().parse::<i64>().ok();
        let valid = match requested {
            Some(id) if id > 0 => {
                sqlx::query_scalar::<_, i64>("SELECT 1 FROM profiles WHERE id = ? LIMIT 1")
                    .bind(id)
                    .fetch_optional(pool)
                    .await
                    .map(|row| row.is_some())
                    .unwrap_or(false)
            }
            _ => false,
        };
        if !valid {
            return error(
                StatusCode::NOT_FOUND,
                format!("no such profile: {}", requested_raw),
            )
            .into_response();
        }
        active = requested;
    }

    let result = if let Some(profile_id) = active {
        // Upsert into the profile chain; unknown model ids are skipped so a
        // stale client snapshot cannot trip the foreign key.
        let mut tx = match pool.begin().await {
            Ok(tx) => tx,
            Err(e) => {
                return error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
            }
        };
        for entry in &entries {
            let known = sqlx::query_scalar::<_, i64>("SELECT 1 FROM models WHERE id = ? LIMIT 1")
                .bind(entry.model_db_id)
                .fetch_optional(&mut *tx)
                .await
                .map(|row| row.is_some())
                .unwrap_or(false);
            if !known {
                continue;
            }
            if let Err(e) = sqlx::query(
                "INSERT INTO profile_models (profile_id, model_db_id, priority, enabled)
                 VALUES (?, ?, ?, ?)
                 ON CONFLICT(profile_id, model_db_id)
                 DO UPDATE SET priority = excluded.priority, enabled = excluded.enabled",
            )
            .bind(profile_id)
            .bind(entry.model_db_id)
            .bind(entry.priority)
            .bind(entry.enabled as i64)
            .execute(&mut *tx)
            .await
            {
                return error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
            }
        }
        tx.commit().await
    } else {
        let mut tx = match pool.begin().await {
            Ok(tx) => tx,
            Err(e) => {
                return error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
            }
        };
        for entry in &entries {
            if let Err(e) = sqlx::query(
                "UPDATE fallback_config SET priority = ?, enabled = ? WHERE model_db_id = ?",
            )
            .bind(entry.priority)
            .bind(entry.enabled as i64)
            .bind(entry.model_db_id)
            .execute(&mut *tx)
            .await
            {
                return error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
            }
        }
        tx.commit().await
    };

    match result {
        Ok(()) => Json(json!({ "success": true })).into_response(),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

// ── settings ────────────────────────────────────────────────────────────────

async fn get_settings(State(state): State<AppState>) -> impl IntoResponse {
    match state.db.all_settings().await {
        Ok(settings) => Json(json!(settings)).into_response(),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn put_settings(State(state): State<AppState>, Json(body): Json<Value>) -> impl IntoResponse {
    let Some(obj) = body.as_object() else {
        return error(StatusCode::BAD_REQUEST, "Expected an object").into_response();
    };
    for (key, value) in obj {
        let value = match value {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        };
        if let Err(e) = state.db.set_setting(key, &value).await {
            return error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
        }
    }
    Json(json!({ "updated": true })).into_response()
}

// ── profiles ────────────────────────────────────────────────────────────────

async fn list_profiles(State(state): State<AppState>) -> impl IntoResponse {
    match state.db.list_profiles().await {
        Ok(profiles) => Json(json!(profiles)).into_response(),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn create_profile(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    let name = body
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("Profile");
    let profile_type = body.get("type").and_then(Value::as_str).unwrap_or("custom");
    let pool = state.db.pool();
    match exollmapi_db::repository::create_profile(pool, name, profile_type).await {
        Ok(id) => (StatusCode::CREATED, Json(json!({ "id": id, "name": name }))).into_response(),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn delete_profile(State(state): State<AppState>, Path(id): Path<i64>) -> impl IntoResponse {
    match exollmapi_db::repository::delete_profile(state.db.pool(), id).await {
        Ok(true) => Json(json!({ "deleted": true, "id": id })).into_response(),
        Ok(false) => error(StatusCode::NOT_FOUND, "Profile not found").into_response(),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn profile_models(State(state): State<AppState>, Path(id): Path<i64>) -> impl IntoResponse {
    match exollmapi_db::repository::list_profile_models(state.db.pool(), id).await {
        Ok(models) => Json(json!(models)).into_response(),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn put_profile_models(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    let ids: Vec<i64> = body
        .get("modelIds")
        .or_else(|| body.get("models"))
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(Value::as_i64).collect())
        .unwrap_or_default();
    match exollmapi_db::repository::set_profile_models(state.db.pool(), id, &ids).await {
        Ok(()) => Json(json!({ "updated": true, "count": ids.len() })).into_response(),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

// ── analytics ───────────────────────────────────────────────────────────────

async fn analytics_summary(State(state): State<AppState>) -> impl IntoResponse {
    let summary = state
        .db
        .get_usage_summary()
        .await
        .unwrap_or_else(|_| json!({}));
    let requests = summary["requests"].as_i64().unwrap_or(0);
    let success = summary["success_count"].as_i64().unwrap_or(0);
    let errors = summary["error_count"].as_i64().unwrap_or(0);
    let decided = success + errors;
    let success_rate = if decided > 0 {
        (success as f64 / decided as f64 * 1000.0).round() / 10.0
    } else {
        0.0
    };

    Json(json!({
        "totalRequests": requests,
        "successRate": success_rate,
        "totalInputTokens": summary["input_tokens"].as_i64().unwrap_or(0),
        "totalOutputTokens": summary["output_tokens"].as_i64().unwrap_or(0),
        "avgLatencyMs": summary["avg_latency_ms"].as_f64().unwrap_or(0.0).round() as i64,
        "p50LatencyMs": Value::Null,
        "p95LatencyMs": Value::Null,
        "avgTtfbMs": Value::Null,
        "requestTypeCounts": { "chat": requests, "embedding": 0 },
        "estSavings": summary["cost_usd"].as_f64().unwrap_or(0.0),
        "pinnedCount": 0,
        "pinHonoredCount": 0,
        "lifetimeFirstRequestAt": Value::Null,
    }))
}

async fn analytics_by_platform(State(state): State<AppState>) -> impl IntoResponse {
    match state.db.get_usage_breakdown().await {
        Ok(value) => Json(value["by_platform"].clone()).into_response(),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn analytics_by_model(State(state): State<AppState>) -> impl IntoResponse {
    match state.db.get_usage_breakdown().await {
        Ok(value) => Json(value["by_model"].clone()).into_response(),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn analytics_requests(State(state): State<AppState>) -> impl IntoResponse {
    match exollmapi_db::repository::list_requests(state.db.pool(), 100, 0).await {
        Ok(requests) => Json(json!(requests)).into_response(),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

// ── health / status / logs ──────────────────────────────────────────────────

async fn health(State(state): State<AppState>) -> impl IntoResponse {
    let keys = state.db.list_keys().await.unwrap_or_default();
    let mut healthy = 0;
    let mut rate_limited = 0;
    let mut invalid = 0;
    let mut unknown = 0;
    for key in &keys {
        match key.status {
            exollmapi_core::wire::KeyStatus::Healthy => healthy += 1,
            exollmapi_core::wire::KeyStatus::RateLimited => rate_limited += 1,
            exollmapi_core::wire::KeyStatus::Invalid => invalid += 1,
            _ => unknown += 1,
        }
    }

    Json(json!({
        "status": "ok",
        "keys": {
            "total": keys.len(),
            "healthy": healthy,
            "rateLimited": rate_limited,
            "invalid": invalid,
            "unknown": unknown,
        },
        "models": state.db.count_models().await.unwrap_or(0),
        "providers": state.providers.list().len(),
        "memoryKb": crate::dashboard::rss_kb(),
        "uptimeSecs": state.uptime_secs(),
    }))
}

async fn check_all_keys(State(state): State<AppState>) -> impl IntoResponse {
    let keys = state.db.list_keys().await.unwrap_or_default();
    let mut checked = 0;
    let mut valid = 0;
    let mut models_discovered = 0;

    for key in keys {
        let platform = key.platform.as_str();
        if state.providers.get(platform).is_none() {
            continue;
        }
        checked += 1;
        let (is_valid, discovered) = crate::key_lifecycle::check_and_discover_key(
            &state,
            key.id,
            platform,
            key.base_url.as_deref(),
        )
        .await;
        if is_valid {
            valid += 1;
        }
        models_discovered += discovered;
    }

    Json(json!({ "checked": checked, "valid": valid, "modelsDiscovered": models_discovered }))
}

async fn check_key(State(state): State<AppState>, Path(id): Path<i64>) -> impl IntoResponse {
    let keys = state.db.list_keys().await.unwrap_or_default();
    let Some(key) = keys.into_iter().find(|k| k.id == id) else {
        return error(StatusCode::NOT_FOUND, "Key not found").into_response();
    };
    if state.providers.get(key.platform.as_str()).is_none() {
        return error(StatusCode::BAD_REQUEST, "Unknown platform").into_response();
    }

    let (valid, models_discovered) = crate::key_lifecycle::check_and_discover_key(
        &state,
        id,
        key.platform.as_str(),
        key.base_url.as_deref(),
    )
    .await;
    Json(json!({ "id": id, "valid": valid, "modelsDiscovered": models_discovered })).into_response()
}

async fn status(State(state): State<AppState>) -> impl IntoResponse {
    let models = state.db.count_models().await.unwrap_or(0);
    let keys = state.db.list_keys().await.unwrap_or_default();
    let requests = exollmapi_db::repository::count_requests(state.db.pool())
        .await
        .unwrap_or(0);

    Json(json!({
        "status": "ok",
        "version": env!("CARGO_PKG_VERSION"),
        "uptimeSecs": state.uptime_secs(),
        "memoryKb": crate::dashboard::rss_kb(),
        "models": models,
        "keys": keys.len(),
        "requests": requests,
        "providers": state.providers.list().len(),
        "chatProviders": state.providers.list().iter().filter(|d| d.supports_chat).count(),
        "searchProviders": state.providers.list().iter().filter(|d| d.kind == ProviderKind::Search).count(),
    }))
}

async fn logs(State(state): State<AppState>) -> impl IntoResponse {
    match exollmapi_db::repository::list_server_logs(state.db.pool(), 200).await {
        Ok(logs) => Json(json!(logs)).into_response(),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}
