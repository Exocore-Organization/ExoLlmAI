//! Data access layer mirroring the original `server/src/db/*` repositories.
//! All queries target the original schema created by migration 011.

use exollmapi_core::{
    Error, Result,
    crypto::{EncryptedData, decrypt_string, encrypt_string},
    platform::Platform,
    util::mask_api_key,
    wire::{
        ApiKey, ApiKeyCooldown, ApiKeyModel, FallbackEntry, KeyStatus, KeyVerificationBasis, Model,
        MonthlyUsage,
    },
};
use sqlx::{Row, SqlitePool};
use tracing::warn;

use crate::connection::Database;
use crate::schema::*;

// ── helpers ─────────────────────────────────────────────────────────────────

fn now_string() -> String {
    chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn parse_platform(value: &str) -> Platform {
    Platform::from_str(value).unwrap_or(Platform::Google)
}

fn parse_status(value: &str) -> KeyStatus {
    match value {
        "healthy" => KeyStatus::Healthy,
        "rate_limited" => KeyStatus::RateLimited,
        "invalid" => KeyStatus::Invalid,
        "error" => KeyStatus::Error,
        _ => KeyStatus::Unknown,
    }
}

fn status_str(status: KeyStatus) -> &'static str {
    match status {
        KeyStatus::Healthy => "healthy",
        KeyStatus::RateLimited => "rate_limited",
        KeyStatus::Invalid => "invalid",
        KeyStatus::Error => "error",
        KeyStatus::Unknown => "unknown",
    }
}

fn model_from_row(row: &ModelRow) -> Model {
    Model {
        id: row.id,
        platform: parse_platform(&row.platform),
        model_id: row.model_id.clone(),
        display_name: row.display_name.clone(),
        intelligence_rank: row.intelligence_rank,
        speed_rank: row.speed_rank,
        size_label: row.size_label.clone(),
        rpm_limit: row.rpm_limit,
        rpd_limit: row.rpd_limit,
        tpm_limit: row.tpm_limit,
        tpd_limit: row.tpd_limit,
        monthly_token_budget: row.monthly_token_budget.clone(),
        context_window: row.context_window,
        enabled: row.enabled != 0,
        supports_vision: row.supports_vision != 0,
        supports_tools: row.supports_tools != 0,
        source: Some(row.source.clone()),
        key_id: row.key_id,
        endpoint_scope: if row.endpoint_scope.is_empty() {
            None
        } else {
            Some(row.endpoint_scope.clone())
        },
    }
}

/// Encrypted keys are stored as `salt:ciphertext` in `encrypted_key`, the nonce
/// in `iv`, and an empty `auth_tag` (AES-GCM tags are part of the ciphertext).
pub fn decrypt_key_row(row: &ApiKeyRow, db: &Database) -> Result<String> {
    let (salt, ciphertext) = row
        .encrypted_key
        .split_once(':')
        .ok_or_else(|| Error::Crypto("Malformed encrypted key".into()))?;
    let data = EncryptedData {
        ciphertext: ciphertext.to_string(),
        nonce: row.iv.clone(),
        salt: salt.to_string(),
    };
    decrypt_string(&data, db.master_key())
}

fn api_key_from_row(row: &ApiKeyRow, db: &Database) -> ApiKey {
    let masked_key = decrypt_key_row(row, db)
        .map(|secret| mask_api_key(&secret))
        .unwrap_or_else(|e| {
            warn!("Failed to decrypt key {}: {}", row.id, e);
            "****".to_string()
        });

    let model_scope: Option<Vec<String>> = row
        .model_scope_json
        .as_deref()
        .and_then(|json| serde_json::from_str(json).ok());

    let verification_basis = row
        .verification_basis
        .as_deref()
        .and_then(|value| match value {
            "models_only" => Some(KeyVerificationBasis::ModelsOnly),
            "inference_verified" => Some(KeyVerificationBasis::InferenceVerified),
            _ => None,
        });

    ApiKey {
        id: row.id,
        platform: parse_platform(&row.platform),
        label: row.label.clone(),
        masked_key,
        base_url: row.base_url.clone(),
        api_url: row.base_url.clone(),
        group_label: row.group_label.clone(),
        status: parse_status(&row.status),
        enabled: row.enabled != 0,
        keyless: false,
        key_optional: None,
        exportable: true,
        created_at: row.created_at.clone(),
        last_checked_at: row.last_checked_at.clone(),
        last_healthy_at: row.last_healthy_at.clone(),
        verification_basis,
        last_health_error: row.last_health_error.clone(),
        model_scope,
        monthly_request_cap: if row.monthly_request_cap > 0 {
            Some(row.monthly_request_cap)
        } else {
            None
        },
        monthly_token_cap: if row.monthly_token_cap > 0 {
            Some(row.monthly_token_cap)
        } else {
            None
        },
        monthly_usage: None,
        masked_proxy_url: None,
        models: None,
        cooldowns: None,
        model_discovery: None,
        auto_health_check: None,
        models_available: None,
        key_check_unavailable: None,
    }
}

// ── models ──────────────────────────────────────────────────────────────────

pub async fn list_models(pool: &SqlitePool) -> Result<Vec<Model>> {
    let rows = sqlx::query_as::<_, ModelRow>(
        "SELECT * FROM models ORDER BY intelligence_rank ASC, id ASC",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.iter().map(model_from_row).collect())
}

pub async fn get_model(pool: &SqlitePool, id: &str) -> Result<Option<Model>> {
    let row = if let Ok(numeric_id) = id.parse::<i64>() {
        sqlx::query_as::<_, ModelRow>("SELECT * FROM models WHERE id = ?")
            .bind(numeric_id)
            .fetch_optional(pool)
            .await?
    } else {
        sqlx::query_as::<_, ModelRow>(
            "SELECT * FROM models WHERE model_id = ? ORDER BY id ASC LIMIT 1",
        )
        .bind(id)
        .fetch_optional(pool)
        .await?
    };
    Ok(row.as_ref().map(model_from_row))
}

pub async fn upsert_model(pool: &SqlitePool, model: &Model) -> Result<()> {
    sqlx::query(
        "INSERT INTO models (
            platform, model_id, display_name, intelligence_rank, speed_rank, size_label,
            rpm_limit, rpd_limit, tpm_limit, tpd_limit, monthly_token_budget, context_window,
            enabled, supports_vision, key_id, supports_tools, source, endpoint_scope
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
        ON CONFLICT(platform, model_id, endpoint_scope) DO UPDATE SET
            display_name = excluded.display_name,
            intelligence_rank = excluded.intelligence_rank,
            speed_rank = excluded.speed_rank,
            size_label = excluded.size_label,
            rpm_limit = excluded.rpm_limit,
            rpd_limit = excluded.rpd_limit,
            tpm_limit = excluded.tpm_limit,
            tpd_limit = excluded.tpd_limit,
            monthly_token_budget = excluded.monthly_token_budget,
            context_window = excluded.context_window,
            enabled = excluded.enabled,
            supports_vision = excluded.supports_vision,
            key_id = excluded.key_id,
            supports_tools = excluded.supports_tools,
            source = excluded.source",
    )
    .bind(model.platform.as_str())
    .bind(&model.model_id)
    .bind(&model.display_name)
    .bind(model.intelligence_rank)
    .bind(model.speed_rank)
    .bind(&model.size_label)
    .bind(model.rpm_limit)
    .bind(model.rpd_limit)
    .bind(model.tpm_limit)
    .bind(model.tpd_limit)
    .bind(&model.monthly_token_budget)
    .bind(model.context_window)
    .bind(model.enabled as i64)
    .bind(model.supports_vision as i64)
    .bind(model.key_id)
    .bind(model.supports_tools as i64)
    .bind(model.source.as_deref().unwrap_or("catalog"))
    .bind(model.endpoint_scope.as_deref().unwrap_or(""))
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn delete_model(pool: &SqlitePool, id: &str) -> Result<bool> {
    let mut tx = pool.begin().await?;

    let model_ids: Vec<i64> = if let Ok(numeric_id) = id.parse::<i64>() {
        sqlx::query_scalar("SELECT id FROM models WHERE id = ?")
            .bind(numeric_id)
            .fetch_all(&mut *tx)
            .await?
    } else {
        sqlx::query_scalar("SELECT id FROM models WHERE model_id = ?")
            .bind(id)
            .fetch_all(&mut *tx)
            .await?
    };

    for model_id in &model_ids {
        sqlx::query("DELETE FROM fallback_config WHERE model_db_id = ?")
            .bind(model_id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM profile_models WHERE model_db_id = ?")
            .bind(model_id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM models WHERE id = ?")
            .bind(model_id)
            .execute(&mut *tx)
            .await?;
    }

    tx.commit().await?;
    Ok(!model_ids.is_empty())
}

pub async fn count_models(pool: &SqlitePool) -> Result<i64> {
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM models")
        .fetch_one(pool)
        .await?;
    Ok(count)
}

// ── keys ────────────────────────────────────────────────────────────────────

pub async fn add_key(
    db: &Database,
    platform: &str,
    label: &str,
    secret: &str,
    base_url: Option<&str>,
) -> Result<i64> {
    let encrypted = encrypt_string(secret, db.master_key())?;
    let encrypted_key = format!("{}:{}", encrypted.salt, encrypted.ciphertext);

    let result = sqlx::query(
        "INSERT INTO api_keys (platform, label, encrypted_key, iv, auth_tag, status, enabled, base_url)
         VALUES (?, ?, ?, ?, '', 'unknown', 1, ?)",
    )
    .bind(platform)
    .bind(label)
    .bind(encrypted_key)
    .bind(&encrypted.nonce)
    .bind(base_url)
    .execute(db.pool())
    .await?;

    Ok(result.last_insert_rowid())
}

/// Returns `(key_id, secret, base_url)` for the best usable key of a platform,
/// preferring healthy keys, then most recently healthy, then oldest.
pub async fn active_key_for_platform(
    db: &Database,
    platform: &str,
) -> Result<Option<(i64, String, Option<String>)>> {
    let row = sqlx::query_as::<_, ApiKeyRow>(
        "SELECT * FROM api_keys
         WHERE platform = ? AND enabled = 1 AND status <> 'invalid'
         ORDER BY CASE status WHEN 'healthy' THEN 0 ELSE 1 END,
                  COALESCE(last_healthy_at, '') DESC,
                  id ASC
         LIMIT 1",
    )
    .bind(platform)
    .fetch_optional(db.pool())
    .await?;

    match row {
        Some(row) => {
            let secret = decrypt_key_row(&row, db)?;
            Ok(Some((row.id, secret, row.base_url)))
        }
        None => Ok(None),
    }
}

pub async fn list_keys(db: &Database) -> Result<Vec<ApiKey>> {
    let rows = sqlx::query_as::<_, ApiKeyRow>("SELECT * FROM api_keys ORDER BY id ASC")
        .fetch_all(db.pool())
        .await?;
    Ok(rows.iter().map(|row| api_key_from_row(row, db)).collect())
}

pub async fn get_key_row(db: &Database, id: i64) -> Result<Option<ApiKeyRow>> {
    let row = sqlx::query_as::<_, ApiKeyRow>("SELECT * FROM api_keys WHERE id = ?")
        .bind(id)
        .fetch_optional(db.pool())
        .await?;
    Ok(row)
}

pub async fn reveal_key(db: &Database, id: i64) -> Result<Option<String>> {
    match get_key_row(db, id).await? {
        Some(row) => Ok(Some(decrypt_key_row(&row, db)?)),
        None => Ok(None),
    }
}

pub async fn delete_key(pool: &SqlitePool, id: &str) -> Result<bool> {
    let numeric_id = id
        .parse::<i64>()
        .map_err(|_| Error::InvalidRequest(format!("Invalid key id: {}", id)))?;
    let result = sqlx::query("DELETE FROM api_keys WHERE id = ?")
        .bind(numeric_id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() > 0)
}

pub async fn update_key_status(
    db: &Database,
    id: i64,
    status: KeyStatus,
    error: Option<&str>,
) -> Result<()> {
    let now = now_string();
    if status == KeyStatus::Healthy {
        sqlx::query(
            "UPDATE api_keys SET status = ?, last_checked_at = ?, last_healthy_at = ?,
             last_health_error = NULL WHERE id = ?",
        )
        .bind(status_str(status))
        .bind(&now)
        .bind(&now)
        .bind(id)
        .execute(db.pool())
        .await?;
    } else {
        sqlx::query(
            "UPDATE api_keys SET status = ?, last_checked_at = ?, last_health_error = ? WHERE id = ?",
        )
        .bind(status_str(status))
        .bind(&now)
        .bind(error)
        .bind(id)
        .execute(db.pool())
        .await?;
    }
    Ok(())
}

pub async fn test_key(db: &Database, id: &str) -> Result<bool> {
    let numeric_id = id
        .parse::<i64>()
        .map_err(|_| Error::InvalidRequest(format!("Invalid key id: {}", id)))?;

    match get_key_row(db, numeric_id).await? {
        Some(row) => {
            let valid = decrypt_key_row(&row, db).is_ok();
            let status = if valid {
                KeyStatus::Healthy
            } else {
                KeyStatus::Invalid
            };
            update_key_status(db, numeric_id, status, Some("decryption failed")).await?;
            Ok(valid)
        }
        None => Ok(false),
    }
}

pub async fn touch_key(
    pool: &SqlitePool,
    id: &str,
    success: bool,
    _model: Option<&str>,
) -> Result<()> {
    let numeric_id = id
        .parse::<i64>()
        .map_err(|_| Error::InvalidRequest(format!("Invalid key id: {}", id)))?;
    let now = now_string();
    if success {
        sqlx::query(
            "UPDATE api_keys SET last_checked_at = ?, last_healthy_at = ?, status = 'healthy' WHERE id = ?",
        )
        .bind(&now)
        .bind(&now)
        .bind(numeric_id)
        .execute(pool)
        .await?;
    } else {
        sqlx::query("UPDATE api_keys SET last_checked_at = ? WHERE id = ?")
            .bind(&now)
            .bind(numeric_id)
            .execute(pool)
            .await?;
    }
    Ok(())
}

pub async fn key_models(db: &Database, key_id: i64) -> Result<Vec<ApiKeyModel>> {
    let row = get_key_row(db, key_id).await?;
    let Some(row) = row else {
        return Ok(Vec::new());
    };

    let scope: Option<Vec<String>> = row
        .model_scope_json
        .as_deref()
        .and_then(|json| serde_json::from_str(json).ok());

    let models = sqlx::query_as::<_, ModelRow>(
        "SELECT * FROM models WHERE platform = ? ORDER BY intelligence_rank ASC",
    )
    .bind(&row.platform)
    .fetch_all(db.pool())
    .await?;

    Ok(models
        .into_iter()
        .filter(|m| {
            scope
                .as_ref()
                .map(|ids| ids.iter().any(|id| id == &m.model_id))
                .unwrap_or(true)
        })
        .map(|m| ApiKeyModel {
            id: m.id,
            kind: "chat".to_string(),
            model_id: m.model_id,
            display_name: m.display_name,
            family: None,
        })
        .collect())
}

pub async fn key_cooldowns(db: &Database, key_id: i64) -> Result<Vec<ApiKeyCooldown>> {
    let now = now_ms();
    let rows = sqlx::query_as::<_, RateLimitCooldownRow>(
        "SELECT * FROM rate_limit_cooldowns WHERE key_id = ? AND expires_at_ms > ?",
    )
    .bind(key_id)
    .bind(now)
    .fetch_all(db.pool())
    .await?;

    Ok(rows
        .into_iter()
        .map(|row| ApiKeyCooldown {
            model_id: row.model_id,
            source: Some(row.source),
            expires_at_ms: row.expires_at_ms,
            remaining_ms: (row.expires_at_ms - now).max(0),
        })
        .collect())
}

// ── usage / analytics ───────────────────────────────────────────────────────

pub async fn get_usage_summary(pool: &SqlitePool) -> Result<serde_json::Value> {
    let row = sqlx::query(
        "SELECT COUNT(*) AS requests,
                COALESCE(SUM(input_tokens), 0) AS input_tokens,
                COALESCE(SUM(output_tokens), 0) AS output_tokens,
                COALESCE(SUM(input_tokens + output_tokens), 0) AS tokens,
                COALESCE(SUM(CASE WHEN status = 'success' THEN 1 ELSE 0 END), 0) AS success_count,
                COALESCE(SUM(CASE WHEN status <> 'success' THEN 1 ELSE 0 END), 0) AS error_count,
                COALESCE(AVG(latency_ms), 0.0) AS avg_latency_ms,
                COALESCE(SUM(
                    COALESCE(m.paid_input_per_m, 0.0) * input_tokens / 1000000.0 +
                    COALESCE(m.paid_output_per_m, 0.0) * output_tokens / 1000000.0
                ), 0.0) AS cost
         FROM requests r LEFT JOIN models m ON m.id = r.model_db_id",
    )
    .fetch_one(pool)
    .await?;

    let cost: f64 = row
        .try_get::<Option<f64>, _>("cost")
        .ok()
        .flatten()
        .unwrap_or(0.0);
    let avg_latency: f64 = row
        .try_get::<Option<f64>, _>("avg_latency_ms")
        .ok()
        .flatten()
        .unwrap_or(0.0);

    Ok(serde_json::json!({
        "requests": row.get::<i64, _>("requests"),
        "tokens": row.get::<i64, _>("tokens"),
        "input_tokens": row.get::<i64, _>("input_tokens"),
        "output_tokens": row.get::<i64, _>("output_tokens"),
        "success_count": row.get::<i64, _>("success_count"),
        "error_count": row.get::<i64, _>("error_count"),
        "avg_latency_ms": avg_latency,
        "cost_usd": cost,
    }))
}

pub async fn get_usage_breakdown(pool: &SqlitePool) -> Result<serde_json::Value> {
    let by_platform = sqlx::query(
        "SELECT platform,
                COUNT(*) AS requests,
                COALESCE(SUM(input_tokens + output_tokens), 0) AS tokens
         FROM requests GROUP BY platform ORDER BY requests DESC",
    )
    .fetch_all(pool)
    .await?;
    let by_model = sqlx::query(
        "SELECT model_id,
                COUNT(*) AS requests,
                COALESCE(SUM(input_tokens + output_tokens), 0) AS tokens
         FROM requests GROUP BY model_id ORDER BY requests DESC LIMIT 20",
    )
    .fetch_all(pool)
    .await?;

    let platforms: Vec<serde_json::Value> = by_platform
        .iter()
        .map(|row| {
            serde_json::json!({
                "platform": row.get::<String, _>("platform"),
                "requests": row.get::<i64, _>("requests"),
                "tokens": row.get::<i64, _>("tokens"),
            })
        })
        .collect();
    let models: Vec<serde_json::Value> = by_model
        .iter()
        .map(|row| {
            serde_json::json!({
                "model_id": row.get::<String, _>("model_id"),
                "requests": row.get::<i64, _>("requests"),
                "tokens": row.get::<i64, _>("tokens"),
            })
        })
        .collect();

    Ok(serde_json::json!({
        "by_platform": platforms,
        "by_model": models,
    }))
}

pub async fn get_hourly_usage(pool: &SqlitePool, limit: i64) -> Result<Vec<RequestHourlyRow>> {
    let rows = sqlx::query_as::<_, RequestHourlyRow>(
        "SELECT * FROM request_hourly ORDER BY hour DESC LIMIT ?",
    )
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

pub async fn refresh_hourly_usage(pool: &SqlitePool) -> Result<()> {
    sqlx::query(
        "INSERT INTO request_hourly (hour, total_requests, success_count, error_count, input_tokens, output_tokens)
         SELECT strftime('%Y-%m-%dT%H:00:00', created_at) AS hour,
                COUNT(*),
                SUM(CASE WHEN status = 'success' THEN 1 ELSE 0 END),
                SUM(CASE WHEN status <> 'success' THEN 1 ELSE 0 END),
                COALESCE(SUM(input_tokens), 0),
                COALESCE(SUM(output_tokens), 0)
         FROM requests
         WHERE created_at >= datetime('now', '-2 days')
         GROUP BY hour
         ON CONFLICT(hour) DO UPDATE SET
            total_requests = excluded.total_requests,
            success_count = excluded.success_count,
            error_count = excluded.error_count,
            input_tokens = excluded.input_tokens,
            output_tokens = excluded.output_tokens",
    )
    .execute(pool)
    .await?;
    Ok(())
}

// ── requests ────────────────────────────────────────────────────────────────

pub struct NewRequest<'a> {
    pub platform: &'a str,
    pub model_id: &'a str,
    pub key_id: Option<i64>,
    pub status: &'a str,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub latency_ms: i64,
    pub error: Option<&'a str>,
    pub requested_model: Option<&'a str>,
    pub ttfb_ms: Option<i64>,
    pub served_model: Option<&'a str>,
    pub model_db_id: Option<i64>,
    pub caller: Option<&'a str>,
    pub request_type: &'a str,
    pub media_model_db_id: Option<i64>,
    pub client_ip: Option<&'a str>,
    pub client_user_agent: Option<&'a str>,
    pub failure_attribution: Option<&'a str>,
}

pub async fn log_request(pool: &SqlitePool, request: &NewRequest<'_>) -> Result<i64> {
    let result = sqlx::query(
        "INSERT INTO requests (
            platform, model_id, key_id, status, input_tokens, output_tokens, latency_ms,
            error, requested_model, ttfb_ms, served_model, model_db_id, caller, request_type,
            media_model_db_id, client_ip, client_user_agent, failure_attribution
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(request.platform)
    .bind(request.model_id)
    .bind(request.key_id)
    .bind(request.status)
    .bind(request.input_tokens)
    .bind(request.output_tokens)
    .bind(request.latency_ms)
    .bind(request.error)
    .bind(request.requested_model)
    .bind(request.ttfb_ms)
    .bind(request.served_model)
    .bind(request.model_db_id)
    .bind(request.caller)
    .bind(request.request_type)
    .bind(request.media_model_db_id)
    .bind(request.client_ip)
    .bind(request.client_user_agent)
    .bind(request.failure_attribution)
    .execute(pool)
    .await?;
    Ok(result.last_insert_rowid())
}

pub async fn log_request_attempt(
    pool: &SqlitePool,
    request_id: i64,
    ordinal: i64,
    platform: &str,
    model_id: &str,
    key_ordinal: i64,
    outcome: &str,
    start_offset_ms: i64,
    duration_ms: i64,
    error_summary: Option<&str>,
    key_label: Option<&str>,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO request_attempts (
            request_id, ordinal, platform, model_id, key_ordinal, outcome,
            start_offset_ms, duration_ms, error_summary, key_label
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(request_id)
    .bind(ordinal)
    .bind(platform)
    .bind(model_id)
    .bind(key_ordinal)
    .bind(outcome)
    .bind(start_offset_ms)
    .bind(duration_ms)
    .bind(error_summary)
    .bind(key_label)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn list_requests(pool: &SqlitePool, limit: i64, offset: i64) -> Result<Vec<RequestRow>> {
    let rows =
        sqlx::query_as::<_, RequestRow>("SELECT * FROM requests ORDER BY id DESC LIMIT ? OFFSET ?")
            .bind(limit)
            .bind(offset)
            .fetch_all(pool)
            .await?;
    Ok(rows)
}

pub async fn list_request_attempts(
    pool: &SqlitePool,
    request_id: i64,
) -> Result<Vec<RequestAttemptRow>> {
    let rows = sqlx::query_as::<_, RequestAttemptRow>(
        "SELECT * FROM request_attempts WHERE request_id = ? ORDER BY ordinal ASC",
    )
    .bind(request_id)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

pub async fn count_requests(pool: &SqlitePool) -> Result<i64> {
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM requests")
        .fetch_one(pool)
        .await?;
    Ok(count)
}

// ── settings ────────────────────────────────────────────────────────────────

pub async fn get_setting(pool: &SqlitePool, key: &str) -> Result<Option<String>> {
    let value: Option<String> = sqlx::query_scalar("SELECT value FROM settings WHERE key = ?")
        .bind(key)
        .fetch_optional(pool)
        .await?;
    Ok(value)
}

pub async fn set_setting(pool: &SqlitePool, key: &str, value: &str) -> Result<()> {
    sqlx::query(
        "INSERT INTO settings (key, value) VALUES (?, ?)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(key)
    .bind(value)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn all_settings(pool: &SqlitePool) -> Result<std::collections::HashMap<String, String>> {
    let rows = sqlx::query_as::<_, SettingRow>("SELECT * FROM settings ORDER BY key")
        .fetch_all(pool)
        .await?;
    Ok(rows.into_iter().map(|row| (row.key, row.value)).collect())
}

// ── profiles ────────────────────────────────────────────────────────────────

pub async fn list_profiles(pool: &SqlitePool) -> Result<Vec<ProfileRow>> {
    let rows = sqlx::query_as::<_, ProfileRow>(
        "SELECT * FROM profiles ORDER BY is_favorite DESC, sort_order ASC, id ASC",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

pub async fn get_profile(pool: &SqlitePool, id: i64) -> Result<Option<ProfileRow>> {
    let row = sqlx::query_as::<_, ProfileRow>("SELECT * FROM profiles WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await?;
    Ok(row)
}

pub async fn create_profile(pool: &SqlitePool, name: &str, profile_type: &str) -> Result<i64> {
    let result = sqlx::query(
        "INSERT INTO profiles (name, type, sort_order) VALUES (?, ?,
            (SELECT COALESCE(MAX(sort_order), 0) + 1 FROM profiles))",
    )
    .bind(name)
    .bind(profile_type)
    .execute(pool)
    .await?;
    Ok(result.last_insert_rowid())
}

pub async fn delete_profile(pool: &SqlitePool, id: i64) -> Result<bool> {
    let result = sqlx::query("DELETE FROM profiles WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() > 0)
}

pub async fn list_profile_models(pool: &SqlitePool, profile_id: i64) -> Result<Vec<Model>> {
    let rows = sqlx::query_as::<_, ModelRow>(
        "SELECT m.* FROM models m
         JOIN profile_models pm ON pm.model_db_id = m.id
         WHERE pm.profile_id = ? AND pm.enabled = 1
         ORDER BY pm.priority ASC",
    )
    .bind(profile_id)
    .fetch_all(pool)
    .await?;
    Ok(rows.iter().map(model_from_row).collect())
}

pub async fn set_profile_models(
    pool: &SqlitePool,
    profile_id: i64,
    model_ids: &[i64],
) -> Result<()> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM profile_models WHERE profile_id = ?")
        .bind(profile_id)
        .execute(&mut *tx)
        .await?;
    for (index, model_id) in model_ids.iter().enumerate() {
        sqlx::query(
            "INSERT INTO profile_models (profile_id, model_db_id, priority, enabled)
             VALUES (?, ?, ?, 1)",
        )
        .bind(profile_id)
        .bind(model_id)
        .bind(index as i64)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

// ── fallback ────────────────────────────────────────────────────────────────

pub async fn list_fallback(pool: &SqlitePool) -> Result<Vec<FallbackEntry>> {
    let rows = sqlx::query_as::<_, FallbackConfigRow>(
        "SELECT * FROM fallback_config ORDER BY priority ASC",
    )
    .fetch_all(pool)
    .await?;

    let mut entries = Vec::with_capacity(rows.len());
    for row in rows {
        let model = sqlx::query_as::<_, ModelRow>("SELECT * FROM models WHERE id = ?")
            .bind(row.model_db_id)
            .fetch_optional(pool)
            .await?;
        if let Some(model) = model {
            entries.push(FallbackEntry {
                model_id: model.id,
                platform: parse_platform(&model.platform),
                display_name: model.display_name,
                intelligence_rank: model.intelligence_rank,
                speed_rank: model.speed_rank,
                priority: row.priority,
                enabled: row.enabled != 0,
                group_key: None,
                canonical_id: None,
                group_label: None,
            });
        }
    }
    Ok(entries)
}

pub async fn set_fallback(pool: &SqlitePool, model_ids: &[i64]) -> Result<()> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM fallback_config")
        .execute(&mut *tx)
        .await?;
    for (index, model_id) in model_ids.iter().enumerate() {
        sqlx::query(
            "INSERT INTO fallback_config (model_db_id, priority, enabled) VALUES (?, ?, 1)",
        )
        .bind(model_id)
        .bind(index as i64)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

// ── embeddings / media ──────────────────────────────────────────────────────

pub async fn list_embedding_models(pool: &SqlitePool) -> Result<Vec<EmbeddingModelRow>> {
    let rows = sqlx::query_as::<_, EmbeddingModelRow>(
        "SELECT * FROM embedding_models ORDER BY priority ASC, id ASC",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

pub async fn list_media_models(pool: &SqlitePool) -> Result<Vec<MediaModelRow>> {
    let rows = sqlx::query_as::<_, MediaModelRow>(
        "SELECT * FROM media_models ORDER BY priority ASC, id ASC",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

pub async fn list_search_engines(pool: &SqlitePool) -> Result<Vec<MediaModelRow>> {
    let rows = sqlx::query_as::<_, MediaModelRow>(
        "SELECT * FROM media_models WHERE modality = 'search' ORDER BY priority ASC, id ASC",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

pub async fn get_search_engine(pool: &SqlitePool, id: i64) -> Result<Option<MediaModelRow>> {
    let row = sqlx::query_as::<_, MediaModelRow>(
        "SELECT * FROM media_models WHERE id = ? AND modality = 'search'",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    Ok(row)
}

pub async fn update_search_engine(
    pool: &SqlitePool,
    id: i64,
    enabled: Option<bool>,
    priority: Option<i64>,
) -> Result<bool> {
    let result = sqlx::query(
        "UPDATE media_models SET
            enabled = COALESCE(?, enabled),
            priority = COALESCE(?, priority)
         WHERE id = ? AND modality = 'search'",
    )
    .bind(enabled.map(|v| if v { 1 } else { 0 }))
    .bind(priority)
    .bind(id)
    .execute(pool)
    .await?;
    Ok(result.rows_affected() > 0)
}

pub async fn list_decision_models(pool: &SqlitePool) -> Result<Vec<MediaModelRow>> {
    let rows = sqlx::query_as::<_, MediaModelRow>(
        "SELECT * FROM media_models WHERE modality = 'decision' ORDER BY priority ASC, id ASC",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

pub async fn get_decision_model(pool: &SqlitePool, id: i64) -> Result<Option<MediaModelRow>> {
    let row = sqlx::query_as::<_, MediaModelRow>(
        "SELECT * FROM media_models WHERE id = ? AND modality = 'decision'",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    Ok(row)
}

pub async fn update_decision_model(pool: &SqlitePool, id: i64, enabled: bool) -> Result<bool> {
    let result =
        sqlx::query("UPDATE media_models SET enabled = ? WHERE id = ? AND modality = 'decision'")
            .bind(if enabled { 1 } else { 0 })
            .bind(id)
            .execute(pool)
            .await?;
    Ok(result.rows_affected() > 0)
}

/// A decrypted credential candidate for the decision chain.
pub struct CandidateKey {
    pub id: i64,
    pub secret: String,
    pub base_url: Option<String>,
    pub monthly_request_cap: i64,
    pub monthly_token_cap: i64,
}

/// Per-key model scope: an optional JSON array of model ids the key serves.
/// A missing, empty, or corrupt scope means the key serves everything.
fn key_scope_allows(json: Option<&str>, model_id: &str) -> bool {
    let Some(json) = json else {
        return true;
    };
    let Ok(parsed) = serde_json::from_str::<serde_json::Value>(json) else {
        return true;
    };
    let Some(arr) = parsed.as_array() else {
        return true;
    };
    let ids: Vec<&str> = arr
        .iter()
        .filter_map(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .collect();
    ids.is_empty() || ids.contains(&model_id)
}

/// Decrypted usable keys for one decision row, in random order like the
/// original credential reservation. A custom row is bound to its endpoint key
/// plus any sibling custom key sharing the same base URL; every other row
/// draws from all usable keys of its platform.
pub async fn decision_candidate_keys(
    db: &Database,
    platform: &str,
    key_id: Option<i64>,
    model_id: &str,
) -> Result<Vec<CandidateKey>> {
    let custom = platform == "custom" && key_id.is_some();
    let rows = if custom {
        let key_id = key_id.unwrap();
        sqlx::query_as::<_, ApiKeyRow>(
            "SELECT * FROM api_keys
             WHERE (id = ? OR (platform = 'custom' AND base_url IS NOT NULL AND base_url <> ''
                    AND base_url = (SELECT base_url FROM api_keys WHERE id = ? AND platform = 'custom')))
               AND enabled = 1 AND status IN ('healthy', 'unknown') ORDER BY RANDOM()",
        )
        .bind(key_id)
        .bind(key_id)
        .fetch_all(db.pool())
        .await?
    } else if let Some(key_id) = key_id {
        sqlx::query_as::<_, ApiKeyRow>(
            "SELECT * FROM api_keys WHERE id = ?
               AND enabled = 1 AND status IN ('healthy', 'unknown') ORDER BY RANDOM()",
        )
        .bind(key_id)
        .fetch_all(db.pool())
        .await?
    } else {
        sqlx::query_as::<_, ApiKeyRow>(
            "SELECT * FROM api_keys WHERE platform = ?
               AND enabled = 1 AND status IN ('healthy', 'unknown') ORDER BY RANDOM()",
        )
        .bind(platform)
        .fetch_all(db.pool())
        .await?
    };
    let mut out = Vec::new();
    for row in rows {
        if custom && !key_scope_allows(row.model_scope_json.as_deref(), model_id) {
            continue;
        }
        let secret = match decrypt_key_row(&row, db) {
            Ok(secret) => secret,
            Err(_) => continue,
        };
        out.push(CandidateKey {
            id: row.id,
            secret,
            base_url: row.base_url.clone(),
            monthly_request_cap: row.monthly_request_cap,
            monthly_token_cap: row.monthly_token_cap,
        });
    }
    Ok(out)
}

/// (platform, model_id, ok decisions this month) for the decision dashboard.
pub async fn decision_month_counts_by_model(
    pool: &SqlitePool,
) -> Result<Vec<(String, String, i64)>> {
    let rows: Vec<(String, String, i64)> = sqlx::query_as(
        "SELECT platform, model_id, COUNT(*) FROM decision_requests
         WHERE status = 'ok' AND created_at >= datetime('now', 'start of month')
         GROUP BY platform, model_id",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

/// Settle one successful decision straight into the monthly ledger. Decisions
/// log to `decision_requests`, not `requests`, so the `requests` trigger never
/// sees them and the spend is recorded here instead.
pub async fn record_monthly_usage(pool: &SqlitePool, key_id: i64, tokens: i64) -> Result<()> {
    let month = chrono::Utc::now().format("%Y-%m").to_string();
    sqlx::query(
        "INSERT INTO key_monthly_usage (key_id, month, requests, tokens)
         VALUES (?, ?, 1, MAX(0, ?))
         ON CONFLICT(key_id, month) DO UPDATE SET
            requests = requests + 1,
            tokens = tokens + excluded.tokens",
    )
    .bind(key_id)
    .bind(month)
    .bind(tokens)
    .execute(pool)
    .await?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub async fn insert_media_model(
    pool: &SqlitePool,
    platform: &str,
    model_id: &str,
    display_name: &str,
    modality: &str,
    enabled: bool,
    quota_label: &str,
    key_id: Option<i64>,
    meta_json: Option<&str>,
    source: &str,
) -> Result<i64> {
    let result = sqlx::query(
        "INSERT INTO media_models (
            platform, model_id, display_name, modality, priority, enabled,
            quota_label, key_id, meta_json, endpoint_scope, source
         ) VALUES (?, ?, ?, ?, (SELECT COALESCE(MAX(priority), 0) + 1 FROM media_models),
                   ?, ?, ?, ?, '', ?)",
    )
    .bind(platform)
    .bind(model_id)
    .bind(display_name)
    .bind(modality)
    .bind(if enabled { 1 } else { 0 })
    .bind(quota_label)
    .bind(key_id)
    .bind(meta_json)
    .bind(source)
    .execute(pool)
    .await?;
    Ok(result.last_insert_rowid())
}

#[allow(clippy::too_many_arguments)]
pub async fn insert_embedding_model(
    pool: &SqlitePool,
    family: &str,
    platform: &str,
    model_id: &str,
    display_name: &str,
    dimensions: i64,
    max_input_tokens: Option<i64>,
    enabled: bool,
    quota_label: &str,
    key_id: Option<i64>,
    rpm_limit: Option<i64>,
    rpd_limit: Option<i64>,
    tpm_limit: Option<i64>,
    tpd_limit: Option<i64>,
    input_type: Option<&str>,
    source: &str,
) -> Result<i64> {
    let result = sqlx::query(
        "INSERT INTO embedding_models (
            family, platform, model_id, display_name, dimensions, max_input_tokens,
            priority, enabled, quota_label, key_id, rpm_limit, rpd_limit, tpm_limit,
            tpd_limit, input_type, source
         ) VALUES (?, ?, ?, ?, ?, ?,
                   (SELECT COALESCE(MAX(priority), 0) + 1 FROM embedding_models),
                   ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(family)
    .bind(platform)
    .bind(model_id)
    .bind(display_name)
    .bind(dimensions)
    .bind(max_input_tokens)
    .bind(if enabled { 1 } else { 0 })
    .bind(quota_label)
    .bind(key_id)
    .bind(rpm_limit)
    .bind(rpd_limit)
    .bind(tpm_limit)
    .bind(tpd_limit)
    .bind(input_type)
    .bind(source)
    .execute(pool)
    .await?;
    Ok(result.last_insert_rowid())
}

pub async fn count_key_references(pool: &SqlitePool, key_id: i64) -> Result<i64> {
    let count: i64 = sqlx::query_scalar(
        "SELECT (SELECT COUNT(*) FROM media_models WHERE key_id = ?)
              + (SELECT COUNT(*) FROM embedding_models WHERE key_id = ?)
              + (SELECT COUNT(*) FROM models WHERE key_id = ?)",
    )
    .bind(key_id)
    .bind(key_id)
    .bind(key_id)
    .fetch_one(pool)
    .await?;
    Ok(count)
}

pub async fn update_media_model_enabled(pool: &SqlitePool, id: i64, enabled: bool) -> Result<bool> {
    let result = sqlx::query("UPDATE media_models SET enabled = ? WHERE id = ?")
        .bind(if enabled { 1 } else { 0 })
        .bind(id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() > 0)
}

pub async fn delete_media_model(pool: &SqlitePool, id: i64) -> Result<bool> {
    let result = sqlx::query("DELETE FROM media_models WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() > 0)
}

pub async fn update_embedding_model(
    pool: &SqlitePool,
    id: i64,
    priority: Option<i64>,
    enabled: Option<bool>,
) -> Result<bool> {
    let result = sqlx::query(
        "UPDATE embedding_models SET
            priority = COALESCE(?, priority),
            enabled = COALESCE(?, enabled)
         WHERE id = ?",
    )
    .bind(priority)
    .bind(enabled.map(|v| if v { 1 } else { 0 }))
    .bind(id)
    .execute(pool)
    .await?;
    Ok(result.rows_affected() > 0)
}

pub async fn delete_embedding_model(pool: &SqlitePool, id: i64) -> Result<bool> {
    let result = sqlx::query("DELETE FROM embedding_models WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() > 0)
}

/// (media_model_db_id, requests_today, requests_month) for successful requests.
pub async fn media_usage_counts(pool: &SqlitePool) -> Result<Vec<(i64, i64, i64)>> {
    let rows: Vec<(i64, i64, i64)> = sqlx::query_as(
        "SELECT media_model_db_id,
                SUM(CASE WHEN created_at >= datetime('now','start of day') THEN 1 ELSE 0 END),
                COUNT(*)
         FROM requests
         WHERE status = 'success' AND media_model_db_id IS NOT NULL
         GROUP BY media_model_db_id",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

/// (platform, model_id, requests_today, requests_month) for successful media requests.
pub async fn media_usage_by_model(pool: &SqlitePool) -> Result<Vec<(String, String, i64, i64)>> {
    let rows: Vec<(String, String, i64, i64)> = sqlx::query_as(
        "SELECT platform, model_id,
                SUM(CASE WHEN created_at >= datetime('now','start of day') THEN 1 ELSE 0 END),
                COUNT(*)
         FROM requests
         WHERE status = 'success' AND request_type IN ('image','video','audio','transcription','rerank')
         GROUP BY platform, model_id",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

pub async fn decision_month_counts(pool: &SqlitePool) -> Result<Vec<(String, i64)>> {
    let rows: Vec<(String, i64)> = sqlx::query_as(
        "SELECT model_id, COUNT(*) FROM decision_requests
         WHERE status = 'ok' AND created_at >= datetime('now','start of month')
         GROUP BY model_id",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

/// (platform, model_id, requests_today, requests_month) for embedding requests.
pub async fn embedding_usage_counts(pool: &SqlitePool) -> Result<Vec<(String, String, i64, i64)>> {
    let rows: Vec<(String, String, i64, i64)> = sqlx::query_as(
        "SELECT platform, model_id,
                SUM(CASE WHEN created_at >= datetime('now','start of day') THEN 1 ELSE 0 END),
                COUNT(*)
         FROM requests
         WHERE status = 'success' AND request_type = 'embedding'
         GROUP BY platform, model_id",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

pub async fn search_month_counts(pool: &SqlitePool) -> Result<Vec<(String, String, i64)>> {
    let rows: Vec<(String, String, i64)> = sqlx::query_as(
        "SELECT platform, engine_id, COUNT(*) FROM search_requests
         WHERE status = 'ok' AND created_at >= datetime('now', 'start of month')
         GROUP BY platform, engine_id",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

// ── cooldowns / probes ──────────────────────────────────────────────────────

pub async fn set_cooldown(
    pool: &SqlitePool,
    platform: &str,
    model_id: &str,
    key_id: i64,
    expires_at_ms: i64,
    source: &str,
) -> Result<()> {
    let now = now_ms();
    sqlx::query(
        "INSERT INTO rate_limit_cooldowns (platform, model_id, key_id, expires_at_ms, source, set_at_ms)
         VALUES (?, ?, ?, ?, ?, ?)
         ON CONFLICT(platform, model_id, key_id) DO UPDATE SET
            expires_at_ms = excluded.expires_at_ms,
            source = excluded.source,
            set_at_ms = excluded.set_at_ms",
    )
    .bind(platform)
    .bind(model_id)
    .bind(key_id)
    .bind(expires_at_ms)
    .bind(source)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn list_active_cooldowns(pool: &SqlitePool) -> Result<Vec<RateLimitCooldownRow>> {
    let now = now_ms();
    let rows = sqlx::query_as::<_, RateLimitCooldownRow>(
        "SELECT * FROM rate_limit_cooldowns WHERE expires_at_ms > ? ORDER BY expires_at_ms ASC",
    )
    .bind(now)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

pub async fn clear_cooldown(
    pool: &SqlitePool,
    platform: &str,
    model_id: &str,
    key_id: i64,
) -> Result<bool> {
    let result = sqlx::query(
        "DELETE FROM rate_limit_cooldowns WHERE platform = ? AND model_id = ? AND key_id = ?",
    )
    .bind(platform)
    .bind(model_id)
    .bind(key_id)
    .execute(pool)
    .await?;
    Ok(result.rows_affected() > 0)
}

pub async fn list_model_probe_status(pool: &SqlitePool) -> Result<Vec<ModelProbeStatusRow>> {
    let rows = sqlx::query_as::<_, ModelProbeStatusRow>(
        "SELECT * FROM model_probe_status ORDER BY last_probed_at DESC",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

// ── monthly usage ───────────────────────────────────────────────────────────

pub async fn key_monthly_usage(
    pool: &SqlitePool,
    key_id: i64,
) -> Result<Option<KeyMonthlyUsageRow>> {
    let month = chrono::Utc::now().format("%Y-%m").to_string();
    let row = sqlx::query_as::<_, KeyMonthlyUsageRow>(
        "SELECT * FROM key_monthly_usage WHERE key_id = ? AND month = ?",
    )
    .bind(key_id)
    .bind(&month)
    .fetch_optional(pool)
    .await?;
    Ok(row)
}

pub async fn model_monthly_usage(pool: &SqlitePool) -> Result<Vec<ModelMonthlyUsageRow>> {
    let month = chrono::Utc::now().format("%Y-%m").to_string();
    let rows = sqlx::query_as::<_, ModelMonthlyUsageRow>(
        "SELECT * FROM model_monthly_usage WHERE month = ? ORDER BY tokens DESC",
    )
    .bind(&month)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

pub async fn monthly_usage_for_key(pool: &SqlitePool, key_id: i64) -> Result<Option<MonthlyUsage>> {
    Ok(key_monthly_usage(pool, key_id).await?.map(|row| {
        let resets_at = format!(
            "{}-01T00:00:00Z",
            (chrono::Utc::now() + chrono::Duration::days(31)).format("%Y-%m")
        );
        MonthlyUsage {
            requests: row.requests,
            tokens: row.tokens,
            resets_at,
        }
    }))
}

// ── search / decision requests ──────────────────────────────────────────────

pub async fn log_search_request(
    pool: &SqlitePool,
    engine_id: &str,
    platform: &str,
    key_id: Option<i64>,
    status: &str,
    latency_ms: i64,
    result_count: i64,
    error: Option<&str>,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO search_requests (engine_id, platform, key_id, status, latency_ms, result_count, error)
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(engine_id)
    .bind(platform)
    .bind(key_id)
    .bind(status)
    .bind(latency_ms)
    .bind(result_count)
    .bind(error)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn log_decision_request(
    pool: &SqlitePool,
    model_id: &str,
    platform: &str,
    key_id: Option<i64>,
    status: &str,
    latency_ms: i64,
    question_count: i64,
    input_tokens: i64,
    error: Option<&str>,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO decision_requests (model_id, platform, key_id, status, latency_ms, question_count, input_tokens, error)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(model_id)
    .bind(platform)
    .bind(key_id)
    .bind(status)
    .bind(latency_ms)
    .bind(question_count)
    .bind(input_tokens)
    .bind(error)
    .execute(pool)
    .await?;
    Ok(())
}

// ── server logs ─────────────────────────────────────────────────────────────

pub async fn log_server_event(
    pool: &SqlitePool,
    level: &str,
    source: Option<&str>,
    provider: Option<&str>,
    model: Option<&str>,
    event: Option<&str>,
    request_id: Option<&str>,
    message: &str,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO server_logs (level, source, provider, model, event, request_id, message, created_at_ms)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(level)
    .bind(source)
    .bind(provider)
    .bind(model)
    .bind(event)
    .bind(request_id)
    .bind(message)
    .bind(now_ms())
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn list_server_logs(pool: &SqlitePool, limit: i64) -> Result<Vec<ServerLogRow>> {
    let rows =
        sqlx::query_as::<_, ServerLogRow>("SELECT * FROM server_logs ORDER BY id DESC LIMIT ?")
            .bind(limit)
            .fetch_all(pool)
            .await?;
    Ok(rows)
}

// ── response cache ──────────────────────────────────────────────────────────

pub async fn get_cached_response(
    pool: &SqlitePool,
    cache_key: &str,
) -> Result<Option<ResponseCacheRow>> {
    let now = now_ms();
    let row = sqlx::query_as::<_, ResponseCacheRow>(
        "SELECT * FROM response_cache WHERE cache_key = ? AND expires_at_ms > ?",
    )
    .bind(cache_key)
    .bind(now)
    .fetch_optional(pool)
    .await?;

    if row.is_some() {
        sqlx::query(
            "UPDATE response_cache SET hit_count = hit_count + 1, last_hit_at_ms = ? WHERE cache_key = ?",
        )
        .bind(now)
        .bind(cache_key)
        .execute(pool)
        .await?;
    }
    Ok(row)
}

pub async fn put_cached_response(
    pool: &SqlitePool,
    cache_key: &str,
    body_json: &str,
    platform: &str,
    model_id: &str,
    key_id: Option<i64>,
    prompt_tokens: i64,
    completion_tokens: i64,
    ttl_ms: i64,
) -> Result<()> {
    let now = now_ms();
    sqlx::query(
        "INSERT INTO response_cache (
            cache_key, body_json, platform, model_id, key_id, prompt_tokens,
            completion_tokens, created_at_ms, expires_at_ms
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
        ON CONFLICT(cache_key) DO UPDATE SET
            body_json = excluded.body_json,
            created_at_ms = excluded.created_at_ms,
            expires_at_ms = excluded.expires_at_ms",
    )
    .bind(cache_key)
    .bind(body_json)
    .bind(platform)
    .bind(model_id)
    .bind(key_id)
    .bind(prompt_tokens)
    .bind(completion_tokens)
    .bind(now)
    .bind(now + ttl_ms)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn purge_expired_cache(pool: &SqlitePool) -> Result<u64> {
    let result = sqlx::query("DELETE FROM response_cache WHERE expires_at_ms <= ?")
        .bind(now_ms())
        .execute(pool)
        .await?;
    Ok(result.rows_affected())
}

// ── backups ─────────────────────────────────────────────────────────────────

pub async fn record_backup(
    pool: &SqlitePool,
    filename: &str,
    filepath: Option<&str>,
    filesize: i64,
    is_full: bool,
    source: &str,
    tables_json: &str,
) -> Result<i64> {
    let result = sqlx::query(
        "INSERT INTO backups (filename, filepath, filesize, is_full, source, created_at, tables_json)
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(filename)
    .bind(filepath)
    .bind(filesize)
    .bind(is_full as i64)
    .bind(source)
    .bind(now_string())
    .bind(tables_json)
    .execute(pool)
    .await?;
    Ok(result.last_insert_rowid())
}

pub async fn list_backups(pool: &SqlitePool) -> Result<Vec<BackupRow>> {
    let rows = sqlx::query_as::<_, BackupRow>("SELECT * FROM backups ORDER BY id DESC")
        .fetch_all(pool)
        .await?;
    Ok(rows)
}

// ── Database convenience methods ────────────────────────────────────────────

impl Database {
    pub async fn list_models(&self) -> Result<Vec<Model>> {
        list_models(self.pool()).await
    }

    pub async fn get_model(&self, id: &str) -> Result<Option<Model>> {
        get_model(self.pool(), id).await
    }

    pub async fn upsert_model(&self, model: &Model) -> Result<()> {
        upsert_model(self.pool(), model).await
    }

    pub async fn delete_model(&self, id: &str) -> Result<bool> {
        delete_model(self.pool(), id).await
    }

    pub async fn count_models(&self) -> Result<i64> {
        count_models(self.pool()).await
    }

    pub async fn add_key(
        &self,
        platform: &str,
        label: &str,
        secret: &str,
        base_url: Option<&str>,
    ) -> Result<i64> {
        add_key(self, platform, label, secret, base_url).await
    }

    pub async fn active_key_for_platform(
        &self,
        platform: &str,
    ) -> Result<Option<(i64, String, Option<String>)>> {
        active_key_for_platform(self, platform).await
    }

    pub async fn list_keys(&self) -> Result<Vec<ApiKey>> {
        list_keys(self).await
    }

    pub async fn reveal_key(&self, id: i64) -> Result<Option<String>> {
        reveal_key(self, id).await
    }

    pub async fn delete_key(&self, id: &str) -> Result<bool> {
        delete_key(self.pool(), id).await
    }

    pub async fn test_key(&self, id: &str) -> Result<bool> {
        test_key(self, id).await
    }

    pub async fn touch_key(&self, id: &str, success: bool, model: Option<&str>) -> Result<()> {
        touch_key(self.pool(), id, success, model).await
    }

    pub async fn get_usage_summary(&self) -> Result<serde_json::Value> {
        get_usage_summary(self.pool()).await
    }

    pub async fn get_usage_breakdown(&self) -> Result<serde_json::Value> {
        get_usage_breakdown(self.pool()).await
    }

    pub async fn get_setting(&self, key: &str) -> Result<Option<String>> {
        get_setting(self.pool(), key).await
    }

    pub async fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        set_setting(self.pool(), key, value).await
    }

    pub async fn all_settings(&self) -> Result<std::collections::HashMap<String, String>> {
        all_settings(self.pool()).await
    }

    pub async fn list_profiles(&self) -> Result<Vec<ProfileRow>> {
        list_profiles(self.pool()).await
    }

    pub async fn list_fallback(&self) -> Result<Vec<FallbackEntry>> {
        list_fallback(self.pool()).await
    }

    pub async fn set_fallback(&self, model_ids: &[i64]) -> Result<()> {
        set_fallback(self.pool(), model_ids).await
    }

    pub async fn list_embedding_models(&self) -> Result<Vec<EmbeddingModelRow>> {
        list_embedding_models(self.pool()).await
    }

    pub async fn list_media_models(&self) -> Result<Vec<MediaModelRow>> {
        list_media_models(self.pool()).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use exollmapi_core::wire::Model as WireModel;

    async fn setup() -> Database {
        let db = Database::new_in_memory().await.unwrap();
        crate::run_migrations(db.pool()).await.unwrap();
        db
    }

    fn sample_model() -> WireModel {
        WireModel {
            id: 0,
            platform: Platform::Google,
            model_id: "gpt-test".into(),
            display_name: "GPT Test".into(),
            intelligence_rank: 1,
            speed_rank: 1,
            size_label: "large".into(),
            rpm_limit: Some(60),
            rpd_limit: None,
            tpm_limit: None,
            tpd_limit: None,
            monthly_token_budget: String::new(),
            context_window: Some(128_000),
            enabled: true,
            supports_vision: true,
            supports_tools: true,
            source: Some("catalog".into()),
            key_id: None,
            endpoint_scope: None,
        }
    }

    #[tokio::test]
    async fn test_add_list_delete_key() {
        let db = setup().await;
        let id = db
            .add_key("google", "test", "sk-secret-value", None)
            .await
            .unwrap();
        let keys = db.list_keys().await.unwrap();
        assert_eq!(keys.len(), 1);
        assert_eq!(keys[0].platform, Platform::Google);
        assert_eq!(keys[0].masked_key, "sk-s...alue");
        assert!(db.reveal_key(id).await.unwrap().unwrap() == "sk-secret-value");

        assert!(db.delete_key(&id.to_string()).await.unwrap());
        assert_eq!(db.list_keys().await.unwrap().len(), 0);
    }

    #[tokio::test]
    async fn test_models_upsert() {
        let db = setup().await;
        db.upsert_model(&sample_model()).await.unwrap();
        db.upsert_model(&sample_model()).await.unwrap();

        assert_eq!(db.count_models().await.unwrap(), 1);
        let found = db.get_model("gpt-test").await.unwrap().unwrap();
        assert_eq!(found.model_id, "gpt-test");
        assert_eq!(found.platform, Platform::Google);
        assert!(found.supports_vision);

        let by_id = db.get_model(&found.id.to_string()).await.unwrap().unwrap();
        assert_eq!(by_id.id, found.id);
    }

    #[tokio::test]
    async fn test_usage_summary() {
        let db = setup().await;
        let model = sample_model();
        db.upsert_model(&model).await.unwrap();
        let model = db.get_model("gpt-test").await.unwrap().unwrap();
        let key_id = db
            .add_key("google", "test", "sk-secret", None)
            .await
            .unwrap();

        log_request(
            db.pool(),
            &NewRequest {
                platform: "google",
                model_id: "gpt-test",
                key_id: Some(key_id),
                status: "success",
                input_tokens: 10,
                output_tokens: 5,
                latency_ms: 120,
                error: None,
                requested_model: Some("gpt-test"),
                ttfb_ms: Some(50),
                served_model: Some("gpt-test"),
                model_db_id: Some(model.id),
                caller: Some("test"),
                request_type: "chat",
                media_model_db_id: None,
                client_ip: None,
                client_user_agent: None,
                failure_attribution: None,
            },
        )
        .await
        .unwrap();

        let summary = db.get_usage_summary().await.unwrap();
        assert_eq!(summary["requests"], 1);
        assert_eq!(summary["tokens"], 15);
        assert_eq!(summary["success_count"], 1);

        let monthly = key_monthly_usage(db.pool(), key_id).await.unwrap().unwrap();
        assert_eq!(monthly.requests, 1);
        assert_eq!(monthly.tokens, 15);
    }

    #[tokio::test]
    async fn test_settings_roundtrip() {
        let db = setup().await;
        assert!(db.get_setting("theme").await.unwrap().is_none());
        db.set_setting("theme", "dark").await.unwrap();
        assert_eq!(db.get_setting("theme").await.unwrap().unwrap(), "dark");
        db.set_setting("theme", "light").await.unwrap();
        assert_eq!(db.get_setting("theme").await.unwrap().unwrap(), "light");
    }

    #[tokio::test]
    async fn test_fallback_roundtrip() {
        let db = setup().await;
        db.upsert_model(&sample_model()).await.unwrap();
        let model = db.get_model("gpt-test").await.unwrap().unwrap();
        db.set_fallback(&[model.id]).await.unwrap();
        let entries = db.list_fallback().await.unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].model_id, model.id);
    }
}
