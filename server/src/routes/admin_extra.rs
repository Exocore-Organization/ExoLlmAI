//! Remaining dashboard/admin surfaces: auth, client profiles, conversations,
//! backups, cache, compression, free-tier, premium, update, URL tokens,
//! analytics extras, key/model/health/settings extras.

use crate::state::AppState;
use axum::{
    Json, Router,
    body::Body,
    extract::{Multipart, Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{delete, get, patch, post, put},
};
use exollmapi_core::crypto::{
    EncryptedData, decrypt_string, encrypt_string, hash_password, verify_password,
};
use exollmapi_db::repository;
use exollmapi_db::schema::{ClientProfileRow, PlaygroundConversationRow, RequestRow, UserRow};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/auth/status", get(auth_status))
        .route("/api/auth/setup", post(auth_setup))
        .route("/api/auth/login", post(auth_login))
        .route("/api/auth/logout", post(auth_logout))
        .route("/api/auth/me", get(auth_me))
        .route("/api/auth/change-email", post(auth_change_email))
        .route("/api/auth/change-password", post(auth_change_password))
        .route("/api/auth/forgot-password", post(auth_forgot_password))
        .route("/api/auth/reset-password", post(auth_reset_password))
        .route("/api/auth/desktop-session", post(auth_desktop_session))
        .route("/api/auth/oidc/login", get(oidc_disabled))
        .route("/api/auth/oidc/callback", get(oidc_disabled))
        .route("/api/auth/oidc/exchange", post(oidc_disabled))
        .route("/api/auth/oidc/reauth/start", post(oidc_disabled))
        .route(
            "/api/client-profiles",
            get(list_client_profiles).post(create_client_profile),
        )
        .route(
            "/api/client-profiles/:id",
            patch(patch_client_profile).delete(delete_client_profile),
        )
        .route(
            "/api/client-profiles/:id/rotate",
            post(rotate_client_profile),
        )
        .route(
            "/api/conversations",
            get(list_conversations).post(create_conversation),
        )
        .route(
            "/api/conversations/:id",
            get(get_conversation)
                .put(update_conversation)
                .delete(delete_conversation),
        )
        .route("/api/logs/clear", post(clear_logs))
        .route("/api/fallback/quota-forecast", get(fallback_quota_forecast))
        .route(
            "/api/fallback/routing",
            get(get_fallback_routing).put(put_fallback_routing),
        )
        .route(
            "/api/fallback/penalty-inspector",
            get(penalty_inspector).delete(clear_penalty_inspector),
        )
        .route("/api/fallback/token-usage", get(fallback_token_usage))
        .route(
            "/api/fallback/rate-limit-usage",
            get(fallback_rate_limit_usage),
        )
        .route("/api/fallback/sort/:preset", post(fallback_sort))
        .route(
            "/api/profiles/active",
            get(get_active_profile).post(set_active_profile),
        )
        .route("/api/profiles/:id/reorder", put(reorder_profile))
        .route("/api/profiles/:id/reset", post(reset_profile))
        .route("/api/profiles/:id/sort/:preset", post(sort_profile))
        .route("/api/profiles/:id", put(update_profile))
        .route("/api/backups/tables", get(backup_tables))
        .route(
            "/api/backups/schedule",
            get(get_backup_schedule).put(put_backup_schedule),
        )
        .route("/api/backups", get(list_backups).post(create_backup))
        .route("/api/backups/:id/download", get(download_backup))
        .route("/api/backups/:id/restore", post(restore_backup))
        .route("/api/backups/:id", delete(delete_backup))
        .route("/api/cache/stats", get(cache_stats))
        .route("/api/cache/config", put(cache_config))
        .route("/api/cache", delete(clear_cache))
        .route("/api/compression/stats", get(compression_stats))
        .route("/api/compression/preview", post(compression_preview))
        .route("/api/free-tier", get(free_tier))
        .route("/api/premium", get(premium_status))
        .route(
            "/api/premium/key",
            post(premium_set_key).delete(premium_delete_key),
        )
        .route("/api/premium/sync", post(premium_sync))
        .route("/api/premium/portal", post(premium_portal))
        .route("/api/update/release", get(update_release))
        .route("/api/update/check", get(update_check))
        .route("/api/update/status", get(update_status))
        .route("/api/update/apply", post(update_apply))
        .route("/api/analytics/search", get(analytics_search))
        .route("/api/analytics/by-client", get(analytics_by_client))
        .route("/api/analytics/by-key", get(analytics_by_key))
        .route("/api/analytics/timeline", get(analytics_timeline))
        .route(
            "/api/analytics/error-distribution",
            get(analytics_error_distribution),
        )
        .route("/api/analytics/errors", get(analytics_errors))
        .route("/api/analytics/requests/:id", get(analytics_request_detail))
        .route("/api/keys/export", get(export_keys))
        .route("/api/keys/keyless-available", get(keyless_available))
        .route("/api/keys/keyless-available/enable", post(keyless_enable))
        .route("/api/keys/keyless-available/dismiss", post(keyless_dismiss))
        .route("/api/keys/custom/probe", post(custom_probe))
        .route(
            "/api/keys/custom/discover-models",
            post(custom_discover_models),
        )
        .route("/api/keys/custom", post(custom_add_key))
        .route("/api/keys/:id/cooldowns", delete(clear_key_cooldowns))
        .route(
            "/api/keys/:id/cooldowns/checkin",
            delete(clear_key_cooldowns),
        )
        .route("/api/keys/platform/:platform", patch(patch_platform_keys))
        .route("/api/keys/:id", patch(patch_key))
        .route("/api/keys/import", post(import_keys))
        .route("/api/keys/preview", post(preview_keys))
        .route("/api/keys/import-selected", post(import_selected_keys))
        .route(
            "/api/keys/discovered-models",
            post(register_discovered_models),
        )
        .route("/api/models/custom/:id", delete(delete_custom_model))
        .route("/api/models/:id/test", post(test_model))
        .route("/api/health/quota/:keyId", post(health_quota))
        .route("/api/health/probe-models", post(health_probe_models))
        .route("/api/settings/version", get(settings_version))
        .route(
            "/api/settings/update-check",
            get(get_update_check).put(put_update_check),
        )
        .route(
            "/api/settings/system-date",
            get(get_system_date).put(put_system_date),
        )
        .route(
            "/api/settings/compression",
            get(get_compression).put(put_compression),
        )
        .route("/api/settings/unify", get(get_unify).put(put_unify))
        .route("/api/settings/fusion", get(get_fusion).put(put_fusion))
        .route(
            "/api/settings/enable-mcp",
            get(get_enable_mcp).put(put_enable_mcp),
        )
        .route(
            "/api/settings/anthropic-map",
            get(get_anthropic_map).put(put_anthropic_map),
        )
        .route(
            "/api/settings/gemini-map",
            get(get_gemini_map).put(put_gemini_map),
        )
        .route(
            "/api/settings/agent-compatibility",
            get(get_agent_compat).put(put_agent_compat),
        )
        .route(
            "/api/settings/url-tokens",
            get(get_url_tokens).post(create_url_token),
        )
        .route("/api/settings/url-tokens/:id", delete(delete_url_token))
        .route(
            "/api/settings/output-limit",
            get(get_output_limit).put(put_output_limit),
        )
        .route(
            "/api/settings/min-context-window",
            get(get_min_context).put(put_min_context),
        )
        .route(
            "/api/settings/guardrails",
            get(get_guardrails).put(put_guardrails),
        )
        .route(
            "/api/settings/headroom",
            get(get_headroom).put(put_headroom),
        )
        .route(
            "/api/settings/task-weight-share",
            get(get_task_weight).put(put_task_weight),
        )
        .route(
            "/api/settings/min-reliability-floor",
            get(get_reliability).put(put_reliability),
        )
        .route(
            "/api/settings/provider-moment-attribution",
            get(get_moment_attr).put(put_moment_attr),
        )
        .route("/api/settings/api-key", get(get_unified_key))
        .route(
            "/api/settings/api-key/regenerate",
            post(regenerate_unified_key),
        )
        .route("/api/settings/proxy", get(get_proxy).put(put_proxy))
        .route("/api/settings/proxy/test", post(test_proxy))
        .route("/v1/t/:token/chat/completions", post(token_chat))
        .route("/v1/t/:token/models", get(token_models))
        .route("/v1/t/:token/embeddings", post(token_embeddings))
}

// ── helpers ─────────────────────────────────────────────────────────────────

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn hash_token(token: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(token.as_bytes());
    hex::encode(hasher.finalize())
}

fn random_token(prefix: &str) -> String {
    use rand::RngCore;
    let mut bytes = [0u8; 24];
    rand::thread_rng().fill_bytes(&mut bytes);
    format!("{}{}", prefix, hex::encode(bytes))
}

fn api_error(status: StatusCode, message: impl Into<String>) -> Response {
    (
        status,
        Json(json!({ "error": { "message": message.into(), "type": "invalid_request_error" } })),
    )
        .into_response()
}

fn bearer_token(headers: &HeaderMap) -> Option<String> {
    if let Some(value) = headers
        .get("x-dashboard-token")
        .and_then(|v| v.to_str().ok())
    {
        return Some(value.to_string());
    }
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .map(str::to_string)
}

async fn user_for_token(state: &AppState, token: &str) -> Option<UserRow> {
    let hash = hash_token(token);
    let session: Option<exollmapi_db::schema::SessionRow> =
        sqlx::query_as("SELECT * FROM sessions WHERE token_hash = ? AND expires_at_ms > ?")
            .bind(&hash)
            .bind(now_ms())
            .fetch_optional(state.db.pool())
            .await
            .ok()
            .flatten();
    let session = session?;
    sqlx::query_as::<_, UserRow>("SELECT * FROM users WHERE id = ?")
        .bind(session.user_id)
        .fetch_optional(state.db.pool())
        .await
        .ok()
        .flatten()
}

async fn current_user(state: &AppState, headers: &HeaderMap) -> Option<UserRow> {
    let token = bearer_token(headers)?;
    user_for_token(state, &token).await
}

async fn require_user(state: &AppState, headers: &HeaderMap) -> Result<UserRow, Response> {
    current_user(state, headers)
        .await
        .ok_or_else(|| api_error(StatusCode::UNAUTHORIZED, "Authentication required"))
}

async fn create_session(state: &AppState, user_id: i64, source: &str) -> Result<String, Response> {
    let token = random_token("");
    let hash = hash_token(&token);
    let expires = now_ms() + 30 * 24 * 60 * 60 * 1000;
    sqlx::query(
        "INSERT INTO sessions (token_hash, user_id, expires_at_ms, auth_source)
         VALUES (?, ?, ?, ?)",
    )
    .bind(&hash)
    .bind(user_id)
    .bind(expires)
    .bind(source)
    .execute(state.db.pool())
    .await
    .map_err(|e| api_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(token)
}

async fn user_count(state: &AppState) -> i64 {
    sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM users")
        .fetch_one(state.db.pool())
        .await
        .unwrap_or(0)
}

fn static_reset_codes() -> &'static Mutex<HashMap<String, (String, i64)>> {
    static CODES: OnceLock<Mutex<HashMap<String, (String, i64)>>> = OnceLock::new();
    CODES.get_or_init(|| Mutex::new(HashMap::new()))
}

// ── auth ────────────────────────────────────────────────────────────────────

async fn auth_status(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let count = user_count(&state).await;
    let user = current_user(&state, &headers).await;
    Json(json!({
        "needsSetup": count == 0,
        "authenticated": user.is_some(),
        "email": user.as_ref().map(|u| u.email.clone()),
        "desktop": true,
        "authSource": user.as_ref().map(|_| "session"),
        "hasLocalPassword": user.as_ref().map(|u| u.has_local_password != 0).unwrap_or(false),
        "reauthenticatedUntilMs": null,
        "oidc": null,
    }))
    .into_response()
}

async fn auth_setup(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    if user_count(&state).await > 0 {
        return api_error(
            StatusCode::CONFLICT,
            "This instance has already been claimed",
        );
    }
    let Some(email) = body.get("email").and_then(Value::as_str) else {
        return api_error(StatusCode::BAD_REQUEST, "email is required");
    };
    let Some(password) = body.get("password").and_then(Value::as_str) else {
        return api_error(StatusCode::BAD_REQUEST, "password is required");
    };
    if password.len() < 8 {
        return api_error(
            StatusCode::BAD_REQUEST,
            "Password must be at least 8 characters",
        );
    }
    let hash = match hash_password(password) {
        Ok(hash) => hash,
        Err(e) => return api_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };
    let result = sqlx::query(
        "INSERT INTO users (email, password_hash, has_local_password) VALUES (?, ?, 1)",
    )
    .bind(email)
    .bind(hash)
    .execute(state.db.pool())
    .await;
    let user_id = match result {
        Ok(result) => result.last_insert_rowid(),
        Err(e) => return api_error(StatusCode::CONFLICT, e.to_string()),
    };
    match create_session(&state, user_id, "password").await {
        Ok(token) => (
            StatusCode::CREATED,
            Json(json!({ "token": token, "email": email })),
        )
            .into_response(),
        Err(response) => response,
    }
}

async fn auth_login(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    let Some(email) = body.get("email").and_then(Value::as_str) else {
        return api_error(StatusCode::BAD_REQUEST, "email is required");
    };
    let Some(password) = body.get("password").and_then(Value::as_str) else {
        return api_error(StatusCode::BAD_REQUEST, "password is required");
    };
    let user: Option<UserRow> = sqlx::query_as("SELECT * FROM users WHERE email = ?")
        .bind(email)
        .fetch_optional(state.db.pool())
        .await
        .ok()
        .flatten();
    let Some(user) = user else {
        return api_error(StatusCode::UNAUTHORIZED, "Invalid email or password");
    };
    if user.has_local_password == 0 {
        return api_error(StatusCode::FORBIDDEN, "Password login is disabled");
    }
    if !verify_password(&user.password_hash, password).unwrap_or(false) {
        return api_error(StatusCode::UNAUTHORIZED, "Invalid email or password");
    }
    match create_session(&state, user.id, "password").await {
        Ok(token) => Json(json!({ "token": token, "email": user.email })).into_response(),
        Err(response) => response,
    }
}

async fn auth_logout(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Some(token) = bearer_token(&headers) {
        let _ = sqlx::query("DELETE FROM sessions WHERE token_hash = ?")
            .bind(hash_token(&token))
            .execute(state.db.pool())
            .await;
    }
    Json(json!({ "success": true })).into_response()
}

async fn auth_me(State(state): State<AppState>, headers: HeaderMap) -> Response {
    match require_user(&state, &headers).await {
        Ok(user) => Json(json!({
            "email": user.email,
            "authSource": "session",
            "hasLocalPassword": user.has_local_password != 0,
            "reauthenticatedUntilMs": null,
        }))
        .into_response(),
        Err(response) => response,
    }
}

async fn auth_change_email(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let user = match require_user(&state, &headers).await {
        Ok(user) => user,
        Err(response) => return response,
    };
    let Some(password) = body.get("currentPassword").and_then(Value::as_str) else {
        return api_error(StatusCode::BAD_REQUEST, "currentPassword is required");
    };
    let Some(new_email) = body.get("newEmail").and_then(Value::as_str) else {
        return api_error(StatusCode::BAD_REQUEST, "newEmail is required");
    };
    if !verify_password(&user.password_hash, password).unwrap_or(false) {
        return api_error(StatusCode::FORBIDDEN, "Current password is incorrect");
    }
    match sqlx::query("UPDATE users SET email = ? WHERE id = ?")
        .bind(new_email)
        .bind(user.id)
        .execute(state.db.pool())
        .await
    {
        Ok(_) => Json(json!({ "success": true, "email": new_email })).into_response(),
        Err(e) => api_error(StatusCode::CONFLICT, e.to_string()),
    }
}

async fn auth_change_password(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let user = match require_user(&state, &headers).await {
        Ok(user) => user,
        Err(response) => return response,
    };
    let Some(current) = body.get("currentPassword").and_then(Value::as_str) else {
        return api_error(StatusCode::BAD_REQUEST, "currentPassword is required");
    };
    let Some(new_password) = body.get("newPassword").and_then(Value::as_str) else {
        return api_error(StatusCode::BAD_REQUEST, "newPassword is required");
    };
    if new_password.len() < 8 {
        return api_error(
            StatusCode::BAD_REQUEST,
            "Password must be at least 8 characters",
        );
    }
    if !verify_password(&user.password_hash, current).unwrap_or(false) {
        return api_error(StatusCode::FORBIDDEN, "Current password is incorrect");
    }
    let hash = match hash_password(new_password) {
        Ok(hash) => hash,
        Err(e) => return api_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };
    let _ = sqlx::query("UPDATE users SET password_hash = ? WHERE id = ?")
        .bind(&hash)
        .bind(user.id)
        .execute(state.db.pool())
        .await;
    let _ = sqlx::query("DELETE FROM sessions WHERE user_id = ?")
        .bind(user.id)
        .execute(state.db.pool())
        .await;
    Json(json!({ "success": true })).into_response()
}

async fn auth_forgot_password(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    let email = body
        .get("email")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let code = format!("{:06}", rand::random::<u32>() % 1_000_000);
    static_reset_codes()
        .lock()
        .unwrap()
        .insert(email.clone(), (code.clone(), now_ms() + 15 * 60 * 1000));
    let _ = repository::log_server_event(
        state.db.pool(),
        "warn",
        Some("auth"),
        None,
        None,
        Some("password_reset"),
        None,
        &format!("Password reset code for {}: {}", email, code),
    )
    .await;
    Json(json!({ "success": true })).into_response()
}

async fn auth_reset_password(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    let Some(email) = body.get("email").and_then(Value::as_str) else {
        return api_error(StatusCode::BAD_REQUEST, "email is required");
    };
    let Some(code) = body.get("resetCode").and_then(Value::as_str) else {
        return api_error(StatusCode::BAD_REQUEST, "resetCode is required");
    };
    let Some(new_password) = body.get("newPassword").and_then(Value::as_str) else {
        return api_error(StatusCode::BAD_REQUEST, "newPassword is required");
    };
    let valid = static_reset_codes()
        .lock()
        .unwrap()
        .get(email)
        .map(|(expected, expires)| expected == code && *expires > now_ms())
        .unwrap_or(false);
    if !valid {
        return api_error(StatusCode::UNAUTHORIZED, "Invalid or expired reset code");
    }
    let hash = match hash_password(new_password) {
        Ok(hash) => hash,
        Err(e) => return api_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };
    let user: Option<UserRow> = sqlx::query_as("SELECT * FROM users WHERE email = ?")
        .bind(email)
        .fetch_optional(state.db.pool())
        .await
        .ok()
        .flatten();
    let Some(user) = user else {
        return api_error(StatusCode::NOT_FOUND, "User not found");
    };
    let _ = sqlx::query("UPDATE users SET password_hash = ?, has_local_password = 1 WHERE id = ?")
        .bind(&hash)
        .bind(user.id)
        .execute(state.db.pool())
        .await;
    let _ = sqlx::query("DELETE FROM sessions WHERE user_id = ?")
        .bind(user.id)
        .execute(state.db.pool())
        .await;
    static_reset_codes().lock().unwrap().remove(email);
    match create_session(&state, user.id, "password").await {
        Ok(token) => {
            Json(json!({ "success": true, "token": token, "email": email })).into_response()
        }
        Err(response) => response,
    }
}

async fn auth_desktop_session(State(state): State<AppState>) -> Response {
    let user: Option<UserRow> =
        sqlx::query_as("SELECT * FROM users WHERE email = 'desktop@localhost'")
            .fetch_optional(state.db.pool())
            .await
            .ok()
            .flatten();
    let user = match user {
        Some(user) => user,
        None => {
            let hash = hash_password(&random_token("")).unwrap_or_default();
            match sqlx::query(
                "INSERT INTO users (email, password_hash, has_local_password) VALUES ('desktop@localhost', ?, 0)",
            )
            .bind(hash)
            .execute(state.db.pool())
            .await
            {
                Ok(result) => UserRow {
                    id: result.last_insert_rowid(),
                    email: "desktop@localhost".into(),
                    password_hash: String::new(),
                    created_at: String::new(),
                    has_local_password: 0,
                },
                Err(e) => return api_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
            }
        }
    };
    match create_session(&state, user.id, "desktop").await {
        Ok(token) => Json(json!({ "token": token })).into_response(),
        Err(response) => response,
    }
}

async fn oidc_disabled() -> Response {
    api_error(StatusCode::NOT_FOUND, "OIDC is not configured")
}

// ── client profiles ─────────────────────────────────────────────────────────

fn profile_view(state: &AppState, row: &ClientProfileRow) -> Value {
    let masked = decrypt_string(
        &EncryptedData {
            ciphertext: row
                .encrypted_key
                .split_once(':')
                .map(|(_, c)| c.to_string())
                .unwrap_or_else(|| row.encrypted_key.clone()),
            nonce: row.iv.clone(),
            salt: row
                .encrypted_key
                .split_once(':')
                .map(|(s, _)| s.to_string())
                .unwrap_or_default(),
        },
        state.db.master_key(),
    )
    .map(|token| exollmapi_core::util::mask_api_key(&token))
    .unwrap_or_else(|_| "****".into());
    json!({
        "id": row.id,
        "name": row.name,
        "maskedKey": masked,
        "systemPrompt": row.system_prompt,
        "enabled": row.enabled != 0,
        "createdAt": row.created_at,
        "updatedAt": row.updated_at,
    })
}

async fn list_client_profiles(State(state): State<AppState>) -> Response {
    let rows: Vec<ClientProfileRow> =
        sqlx::query_as("SELECT * FROM client_profiles ORDER BY id ASC")
            .fetch_all(state.db.pool())
            .await
            .unwrap_or_default();
    Json(Value::Array(
        rows.iter().map(|row| profile_view(&state, row)).collect(),
    ))
    .into_response()
}

async fn create_client_profile(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    let Some(name) = body.get("name").and_then(Value::as_str) else {
        return api_error(StatusCode::BAD_REQUEST, "name is required");
    };
    let system_prompt = body.get("systemPrompt").and_then(Value::as_str);
    let token = random_token("sk-cp-");
    let encrypted = match encrypt_string(&token, state.db.master_key()) {
        Ok(encrypted) => encrypted,
        Err(e) => return api_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };
    let result = sqlx::query(
        "INSERT INTO client_profiles (name, token_hash, encrypted_key, iv, auth_tag, system_prompt, enabled, created_at, updated_at)
         VALUES (?, ?, ?, ?, '', ?, 1, datetime('now'), datetime('now'))",
    )
    .bind(name)
    .bind(hash_token(&token))
    .bind(format!("{}:{}", encrypted.salt, encrypted.ciphertext))
    .bind(&encrypted.nonce)
    .bind(system_prompt)
    .execute(state.db.pool())
    .await;
    let id = match result {
        Ok(result) => result.last_insert_rowid(),
        Err(e) => return api_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };
    let row: ClientProfileRow = sqlx::query_as("SELECT * FROM client_profiles WHERE id = ?")
        .bind(id)
        .fetch_one(state.db.pool())
        .await
        .unwrap();
    let mut view = profile_view(&state, &row);
    view["key"] = json!(token);
    (StatusCode::CREATED, Json(view)).into_response()
}

async fn patch_client_profile(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(body): Json<Value>,
) -> Response {
    let Some(row) =
        sqlx::query_as::<_, ClientProfileRow>("SELECT * FROM client_profiles WHERE id = ?")
            .bind(id)
            .fetch_optional(state.db.pool())
            .await
            .ok()
            .flatten()
    else {
        return api_error(StatusCode::NOT_FOUND, "Client profile not found");
    };
    let name = body
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or(&row.name);
    let enabled = body
        .get("enabled")
        .and_then(Value::as_bool)
        .map(|v| if v { 1 } else { 0 })
        .unwrap_or(row.enabled);
    let system_prompt = if body
        .get("systemPrompt")
        .map(Value::is_null)
        .unwrap_or(false)
    {
        None
    } else {
        body.get("systemPrompt")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or(row.system_prompt.clone())
    };
    let _ = sqlx::query(
        "UPDATE client_profiles SET name = ?, enabled = ?, system_prompt = ?, updated_at = datetime('now') WHERE id = ?",
    )
    .bind(name)
    .bind(enabled)
    .bind(system_prompt)
    .bind(id)
    .execute(state.db.pool())
    .await;
    let row: ClientProfileRow = sqlx::query_as("SELECT * FROM client_profiles WHERE id = ?")
        .bind(id)
        .fetch_one(state.db.pool())
        .await
        .unwrap();
    Json(profile_view(&state, &row)).into_response()
}

async fn rotate_client_profile(State(state): State<AppState>, Path(id): Path<i64>) -> Response {
    let Some(_row) =
        sqlx::query_as::<_, ClientProfileRow>("SELECT * FROM client_profiles WHERE id = ?")
            .bind(id)
            .fetch_optional(state.db.pool())
            .await
            .ok()
            .flatten()
    else {
        return api_error(StatusCode::NOT_FOUND, "Client profile not found");
    };
    let token = random_token("sk-cp-");
    let encrypted = match encrypt_string(&token, state.db.master_key()) {
        Ok(encrypted) => encrypted,
        Err(e) => return api_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };
    let _ = sqlx::query(
        "UPDATE client_profiles SET token_hash = ?, encrypted_key = ?, iv = ?, updated_at = datetime('now') WHERE id = ?",
    )
    .bind(hash_token(&token))
    .bind(format!("{}:{}", encrypted.salt, encrypted.ciphertext))
    .bind(&encrypted.nonce)
    .bind(id)
    .execute(state.db.pool())
    .await;
    let row: ClientProfileRow = sqlx::query_as("SELECT * FROM client_profiles WHERE id = ?")
        .bind(id)
        .fetch_one(state.db.pool())
        .await
        .unwrap();
    let mut view = profile_view(&state, &row);
    view["key"] = json!(token);
    Json(view).into_response()
}

async fn delete_client_profile(State(state): State<AppState>, Path(id): Path<i64>) -> Response {
    let _ = sqlx::query("DELETE FROM client_profiles WHERE id = ?")
        .bind(id)
        .execute(state.db.pool())
        .await;
    Json(json!({ "success": true })).into_response()
}

// ── conversations ───────────────────────────────────────────────────────────

fn conversation_view(row: &PlaygroundConversationRow, full: bool) -> Value {
    let messages: Vec<Value> = serde_json::from_str(&row.messages_json).unwrap_or_default();
    let mut view = json!({
        "id": row.id,
        "title": row.title,
        "model": row.model,
        "messageCount": messages.len(),
        "createdAt": row.created_at_ms,
        "updatedAt": row.updated_at_ms,
    });
    if full {
        view["messages"] = json!(messages);
        view["systemPrompt"] = json!(row.system_prompt);
    }
    view
}

async fn list_conversations(State(state): State<AppState>) -> Response {
    match sqlx::query_as::<_, PlaygroundConversationRow>(
        "SELECT * FROM playground_conversations ORDER BY updated_at_ms DESC",
    )
    .fetch_all(state.db.pool())
    .await
    {
        Ok(rows) => Json(Value::Array(
            rows.iter()
                .map(|row| conversation_view(row, false))
                .collect(),
        ))
        .into_response(),
        Err(error) => api_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Could not list conversations: {error}"),
        ),
    }
}

async fn get_conversation(State(state): State<AppState>, Path(id): Path<i64>) -> Response {
    let row = match sqlx::query_as::<_, PlaygroundConversationRow>(
        "SELECT * FROM playground_conversations WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(state.db.pool())
    .await
    {
        Ok(row) => row,
        Err(error) => {
            return api_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Could not load conversation: {error}"),
            );
        }
    };
    match row {
        Some(row) => Json(conversation_view(&row, true)).into_response(),
        None => api_error(StatusCode::NOT_FOUND, "Conversation not found"),
    }
}

fn conversation_body(
    body: &Value,
) -> Result<(String, String, Option<String>, Option<String>), Response> {
    let title = body
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("New conversation")
        .to_string();
    let messages = body.get("messages").cloned().unwrap_or(json!([]));
    let serialized = messages.to_string();
    if serialized.len() > 2 * 1024 * 1024 {
        return Err(api_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "Conversation is too large",
        ));
    }
    let model = body
        .get("model")
        .and_then(Value::as_str)
        .map(str::to_string);
    let system_prompt = body
        .get("systemPrompt")
        .and_then(Value::as_str)
        .map(str::to_string);
    Ok((title, serialized, model, system_prompt))
}

async fn create_conversation(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    let (title, messages, model, system_prompt) = match conversation_body(&body) {
        Ok(parts) => parts,
        Err(response) => return response,
    };
    let result = sqlx::query(
        "INSERT INTO playground_conversations (title, messages_json, model, system_prompt, created_at_ms, updated_at_ms)
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(title)
    .bind(messages)
    .bind(model)
    .bind(system_prompt)
    .bind(now_ms())
    .bind(now_ms())
    .execute(state.db.pool())
    .await;
    let id = match result {
        Ok(result) => result.last_insert_rowid(),
        Err(e) => return api_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };
    get_conversation(State(state), Path(id)).await
}

async fn update_conversation(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(body): Json<Value>,
) -> Response {
    let existing = match sqlx::query_as::<_, PlaygroundConversationRow>(
        "SELECT * FROM playground_conversations WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(state.db.pool())
    .await
    {
        Ok(Some(existing)) => existing,
        Ok(None) => return api_error(StatusCode::NOT_FOUND, "Conversation not found"),
        Err(error) => {
            return api_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Could not load conversation for update: {error}"),
            );
        }
    };
    let title = body
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or(&existing.title)
        .to_string();
    let messages = body
        .get("messages")
        .cloned()
        .unwrap_or_else(|| serde_json::from_str(&existing.messages_json).unwrap_or(json!([])));
    let serialized = messages.to_string();
    if serialized.len() > 2 * 1024 * 1024 {
        return api_error(StatusCode::PAYLOAD_TOO_LARGE, "Conversation is too large");
    }
    let model = if body.get("model").map(Value::is_null).unwrap_or(false) {
        None
    } else {
        body.get("model")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or(existing.model)
    };
    let system_prompt = if body
        .get("systemPrompt")
        .map(Value::is_null)
        .unwrap_or(false)
    {
        None
    } else {
        body.get("systemPrompt")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or(existing.system_prompt)
    };
    if let Err(error) = sqlx::query(
        "UPDATE playground_conversations SET title = ?, messages_json = ?, model = ?, system_prompt = ?, updated_at_ms = ? WHERE id = ?",
    )
    .bind(title)
    .bind(serialized)
    .bind(model)
    .bind(system_prompt)
    .bind(now_ms())
    .bind(id)
    .execute(state.db.pool())
    .await
    {
        return api_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Could not update conversation: {error}"),
        );
    }
    get_conversation(State(state), Path(id)).await
}

async fn delete_conversation(State(state): State<AppState>, Path(id): Path<i64>) -> Response {
    match sqlx::query("DELETE FROM playground_conversations WHERE id = ?")
        .bind(id)
        .execute(state.db.pool())
        .await
    {
        Ok(result) if result.rows_affected() > 0 => {
            Json(json!({ "success": true })).into_response()
        }
        Ok(_) => api_error(StatusCode::NOT_FOUND, "Conversation not found"),
        Err(error) => api_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Could not delete conversation: {error}"),
        ),
    }
}

// ── logs ────────────────────────────────────────────────────────────────────

async fn clear_logs(State(state): State<AppState>) -> Response {
    let _ = sqlx::query("DELETE FROM server_logs")
        .execute(state.db.pool())
        .await;
    Json(json!({ "ok": true })).into_response()
}

// ── backups ─────────────────────────────────────────────────────────────────

fn backup_dir(state: &AppState) -> std::path::PathBuf {
    let db_path = std::path::Path::new(&state.config.database.path);
    db_path
        .parent()
        .map(|parent| parent.join("backups"))
        .unwrap_or_else(|| std::path::PathBuf::from("backups"))
}

fn quote_sqlite_identifier(identifier: &str) -> String {
    format!("\"{}\"", identifier.replace('"', "\"\""))
}

async fn backup_tables(State(state): State<AppState>) -> Response {
    let tables: Vec<(String,)> = sqlx::query_as(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
    )
    .fetch_all(state.db.pool())
    .await
    .unwrap_or_default();
    Json(json!({ "tables": tables.into_iter().map(|(name,)| name).collect::<Vec<_>>() }))
        .into_response()
}

async fn get_backup_schedule(State(state): State<AppState>) -> Response {
    let stored = repository::get_setting(state.db.pool(), "backup_schedule")
        .await
        .ok()
        .flatten()
        .and_then(|value| serde_json::from_str::<Value>(&value).ok())
        .unwrap_or_else(|| {
            json!({
                "enabled": false,
                "time": "03:00",
                "intervalDays": 1,
                "backupPath": backup_dir(&state).to_string_lossy(),
            })
        });
    Json(stored).into_response()
}

async fn put_backup_schedule(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    let _ = repository::set_setting(state.db.pool(), "backup_schedule", &body.to_string()).await;
    Json(body).into_response()
}

fn backup_view(row: &exollmapi_db::schema::BackupRow) -> Value {
    let tables: Value = serde_json::from_str(&row.tables_json).unwrap_or(json!([]));
    json!({
        "id": row.id,
        "filename": row.filename,
        "filesize": row.filesize,
        "isFull": row.is_full != 0,
        "source": row.source,
        "createdAt": row.created_at,
        "tables": tables,
    })
}

async fn list_backups(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let page = params
        .get("page")
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(1)
        .max(1);
    let page_size = params
        .get("pageSize")
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(25)
        .clamp(1, 200);
    let rows = repository::list_backups(state.db.pool())
        .await
        .unwrap_or_default();
    let total = rows.len() as i64;
    let items: Vec<Value> = rows
        .iter()
        .skip(((page - 1) * page_size) as usize)
        .take(page_size as usize)
        .map(backup_view)
        .collect();
    Json(json!({ "items": items, "total": total })).into_response()
}

async fn create_backup(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    let dir = backup_dir(&state);
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return api_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    }
    let filename = format!(
        "backup-{}.sqlite",
        chrono::Utc::now().format("%Y%m%d-%H%M%S")
    );
    let path = dir.join(&filename);
    let path_str = path.to_string_lossy().to_string();
    if let Err(e) = sqlx::query("VACUUM INTO ?")
        .bind(&path_str)
        .execute(state.db.pool())
        .await
    {
        return api_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    }
    let filesize = std::fs::metadata(&path)
        .map(|m| m.len() as i64)
        .unwrap_or(0);
    let tables = body.get("tables").cloned().unwrap_or(json!([]));
    let is_full = body.get("tables").is_none();
    let id = repository::record_backup(
        state.db.pool(),
        &filename,
        Some(&path_str),
        filesize,
        is_full,
        "manual",
        &tables.to_string(),
    )
    .await
    .unwrap_or(0);
    let row = exollmapi_db::schema::BackupRow {
        id,
        filename,
        filepath: Some(path_str),
        filesize,
        is_full: if is_full { 1 } else { 0 },
        source: "manual".into(),
        created_at: chrono::Utc::now().to_rfc3339(),
        tables_json: tables.to_string(),
    };
    (
        StatusCode::CREATED,
        Json(json!({ "backup": backup_view(&row) })),
    )
        .into_response()
}

async fn download_backup(State(state): State<AppState>, Path(id): Path<i64>) -> Response {
    let rows = repository::list_backups(state.db.pool())
        .await
        .unwrap_or_default();
    let Some(row) = rows.into_iter().find(|row| row.id == id) else {
        return api_error(StatusCode::NOT_FOUND, "Backup not found");
    };
    let Some(path) = row.filepath else {
        return api_error(StatusCode::NOT_FOUND, "Backup file missing");
    };
    match std::fs::read(&path) {
        Ok(bytes) => Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "application/octet-stream")
            .header(
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{}\"", row.filename),
            )
            .body(Body::from(bytes))
            .unwrap(),
        Err(e) => api_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn restore_backup(State(state): State<AppState>, Path(id): Path<i64>) -> Response {
    let rows = repository::list_backups(state.db.pool())
        .await
        .unwrap_or_default();
    let Some(row) = rows.into_iter().find(|row| row.id == id) else {
        return api_error(StatusCode::NOT_FOUND, "Backup not found");
    };
    let Some(path) = row.filepath else {
        return api_error(StatusCode::NOT_FOUND, "Backup file missing");
    };
    if !std::path::Path::new(&path).is_file() {
        return api_error(StatusCode::NOT_FOUND, "Backup file missing");
    }

    let mut tx = match state.db.pool().begin().await {
        Ok(tx) => tx,
        Err(error) => {
            return api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string());
        }
    };
    let _ = sqlx::query("PRAGMA foreign_keys = OFF")
        .execute(&mut *tx)
        .await;
    if let Err(error) = sqlx::query("ATTACH DATABASE ? AS restore")
        .bind(&path)
        .execute(&mut *tx)
        .await
    {
        return api_error(StatusCode::CONFLICT, error.to_string());
    }
    let tables: Vec<(String,)> = match sqlx::query_as(
        "SELECT name FROM restore.sqlite_master \
         WHERE type = 'table' AND name NOT LIKE 'sqlite_%' \
         ORDER BY name",
    )
    .fetch_all(&mut *tx)
    .await
    {
        Ok(tables) => tables,
        Err(error) => {
            return api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string());
        }
    };
    for (table,) in tables {
        let quoted = quote_sqlite_identifier(&table);
        let delete = format!("DELETE FROM main.{quoted}");
        if let Err(error) = sqlx::query(&delete).execute(&mut *tx).await {
            let _ = tx.rollback().await;
            let _ = sqlx::query("DETACH DATABASE restore")
                .execute(state.db.pool())
                .await;
            return api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string());
        }
        let insert = format!("INSERT INTO main.{quoted} SELECT * FROM restore.{quoted}");
        if let Err(error) = sqlx::query(&insert).execute(&mut *tx).await {
            let _ = tx.rollback().await;
            let _ = sqlx::query("DETACH DATABASE restore")
                .execute(state.db.pool())
                .await;
            return api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string());
        }
    }
    if let Err(error) = tx.commit().await {
        return api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string());
    }
    let _ = sqlx::query("DETACH DATABASE restore")
        .execute(state.db.pool())
        .await;
    Json(json!({"success": true, "backupId": id})).into_response()
}

async fn delete_backup(State(state): State<AppState>, Path(id): Path<i64>) -> Response {
    let rows = repository::list_backups(state.db.pool())
        .await
        .unwrap_or_default();
    if let Some(row) = rows.into_iter().find(|row| row.id == id) {
        if let Some(path) = row.filepath {
            let _ = std::fs::remove_file(path);
        }
    }
    let _ = sqlx::query("DELETE FROM backups WHERE id = ?")
        .bind(id)
        .execute(state.db.pool())
        .await;
    Json(json!({ "success": true })).into_response()
}

// ── cache / compression ─────────────────────────────────────────────────────

async fn cache_stats(State(state): State<AppState>) -> Response {
    let enabled = repository::get_setting(state.db.pool(), "response_cache_enabled")
        .await
        .ok()
        .flatten()
        .map(|v| v == "true" || v == "1")
        .unwrap_or(false);
    let stats: (i64, i64, i64, i64) = sqlx::query_as(
        "SELECT COUNT(*), COALESCE(SUM(hit_count), 0), COALESCE(SUM(prompt_tokens), 0), COALESCE(SUM(completion_tokens), 0)
         FROM response_cache",
    )
    .fetch_one(state.db.pool())
    .await
    .unwrap_or((0, 0, 0, 0));
    let lookups = stats.1;
    let hit_rate = if stats.0 > 0 {
        (lookups as f64 / (lookups + stats.0) as f64) * 100.0
    } else {
        0.0
    };
    Json(json!({
        "enabled": enabled,
        "ttlSeconds": 3600,
        "maxEntries": 1000,
        "maxTemperature": 0.2,
        "entries": stats.0,
        "totalHits": stats.1,
        "estimatedRequestsSaved": stats.1,
        "savedPromptTokens": stats.2,
        "savedCompletionTokens": stats.3,
        "lookupHits": stats.1,
        "lookupMisses": 0,
        "hitRate": hit_rate,
        "savedTokens": stats.2 + stats.3,
    }))
    .into_response()
}

async fn cache_config(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    if let Some(enabled) = body.get("enabled").and_then(Value::as_bool) {
        let _ = repository::set_setting(
            state.db.pool(),
            "response_cache_enabled",
            if enabled { "true" } else { "false" },
        )
        .await;
        return Json(json!({ "enabled": enabled })).into_response();
    }
    cache_stats(State(state)).await
}

async fn clear_cache(State(state): State<AppState>) -> Response {
    let result = sqlx::query("DELETE FROM response_cache")
        .execute(state.db.pool())
        .await;
    let cleared = result.map(|r| r.rows_affected()).unwrap_or(0);
    Json(json!({ "cleared": cleared })).into_response()
}

async fn compression_stats(State(state): State<AppState>) -> Response {
    let config = repository::get_setting(state.db.pool(), "compression")
        .await
        .ok()
        .flatten()
        .and_then(|value| serde_json::from_str::<Value>(&value).ok())
        .unwrap_or_else(|| {
            json!({
                "mode": "off",
                "engines": [],
                "trustProjectFilters": false,
                "prefixFreeze": true,
            })
        });
    Json(json!({
        "config": config,
        "requests": 0,
        "compressedRequests": 0,
        "originalChars": 0,
        "compressedChars": 0,
        "estSavedTokens": 0,
        "savingsPercent": 0,
        "avgDurationMs": 0,
        "byMode": {},
        "engines": [],
    }))
    .into_response()
}

async fn compression_preview(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    let original = body
        .get("messages")
        .cloned()
        .or_else(|| body.get("body").cloned())
        .unwrap_or(json!([]));
    let text = original.to_string();
    let mode = body.get("mode").and_then(Value::as_str).unwrap_or("off");
    let _ = repository::get_setting(state.db.pool(), "compression").await;
    Json(json!({
        "mode": mode,
        "original": original,
        "compressed": original,
        "diff": {
            "beforeChars": text.chars().count(),
            "afterChars": text.chars().count(),
            "savedChars": 0,
        },
        "stats": {
            "requests": 0,
            "compressedRequests": 0,
            "originalChars": 0,
            "compressedChars": 0,
            "estSavedTokens": 0,
            "savingsPercent": 0,
            "avgDurationMs": 0,
        },
    }))
    .into_response()
}

// ── free tier / premium / update ────────────────────────────────────────────

async fn free_tier(State(state): State<AppState>) -> Response {
    let models = state.db.list_models().await.unwrap_or_default();
    let keys = state.db.list_keys().await.unwrap_or_default();

    let mut groups: Vec<(String, Vec<&exollmapi_core::wire::Model>)> = Vec::new();
    for model in models.iter().filter(|m| m.enabled) {
        let platform = model.platform.as_str().to_string();
        match groups.iter_mut().find(|(p, _)| p == &platform) {
            Some((_, items)) => items.push(model),
            None => groups.push((platform, vec![model])),
        }
    }

    let pools: Vec<Value> = groups
        .iter()
        .map(|(platform, items)| {
            let key_count = keys
                .iter()
                .filter(|k| k.platform.as_str() == platform)
                .count();
            json!({
                "poolKey": platform,
                "platform": platform,
                "memberModelIds": items.iter().map(|m| m.model_id.clone()).collect::<Vec<_>>(),
                "modelCount": items.len(),
                "disabledModelCount": 0,
                "keyCount": key_count,
                "documentedBudget": null,
                "bestLabel": null,
                "kind": "unpublished",
                "quota": null,
            })
        })
        .collect();

    Json(json!({
        "generatedAt": chrono::Utc::now().to_rfc3339(),
        "summary": {
            "poolCount": groups.len(),
            "documentedMonthlyTokens": 0,
            "creditsBasedPools": 0,
            "unpublishedPools": groups.len(),
        },
        "pools": pools,
    }))
    .into_response()
}

async fn premium_status(State(state): State<AppState>) -> Response {
    let key = repository::get_setting(state.db.pool(), "premium_license_key")
        .await
        .ok()
        .flatten();
    Json(json!({
        "hasKey": key.is_some(),
        "maskedKey": key.as_deref().map(exollmapi_core::util::mask_api_key),
        "license": null,
        "catalog": {
            "baseUrl": "",
            "appliedVersion": repository::get_setting(state.db.pool(), "catalog_applied_version").await.ok().flatten(),
            "appliedTier": repository::get_setting(state.db.pool(), "catalog_applied_tier").await.ok().flatten(),
            "lastSyncMs": null,
            "lastError": null,
        },
        "siteUrl": "https://github.com/ExoLlmAI",
    }))
    .into_response()
}

async fn premium_set_key(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    let Some(key) = body.get("key").and_then(Value::as_str) else {
        return api_error(StatusCode::BAD_REQUEST, "key is required");
    };
    if key.len() < 8 {
        return api_error(StatusCode::BAD_REQUEST, "License key is too short");
    }
    let _ = repository::set_setting(state.db.pool(), "premium_license_key", key).await;
    let mut response = premium_status(State(state)).await;
    let _ = &mut response;
    response
}

async fn premium_delete_key(State(state): State<AppState>) -> Response {
    let _ = sqlx::query("DELETE FROM settings WHERE key = 'premium_license_key'")
        .execute(state.db.pool())
        .await;
    premium_status(State(state)).await
}

async fn premium_sync(State(state): State<AppState>) -> Response {
    premium_status(State(state)).await
}

async fn premium_portal() -> Response {
    api_error(StatusCode::BAD_GATEWAY, "Premium portal is unavailable")
}

async fn update_release() -> Response {
    Json(json!({ "disabled": true })).into_response()
}

async fn update_check() -> Response {
    Json(json!({
        "status": "disabled",
        "installation": "source",
        "localSha": null,
        "checkedAt": chrono::Utc::now().to_rfc3339(),
        "version": env!("CARGO_PKG_VERSION"),
        "selfUpdate": false,
    }))
    .into_response()
}

async fn update_status() -> Response {
    Json(json!({
        "status": "disabled",
        "installation": "source",
        "selfUpdate": false,
        "localSha": null,
        "lastChecked": null,
        "version": env!("CARGO_PKG_VERSION"),
    }))
    .into_response()
}

async fn update_apply() -> Response {
    api_error(
        StatusCode::CONFLICT,
        "Self-update is not supported in this build",
    )
}

// ── analytics extras ────────────────────────────────────────────────────────

async fn analytics_search(State(state): State<AppState>) -> Response {
    let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM search_requests")
        .fetch_one(state.db.pool())
        .await
        .unwrap_or(0);
    let today: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM search_requests WHERE created_at >= datetime('now','start of day')",
    )
    .fetch_one(state.db.pool())
    .await
    .unwrap_or(0);
    let success: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM search_requests WHERE status = 'ok'")
            .fetch_one(state.db.pool())
            .await
            .unwrap_or(0);
    let avg_latency: f64 =
        sqlx::query_scalar("SELECT COALESCE(AVG(latency_ms), 0) FROM search_requests")
            .fetch_one(state.db.pool())
            .await
            .unwrap_or(0.0);
    let by_engine: Vec<(String, i64)> = sqlx::query_as(
        "SELECT engine_id, COUNT(*) FROM search_requests GROUP BY engine_id ORDER BY COUNT(*) DESC",
    )
    .fetch_all(state.db.pool())
    .await
    .unwrap_or_default();
    let series: Vec<(String, String, i64)> = sqlx::query_as(
        "SELECT date(created_at), engine_id, COUNT(*) FROM search_requests
         GROUP BY date(created_at), engine_id ORDER BY date(created_at) ASC",
    )
    .fetch_all(state.db.pool())
    .await
    .unwrap_or_default();

    Json(json!({
        "total": total,
        "today": today,
        "successRate": if total > 0 { success as f64 / total as f64 } else { 0.0 },
        "avgLatencyMs": avg_latency,
        "byEngine": by_engine.into_iter().map(|(engine, count)| json!({
            "engineId": engine, "displayName": engine, "count": count
        })).collect::<Vec<_>>(),
        "series": series.into_iter().map(|(date, engine, count)| json!({
            "date": date, "engineId": engine, "count": count
        })).collect::<Vec<_>>(),
    }))
    .into_response()
}

async fn analytics_by_client(State(state): State<AppState>) -> Response {
    let rows: Vec<(Option<String>, i64, i64, f64, i64, i64, Option<String>)> = sqlx::query_as(
        "SELECT client_agent, COUNT(*),
                COALESCE(SUM(CASE WHEN status = 'success' THEN 1 ELSE 0 END), 0),
                COALESCE(AVG(latency_ms), 0),
                COALESCE(SUM(input_tokens), 0),
                COALESCE(SUM(output_tokens), 0),
                MAX(created_at)
         FROM requests GROUP BY client_agent ORDER BY COUNT(*) DESC",
    )
    .fetch_all(state.db.pool())
    .await
    .unwrap_or_default();
    Json(Value::Array(
        rows.into_iter()
            .map(|(agent, requests, success, latency, input, output, last_seen)| {
                json!({
                    "clientAgent": agent.unwrap_or_else(|| "unknown".into()),
                    "requests": requests,
                    "successRate": if requests > 0 { success as f64 / requests as f64 } else { 0.0 },
                    "avgLatencyMs": latency,
                    "totalInputTokens": input,
                    "totalOutputTokens": output,
                    "lastSeenAt": last_seen,
                })
            })
            .collect(),
    ))
    .into_response()
}

async fn analytics_by_key(State(state): State<AppState>) -> Response {
    let rows: Vec<(i64, Option<String>, Option<String>, i64, i64, f64, i64, i64)> = sqlx::query_as(
        "SELECT r.key_id, k.label, k.platform, COUNT(*),
                COALESCE(SUM(CASE WHEN r.status = 'success' THEN 1 ELSE 0 END), 0),
                COALESCE(AVG(r.latency_ms), 0),
                COALESCE(SUM(r.input_tokens), 0),
                COALESCE(SUM(r.output_tokens), 0)
         FROM requests r LEFT JOIN api_keys k ON k.id = r.key_id
         WHERE r.key_id IS NOT NULL
         GROUP BY r.key_id ORDER BY COUNT(*) DESC LIMIT 50",
    )
    .fetch_all(state.db.pool())
    .await
    .unwrap_or_default();
    Json(Value::Array(
        rows.into_iter()
            .map(|(key_id, label, platform, requests, success, latency, input, output)| {
                json!({
                    "keyId": key_id,
                    "label": label,
                    "platform": platform,
                    "requests": requests,
                    "successRate": if requests > 0 { success as f64 / requests as f64 } else { 0.0 },
                    "avgLatencyMs": latency,
                    "totalInputTokens": input,
                    "totalOutputTokens": output,
                })
            })
            .collect(),
    ))
    .into_response()
}

async fn analytics_timeline(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let interval = params
        .get("interval")
        .cloned()
        .unwrap_or_else(|| "hour".into());
    let rows: Vec<(i64, i64, i64, i64, i64)> = if interval == "day" {
        sqlx::query_as(
            "SELECT (strftime('%s', hour) / 86400) * 86400 AS bucket,
                    SUM(requests), SUM(success_count), SUM(input_tokens), SUM(output_tokens)
             FROM request_hourly GROUP BY bucket ORDER BY bucket ASC",
        )
        .fetch_all(state.db.pool())
        .await
        .unwrap_or_default()
    } else {
        sqlx::query_as(
            "SELECT (strftime('%s', hour) / 3600) * 3600 AS bucket,
                    SUM(requests), SUM(success_count), SUM(input_tokens), SUM(output_tokens)
             FROM request_hourly GROUP BY bucket ORDER BY bucket ASC",
        )
        .fetch_all(state.db.pool())
        .await
        .unwrap_or_default()
    };
    Json(Value::Array(
        rows.into_iter()
            .map(|(timestamp, requests, success, input, output)| {
                json!({
                    "timestamp": timestamp * 1000,
                    "requests": requests,
                    "successCount": success,
                    "failureCount": requests - success,
                    "inputTokens": input,
                    "outputTokens": output,
                })
            })
            .collect(),
    ))
    .into_response()
}

fn categorize_error(error: &str) -> &'static str {
    let lower = error.to_lowercase();
    if lower.contains("auth") || lower.contains("401") || lower.contains("403") {
        "auth"
    } else if lower.contains("rate") || lower.contains("429") {
        "rate_limit"
    } else if lower.contains("timeout") || lower.contains("timed out") {
        "timeout"
    } else if lower.contains("400") || lower.contains("invalid") {
        "invalid_request"
    } else if lower.contains("500") || lower.contains("502") || lower.contains("503") {
        "upstream"
    } else {
        "other"
    }
}

async fn analytics_error_distribution(State(state): State<AppState>) -> Response {
    let rows: Vec<(String, String, Option<String>, i64)> = sqlx::query_as(
        "SELECT platform, COALESCE(error, ''), model_id, COUNT(*) FROM requests
         WHERE status != 'success' GROUP BY platform, error, model_id",
    )
    .fetch_all(state.db.pool())
    .await
    .unwrap_or_default();
    let mut by_category: HashMap<&'static str, i64> = HashMap::new();
    let mut by_platform: HashMap<String, i64> = HashMap::new();
    let detailed: Vec<Value> = rows
        .iter()
        .map(|(platform, error, model, count)| {
            let category = categorize_error(error);
            *by_category.entry(category).or_insert(0) += count;
            *by_platform.entry(platform.clone()).or_insert(0) += count;
            json!({
                "platform": platform,
                "model_id": model,
                "error_category": category,
                "count": count,
            })
        })
        .collect();
    Json(json!({
        "byCategory": by_category.into_iter().map(|(category, count)| json!({
            "category": category, "count": count
        })).collect::<Vec<_>>(),
        "byPlatform": by_platform.into_iter().map(|(platform, count)| json!({
            "platform": platform, "providerId": platform, "endpoint": "", "count": count
        })).collect::<Vec<_>>(),
        "detailed": detailed,
    }))
    .into_response()
}

async fn analytics_errors(State(state): State<AppState>) -> Response {
    let rows: Vec<RequestRow> = sqlx::query_as(
        "SELECT * FROM requests WHERE status != 'success' ORDER BY id DESC LIMIT 50",
    )
    .fetch_all(state.db.pool())
    .await
    .unwrap_or_default();
    Json(Value::Array(
        rows.into_iter()
            .map(|row| {
                json!({
                    "id": row.id,
                    "platform": row.platform,
                    "providerId": row.platform,
                    "endpoint": "",
                    "modelId": row.model_id,
                    "error": row.error,
                    "latencyMs": row.latency_ms,
                    "createdAt": row.created_at,
                })
            })
            .collect(),
    ))
    .into_response()
}

async fn analytics_request_detail(State(state): State<AppState>, Path(id): Path<i64>) -> Response {
    let row: Option<RequestRow> = sqlx::query_as("SELECT * FROM requests WHERE id = ?")
        .bind(id)
        .fetch_optional(state.db.pool())
        .await
        .ok()
        .flatten();
    let Some(row) = row else {
        return api_error(StatusCode::NOT_FOUND, "Request not found");
    };
    let attempts = repository::list_request_attempts(state.db.pool(), id)
        .await
        .unwrap_or_default();
    Json(json!({
        "id": row.id,
        "platform": row.platform,
        "modelId": row.model_id,
        "requestedModel": row.requested_model,
        "servedModel": row.served_model,
        "requestType": row.request_type,
        "status": row.status,
        "inputTokens": row.input_tokens,
        "outputTokens": row.output_tokens,
        "latencyMs": row.latency_ms,
        "ttfbMs": row.ttfb_ms,
        "error": row.error,
        "clientIp": row.client_ip,
        "clientUserAgent": row.client_user_agent,
        "clientAgent": row.client_agent,
        "createdAt": row.created_at,
        "attempts": attempts.into_iter().map(|a| json!({
            "ordinal": a.ordinal,
            "platform": a.platform,
            "modelId": a.model_id,
            "keyOrdinal": a.key_ordinal,
            "keyLabel": a.key_label,
            "outcome": a.outcome,
            "startOffsetMs": a.start_offset_ms,
            "durationMs": a.duration_ms,
            "errorSummary": a.error_summary,
        })).collect::<Vec<_>>(),
    }))
    .into_response()
}

// ── keys extras ─────────────────────────────────────────────────────────────

async fn export_keys(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let format = params
        .get("format")
        .cloned()
        .unwrap_or_else(|| "json".into());
    let healthy_only = params.get("healthy").map(|v| v == "true").unwrap_or(false);
    let keys = state.db.list_keys().await.unwrap_or_default();
    let mut entries: Vec<Value> = Vec::new();
    for key in keys {
        if healthy_only && !matches!(key.status, exollmapi_core::wire::KeyStatus::Healthy) {
            continue;
        }
        let secret = match state.db.reveal_key(key.id).await {
            Ok(Some(secret)) => secret,
            _ => continue,
        };
        entries.push(json!({
            "platform": key.platform.as_str(),
            "key": secret,
            "label": key.label,
        }));
    }
    if entries.is_empty() {
        return api_error(StatusCode::NOT_FOUND, "No keys to export");
    }

    match format.as_str() {
        "env" => {
            let body = entries
                .iter()
                .map(|entry| {
                    format!(
                        "{}_API_KEY={}",
                        entry["platform"].as_str().unwrap_or("").to_uppercase(),
                        entry["key"].as_str().unwrap_or("")
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "text/plain")
                .header(
                    header::CONTENT_DISPOSITION,
                    "attachment; filename=\"exollmai-keys.env\"",
                )
                .body(Body::from(body))
                .unwrap()
        }
        "csv" => {
            let body = entries
                .iter()
                .map(|entry| {
                    format!(
                        "{},{},{}",
                        entry["platform"].as_str().unwrap_or(""),
                        entry["key"].as_str().unwrap_or(""),
                        entry["label"].as_str().unwrap_or("")
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "text/csv")
                .header(
                    header::CONTENT_DISPOSITION,
                    "attachment; filename=\"exollmai-keys.csv\"",
                )
                .body(Body::from(body))
                .unwrap()
        }
        _ => {
            let body = serde_json::to_vec_pretty(&json!({
            "version": 1,
            "exportedAt": chrono::Utc::now().to_rfc3339(),
            "source": "exollmai",
            "keys": entries,
            }))
            .unwrap_or_default();
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "application/json")
                .header(
                    header::CONTENT_DISPOSITION,
                    "attachment; filename=\"exollmai-keys.json\"",
                )
                .body(Body::from(body))
                .unwrap()
        }
    }
}

async fn keyless_available(State(state): State<AppState>) -> Response {
    let keys = state.db.list_keys().await.unwrap_or_default();
    let providers: Vec<Value> = state
        .providers
        .list()
        .iter()
        .filter(|def| def.keyless && !keys.iter().any(|k| k.platform.as_str() == def.platform))
        .map(|def| json!({ "platform": def.platform, "name": def.name }))
        .collect();
    Json(json!({ "providers": providers })).into_response()
}

async fn keyless_enable(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    let Some(platform) = body.get("platform").and_then(Value::as_str) else {
        return api_error(StatusCode::BAD_REQUEST, "platform is required");
    };
    match state.db.add_key(platform, "keyless", "no-key", None).await {
        Ok(_) => Json(json!({ "enabled": true })).into_response(),
        Err(e) => api_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn keyless_dismiss() -> Response {
    Json(json!({ "ok": true })).into_response()
}

async fn custom_probe(State(_state): State<AppState>, Json(body): Json<Value>) -> Response {
    let Some(base_url) = body.get("baseUrl").and_then(Value::as_str) else {
        return api_error(StatusCode::BAD_REQUEST, "baseUrl is required");
    };
    let api_key = body
        .get("apiKey")
        .and_then(Value::as_str)
        .unwrap_or("no-key");
    let model = body
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("gpt-3.5-turbo");
    let client = reqwest::Client::new();
    let started = Instant::now();
    let mut request = client
        .post(format!(
            "{}/chat/completions",
            base_url.trim_end_matches('/')
        ))
        .json(&json!({
            "model": model,
            "messages": [{ "role": "user", "content": "Reply with the single word: ok" }],
            "max_tokens": 5,
        }));
    if api_key != "no-key" {
        request = request.bearer_auth(api_key);
    }
    match request.send().await {
        Ok(response) if response.status().is_success() => Json(json!({
            "modelId": model,
            "latencyMs": started.elapsed().as_millis() as i64,
        }))
        .into_response(),
        Ok(response) => api_error(
            StatusCode::BAD_GATEWAY,
            format!("probe failed with status {}", response.status()),
        ),
        Err(e) => api_error(StatusCode::BAD_GATEWAY, e.to_string()),
    }
}

async fn custom_discover_models(
    State(_state): State<AppState>,
    Json(body): Json<Value>,
) -> Response {
    let Some(base_url) = body.get("baseUrl").and_then(Value::as_str) else {
        return api_error(StatusCode::BAD_REQUEST, "baseUrl is required");
    };
    let api_key = body
        .get("apiKey")
        .and_then(Value::as_str)
        .unwrap_or("no-key");
    let client = reqwest::Client::new();
    let mut request = client.get(format!("{}/models", base_url.trim_end_matches('/')));
    if api_key != "no-key" {
        request = request.bearer_auth(api_key);
    }
    match request.send().await {
        Ok(response) if response.status().is_success() => {
            let upstream: Value = response.json().await.unwrap_or(json!({}));
            let models: Vec<String> = upstream
                .get("data")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| item.get("id").and_then(Value::as_str))
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            Json(json!({
                "baseUrl": base_url,
                "keyId": null,
                "models": models,
                "total": models.len(),
                "registeredCount": 0,
            }))
            .into_response()
        }
        Ok(response) => api_error(
            StatusCode::BAD_GATEWAY,
            format!("discovery failed with status {}", response.status()),
        ),
        Err(e) => api_error(StatusCode::BAD_GATEWAY, e.to_string()),
    }
}

async fn custom_add_key(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    let Some(base_url) = body.get("baseUrl").and_then(Value::as_str) else {
        return api_error(StatusCode::BAD_REQUEST, "baseUrl is required");
    };
    let api_key = body
        .get("apiKey")
        .and_then(Value::as_str)
        .unwrap_or("no-key");
    let label = body.get("label").and_then(Value::as_str).unwrap_or("");
    let models: Vec<Value> = match body.get("models") {
        Some(Value::Array(items)) => items.clone(),
        _ => body
            .get("model")
            .and_then(Value::as_str)
            .map(|model| vec![json!({ "model": model })])
            .unwrap_or_default(),
    };
    if models.is_empty() {
        return api_error(StatusCode::BAD_REQUEST, "model or models is required");
    }
    let key_id = match state
        .db
        .add_key("custom", label, api_key, Some(base_url))
        .await
    {
        Ok(id) => id,
        Err(e) => return api_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };
    let (valid, discovered) =
        crate::key_lifecycle::check_and_discover_key(&state, key_id, "custom", Some(base_url))
            .await;
    let mut created = Vec::new();
    for entry in &models {
        let model = entry.get("model").and_then(Value::as_str).unwrap_or("");
        if model.is_empty() {
            continue;
        }
        let display_name = entry
            .get("displayName")
            .and_then(Value::as_str)
            .unwrap_or(model);
        let wire_model = exollmapi_core::wire::Model {
            id: 0,
            platform: exollmapi_core::platform::Platform::Custom,
            model_id: model.to_string(),
            display_name: display_name.to_string(),
            intelligence_rank: 0,
            speed_rank: 0,
            size_label: String::new(),
            rpm_limit: None,
            rpd_limit: None,
            tpm_limit: None,
            tpd_limit: entry.get("tpdLimit").and_then(Value::as_i64),
            monthly_token_budget: entry
                .get("monthlyTokenBudget")
                .map(|v| v.to_string())
                .unwrap_or_else(|| "0".into()),
            context_window: None,
            enabled: true,
            supports_vision: entry
                .get("supportsVision")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            supports_tools: entry
                .get("supportsTools")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            source: Some("custom".into()),
            key_id: Some(key_id),
            endpoint_scope: Some(String::new()),
        };
        let _ = repository::upsert_model(state.db.pool(), &wire_model).await;
        created.push(model.to_string());
    }
    (
        StatusCode::CREATED,
        Json(json!({
            "success": true,
            "keyId": key_id,
            "platform": "custom",
            "baseUrl": base_url,
            "models": created,
            "media": [],
            "embeddings": [],
            "videoSkipped": [],
            "modelErrors": [],
            "created": created.len(),
            "checked": true,
            "valid": valid,
            "modelsDiscovered": discovered,
            "alreadyRegistered": 0,
            "maskedKey": exollmapi_core::util::mask_api_key(api_key),
        })),
    )
        .into_response()
}

async fn clear_key_cooldowns(State(state): State<AppState>, Path(id): Path<i64>) -> Response {
    let result = sqlx::query("DELETE FROM rate_limit_cooldowns WHERE key_id = ?")
        .bind(id)
        .execute(state.db.pool())
        .await;
    let cleared = result.map(|r| r.rows_affected()).unwrap_or(0);
    Json(json!({ "cleared": cleared })).into_response()
}

async fn patch_platform_keys(
    State(state): State<AppState>,
    Path(platform): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    let Some(enabled) = body.get("enabled").and_then(Value::as_bool) else {
        return api_error(StatusCode::BAD_REQUEST, "enabled is required");
    };
    let result = sqlx::query("UPDATE api_keys SET enabled = ? WHERE platform = ?")
        .bind(if enabled { 1 } else { 0 })
        .bind(&platform)
        .execute(state.db.pool())
        .await;
    match result {
        Ok(result) => Json(json!({
            "success": true,
            "enabled": enabled,
            "updatedKeys": result.rows_affected(),
        }))
        .into_response(),
        Err(e) => api_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn patch_key(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(body): Json<Value>,
) -> Response {
    let Some(row) = repository::get_key_row(&state.db, id).await.ok().flatten() else {
        return api_error(StatusCode::NOT_FOUND, "Key not found");
    };
    let enabled = body
        .get("enabled")
        .and_then(Value::as_bool)
        .map(|v| if v { 1 } else { 0 })
        .unwrap_or(row.enabled);
    let label = body
        .get("label")
        .and_then(Value::as_str)
        .unwrap_or(&row.label);
    let group_label = body
        .get("groupLabel")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or(row.group_label.clone());
    let _ = sqlx::query("UPDATE api_keys SET enabled = ?, label = ?, group_label = ? WHERE id = ?")
        .bind(enabled)
        .bind(label)
        .bind(group_label)
        .bind(id)
        .execute(state.db.pool())
        .await;
    Json(json!({
        "success": true,
        "enabled": enabled != 0,
        "label": label,
    }))
    .into_response()
}

fn parse_import_text(text: &str) -> Vec<Value> {
    if let Ok(value) = serde_json::from_str::<Value>(text) {
        let entries = value
            .get("keys")
            .and_then(Value::as_array)
            .or_else(|| value.as_array());
        if let Some(entries) = entries {
            return entries.iter().filter_map(|entry| {
                let platform=entry.get("platform").or_else(||entry.get("provider")).and_then(Value::as_str).unwrap_or("custom");
                let key=entry.get("key").or_else(||entry.get("api_key")).or_else(||entry.get("keyValue")).and_then(Value::as_str)?;
                if key.trim().is_empty(){return None}
                Some(json!({"platform":platform,"key":key,"label":entry.get("label").and_then(Value::as_str).unwrap_or("imported"),"base_url":entry.get("base_url").or_else(||entry.get("baseUrl")).and_then(Value::as_str)}))
            }).collect();
        }
    }
    let mut keys = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (platform, value) = if let Some((platform, value)) = line.split_once(':') {
            (platform.trim().to_string(), value.trim().to_string())
        } else if let Some((platform, value)) = line.split_once(',') {
            (platform.trim().to_string(), value.trim().to_string())
        } else {
            ("custom".to_string(), line.to_string())
        };
        keys.push(json!({ "platform": platform, "key": value }));
    }
    keys
}

async fn import_keys(State(state): State<AppState>, mut multipart: Multipart) -> Response {
    let mut text = String::new();
    while let Ok(Some(field)) = multipart.next_field().await {
        if let Ok(value) = field.text().await {
            text.push_str(&value);
            text.push('\n');
        }
    }
    let keys = parse_import_text(&text);
    let mut imported = 0;
    let mut checked = 0;
    let mut valid = 0;
    let mut models_registered = 0;
    let mut errors = Vec::new();
    for entry in keys {
        let platform = entry["platform"].as_str().unwrap_or("custom");
        let key = entry["key"].as_str().unwrap_or("");
        if key.is_empty() {
            continue;
        }
        let label = entry["label"].as_str().unwrap_or("imported");
        let base = entry.get("base_url").and_then(Value::as_str);
        match state.db.add_key(platform, label, key, base).await {
            Ok(id) => {
                imported += 1;
                let (is_valid, discovered) =
                    crate::key_lifecycle::check_and_discover_key(&state, id, platform, base).await;
                checked += 1;
                valid += usize::from(is_valid);
                models_registered += discovered;
            }
            Err(e) => errors.push(e.to_string()),
        }
    }
    Json(json!({
        "imported": imported,
        "skipped": 0,
        "errors": errors,
        "total": imported,
        "checked": checked,
        "valid": valid,
        "modelsRegistered": models_registered,
    }))
    .into_response()
}

async fn preview_keys(mut multipart: Multipart) -> Response {
    let mut text = String::new();
    while let Ok(Some(field)) = multipart.next_field().await {
        if let Ok(value) = field.text().await {
            text.push_str(&value);
            text.push('\n');
        }
    }
    let keys: Vec<Value> = parse_import_text(&text)
        .into_iter()
        .map(|entry| json!({
            "keyName": "",
            "keyValue": entry["key"],
            "detectedPlatform": entry["platform"],
            "prefix": entry["key"].as_str().map(|v| v.chars().take(6).collect::<String>()).unwrap_or_default(),
            "baseUrl": null,
            "models": null,
            "isDuplicate": false,
        }))
        .collect();
    Json(json!({
        "keys": keys,
        "total": keys.len(),
        "skipped": 0,
        "duplicates": 0,
    }))
    .into_response()
}

async fn import_selected_keys(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    let entries = body
        .get("keys")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut imported = 0;
    let mut checked = 0;
    let mut valid = 0;
    let mut models_registered = 0;
    let mut errors = Vec::new();
    for entry in entries {
        let platform = entry
            .get("platform")
            .and_then(Value::as_str)
            .unwrap_or("custom");
        let key = entry.get("keyValue").and_then(Value::as_str).unwrap_or("");
        if key.is_empty() {
            continue;
        }
        let base_url = entry.get("baseUrl").and_then(Value::as_str);
        let label = entry
            .get("label")
            .and_then(Value::as_str)
            .unwrap_or("imported");
        match state.db.add_key(platform, label, key, base_url).await {
            Ok(id) => {
                imported += 1;
                let (is_valid, discovered) =
                    crate::key_lifecycle::check_and_discover_key(&state, id, platform, base_url)
                        .await;
                checked += 1;
                valid += usize::from(is_valid);
                models_registered += discovered;
            }
            Err(e) => errors.push(e.to_string()),
        }
    }
    Json(json!({
        "imported": imported,
        "skipped": [],
        "errors": errors,
        "total": imported,
        "checked": checked,
        "valid": valid,
        "modelsRegistered": models_registered,
    }))
    .into_response()
}

// ── models extras ───────────────────────────────────────────────────────────

async fn delete_custom_model(State(state): State<AppState>, Path(id): Path<i64>) -> Response {
    match state.db.delete_model(&id.to_string()).await {
        Ok(true) => Json(json!({ "success": true })).into_response(),
        Ok(false) => api_error(StatusCode::NOT_FOUND, "Model not found"),
        Err(e) => api_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn test_model(State(state): State<AppState>, Path(id): Path<i64>) -> Response {
    let Some(row) = state.db.get_model(&id.to_string()).await.ok().flatten() else {
        return api_error(StatusCode::NOT_FOUND, "Model not found");
    };
    let started = Instant::now();
    let chat_body = json!({
        "model": row.model_id,
        "messages": [{ "role": "user", "content": "Reply with the single word: ok" }],
        "max_tokens": 5,
    });
    match crate::routes::handlers::handle_chat(&state, &chat_body).await {
        Ok(_) => Json(json!({
            "success": true,
            "modelId": row.model_id,
            "latencyMs": started.elapsed().as_millis() as i64,
        }))
        .into_response(),
        Err(e) => Json(json!({
            "success": false,
            "modelId": row.model_id,
            "latencyMs": started.elapsed().as_millis() as i64,
            "error": e.to_string(),
        }))
        .into_response(),
    }
}

// ── health extras ───────────────────────────────────────────────────────────

async fn health_quota(State(state): State<AppState>, Path(key_id): Path<i64>) -> Response {
    let rows = sqlx::query_as::<
        _,
        (
            String,
            String,
            Option<i64>,
            Option<i64>,
            Option<String>,
            f64,
            String,
        ),
    >(
        "SELECT platform, quota_pool_key, limit_value, remaining_value, reset_at, confidence, observed_at \
         FROM provider_quota_state WHERE key_id = ? ORDER BY updated_at DESC",
    )
    .bind(key_id)
    .fetch_all(state.db.pool())
    .await
    .unwrap_or_default();
    let quota_states = rows
        .into_iter()
        .map(
            |(platform, pool, limit, remaining, reset_at, confidence, observed_at)| {
                json!({
                    "platform": platform,
                    "pool": pool,
                    "limit": limit,
                    "remaining": remaining,
                    "resetAt": reset_at,
                    "confidence": confidence,
                    "observedAt": observed_at,
                })
            },
        )
        .collect::<Vec<_>>();
    Json(json!({
        "keyId": key_id,
        "recorded": !quota_states.is_empty(),
        "quotaStates": quota_states,
    }))
    .into_response()
}

async fn health_probe_models(State(state): State<AppState>) -> Response {
    let keys = state.db.list_keys().await.unwrap_or_default();
    let mut probed = Vec::new();
    let mut outcomes = Vec::new();
    for key in keys {
        if !key.enabled {
            continue;
        }
        probed.push(json!({
            "keyId": key.id,
            "platform": key.platform,
            "label": key.label,
        }));
        outcomes.push(json!({
            "keyId": key.id,
            "platform": key.platform,
            "status": match key.status {
                exollmapi_core::wire::KeyStatus::Healthy => "healthy",
                exollmapi_core::wire::KeyStatus::Unknown => "unknown",
                exollmapi_core::wire::KeyStatus::Invalid => "invalid",
                exollmapi_core::wire::KeyStatus::RateLimited => "rate_limited",
                exollmapi_core::wire::KeyStatus::Error => "error",
            },
        }));
    }
    Json(json!({ "probed": probed, "outcomes": outcomes })).into_response()
}

// ── settings extras ─────────────────────────────────────────────────────────

async fn get_setting_json(state: &AppState, key: &str, default: Value) -> Value {
    repository::get_setting(state.db.pool(), key)
        .await
        .ok()
        .flatten()
        .and_then(|value| serde_json::from_str::<Value>(&value).ok())
        .unwrap_or(default)
}

async fn put_setting_json(state: &AppState, key: &str, value: &Value) {
    let _ = repository::set_setting(state.db.pool(), key, &value.to_string()).await;
}

macro_rules! setting_pair {
    ($get:ident, $put:ident, $key:expr, $default:expr) => {
        async fn $get(State(state): State<AppState>) -> Response {
            Json(get_setting_json(&state, $key, $default).await).into_response()
        }
        async fn $put(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
            let mut current = get_setting_json(&state, $key, $default).await;
            if let (Some(current), Some(incoming)) = (current.as_object_mut(), body.as_object()) {
                for (key, value) in incoming {
                    current.insert(key.clone(), value.clone());
                }
            } else {
                current = body.clone();
            }
            put_setting_json(&state, $key, &current).await;
            Json(current).into_response()
        }
    };
}

setting_pair!(
    get_update_check,
    put_update_check,
    "update_check_enabled",
    json!({ "enabled": true })
);
setting_pair!(
    get_system_date,
    put_system_date,
    "system_date_mode",
    json!({ "mode": "off" })
);
setting_pair!(
    get_compression,
    put_compression,
    "compression",
    json!({ "mode": "off", "engines": [], "trustProjectFilters": false, "prefixFreeze": true })
);
setting_pair!(
    get_unify,
    put_unify,
    "unify",
    json!({ "enabled": false, "overrides": {} })
);
setting_pair!(
    get_fusion,
    put_fusion,
    "fusion",
    json!({ "config": {}, "maxK": 3 })
);
setting_pair!(
    get_enable_mcp,
    put_enable_mcp,
    "enable_mcp",
    json!({ "enabled": false })
);
setting_pair!(
    get_anthropic_map,
    put_anthropic_map,
    "anthropic_model_map",
    json!({ "map": {} })
);
setting_pair!(
    get_gemini_map,
    put_gemini_map,
    "gemini_model_map",
    json!({ "map": {} })
);
setting_pair!(
    get_agent_compat,
    put_agent_compat,
    "agent_compatibility",
    json!({ "ollamaEmulation": "off", "exposeClaudeDiscoveryAliases": false })
);
setting_pair!(
    get_output_limit,
    put_output_limit,
    "output_limit",
    json!({ "mode": "off", "effectiveCap": null, "autoValue": null })
);
setting_pair!(
    get_min_context,
    put_min_context,
    "min_context_window",
    json!({ "value": "off", "presets": ["off", "32k", "128k", "512k", "1m"] })
);
setting_pair!(
    get_guardrails,
    put_guardrails,
    "guardrails",
    json!({ "requestMaxTokensBudget": null, "maxConsecutiveUpstreamFails": null })
);
setting_pair!(
    get_headroom,
    put_headroom,
    "headroom",
    json!({ "rampStart": null, "floor": null })
);
setting_pair!(
    get_task_weight,
    put_task_weight,
    "task_weight_share",
    json!({ "share": null })
);
setting_pair!(
    get_reliability,
    put_reliability,
    "min_reliability_floor",
    json!({ "floor": null })
);
setting_pair!(
    get_moment_attr,
    put_moment_attr,
    "provider_moment_attribution",
    json!({ "enabled": false })
);

async fn settings_version() -> Response {
    Json(json!({ "version": env!("CARGO_PKG_VERSION") })).into_response()
}

async fn get_url_tokens(State(state): State<AppState>) -> Response {
    let rows: Vec<exollmapi_db::schema::UrlTokenRow> =
        sqlx::query_as("SELECT * FROM url_tokens WHERE revoked_at IS NULL ORDER BY id ASC")
            .fetch_all(state.db.pool())
            .await
            .unwrap_or_default();
    Json(json!({
        "tokens": rows.into_iter().map(|row| json!({
            "id": row.id,
            "label": row.label,
            "tokenPrefix": row.token_prefix,
            "createdAt": row.created_at,
            "lastUsedAt": row.last_used_at,
            "revokedAt": row.revoked_at,
        })).collect::<Vec<_>>(),
    }))
    .into_response()
}

async fn create_url_token(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    let label = body.get("label").and_then(Value::as_str).unwrap_or("");
    let token = random_token("ext_");
    let prefix: String = token.chars().take(8).collect();
    let result =
        sqlx::query("INSERT INTO url_tokens (token_hash, label, token_prefix) VALUES (?, ?, ?)")
            .bind(hash_token(&token))
            .bind(label)
            .bind(&prefix)
            .execute(state.db.pool())
            .await;
    let id = match result {
        Ok(result) => result.last_insert_rowid(),
        Err(e) => return api_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };
    (
        StatusCode::CREATED,
        Json(json!({
            "id": id,
            "label": label,
            "tokenPrefix": prefix,
            "token": token,
            "createdAt": chrono::Utc::now().to_rfc3339(),
            "lastUsedAt": null,
            "revokedAt": null,
        })),
    )
        .into_response()
}

async fn delete_url_token(State(state): State<AppState>, Path(id): Path<i64>) -> Response {
    let _ = sqlx::query("UPDATE url_tokens SET revoked_at = datetime('now') WHERE id = ?")
        .bind(id)
        .execute(state.db.pool())
        .await;
    StatusCode::NO_CONTENT.into_response()
}

async fn get_unified_key(State(state): State<AppState>) -> Response {
    let key = match repository::get_setting(state.db.pool(), "unified_api_key").await {
        Ok(Some(key)) if !key.is_empty() => key,
        Ok(_) => {
            let key = random_token("sk-exo-");
            if let Err(error) =
                repository::set_setting(state.db.pool(), "unified_api_key", &key).await
            {
                tracing::error!(%error, "Could not initialize the unified API key");
                return api_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Could not initialize the unified API key",
                );
            }
            key
        }
        Err(error) => {
            tracing::error!(%error, "Could not read the unified API key");
            return api_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Could not load the unified API key",
            );
        }
    };
    Json(json!({ "apiKey": key })).into_response()
}

async fn regenerate_unified_key(State(state): State<AppState>) -> Response {
    let key = random_token("sk-exo-");
    let _ = repository::set_setting(state.db.pool(), "unified_api_key", &key).await;
    Json(json!({ "apiKey": key })).into_response()
}

async fn get_proxy(State(state): State<AppState>) -> Response {
    let stored = get_setting_json(
        &state,
        "proxy",
        json!({
            "proxyUrl": null,
            "proxyMode": "forward",
            "fetchRelayTokenConfigured": false,
            "enabled": false,
            "bypassPlatforms": [],
            "active": false,
        }),
    )
    .await;
    Json(stored).into_response()
}

async fn put_proxy(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    let mut current = get_setting_json(
        &state,
        "proxy",
        json!({
            "proxyUrl": null,
            "proxyMode": "forward",
            "fetchRelayTokenConfigured": false,
            "enabled": false,
            "bypassPlatforms": [],
        }),
    )
    .await;
    if let (Some(current), Some(incoming)) = (current.as_object_mut(), body.as_object()) {
        for (key, value) in incoming {
            current.insert(key.clone(), value.clone());
        }
        current.insert(
            "fetchRelayTokenConfigured".into(),
            json!(current.get("fetchRelayToken").is_some()),
        );
        current.insert("active".into(), json!(current.get("enabled")));
    }
    put_setting_json(&state, "proxy", &current).await;
    Json(current).into_response()
}

async fn test_proxy(Json(body): Json<Value>) -> Response {
    let proxy_url = body.get("proxyUrl").and_then(Value::as_str).unwrap_or("");
    let proxy = match reqwest::Proxy::all(proxy_url) {
        Ok(proxy) => proxy,
        Err(e) => return api_error(StatusCode::BAD_REQUEST, e.to_string()),
    };
    let client = match reqwest::Client::builder().proxy(proxy).build() {
        Ok(client) => client,
        Err(e) => return api_error(StatusCode::BAD_REQUEST, e.to_string()),
    };
    let started = Instant::now();
    match client
        .get("https://api.ipify.org?format=json")
        .timeout(std::time::Duration::from_secs(10))
        .send()
        .await
    {
        Ok(response) if response.status().is_success() => Json(json!({
            "success": true,
            "latencyMs": started.elapsed().as_millis() as i64,
        }))
        .into_response(),
        Ok(response) => Json(json!({
            "success": false,
            "latencyMs": started.elapsed().as_millis() as i64,
            "error": format!("status {}", response.status()),
        }))
        .into_response(),
        Err(e) => Json(json!({
            "success": false,
            "latencyMs": started.elapsed().as_millis() as i64,
            "error": e.to_string(),
        }))
        .into_response(),
    }
}

// ── fallback / profile parity extras ────────────────────────────────────────

fn parse_budget_number(chars: &[char], start: usize) -> Option<(f64, usize)> {
    let mut end = start;
    while end < chars.len() && (chars[end].is_ascii_digit() || chars[end] == '.') {
        end += 1;
    }
    if end == start {
        return None;
    }
    let text: String = chars[start..end].iter().collect();
    text.parse::<f64>().ok().map(|value| (value, end))
}

/// Mirrors the original `parseBudget` label parser: first magnitude match wins,
/// ranges read the upper bound, request-count labels and unit-less numbers are
/// "no budget", and a per-day cap scales by 30.
pub(crate) fn parse_budget_label(label: &str) -> i64 {
    if label.is_empty() {
        return 0;
    }
    let lower = label.to_lowercase();
    let head: String = lower.split('(').next().unwrap_or("").trim().to_string();
    let chars: Vec<char> = head.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let num_start = if chars[i] == '~' { i + 1 } else { i };
        if num_start < chars.len() && chars[num_start].is_ascii_digit() {
            if let Some((first, mut end)) = parse_budget_number(&chars, num_start) {
                let mut high = first;
                if end < chars.len()
                    && chars[end] == '-'
                    && end + 1 < chars.len()
                    && chars[end + 1].is_ascii_digit()
                {
                    if let Some((second, end2)) = parse_budget_number(&chars, end + 1) {
                        high = second;
                        end = end2;
                    }
                }
                if end < chars.len() && (chars[end] == 'm' || chars[end] == 'k') {
                    let after = end + 1;
                    if after >= chars.len() || !chars[after].is_ascii_alphabetic() {
                        let tail: String = chars[after..].iter().collect();
                        let tail = tail.trim_start();
                        let request_words = [
                            "rpd", "rpm", "rph", "rps", "req", "request", "requests", "call",
                            "calls", "message", "messages", "prompt", "prompts", "neuron",
                            "neurons",
                        ];
                        let counts_requests = request_words.iter().any(|word| {
                            tail.starts_with(word) && {
                                let rest = &tail[word.len()..];
                                rest.chars()
                                    .next()
                                    .map(|c| !c.is_ascii_alphanumeric())
                                    .unwrap_or(true)
                            }
                        });
                        if !counts_requests {
                            let tokens = high
                                * if chars[end] == 'm' {
                                    1_000_000.0
                                } else {
                                    1_000.0
                                };
                            let period = tail
                                .split(|c| c == ',' || c == '·' || c == ';')
                                .next()
                                .unwrap_or("");
                            let per_day = period.contains("day")
                                || period.contains("daily")
                                || period.contains("24h");
                            return (if per_day { tokens * 30.0 } else { tokens }) as i64;
                        }
                    }
                }
                i = end.max(i + 1);
                continue;
            }
        }
        i += 1;
    }
    0
}

pub(crate) fn effective_monthly_budget(label: &str, tpd_limit: Option<i64>) -> i64 {
    let from_label = parse_budget_label(label);
    if from_label > 0 {
        return from_label;
    }
    match tpd_limit {
        Some(limit) if limit > 0 => limit * 30,
        _ => 0,
    }
}

fn monthly_budget_score(label: &str, tpd_limit: Option<i64>) -> f64 {
    if let Some(limit) = tpd_limit {
        return (limit * 30) as f64;
    }
    if label.to_lowercase().contains("unlimited") || label.contains('∞') {
        return f64::INFINITY;
    }
    parse_budget_label(label) as f64
}

fn infer_pool_for_platform(platform: &str, model_id: Option<&str>) -> String {
    let model = model_id.unwrap_or("").trim();
    let pool = match platform {
        "openrouter" => {
            if model.ends_with(":free") {
                "openrouter::free"
            } else {
                "openrouter::account"
            }
        }
        "google" => "google::project",
        "groq" => "groq::account",
        "cerebras" => "cerebras::shared",
        "sail" => "sail::monthly-credit",
        "aclide" => "aclide::monthly-credit",
        "speka" => "speka::monthly-credit",
        "nabh" => "nabh::monthly-credit",
        "zro" => "zro::daily-free",
        "novai" => "novai::daily-free",
        "varosity" => "varosity::account-credit",
        "rime" => "rime::monthly-credit",
        "typecast" => "typecast::monthly-credit",
        "cartesia" => "cartesia::monthly-credit",
        "silvr" => "silvr::daily-free",
        "freetts" => "freetts::monthly-characters",
        "freeinference" => "freeinference::daily-free",
        "freemodel" => "freemodel::account-free",
        "apinex" => "apinex::daily-free",
        "onomeo" => "onomeo::five-hour-free",
        "iteracompute" => "iteracompute::monthly-free",
        "plugsky" => "plugsky::fair-use",
        "inferbase" => "inferbase::managed-free",
        "simplellm" => "simplellm::free",
        "electronhub" => {
            if model.ends_with(":free") {
                "electronhub::daily-free"
            } else {
                "electronhub::weekly-credit"
            }
        }
        "experiential" => "experiential::monthly-credit",
        "router9" => "router9::monthly-credit",
        "septor" => "septor::daily-free",
        "clod" => "clod::daily-free",
        "speechify" => "speechify::monthly-characters",
        "roboflow" => "roboflow::monthly-credits",
        "blaze" => "blaze::daily-free",
        "lucidity" => "lucidity::daily-free",
        "airforce" => "airforce::daily-free",
        "dreamprompting" => "dreamprompting::daily-free",
        "waterfall" => "waterfall::community-free",
        "logfare" => "logfare::fair-use",
        "bai" => "bai::promo",
        "radeon" => "radeon::daily-free",
        "sambanova" => "sambanova::shared",
        "nvidia" => "nvidia::credit-pool",
        "mistral" => "mistral::experiment-pool",
        "cohere" => "cohere::trial-pool",
        "cloudflare" => "cloudflare::account",
        "zhipu" => "zhipu::account",
        "ollama" => "ollama::cloud",
        "kilo" => "kilo::anonymous",
        "pollinations" => "pollinations::account",
        "llm7" => "llm7::anonymous",
        "aihorde" => "aihorde::anonymous",
        "huggingface" => "huggingface::router",
        "opencode" => "opencode::promo",
        "routeway" => "routeway::free",
        "bazaarlink" => "bazaarlink::free",
        "ainative" => "ainative::account",
        "aion" => "aion::free",
        "requesty" => "requesty::free",
        "navy" => "navy::free",
        "nara" => "nara::free",
        "sealion" => "sealion::free",
        other => return format!("{}::account", other),
    };
    pool.to_string()
}

async fn active_profile_id_of(state: &AppState) -> Option<i64> {
    repository::get_setting(state.db.pool(), "active_profile_id")
        .await
        .ok()
        .flatten()
        .and_then(|value| value.trim().parse::<i64>().ok())
}

async fn setting_string(state: &AppState, key: &str) -> Option<String> {
    repository::get_setting(state.db.pool(), key)
        .await
        .ok()
        .flatten()
}

fn weights_object_ok(value: &Value) -> bool {
    let read = |name: &str| value.get(name).and_then(Value::as_f64).unwrap_or(-1.0);
    let (reliability, speed, intelligence) =
        (read("reliability"), read("speed"), read("intelligence"));
    reliability >= 0.0
        && speed >= 0.0
        && intelligence >= 0.0
        && reliability + speed + intelligence > 0.0
}

async fn routing_custom_weights(state: &AppState) -> Value {
    setting_string(state, "routing_custom_weights")
        .await
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .filter(weights_object_ok)
        .unwrap_or_else(|| json!({ "reliability": 0.5, "speed": 0.25, "intelligence": 0.25 }))
}

fn preset_weights(strategy: &str) -> Option<Value> {
    match strategy {
        "balanced" => Some(json!({ "reliability": 0.5, "speed": 0.25, "intelligence": 0.25 })),
        "smartest" => Some(json!({ "reliability": 0.35, "speed": 0.1, "intelligence": 0.55 })),
        "fastest" => Some(json!({ "reliability": 0.35, "speed": 0.55, "intelligence": 0.1 })),
        "reliable" => Some(json!({ "reliability": 0.7, "speed": 0.15, "intelligence": 0.15 })),
        _ => None,
    }
}

const ROUTING_STRATEGIES: [&str; 7] = [
    "priority", "balanced", "smartest", "fastest", "reliable", "custom", "decision",
];

async fn routing_strategy(state: &AppState) -> String {
    setting_string(state, "routing_strategy")
        .await
        .filter(|value| ROUTING_STRATEGIES.contains(&value.as_str()))
        .unwrap_or_else(|| "balanced".to_string())
}

async fn cooldown_ceiling(state: &AppState) -> Option<i64> {
    const MIN: i64 = 60_000;
    const MAX: i64 = 86_400_000;
    setting_string(state, "routing_cooldown_ceiling_ms")
        .await
        .and_then(|raw| raw.trim().parse::<i64>().ok())
        .filter(|value| (MIN..=MAX).contains(value))
}

async fn decision_routing_status(state: &AppState) -> Value {
    let model = setting_string(state, "routing_decision_model")
        .await
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "auto".to_string());
    let min_probability = setting_string(state, "routing_decision_min_probability")
        .await
        .and_then(|value| value.trim().parse::<f64>().ok())
        .filter(|value| (0.0..=1.0).contains(value))
        .unwrap_or(0.5);

    let candidates: Vec<(String, String)> = sqlx::query_as(
        "SELECT platform, model_id FROM media_models WHERE modality = 'decision' AND enabled = 1 ORDER BY priority ASC, id ASC",
    )
    .fetch_all(state.db.pool())
    .await
    .unwrap_or_default();

    let usable: Vec<(String, i64)> = sqlx::query_as(
        "SELECT platform, COUNT(*) FROM api_keys WHERE enabled = 1 AND status IN ('healthy', 'unknown') GROUP BY platform",
    )
    .fetch_all(state.db.pool())
    .await
    .unwrap_or_default();
    let usable_map: HashMap<String, i64> = usable.into_iter().collect();

    let filtered: Vec<&(String, String)> = candidates
        .iter()
        .filter(|(platform, id)| {
            if model == "auto" {
                platform != "beatapi"
            } else {
                id == &model
            }
        })
        .collect();

    let mut platforms: Vec<String> = filtered
        .iter()
        .map(|(platform, _)| platform.clone())
        .collect();
    platforms.sort();
    platforms.dedup();
    let ready = filtered
        .iter()
        .any(|(platform, _)| usable_map.get(platform).copied().unwrap_or(0) > 0);

    json!({
        "model": model,
        "minProbability": min_probability,
        "ready": ready,
        "hasModels": !filtered.is_empty(),
        "keyPlatforms": platforms,
        "counts": {},
        "fallbacks": {},
        "recent": [],
    })
}

#[derive(sqlx::FromRow)]
struct ChainRow {
    model_db_id: i64,
    platform: String,
    model_id: String,
    display_name: String,
    intelligence_rank: i64,
    speed_rank: i64,
    monthly_token_budget: String,
    tpd_limit: Option<i64>,
    rpm_limit: Option<i64>,
    rpd_limit: Option<i64>,
    tpm_limit: Option<i64>,
    enabled: i64,
}

async fn chain_rows(state: &AppState) -> Vec<ChainRow> {
    if let Some(profile_id) = active_profile_id_of(state).await {
        if repository::get_profile(state.db.pool(), profile_id)
            .await
            .ok()
            .flatten()
            .is_some()
        {
            return sqlx::query_as::<_, ChainRow>(
                "SELECT m.id AS model_db_id, m.platform, m.model_id, m.display_name,
                        m.intelligence_rank, m.speed_rank, m.monthly_token_budget,
                        m.tpd_limit, m.rpm_limit, m.rpd_limit, m.tpm_limit,
                        pm.enabled AS enabled
                 FROM profile_models pm
                 JOIN models m ON m.id = pm.model_db_id
                 WHERE pm.profile_id = ? AND m.enabled = 1
                 ORDER BY pm.priority ASC",
            )
            .bind(profile_id)
            .fetch_all(state.db.pool())
            .await
            .unwrap_or_default();
        }
    }
    sqlx::query_as::<_, ChainRow>(
        "SELECT m.id AS model_db_id, m.platform, m.model_id, m.display_name,
                m.intelligence_rank, m.speed_rank, m.monthly_token_budget,
                m.tpd_limit, m.rpm_limit, m.rpd_limit, m.tpm_limit,
                fc.enabled AS enabled
         FROM fallback_config fc
         JOIN models m ON m.id = fc.model_db_id
         WHERE m.enabled = 1
         ORDER BY fc.priority ASC",
    )
    .fetch_all(state.db.pool())
    .await
    .unwrap_or_default()
}

async fn routing_snapshot(state: &AppState) -> Value {
    let strategy = routing_strategy(state).await;
    let custom_weights = routing_custom_weights(state).await;
    let key_selection = setting_string(state, "key_selection_strategy")
        .await
        .filter(|value| matches!(value.as_str(), "auto" | "least-remaining" | "round-robin"))
        .unwrap_or_else(|| "auto".to_string());
    let explore_enabled = setting_string(state, "routing_explore_enabled")
        .await
        .as_deref()
        == Some("1");

    let peak_enabled = setting_string(state, "routing_peak_hours_adjust")
        .await
        .as_deref()
        == Some("1");
    let peak_start = setting_string(state, "routing_peak_start_hour")
        .await
        .and_then(|value| value.trim().parse::<i64>().ok())
        .filter(|hour| (0..=23).contains(hour))
        .unwrap_or(18);
    let peak_end = setting_string(state, "routing_peak_end_hour")
        .await
        .and_then(|value| value.trim().parse::<i64>().ok())
        .filter(|hour| (0..=23).contains(hour))
        .unwrap_or(6);
    let peak_timezone = setting_string(state, "routing_peak_timezone")
        .await
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "UTC".to_string());

    let weights = match strategy.as_str() {
        "priority" => Value::Null,
        "custom" | "decision" => custom_weights.clone(),
        other => preset_weights(other).unwrap_or_else(|| custom_weights.clone()),
    };

    let weight_vector = if weights.is_null() {
        preset_weights("balanced").unwrap()
    } else {
        weights.clone()
    };
    let weight_of = |name: &str| {
        weight_vector
            .get(name)
            .and_then(Value::as_f64)
            .unwrap_or(0.0)
    };

    let chain = chain_rows(state).await;
    let stats: Vec<(String, String, i64, i64)> = sqlx::query_as(
        "SELECT platform, model_id,
                SUM(CASE WHEN status = 'success' THEN 1 ELSE 0 END),
                COUNT(*)
         FROM requests
         WHERE created_at >= datetime('now', '-30 days') AND model_id IS NOT NULL AND model_id <> ''
         GROUP BY platform, model_id",
    )
    .fetch_all(state.db.pool())
    .await
    .unwrap_or_default();
    let stats_map: HashMap<(String, String), (i64, i64)> = stats
        .into_iter()
        .map(|(platform, model_id, success, total)| ((platform, model_id), (success, total)))
        .collect();

    let key_counts: Vec<(String, i64)> = sqlx::query_as(
        "SELECT platform, COUNT(*) FROM api_keys WHERE enabled = 1 AND status IN ('healthy', 'unknown') GROUP BY platform",
    )
    .fetch_all(state.db.pool())
    .await
    .unwrap_or_default();
    let key_counts: HashMap<String, i64> = key_counts.into_iter().collect();

    let (speed_min, speed_max) = chain.iter().fold((i64::MAX, i64::MIN), |(lo, hi), row| {
        (lo.min(row.speed_rank), hi.max(row.speed_rank))
    });
    let (intel_min, intel_max) = chain.iter().fold((i64::MAX, i64::MIN), |(lo, hi), row| {
        (lo.min(row.intelligence_rank), hi.max(row.intelligence_rank))
    });

    let normalize = |value: i64, lo: i64, hi: i64| -> f64 {
        if hi <= lo {
            1.0
        } else {
            let ratio = (value - lo) as f64 / (hi - lo) as f64;
            (1.0 - ratio).clamp(0.0, 1.0)
        }
    };

    let mut scores: Vec<Value> = chain
        .iter()
        .map(|row| {
            let (success, total) = stats_map
                .get(&(row.platform.clone(), row.model_id.clone()))
                .copied()
                .unwrap_or((0, 0));
            let reliability = if total > 0 {
                success as f64 / total as f64
            } else {
                0.5
            };
            let speed = normalize(row.speed_rank, speed_min, speed_max);
            let intelligence = normalize(row.intelligence_rank, intel_min, intel_max);
            let headroom = 1.0;
            let rate_limit = 1.0;
            let score = weight_of("reliability") * reliability
                + weight_of("speed") * speed
                + weight_of("intelligence") * intelligence;
            json!({
                "modelDbId": row.model_db_id,
                "platform": row.platform,
                "modelId": row.model_id,
                "displayName": row.display_name,
                "enabled": row.enabled == 1,
                "reliability": (reliability * 1000.0).round() / 1000.0,
                "speed": (speed * 1000.0).round() / 1000.0,
                "intelligence": (intelligence * 1000.0).round() / 1000.0,
                "headroom": headroom,
                "rateLimit": rate_limit,
                "score": (score * 1000.0).round() / 1000.0,
                "totalRequests": total,
            })
        })
        .collect();
    scores.sort_by(|a, b| {
        let left = a.get("score").and_then(Value::as_f64).unwrap_or(0.0);
        let right = b.get("score").and_then(Value::as_f64).unwrap_or(0.0);
        right
            .partial_cmp(&left)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let decision = decision_routing_status(state).await;

    json!({
        "strategy": strategy,
        "keySelectionStrategy": key_selection,
        "weights": weights,
        "customWeights": custom_weights,
        "exploreEnabled": explore_enabled,
        "peakAdjusted": false,
        "peakHoursAdjust": peak_enabled,
        "peakStartHour": peak_start,
        "peakEndHour": peak_end,
        "peakTimezone": peak_timezone,
        "cooldownCeilingMs": cooldown_ceiling(state).await,
        "presets": {
            "balanced": preset_weights("balanced").unwrap(),
            "smartest": preset_weights("smartest").unwrap(),
            "fastest": preset_weights("fastest").unwrap(),
            "reliable": preset_weights("reliable").unwrap(),
        },
        "decision": decision,
        "scores": scores,
        "keyCounts": key_counts,
    })
}

async fn get_fallback_routing(State(state): State<AppState>) -> Response {
    Json(routing_snapshot(&state).await).into_response()
}

async fn put_fallback_routing(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    let Some(obj) = body.as_object() else {
        return api_error(StatusCode::BAD_REQUEST, "Expected an object");
    };

    if let Some(strategy) = obj.get("strategy") {
        let Some(strategy) = strategy.as_str() else {
            return api_error(StatusCode::BAD_REQUEST, "strategy must be a string");
        };
        if !ROUTING_STRATEGIES.contains(&strategy) {
            return api_error(
                StatusCode::BAD_REQUEST,
                format!(
                    "Unknown strategy: {}. Use: {}",
                    strategy,
                    ROUTING_STRATEGIES.join(", ")
                ),
            );
        }
    }

    if let Some(weights) = obj.get("weights") {
        if !weights_object_ok(weights) {
            return api_error(StatusCode::BAD_REQUEST, "Invalid custom weights");
        }
        let reliability = weights
            .get("reliability")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        let speed = weights.get("speed").and_then(Value::as_f64).unwrap_or(0.0);
        let intelligence = weights
            .get("intelligence")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        let sum = reliability + speed + intelligence;
        let normalized = json!({
            "reliability": reliability / sum,
            "speed": speed / sum,
            "intelligence": intelligence / sum,
        });
        put_setting_json(&state, "routing_custom_weights", &normalized).await;
    }

    if let Some(strategy) = obj.get("strategy").and_then(Value::as_str) {
        let _ = repository::set_setting(state.db.pool(), "routing_strategy", strategy).await;
    }
    if let Some(explore) = obj.get("exploreEnabled").and_then(Value::as_bool) {
        let _ = repository::set_setting(
            state.db.pool(),
            "routing_explore_enabled",
            if explore { "1" } else { "0" },
        )
        .await;
    }
    if let Some(selection) = obj.get("keySelectionStrategy") {
        let Some(selection) = selection.as_str() else {
            return api_error(
                StatusCode::BAD_REQUEST,
                "keySelectionStrategy must be a string",
            );
        };
        if !matches!(selection, "auto" | "least-remaining" | "round-robin") {
            return api_error(
                StatusCode::BAD_REQUEST,
                "keySelectionStrategy must be auto, least-remaining or round-robin",
            );
        }
        let _ = repository::set_setting(state.db.pool(), "key_selection_strategy", selection).await;
    }
    if let Some(ceiling) = obj.get("cooldownCeilingMs") {
        if ceiling.is_null() {
            let _ = sqlx::query("DELETE FROM settings WHERE key = 'routing_cooldown_ceiling_ms'")
                .execute(state.db.pool())
                .await;
        } else {
            let Some(value) = ceiling.as_i64() else {
                return api_error(
                    StatusCode::BAD_REQUEST,
                    "cooldownCeilingMs must be an integer or null",
                );
            };
            if !(60_000..=86_400_000).contains(&value) {
                return api_error(
                    StatusCode::BAD_REQUEST,
                    "cooldownCeilingMs must be between 60000 and 86400000 ms",
                );
            }
            let _ = repository::set_setting(
                state.db.pool(),
                "routing_cooldown_ceiling_ms",
                &value.to_string(),
            )
            .await;
        }
    }
    if let Some(model) = obj.get("decisionModel") {
        let Some(model) = model
            .as_str()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        else {
            return api_error(
                StatusCode::BAD_REQUEST,
                "decision model must be a model id or \"auto\"",
            );
        };
        let _ = repository::set_setting(state.db.pool(), "routing_decision_model", model).await;
    }
    if let Some(probability) = obj.get("decisionMinProbability") {
        let Some(probability) = probability.as_f64() else {
            return api_error(
                StatusCode::BAD_REQUEST,
                "minProbability must be between 0 and 1",
            );
        };
        if !(0.0..=1.0).contains(&probability) {
            return api_error(
                StatusCode::BAD_REQUEST,
                "minProbability must be between 0 and 1",
            );
        }
        let _ = repository::set_setting(
            state.db.pool(),
            "routing_decision_min_probability",
            &probability.to_string(),
        )
        .await;
    }
    if obj.contains_key("peakHoursAdjust")
        || obj.contains_key("peakStartHour")
        || obj.contains_key("peakEndHour")
        || obj.contains_key("peakTimezone")
    {
        if let Some(enabled) = obj.get("peakHoursAdjust") {
            let Some(enabled) = enabled.as_bool() else {
                return api_error(StatusCode::BAD_REQUEST, "peakHoursAdjust must be a boolean");
            };
            let _ = repository::set_setting(
                state.db.pool(),
                "routing_peak_hours_adjust",
                if enabled { "1" } else { "0" },
            )
            .await;
        }
        for (field, key) in [
            ("peakStartHour", "routing_peak_start_hour"),
            ("peakEndHour", "routing_peak_end_hour"),
        ] {
            if let Some(value) = obj.get(field) {
                let Some(hour) = value.as_i64() else {
                    return api_error(
                        StatusCode::BAD_REQUEST,
                        format!("{} must be an integer", field),
                    );
                };
                if !(0..=23).contains(&hour) {
                    return api_error(
                        StatusCode::BAD_REQUEST,
                        format!("{} must be an integer between 0 and 23", field),
                    );
                }
                let _ = repository::set_setting(state.db.pool(), key, &hour.to_string()).await;
            }
        }
        if let Some(value) = obj.get("peakTimezone") {
            let Some(timezone) = value
                .as_str()
                .map(str::trim)
                .filter(|value| !value.is_empty())
            else {
                return api_error(
                    StatusCode::BAD_REQUEST,
                    "peakTimezone must be a valid IANA timezone name",
                );
            };
            let _ =
                repository::set_setting(state.db.pool(), "routing_peak_timezone", timezone).await;
        }
    }

    Json(routing_snapshot(&state).await).into_response()
}

async fn fallback_quota_forecast(State(state): State<AppState>) -> Response {
    const WINDOW_MINUTES: i64 = 10;
    const MIN_FORECAST_REQUESTS: i64 = 3;
    const WARNING_REMAINING_RATIO: f64 = 0.2;
    const WARNING_EXHAUSTION_MS: i64 = 2 * 60 * 60 * 1_000;
    const MAX_OBSERVATION_AGE_MS: i64 = WINDOW_MINUTES * 60 * 1_000;

    let now_ms = now_ms();
    let since = chrono::Utc::now() - chrono::Duration::minutes(WINDOW_MINUTES);
    let since_str = since.format("%Y-%m-%d %H:%M:%S").to_string();

    #[derive(sqlx::FromRow)]
    struct ActivityRow {
        platform: String,
        model_id: String,
        count: i64,
    }
    let activity: Vec<ActivityRow> = sqlx::query_as(
        "SELECT platform, model_id, COUNT(*) AS count
         FROM requests
         WHERE created_at >= ? AND status = 'success'
         GROUP BY platform, model_id",
    )
    .bind(&since_str)
    .fetch_all(state.db.pool())
    .await
    .unwrap_or_default();

    let mut counts: HashMap<String, (String, i64)> = HashMap::new();
    for row in &activity {
        let pool = infer_pool_for_platform(&row.platform, Some(&row.model_id));
        let entry = counts
            .entry(pool)
            .or_insert_with(|| (row.platform.clone(), 0));
        entry.1 += row.count;
    }

    #[derive(sqlx::FromRow)]
    struct QuotaRow {
        platform: String,
        quota_pool_key: String,
        limit_value: Option<i64>,
        remaining_value: Option<i64>,
        reset_at: Option<String>,
        confidence: f64,
        observed_at: String,
    }
    let quota_rows: Vec<QuotaRow> = sqlx::query_as(
        "SELECT platform, quota_pool_key, limit_value, remaining_value, reset_at,
                confidence, observed_at
         FROM provider_quota_state
         WHERE metric = 'requests'",
    )
    .fetch_all(state.db.pool())
    .await
    .unwrap_or_default();

    let parse_sqlite_utc = |value: &str| -> Option<i64> {
        chrono::NaiveDateTime::parse_from_str(value.trim(), "%Y-%m-%d %H:%M:%S")
            .ok()
            .map(|naive| naive.and_utc().timestamp_millis())
    };
    let parse_rfc3339 = |value: &str| -> Option<i64> {
        chrono::DateTime::parse_from_rfc3339(value.trim())
            .ok()
            .map(|parsed| parsed.timestamp_millis())
    };
    let parse_time =
        |value: &str| -> Option<i64> { parse_rfc3339(value).or_else(|| parse_sqlite_utc(value)) };

    let unavailable_reason = |row: &QuotaRow| -> Option<&'static str> {
        let limit = row.limit_value.unwrap_or(0);
        let remaining = row.remaining_value;
        if limit <= 0 || remaining.is_none() || remaining.unwrap() < 0 || remaining.unwrap() > limit
        {
            return Some("quota_not_reported");
        }
        let observed = parse_time(&row.observed_at);
        let reset = row.reset_at.as_deref().and_then(parse_time);
        if observed.is_none()
            || observed.unwrap() > now_ms
            || now_ms - observed.unwrap() > MAX_OBSERVATION_AGE_MS
            || reset.map(|value| value <= now_ms).unwrap_or(false)
        {
            return Some("stale_observation");
        }
        if !(row.confidence.is_finite() && row.confidence >= 0.7) {
            return Some("low_confidence");
        }
        if reset.is_none() {
            return Some("reset_not_reported");
        }
        None
    };

    let rank = |row: &QuotaRow| -> i64 {
        match unavailable_reason(row) {
            None => 0,
            Some("reset_not_reported") => 1,
            Some("quota_not_reported") => 3,
            _ => 2,
        }
    };

    let mut selected: HashMap<String, &QuotaRow> = HashMap::new();
    for row in &quota_rows {
        match selected.get(&row.quota_pool_key) {
            None => {
                selected.insert(row.quota_pool_key.clone(), row);
            }
            Some(previous) => {
                let score = |candidate: &QuotaRow| -> f64 {
                    match (candidate.limit_value, candidate.remaining_value) {
                        (Some(limit), Some(remaining)) if limit > 0 => {
                            (remaining as f64 / limit as f64 * 100.0).round()
                        }
                        _ => f64::INFINITY,
                    }
                };
                if rank(row) < rank(previous)
                    || (rank(row) == rank(previous) && score(row) < score(previous))
                {
                    selected.insert(row.quota_pool_key.clone(), row);
                }
            }
        }
    }

    let mut pools: Vec<Value> = Vec::new();
    let mut seen_pools: Vec<String> = Vec::new();
    for row in selected.values() {
        seen_pools.push(row.quota_pool_key.clone());
        let reason = unavailable_reason(row);
        let (platform, count) = counts
            .get(&row.quota_pool_key)
            .cloned()
            .unwrap_or_else(|| (row.platform.clone(), 0));
        let rate = (count as f64 / WINDOW_MINUTES as f64 * 100.0).round() / 100.0;
        let known = reason != Some("quota_not_reported");
        let limit = row.limit_value;
        let remaining = row.remaining_value;
        let remaining_pct = if known {
            match (limit, remaining) {
                (Some(limit), Some(remaining)) if limit > 0 => {
                    Some((remaining as f64 / limit as f64 * 100.0).round() as i64)
                }
                _ => None,
            }
        } else {
            None
        };
        let reset_ms = row.reset_at.as_deref().and_then(parse_time);
        let reset_at = reset_ms.map(|value| {
            chrono::DateTime::<chrono::Utc>::from_timestamp_millis(value)
                .map(|dt| dt.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
                .unwrap_or_default()
        });
        let estimated_exhaustion_at = if reason.is_none()
            && count >= MIN_FORECAST_REQUESTS
            && remaining.unwrap_or(0) > 0
            && rate > 0.0
        {
            let minutes_until_empty = remaining.unwrap() as f64 / rate;
            let mut ms = now_ms + (minutes_until_empty * 60_000.0).ceil() as i64;
            if let Some(reset) = reset_ms {
                if reset < ms {
                    ms = reset;
                }
            }
            if ms <= now_ms {
                None
            } else {
                chrono::DateTime::<chrono::Utc>::from_timestamp_millis(ms)
                    .map(|dt| dt.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
            }
        } else {
            None
        };
        let status = match reason {
            Some("quota_not_reported") => "unknown",
            Some("stale_observation") => "stale",
            Some(_) => "unavailable",
            None => {
                if remaining == Some(0) {
                    "exhausted"
                } else if count < MIN_FORECAST_REQUESTS {
                    "insufficient_data"
                } else if estimated_exhaustion_at.is_some() {
                    "forecast"
                } else {
                    "resets_first"
                }
            }
        };
        let mut warning: Option<&str> = None;
        if reason.is_none() {
            let ratio = match (limit, remaining) {
                (Some(limit), Some(remaining)) if limit > 0 => remaining as f64 / limit as f64,
                _ => 1.0,
            };
            if ratio < WARNING_REMAINING_RATIO {
                warning = Some("low_balance");
            } else if let Some(ref exhaustion) = estimated_exhaustion_at {
                if let Ok(parsed) = chrono::DateTime::parse_from_rfc3339(exhaustion) {
                    if parsed.timestamp_millis() - now_ms <= WARNING_EXHAUSTION_MS {
                        warning = Some("exhausting_soon");
                    }
                }
            }
        }
        pools.push(json!({
            "platform": platform,
            "pool": row.quota_pool_key,
            "limit": limit,
            "remaining": remaining,
            "remainingPct": remaining_pct,
            "observedAt": row.observed_at,
            "resetAt": reset_at,
            "recentRequestCount": count,
            "ratePerMin": rate,
            "estimatedExhaustionAt": estimated_exhaustion_at,
            "unavailableReason": reason,
            "status": status,
            "warning": warning,
        }));
    }
    for (pool, (platform, count)) in &counts {
        if seen_pools.contains(pool) {
            continue;
        }
        pools.push(json!({
            "platform": platform,
            "pool": pool,
            "limit": Value::Null,
            "remaining": Value::Null,
            "remainingPct": Value::Null,
            "observedAt": Value::Null,
            "resetAt": Value::Null,
            "recentRequestCount": count,
            "ratePerMin": (*count as f64 / WINDOW_MINUTES as f64 * 100.0).round() / 100.0,
            "estimatedExhaustionAt": Value::Null,
            "unavailableReason": "quota_not_reported",
            "status": "unknown",
            "warning": Value::Null,
        }));
    }
    pools.sort_by(|a, b| {
        let left = a.get("warning").map(Value::is_string).unwrap_or(false);
        let right = b.get("warning").map(Value::is_string).unwrap_or(false);
        right.cmp(&left).then_with(|| {
            a.get("pool")
                .and_then(Value::as_str)
                .unwrap_or("")
                .cmp(b.get("pool").and_then(Value::as_str).unwrap_or(""))
        })
    });

    let generated_at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    Json(json!({
        "generatedAt": generated_at,
        "observationWindowMinutes": WINDOW_MINUTES,
        "minimumRequests": MIN_FORECAST_REQUESTS,
        "pools": pools,
    }))
    .into_response()
}

async fn penalty_inspector(State(state): State<AppState>) -> Response {
    const LOOKBACK_MINUTES: i64 = 30;
    const MAX_ERRORS_PER_MODEL: usize = 5;

    let now = now_ms();
    let since = chrono::Utc::now() - chrono::Duration::minutes(LOOKBACK_MINUTES);
    let since_str = since.format("%Y-%m-%d %H:%M:%S").to_string();

    #[derive(sqlx::FromRow)]
    struct CooldownRow {
        model_db_id: Option<i64>,
        platform: String,
        model_id: String,
        display_name: Option<String>,
        model_enabled: Option<i64>,
        fallback_enabled: Option<i64>,
        priority: Option<i64>,
        key_id: i64,
        key_label: Option<String>,
        key_status: Option<String>,
        expires_at_ms: i64,
    }
    let cooldowns: Vec<CooldownRow> = sqlx::query_as(
        "SELECT m.id AS model_db_id, c.platform, c.model_id, m.display_name,
                m.enabled AS model_enabled, fc.enabled AS fallback_enabled, fc.priority AS priority,
                c.key_id, ak.label AS key_label, ak.status AS key_status, c.expires_at_ms
         FROM rate_limit_cooldowns c
         LEFT JOIN models m ON m.platform = c.platform AND m.model_id = c.model_id
         LEFT JOIN fallback_config fc ON fc.model_db_id = m.id
         LEFT JOIN api_keys ak ON ak.id = c.key_id
         WHERE c.expires_at_ms > ?",
    )
    .bind(now)
    .fetch_all(state.db.pool())
    .await
    .unwrap_or_default();

    #[derive(sqlx::FromRow)]
    struct ErrorRow {
        id: i64,
        platform: String,
        model_id: String,
        display_name: Option<String>,
        model_enabled: Option<i64>,
        fallback_enabled: Option<i64>,
        priority: Option<i64>,
        key_id: Option<i64>,
        key_label: Option<String>,
        error: Option<String>,
        latency_ms: i64,
        created_at: String,
    }
    let errors: Vec<ErrorRow> = sqlx::query_as(
        "SELECT r.id, r.platform, r.model_id, m.display_name,
                m.enabled AS model_enabled, fc.enabled AS fallback_enabled, fc.priority AS priority,
                r.key_id, ak.label AS key_label, r.error, r.latency_ms, r.created_at
         FROM requests r
         LEFT JOIN models m ON m.platform = r.platform AND m.model_id = r.model_id
         LEFT JOIN fallback_config fc ON fc.model_db_id = m.id
         LEFT JOIN api_keys ak ON ak.id = r.key_id
         WHERE r.status <> 'success' AND r.created_at >= ?
         ORDER BY r.created_at DESC",
    )
    .bind(&since_str)
    .fetch_all(state.db.pool())
    .await
    .unwrap_or_default();

    let mut rows: HashMap<String, Value> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    let row_key = |model_db_id: Option<i64>, platform: &str, model_id: &str| -> String {
        match model_db_id {
            Some(id) => format!("id:{}", id),
            None => format!("model:{}:{}", platform, model_id),
        }
    };
    let ensure_row = |rows: &mut HashMap<String, Value>,
                      order: &mut Vec<String>,
                      model_db_id: Option<i64>,
                      platform: &str,
                      model_id: &str,
                      display_name: Option<&str>,
                      model_enabled: Option<i64>,
                      fallback_enabled: Option<i64>,
                      priority: Option<i64>|
     -> String {
        let key = row_key(model_db_id, platform, model_id);
        rows.entry(key.clone()).or_insert_with(|| {
            order.push(key.clone());
            json!({
                "modelDbId": model_db_id,
                "platform": platform,
                "modelId": model_id,
                "displayName": display_name.unwrap_or(model_id),
                "enabled": model_enabled != Some(0),
                "fallbackEnabled": fallback_enabled != Some(0),
                "priority": priority,
                "penalty": { "hits": 0, "value": 0.0, "rateLimitFactor": 1.0 },
                "cooldowns": [],
                "recentErrors": [],
                "recentErrorCount": 0,
                "reasons": [],
            })
        });
        key
    };

    for row in &cooldowns {
        let key = ensure_row(
            &mut rows,
            &mut order,
            row.model_db_id,
            &row.platform,
            &row.model_id,
            row.display_name.as_deref(),
            row.model_enabled,
            row.fallback_enabled,
            row.priority,
        );
        if let Some(entry) = rows.get_mut(&key) {
            if let Some(cooldown_list) = entry.get_mut("cooldowns").and_then(Value::as_array_mut) {
                cooldown_list.push(json!({
                    "keyId": row.key_id,
                    "keyLabel": row.key_label,
                    "keyStatus": row.key_status,
                    "expiresAtMs": row.expires_at_ms,
                    "expiresInMs": (row.expires_at_ms - now).max(0),
                }));
            }
            if let Some(reasons) = entry.get_mut("reasons").and_then(Value::as_array_mut) {
                let flag = json!("cooldown");
                if !reasons.contains(&flag) {
                    reasons.push(flag);
                }
            }
        }
    }

    let mut error_counts: HashMap<String, i64> = HashMap::new();
    for row in &errors {
        let key = ensure_row(
            &mut rows,
            &mut order,
            None,
            &row.platform,
            &row.model_id,
            row.display_name.as_deref(),
            row.model_enabled,
            row.fallback_enabled,
            row.priority,
        );
        let count = error_counts.entry(key.clone()).or_insert(0);
        *count += 1;
        if (*count as usize) <= MAX_ERRORS_PER_MODEL {
            if let Some(entry) = rows.get_mut(&key) {
                if let Some(error_list) =
                    entry.get_mut("recentErrors").and_then(Value::as_array_mut)
                {
                    error_list.push(json!({
                        "id": row.id,
                        "keyId": row.key_id,
                        "keyLabel": row.key_label,
                        "error": row.error,
                        "latencyMs": row.latency_ms,
                        "createdAt": row.created_at,
                    }));
                }
                if let Some(reasons) = entry.get_mut("reasons").and_then(Value::as_array_mut) {
                    let flag = json!("recent_errors");
                    if !reasons.contains(&flag) {
                        reasons.push(flag);
                    }
                }
            }
        }
    }
    for (key, count) in &error_counts {
        if let Some(entry) = rows.get_mut(key) {
            entry["recentErrorCount"] = json!(count);
        }
    }

    let ordered: Vec<Value> = order
        .iter()
        .filter_map(|key| rows.get(key).cloned())
        .collect();
    Json(json!({
        "generatedAtMs": now,
        "lookbackMinutes": LOOKBACK_MINUTES,
        "rows": ordered,
    }))
    .into_response()
}

async fn clear_penalty_inspector(State(state): State<AppState>) -> Response {
    let result = sqlx::query("DELETE FROM rate_limit_cooldowns")
        .execute(state.db.pool())
        .await;
    let cleared = result
        .map(|outcome| outcome.rows_affected() as i64)
        .unwrap_or(0);
    Json(json!({
        "cooldowns": cleared,
        "penalties": 0,
        "failureWindows": 0,
    }))
    .into_response()
}

async fn fallback_token_usage(State(state): State<AppState>) -> Response {
    let chain = chain_rows(&state).await;

    let key_counts: Vec<(String, i64)> = sqlx::query_as(
        "SELECT platform, COUNT(*) FROM api_keys WHERE enabled = 1 AND status IN ('healthy', 'unknown') GROUP BY platform",
    )
    .fetch_all(state.db.pool())
    .await
    .unwrap_or_default();
    let key_counts: HashMap<String, i64> = key_counts.into_iter().collect();

    let usage: Vec<(String, String, i64)> = sqlx::query_as(
        "SELECT platform, model_id, tokens FROM model_monthly_usage WHERE month = strftime('%Y-%m', 'now')",
    )
    .fetch_all(state.db.pool())
    .await
    .unwrap_or_default();
    let usage_map: HashMap<(String, String), i64> = usage
        .into_iter()
        .map(|(platform, model_id, tokens)| ((platform, model_id), tokens))
        .collect();

    let mut models: Vec<Value> = Vec::new();
    for row in &chain {
        let keys = key_counts.get(&row.platform).copied().unwrap_or(1).max(1);
        let budget = effective_monthly_budget(&row.monthly_token_budget, row.tpd_limit) * keys;
        let used = usage_map
            .get(&(row.platform.clone(), row.model_id.clone()))
            .copied()
            .unwrap_or(0);
        models.push(json!({
            "modelDbId": row.model_db_id,
            "displayName": row.display_name,
            "platform": row.platform,
            "modelId": row.model_id,
            "intelligenceRank": row.intelligence_rank,
            "budget": budget,
            "used": used,
            "enabled": row.enabled == 1,
            "rpmLimit": row.rpm_limit,
            "rpdLimit": row.rpd_limit,
            "tpmLimit": row.tpm_limit,
            "tpdLimit": row.tpd_limit,
        }));
    }
    let total_budget: i64 = models
        .iter()
        .filter_map(|row| row.get("budget").and_then(Value::as_i64))
        .sum();
    let total_used: i64 = models
        .iter()
        .filter_map(|row| row.get("used").and_then(Value::as_i64))
        .sum();

    Json(json!({
        "totalBudget": total_budget,
        "totalUsed": total_used,
        "models": models,
    }))
    .into_response()
}

async fn fallback_rate_limit_usage(State(state): State<AppState>) -> Response {
    let now = now_ms();
    let minute_ago = now - 60 * 1_000;
    let day_ago = now - 24 * 60 * 60 * 1_000;

    #[derive(sqlx::FromRow)]
    struct UsageRow {
        platform: String,
        model_id: String,
        key_id: i64,
        rpm: i64,
        rpd: i64,
        tpm: i64,
    }
    let usage: Vec<UsageRow> = sqlx::query_as(
        "SELECT platform, model_id, key_id,
                SUM(CASE WHEN kind = 'request' AND created_at_ms >= ? THEN 1 ELSE 0 END) AS rpm,
                SUM(CASE WHEN kind = 'request' THEN 1 ELSE 0 END) AS rpd,
                SUM(CASE WHEN kind = 'tokens' AND created_at_ms >= ? THEN tokens ELSE 0 END) AS tpm
         FROM rate_limit_usage
         WHERE created_at_ms >= ?
         GROUP BY platform, model_id, key_id",
    )
    .bind(minute_ago)
    .bind(minute_ago)
    .bind(day_ago)
    .fetch_all(state.db.pool())
    .await
    .unwrap_or_default();

    #[derive(Clone)]
    struct KeyUsage {
        rpm: i64,
        rpd: i64,
        tpm: i64,
    }
    let mut usage_map: HashMap<(String, String, i64), KeyUsage> = HashMap::new();
    for row in usage {
        usage_map.insert(
            (row.platform, row.model_id, row.key_id),
            KeyUsage {
                rpm: row.rpm,
                rpd: row.rpd,
                tpm: row.tpm,
            },
        );
    }

    #[derive(sqlx::FromRow)]
    struct ModelLimitRow {
        model_db_id: i64,
        platform: String,
        model_id: String,
        rpm_limit: Option<i64>,
        rpd_limit: Option<i64>,
        tpm_limit: Option<i64>,
    }
    let models: Vec<ModelLimitRow> = sqlx::query_as(
        "SELECT id AS model_db_id, platform, model_id, rpm_limit, rpd_limit, tpm_limit
         FROM models WHERE enabled = 1",
    )
    .fetch_all(state.db.pool())
    .await
    .unwrap_or_default();

    let eligible_keys: Vec<(i64, String)> = sqlx::query_as(
        "SELECT id, platform FROM api_keys WHERE enabled = 1 AND status IN ('healthy', 'unknown')",
    )
    .fetch_all(state.db.pool())
    .await
    .unwrap_or_default();
    let eligible_by_platform: HashMap<String, Vec<i64>> = {
        let mut map: HashMap<String, Vec<i64>> = HashMap::new();
        for (id, platform) in eligible_keys {
            map.entry(platform).or_default().push(id);
        }
        map
    };

    let pressure =
        |usage: &KeyUsage, rpm: Option<i64>, rpd: Option<i64>, tpm: Option<i64>| -> f64 {
            let ratio = |used: i64, limit: Option<i64>| -> Option<f64> {
                match limit {
                    Some(limit) if limit > 0 => Some(used as f64 / limit as f64),
                    _ => None,
                }
            };
            let mut worst: f64 = 0.0;
            for value in [
                ratio(usage.rpm, rpm),
                ratio(usage.rpd, rpd),
                ratio(usage.tpm, tpm),
            ]
            .into_iter()
            .flatten()
            {
                if value > worst {
                    worst = value;
                }
            }
            worst
        };

    let mut rows: Vec<Value> = Vec::new();
    for model in &models {
        let keys = eligible_by_platform
            .get(&model.platform)
            .cloned()
            .unwrap_or_default();
        let mut best: Option<KeyUsage> = None;
        let mut best_pressure = f64::MAX;
        for key_id in &keys {
            let used = usage_map
                .get(&(model.platform.clone(), model.model_id.clone(), *key_id))
                .cloned()
                .unwrap_or(KeyUsage {
                    rpm: 0,
                    rpd: 0,
                    tpm: 0,
                });
            let value = pressure(&used, model.rpm_limit, model.rpd_limit, model.tpm_limit);
            if value < best_pressure {
                best_pressure = value;
                best = Some(used);
            }
        }
        let Some(best) = best else {
            rows.push(json!({
                "modelDbId": model.model_db_id,
                "platform": model.platform,
                "modelId": model.model_id,
                "rpm": Value::Null,
                "rpd": Value::Null,
                "tpm": Value::Null,
            }));
            continue;
        };
        let window = |used: i64, limit: Option<i64>| -> Value {
            match limit {
                Some(limit) if limit > 0 => json!({ "used": used, "limit": limit }),
                _ => Value::Null,
            }
        };
        rows.push(json!({
            "modelDbId": model.model_db_id,
            "platform": model.platform,
            "modelId": model.model_id,
            "rpm": window(best.rpm, model.rpm_limit),
            "rpd": window(best.rpd, model.rpd_limit),
            "tpm": window(best.tpm, model.tpm_limit),
        }));
    }

    Json(json!({ "generatedAtMs": now, "rows": rows })).into_response()
}

async fn sorted_model_ids(state: &AppState, preset: &str) -> Result<Vec<i64>, String> {
    let pool = state.db.pool();
    match preset {
        "intelligence" => sqlx::query_as::<_, (i64,)>(
            "SELECT id FROM models
             ORDER BY CASE size_label
                        WHEN 'Frontier' THEN 1 WHEN 'Large' THEN 2 WHEN 'Medium' THEN 3
                        WHEN 'Small' THEN 4 ELSE 5 END ASC,
                      intelligence_rank ASC",
        )
        .fetch_all(pool)
        .await
        .map(|rows| rows.into_iter().map(|row| row.0).collect())
        .map_err(|error| error.to_string()),
        "speed" => sqlx::query_as::<_, (i64,)>("SELECT id FROM models ORDER BY speed_rank ASC")
            .fetch_all(pool)
            .await
            .map(|rows| rows.into_iter().map(|row| row.0).collect())
            .map_err(|error| error.to_string()),
        "budget" => {
            let rows: Vec<(i64, String, Option<i64>)> =
                sqlx::query_as("SELECT id, monthly_token_budget, tpd_limit FROM models")
                    .fetch_all(pool)
                    .await
                    .map_err(|error| error.to_string())?;
            let mut scored: Vec<(i64, f64)> = rows
                .into_iter()
                .map(|(id, label, tpd)| (id, monthly_budget_score(&label, tpd)))
                .collect();
            scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
            Ok(scored.into_iter().map(|(id, _)| id).collect())
        }
        other => Err(format!(
            "Unknown preset: {}. Use: intelligence, speed, budget",
            other
        )),
    }
}

async fn fallback_sort(State(state): State<AppState>, Path(preset): Path<String>) -> Response {
    let ids = match sorted_model_ids(&state, &preset).await {
        Ok(ids) => ids,
        Err(message) => return api_error(StatusCode::BAD_REQUEST, message),
    };

    let mut profile_id = active_profile_id_of(&state).await;
    if let Some(id) = profile_id {
        if repository::get_profile(state.db.pool(), id)
            .await
            .ok()
            .flatten()
            .is_none()
        {
            profile_id = None;
        }
    }

    let result = async {
        let mut tx = state.db.pool().begin().await.map_err(|e| e.to_string())?;
        if let Some(profile_id) = profile_id {
            for (index, model_id) in ids.iter().enumerate() {
                sqlx::query(
                    "INSERT INTO profile_models (profile_id, model_db_id, priority, enabled)
                     VALUES (?, ?, ?, 0)
                     ON CONFLICT(profile_id, model_db_id) DO UPDATE SET priority = excluded.priority",
                )
                .bind(profile_id)
                .bind(model_id)
                .bind((index + 1) as i64)
                .execute(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
            }
        } else {
            for (index, model_id) in ids.iter().enumerate() {
                sqlx::query("UPDATE fallback_config SET priority = ? WHERE model_db_id = ?")
                    .bind((index + 1) as i64)
                    .bind(model_id)
                    .execute(&mut *tx)
                    .await
                    .map_err(|e| e.to_string())?;
            }
        }
        tx.commit().await.map_err(|e| e.to_string())
    }
    .await;

    match result {
        Ok(()) => Json(json!({ "success": true, "preset": preset })).into_response(),
        Err(message) => api_error(StatusCode::INTERNAL_SERVER_ERROR, message),
    }
}

async fn get_active_profile(State(state): State<AppState>) -> Response {
    Json(json!({ "activeProfileId": active_profile_id_of(&state).await })).into_response()
}

async fn set_active_profile(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    let profile_id = body.get("profileId");
    match profile_id {
        None | Some(Value::Null) => {
            let _ = sqlx::query("DELETE FROM settings WHERE key = 'active_profile_id'")
                .execute(state.db.pool())
                .await;
            Json(json!({ "activeProfileId": Value::Null })).into_response()
        }
        Some(value) => {
            let Some(id) = value.as_i64() else {
                return api_error(
                    StatusCode::BAD_REQUEST,
                    "profileId must be a number or null",
                );
            };
            if repository::get_profile(state.db.pool(), id)
                .await
                .ok()
                .flatten()
                .is_none()
            {
                return api_error(StatusCode::NOT_FOUND, "Profile not found");
            }
            let _ = repository::set_setting(state.db.pool(), "active_profile_id", &id.to_string())
                .await;
            Json(json!({ "activeProfileId": id })).into_response()
        }
    }
}

async fn profile_json(state: &AppState, id: i64) -> Option<Value> {
    repository::get_profile(state.db.pool(), id)
        .await
        .ok()
        .flatten()
        .and_then(|row| serde_json::to_value(row).ok())
}

async fn update_profile(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(body): Json<Value>,
) -> Response {
    let Some(current) = repository::get_profile(state.db.pool(), id)
        .await
        .ok()
        .flatten()
    else {
        return api_error(StatusCode::NOT_FOUND, "Profile not found");
    };
    let protected = current.profile_type == "default" || current.profile_type == "builtin";

    let name = body
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    if protected {
        if let Some(ref new_name) = name {
            if new_name != &current.name {
                return api_error(StatusCode::FORBIDDEN, "Built-in chains cannot be renamed");
            }
        }
    }
    if let Some(ref new_name) = name {
        if new_name != &current.name {
            let duplicate: Option<(i64,)> =
                sqlx::query_as("SELECT id FROM profiles WHERE LOWER(name) = LOWER(?) AND id <> ?")
                    .bind(new_name)
                    .bind(id)
                    .fetch_optional(state.db.pool())
                    .await
                    .unwrap_or(None);
            if duplicate.is_some() {
                return api_error(
                    StatusCode::CONFLICT,
                    format!("Profile with name '{}' already exists", new_name),
                );
            }
        }
    }

    let emoji = body
        .get("emoji")
        .and_then(Value::as_str)
        .map(str::to_string)
        .filter(|_| !protected)
        .unwrap_or_else(|| current.emoji.clone());
    let color = body
        .get("color")
        .and_then(Value::as_str)
        .map(str::to_string)
        .filter(|_| !protected)
        .unwrap_or_else(|| current.color.clone());
    let name = if protected {
        current.name.clone()
    } else {
        name.unwrap_or_else(|| current.name.clone())
    };
    let is_favorite = match body.get("is_favorite").and_then(Value::as_bool) {
        Some(value) => {
            if value {
                1
            } else {
                0
            }
        }
        None => current.is_favorite,
    };
    let sort_order = body
        .get("sort_order")
        .and_then(Value::as_i64)
        .unwrap_or(current.sort_order);
    let auto_sort = match body.get("auto_sort") {
        Some(Value::Null) => None,
        Some(Value::String(value)) => Some(value.clone()),
        _ => current.auto_sort.clone(),
    };
    let layout_config = match body.get("layout_config") {
        Some(Value::Null) => None,
        Some(Value::String(value)) => Some(value.clone()),
        _ => current.layout_config.clone(),
    };
    let auto_include = match body.get("auto_include_new_models").and_then(Value::as_bool) {
        Some(value) => {
            if value {
                1
            } else {
                0
            }
        }
        None => current.auto_include_new_models,
    };
    let routing_strategy = match body.get("routing_strategy") {
        Some(Value::Null) => None,
        Some(Value::String(value)) => Some(value.clone()),
        _ => current.routing_strategy.clone(),
    };

    let update = sqlx::query(
        "UPDATE profiles SET name = ?, emoji = ?, color = ?, is_favorite = ?, sort_order = ?,
                auto_sort = ?, layout_config = ?, auto_include_new_models = ?, routing_strategy = ?
         WHERE id = ?",
    )
    .bind(&name)
    .bind(&emoji)
    .bind(&color)
    .bind(is_favorite)
    .bind(sort_order)
    .bind(&auto_sort)
    .bind(&layout_config)
    .bind(auto_include)
    .bind(&routing_strategy)
    .bind(id)
    .execute(state.db.pool())
    .await;
    if let Err(error) = update {
        return api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string());
    }

    if let Some(preset) = auto_sort.as_deref() {
        if matches!(preset, "intelligence" | "speed" | "budget") {
            let _ = sort_profile_rows(&state, id, preset).await;
        }
    }

    match profile_json(&state, id).await {
        Some(value) => Json(value).into_response(),
        None => api_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Profile not found after update",
        ),
    }
}

async fn sort_profile_rows(state: &AppState, profile_id: i64, preset: &str) -> Result<(), String> {
    let ids = sorted_model_ids(state, preset).await?;
    let existing: Vec<(i64, i64)> =
        sqlx::query_as("SELECT model_db_id, enabled FROM profile_models WHERE profile_id = ?")
            .bind(profile_id)
            .fetch_all(state.db.pool())
            .await
            .map_err(|error| error.to_string())?;
    let enabled: HashMap<i64, i64> = existing.into_iter().collect();

    let mut tx = state.db.pool().begin().await.map_err(|e| e.to_string())?;
    sqlx::query("DELETE FROM profile_models WHERE profile_id = ?")
        .bind(profile_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
    for (index, model_id) in ids.iter().enumerate() {
        let flag = enabled.get(model_id).copied().unwrap_or(0);
        sqlx::query(
            "INSERT INTO profile_models (profile_id, model_db_id, priority, enabled) VALUES (?, ?, ?, ?)",
        )
        .bind(profile_id)
        .bind(model_id)
        .bind((index + 1) as i64)
        .bind(flag)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
    }
    tx.commit().await.map_err(|e| e.to_string())
}

async fn reorder_profile(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(body): Json<Value>,
) -> Response {
    if repository::get_profile(state.db.pool(), id)
        .await
        .ok()
        .flatten()
        .is_none()
    {
        return api_error(StatusCode::NOT_FOUND, "Profile not found");
    }
    let Some(entries) = body.as_array() else {
        return api_error(
            StatusCode::BAD_REQUEST,
            "Expected an array of profile model entries",
        );
    };
    let mut parsed: Vec<(i64, i64, i64)> = Vec::new();
    for entry in entries {
        let Some(model_db_id) = entry.get("modelDbId").and_then(Value::as_i64) else {
            return api_error(StatusCode::BAD_REQUEST, "modelDbId must be a number");
        };
        let Some(priority) = entry.get("priority").and_then(Value::as_i64) else {
            return api_error(StatusCode::BAD_REQUEST, "priority must be a number");
        };
        let enabled = entry
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        parsed.push((model_db_id, priority, if enabled { 1 } else { 0 }));
    }

    let result = async {
        let mut tx = state.db.pool().begin().await.map_err(|e| e.to_string())?;
        sqlx::query("DELETE FROM profile_models WHERE profile_id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
        for (model_db_id, priority, enabled) in &parsed {
            sqlx::query(
                "INSERT INTO profile_models (profile_id, model_db_id, priority, enabled) VALUES (?, ?, ?, ?)",
            )
            .bind(id)
            .bind(model_db_id)
            .bind(priority)
            .bind(enabled)
            .execute(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
        }
        tx.commit().await.map_err(|e| e.to_string())
    }
    .await;

    match result {
        Ok(()) => Json(json!({ "success": true })).into_response(),
        Err(message) => api_error(StatusCode::INTERNAL_SERVER_ERROR, message),
    }
}

const BASELINE_LAYOUT: &str = r#"{"viewMode":"list","compactMode":false,"limitsMode":false,"limitsVariant":"circle","sortDisabledToBottom":false,"kanbanLayout":[{"id":"board-default","type":"board","title":"Default","emoji":"📋","color":"rgb(99, 102, 241)","collapsed":false,"items":[]}],"tierLayout":[{"id":"tier-default","type":"tier","title":"Default","emoji":"📋","color":"rgb(99, 102, 241)","collapsed":false,"items":[]}]}"#;

async fn reset_profile(State(state): State<AppState>, Path(id): Path<i64>) -> Response {
    if repository::get_profile(state.db.pool(), id)
        .await
        .ok()
        .flatten()
        .is_none()
    {
        return api_error(StatusCode::NOT_FOUND, "Profile not found");
    }

    let result = async {
        let mut tx = state.db.pool().begin().await.map_err(|e| e.to_string())?;
        sqlx::query("UPDATE profiles SET layout_config = ?, auto_sort = NULL WHERE id = ?")
            .bind(BASELINE_LAYOUT)
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
        sqlx::query("DELETE FROM profile_models WHERE profile_id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
        sqlx::query(
            "INSERT INTO profile_models (profile_id, model_db_id, priority, enabled)
             SELECT ?, model_db_id, priority, enabled FROM fallback_config ORDER BY priority ASC",
        )
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
        tx.commit().await.map_err(|e| e.to_string())
    }
    .await;

    match result {
        Ok(()) => match profile_json(&state, id).await {
            Some(value) => Json(value).into_response(),
            None => api_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Profile not found after reset",
            ),
        },
        Err(message) => api_error(StatusCode::INTERNAL_SERVER_ERROR, message),
    }
}

async fn sort_profile(
    State(state): State<AppState>,
    Path((id, preset)): Path<(i64, String)>,
) -> Response {
    if repository::get_profile(state.db.pool(), id)
        .await
        .ok()
        .flatten()
        .is_none()
    {
        return api_error(StatusCode::NOT_FOUND, "Profile not found");
    }
    match sort_profile_rows(&state, id, &preset).await {
        Ok(()) => Json(json!({ "success": true, "preset": preset })).into_response(),
        Err(message) => api_error(StatusCode::BAD_REQUEST, message),
    }
}

fn classify_non_chat(model_id: &str) -> Option<&'static str> {
    let id = model_id.to_lowercase();
    if id.contains("embed")
        || id.starts_with("bge")
        || id.starts_with("gte-")
        || id.contains("rerank")
    {
        return Some("embedding");
    }
    if id.contains("whisper")
        || id.contains("transcribe")
        || id.contains("tts")
        || id.contains("speech")
    {
        return Some("audio");
    }
    if id.contains("dall-e")
        || id.contains("image")
        || id.contains("flux")
        || id.contains("sdxl")
        || id.contains("stable-diffusion")
        || id.contains("imagen")
    {
        return Some("image");
    }
    if id.contains("video")
        || id.contains("veo")
        || id.contains("kling")
        || id.contains("sora")
        || id.contains("hailuo")
    {
        return Some("video");
    }
    None
}

async fn register_discovered_models(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> Response {
    let key_id = body.get("keyId").and_then(Value::as_i64);
    let requested: Vec<String> = body
        .get("models")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let Some(key_id) = key_id else {
        return api_error(StatusCode::BAD_REQUEST, "keyId must be a positive integer");
    };
    if requested.is_empty() {
        return api_error(StatusCode::BAD_REQUEST, "models must be a non-empty array");
    }

    let platform: Option<(String,)> = sqlx::query_as("SELECT platform FROM api_keys WHERE id = ?")
        .bind(key_id)
        .fetch_optional(state.db.pool())
        .await
        .unwrap_or(None);
    let Some((platform,)) = platform else {
        return api_error(
            StatusCode::BAD_REQUEST,
            "keyId does not name a built-in provider key",
        );
    };
    if platform == "custom" {
        return api_error(
            StatusCode::BAD_REQUEST,
            "Custom endpoint models are registered through /api/keys/custom",
        );
    }

    let mut seen: Vec<String> = Vec::new();
    let mut created: Vec<String> = Vec::new();
    let mut existing: Vec<String> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    for model_id in requested {
        if seen.contains(&model_id) {
            continue;
        }
        seen.push(model_id.clone());
        if classify_non_chat(&model_id).is_some() {
            skipped.push(model_id);
            continue;
        }
        let found: Option<(i64,)> = sqlx::query_as(
            "SELECT id FROM models WHERE platform = ? AND model_id = ? AND endpoint_scope = ''",
        )
        .bind(&platform)
        .bind(&model_id)
        .fetch_optional(state.db.pool())
        .await
        .unwrap_or(None);
        if found.is_some() {
            existing.push(model_id);
            continue;
        }
        let insert = sqlx::query(
            "INSERT INTO models (platform, model_id, display_name, intelligence_rank, speed_rank,
                                 size_label, enabled, source)
             VALUES (?, ?, ?, 0, 0, '', 1, 'discovered')",
        )
        .bind(&platform)
        .bind(&model_id)
        .bind(&model_id)
        .execute(state.db.pool())
        .await;
        match insert {
            Ok(_) => created.push(model_id),
            Err(error) => {
                return api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string());
            }
        }
    }

    Json(json!({
        "platform": platform,
        "created": created.len(),
        "registered": created,
        "existing": existing,
        "skippedNonChat": skipped,
    }))
    .into_response()
}

// ── URL token inference routes ──────────────────────────────────────────────

async fn validate_url_token(state: &AppState, token: &str) -> bool {
    let hash = hash_token(token);
    let row: Option<exollmapi_db::schema::UrlTokenRow> =
        sqlx::query_as("SELECT * FROM url_tokens WHERE token_hash = ? AND revoked_at IS NULL")
            .bind(&hash)
            .fetch_optional(state.db.pool())
            .await
            .ok()
            .flatten();
    if row.is_none() {
        return false;
    }
    let _ =
        sqlx::query("UPDATE url_tokens SET last_used_at = datetime('now') WHERE token_hash = ?")
            .bind(&hash)
            .execute(state.db.pool())
            .await;
    true
}

fn invalid_token() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        Json(json!({
            "error": { "message": "Invalid or revoked URL token", "type": "authentication_error" }
        })),
    )
        .into_response()
}

async fn token_chat(
    State(state): State<AppState>,
    Path(token): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    if !validate_url_token(&state, &token).await {
        return invalid_token();
    }
    match crate::routes::handlers::handle_chat(&state, &body).await {
        Ok(response) => Json(response).into_response(),
        Err(e) => (
            StatusCode::from_u16(e.status_code()).unwrap_or(StatusCode::BAD_GATEWAY),
            Json(json!({ "error": { "message": e.to_string(), "type": "provider_error" } })),
        )
            .into_response(),
    }
}

async fn token_models(State(state): State<AppState>, Path(token): Path<String>) -> Response {
    if !validate_url_token(&state, &token).await {
        return invalid_token();
    }
    let models = state.db.list_models().await.unwrap_or_default();
    Json(json!({ "object": "list", "data": models })).into_response()
}

async fn token_embeddings(
    State(state): State<AppState>,
    Path(token): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    if !validate_url_token(&state, &token).await {
        return invalid_token();
    }
    match crate::routes::handlers::handle_embeddings(&state, &body).await {
        Ok(response) => Json(response).into_response(),
        Err(e) => (
            StatusCode::from_u16(e.status_code()).unwrap_or(StatusCode::BAD_GATEWAY),
            Json(json!({ "error": { "message": e.to_string(), "type": "provider_error" } })),
        )
            .into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqlite_restore_identifier_quotes_double_quotes() {
        assert_eq!(quote_sqlite_identifier("plain"), "\"plain\"");
        assert_eq!(quote_sqlite_identifier("odd\"table"), "\"odd\"\"table\"");
    }
}
