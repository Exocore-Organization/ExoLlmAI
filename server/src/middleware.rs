use crate::state::AppState;
use axum::{
    Json,
    body::Body,
    extract::{ConnectInfo, State},
    http::{HeaderValue, Request, StatusCode, Uri, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use serde_json::json;
use std::{
    collections::HashMap,
    net::SocketAddr,
    str::FromStr,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};
use tower_http::{
    compression::CompressionLayer,
    cors::{AllowHeaders, AllowMethods, AllowOrigin, CorsLayer},
    limit::RequestBodyLimitLayer,
    sensitive_headers::SetSensitiveHeadersLayer,
    trace::TraceLayer,
};

/// Enforce the generated ExoLlmAI bearer key on OpenAI-compatible `/v1` routes.
/// A fresh local install remains open until the owner creates a key in the UI.
pub async fn unified_api_auth(
    State(state): State<AppState>,
    request: Request<Body>,
    next: Next,
) -> Response {
    if !request.uri().path().starts_with("/v1/") {
        return next.run(request).await;
    }

    let expected = state
        .db
        .get_setting("unified_api_key")
        .await
        .ok()
        .flatten()
        .filter(|v| !v.is_empty());
    let Some(expected) = expected else {
        return next.run(request).await;
    };
    let bearer = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    let supplied = bearer.or_else(|| {
        request
            .headers()
            .get("x-api-key")
            .and_then(|v| v.to_str().ok())
    });
    if supplied
        .map(|v| constant_time_eq(v.as_bytes(), expected.as_bytes()))
        .unwrap_or(false)
    {
        next.run(request).await
    } else {
        (StatusCode::UNAUTHORIZED, Json(json!({"error":{"message":"A valid ExoLlmAI API key is required.","type":"authentication_error"}}))).into_response()
    }
}

/// Gate the dashboard `/api/*` surface behind a valid dashboard session when
/// the optional setting is enabled. Auth setup/login/status endpoints remain
/// open so first-run and local UI setup continue to work.
pub async fn dashboard_session_auth(
    State(state): State<AppState>,
    request: Request<Body>,
    next: Next,
) -> Response {
    let path = request.uri().path();
    if !path.starts_with("/api/") {
        return next.run(request).await;
    }
    if matches!(
        path,
        "/api/auth/status"
            | "/api/auth/setup"
            | "/api/auth/login"
            | "/api/auth/forgot-password"
            | "/api/auth/reset-password"
            | "/api/auth/desktop-session"
    ) || path.starts_with("/api/auth/oidc/")
    {
        return next.run(request).await;
    }
    let required = dashboard_auth_setting(
        state
            .db
            .get_setting("dashboard_auth_required")
            .await
            .ok()
            .flatten()
            .as_deref(),
    );
    if !required {
        return next.run(request).await;
    }
    let token = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .or_else(|| {
            request
                .headers()
                .get("x-dashboard-token")
                .and_then(|value| value.to_str().ok())
        });
    let Some(token) = token else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error":{"message":"Authentication required","type":"authentication_error"}})),
        )
            .into_response();
    };
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(token.as_bytes());
    let hash = hex::encode(hasher.finalize());
    let valid = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM sessions s JOIN users u ON u.id = s.user_id \
         WHERE s.token_hash = ? AND s.expires_at_ms > ?",
    )
    .bind(hash)
    .bind(chrono::Utc::now().timestamp_millis())
    .fetch_optional(state.db.pool())
    .await
    .ok()
    .flatten()
    .unwrap_or(0)
        > 0;
    if valid {
        next.run(request).await
    } else {
        (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error":{"message":"Authentication required","type":"authentication_error"}})),
        )
            .into_response()
    }
}

/// Collapse repeated whole `/v1` path segments sent by clients that append a
/// versioned endpoint to a versioned base URL, preserving the query string.
pub async fn collapse_doubled_v1(mut request: Request<Body>, next: Next) -> Response {
    if let Some(path_and_query) = request
        .uri()
        .path_and_query()
        .map(|p| p.as_str().to_string())
    {
        let mut cursor = 0usize;
        let mut count = 0usize;
        while path_and_query[cursor..].starts_with("/v1") {
            let after = cursor + 3;
            if after < path_and_query.len()
                && !matches!(path_and_query.as_bytes()[after], b'/' | b'?')
            {
                break;
            }
            count += 1;
            cursor = after;
            if cursor >= path_and_query.len() || path_and_query.as_bytes()[cursor] != b'/' {
                break;
            }
        }
        if count > 1 {
            if let Ok(uri) = Uri::from_str(&format!("/v1{}", &path_and_query[cursor..])) {
                *request.uri_mut() = uri;
            }
        }
    }
    next.run(request).await
}

/// Optional Host-header allowlist for local installs. It is disabled unless
/// ALLOWED_HOSTS is configured; loopback names remain allowed when enabled.
pub async fn allowed_hosts(request: Request<Body>, next: Next) -> Response {
    let configured = std::env::var("ALLOWED_HOSTS").unwrap_or_default();
    let names = configured
        .split(',')
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .collect::<Vec<_>>();
    if names.is_empty() || names.iter().any(|name| *name == "*") {
        return next.run(request).await;
    }
    let host = request
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .and_then(|raw| raw.parse::<axum::http::uri::Authority>().ok())
        .map(|authority| {
            authority
                .host()
                .trim_matches(['[', ']'])
                .to_ascii_lowercase()
        });
    let allowed = host
        .as_deref()
        .map(|host| {
            matches!(host, "localhost" | "127.0.0.1" | "::1")
                || host.ends_with(".localhost")
                || names.iter().any(|name| name.eq_ignore_ascii_case(host))
        })
        .unwrap_or(false);
    if allowed {
        return next.run(request).await;
    }
    (
        StatusCode::FORBIDDEN,
        Json(json!({"error":{"message":"Host header not allowed. Add this hostname to ALLOWED_HOSTS or set ALLOWED_HOSTS=* to disable the check.","type":"invalid_request_error"}})),
    )
        .into_response()
}

#[derive(Clone, Copy)]
struct RateWindow {
    count: u32,
    reset_at: Instant,
}

/// Per-client fixed-window caps for proxy and admin APIs. Configure with
/// PROXY_RATE_LIMIT_RPM (120 default) and ADMIN_RATE_LIMIT_RPM (600 default);
/// set either to zero to disable that surface's cap.
pub async fn per_ip_rate_limit(request: Request<Body>, next: Next) -> Response {
    let path = request.uri().path();
    let (surface, default_limit) = if path.starts_with("/v1/") {
        ("proxy", 120u32)
    } else if path.starts_with("/api/") {
        ("admin", 600u32)
    } else {
        return next.run(request).await;
    };
    let env_key = if surface == "proxy" {
        "PROXY_RATE_LIMIT_RPM"
    } else {
        "ADMIN_RATE_LIMIT_RPM"
    };
    let limit = std::env::var(env_key)
        .ok()
        .and_then(|v| v.trim().parse::<u32>().ok())
        .unwrap_or(default_limit);
    if limit == 0 {
        return next.run(request).await;
    }
    let ip = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|info| info.0.ip().to_string())
        .unwrap_or_else(|| "unknown".into());
    static WINDOWS: OnceLock<Mutex<HashMap<String, RateWindow>>> = OnceLock::new();
    let windows = WINDOWS.get_or_init(|| Mutex::new(HashMap::new()));
    let now = Instant::now();
    let key = format!("{surface}:{ip}");
    let (count, reset_at) = {
        let Ok(mut map) = windows.lock() else {
            return next.run(request).await;
        };
        if map.len() > 10_000 {
            map.retain(|_, window| window.reset_at > now);
        }
        let window = map.entry(key).or_insert(RateWindow {
            count: 0,
            reset_at: now + Duration::from_secs(60),
        });
        if now >= window.reset_at {
            *window = RateWindow {
                count: 0,
                reset_at: now + Duration::from_secs(60),
            };
        }
        window.count = window.count.saturating_add(1);
        (window.count, window.reset_at)
    };
    let reset_seconds = reset_at.saturating_duration_since(now).as_secs().max(1);
    let reset_epoch = chrono::Utc::now().timestamp() + reset_seconds as i64;
    if count > limit {
        return Response::builder()
            .status(StatusCode::TOO_MANY_REQUESTS)
            .header("x-ratelimit-limit", limit.to_string())
            .header("x-ratelimit-remaining", "0")
            .header("x-ratelimit-reset", reset_epoch.to_string())
            .header("retry-after", reset_seconds.to_string())
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json!({"error":{"message":format!("Rate limit exceeded: more than {limit} requests per minute. Retry in {reset_seconds}s."),"type":"rate_limit_error"}}).to_string()))
            .unwrap_or_else(|_| StatusCode::TOO_MANY_REQUESTS.into_response());
    }
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(&limit.to_string()) {
        headers.insert("x-ratelimit-limit", value);
    }
    if let Ok(value) = HeaderValue::from_str(&limit.saturating_sub(count).to_string()) {
        headers.insert("x-ratelimit-remaining", value);
    }
    if let Ok(value) = HeaderValue::from_str(&reset_epoch.to_string()) {
        headers.insert("x-ratelimit-reset", value);
    }
    response
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    let mut diff = left.len() ^ right.len();
    for index in 0..left.len().max(right.len()) {
        diff |= (left.get(index).copied().unwrap_or(0) ^ right.get(index).copied().unwrap_or(0))
            as usize;
    }
    diff == 0
}

/// Normalize body-limit rejections to the OpenAI error contract. The TS
/// `errorHandler` rewrites body-parser's opaque 413 into a JSON
/// `invalid_request_error` with `code: request_too_large`; axum's body-limit
/// layer otherwise returns plain text.
pub async fn normalize_payload_too_large(request: Request<Body>, next: Next) -> Response {
    let mut response = next.run(request).await;
    if response.status() != StatusCode::PAYLOAD_TOO_LARGE {
        return response;
    }
    let is_json = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(|value| value.contains("application/json"))
        .unwrap_or(false);
    if is_json {
        return response;
    }
    let message = "Request body too large. Vision requests embed base64 images in the body; raise REQUEST_BODY_LIMIT_MB (default 25) to accept larger payloads.";
    let body = json!({
        "error": {
            "message": message,
            "type": "invalid_request_error",
            "code": "request_too_large"
        }
    })
    .to_string();
    *response.body_mut() = Body::from(body);
    if let Ok(value) = HeaderValue::from_str("application/json") {
        response.headers_mut().insert(header::CONTENT_TYPE, value);
    }
    response
}

fn dashboard_auth_setting(value: Option<&str>) -> bool {
    value.is_some_and(|value| matches!(value.to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
}

/// Normalize plain 500 responses to the same JSON error contract used by the
/// gateway. In production, do not reveal internal error text.
pub async fn normalize_server_errors(request: Request<Body>, next: Next) -> Response {
    let mut response = next.run(request).await;
    if response.status() != StatusCode::INTERNAL_SERVER_ERROR {
        return response;
    }
    let is_json = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(|value| value.contains("application/json"))
        .unwrap_or(false);
    if is_json {
        return response;
    }
    let production = std::env::var("NODE_ENV")
        .ok()
        .is_some_and(|value| value.eq_ignore_ascii_case("production"));
    let message = if production {
        "Internal server error"
    } else {
        "Internal server error"
    };
    let body = json!({
        "error": {
            "message": message,
            "type": "server_error"
        }
    })
    .to_string();
    *response.body_mut() = Body::from(body);
    if let Ok(value) = HeaderValue::from_str("application/json") {
        response.headers_mut().insert(header::CONTENT_TYPE, value);
    }
    response
}

pub fn middleware_stack() -> tower_http::trace::TraceLayer<
    tower_http::classify::SharedClassifier<tower_http::classify::ServerErrorsAsFailures>,
> {
    TraceLayer::new_for_http()
}

pub fn cors_layer() -> CorsLayer {
    CorsLayer::new()
        .allow_origin(AllowOrigin::any())
        .allow_methods(AllowMethods::any())
        .allow_headers(AllowHeaders::any())
}

pub fn body_limit_layer(body_limit_bytes: usize) -> RequestBodyLimitLayer {
    RequestBodyLimitLayer::new(body_limit_bytes)
}

pub fn compression_layer() -> CompressionLayer {
    CompressionLayer::new()
}

pub fn sensitive_headers_layer() -> SetSensitiveHeadersLayer {
    SetSensitiveHeadersLayer::new([
        axum::http::header::AUTHORIZATION,
        axum::http::header::COOKIE,
        axum::http::header::PROXY_AUTHORIZATION,
        axum::http::HeaderName::from_static("x-api-key"),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dashboard_auth_setting_accepts_explicit_true_values_only() {
        assert!(dashboard_auth_setting(Some("true")));
        assert!(dashboard_auth_setting(Some("1")));
        assert!(dashboard_auth_setting(Some("YES")));
        assert!(!dashboard_auth_setting(Some("false")));
        assert!(!dashboard_auth_setting(None));
    }

    #[test]
    fn test_cors_layer_builds() {
        let _layer = cors_layer();
    }

    #[test]
    fn test_body_limit() {
        let _layer = body_limit_layer(1024 * 1024);
    }
}
