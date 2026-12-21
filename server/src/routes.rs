use crate::state::AppState;
use axum::{
    Json, Router,
    body::Body,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use serde_json::{Value, json};

pub mod admin;
pub mod admin_extra;
pub mod compat;
pub mod media;
pub mod search;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/favicon.svg", get(crate::dashboard::favicon))
        .route("/favicon.ico", get(crate::dashboard::favicon_ico))
        .route(
            "/api/desktop/summary",
            get(crate::dashboard::desktop_summary),
        )
        .route("/legacy", get(crate::dashboard::dashboard))
        .route("/legacy/*path", get(crate::dashboard::page))
        .route("/ui/keys/add", post(crate::dashboard::ui_add_key))
        .route("/ui/keys/toggle", post(crate::dashboard::ui_toggle_key))
        .route("/ui/keys/delete", post(crate::dashboard::ui_delete_key))
        .route(
            "/ui/keys/clear-all",
            post(crate::dashboard::ui_clear_all_keys),
        )
        .route(
            "/ui/keys/undo-clear",
            post(crate::dashboard::ui_undo_clear_keys),
        )
        .route("/ui/keys/check-all", post(crate::dashboard::ui_check_all))
        .route("/ui/keys/check-one", post(crate::dashboard::ui_check_one))
        .route("/ui/keys/export", get(crate::dashboard::ui_export_keys))
        .route("/ui/settings/theme", post(crate::dashboard::ui_set_theme))
        .route(
            "/ui/keys/regenerate",
            post(crate::dashboard::ui_regenerate_key),
        )
        .route(
            "/ui/cooldowns/clear",
            post(crate::dashboard::ui_clear_cooldowns),
        )
        .route(
            "/ui/routing/cooldown",
            post(crate::dashboard::ui_cooldown_settings),
        )
        .route(
            "/ui/routing/strategy",
            post(crate::dashboard::ui_routing_strategy),
        )
        .route("/ui/models/toggle", post(crate::dashboard::ui_toggle_model))
        .route(
            "/ui/models/bulk-toggle",
            post(crate::dashboard::ui_bulk_toggle_models),
        )
        .route("/ui/models/add", post(crate::dashboard::ui_add_model))
        .route(
            "/ui/playground/chat",
            post(crate::dashboard::ui_playground_chat),
        )
        .route(
            "/assets/wallpaper/default.jpg",
            get(crate::dashboard::default_wallpaper),
        )
        .route(
            "/assets/wallpaper/custom.gif",
            get(crate::dashboard::saved_wallpaper),
        )
        .route(
            "/api/wallpaper/custom",
            delete(crate::dashboard::clear_saved_wallpaper),
        )
        .route(
            "/api/wallpaper/convert",
            post(crate::dashboard::convert_wallpaper_video)
                .layer(axum::extract::DefaultBodyLimit::max(50 * 1024 * 1024)),
        )
        .route("/assets/icons/:category/:name", get(crate::dashboard::icon))
        .route("/v1/models", get(list_models))
        .route("/v1/models/:id", get(get_model))
        .route("/v1/chat/completions", post(chat_completions))
        .route("/v1/embeddings", post(embeddings))
        .route("/v1/keys", get(list_keys).post(add_key))
        .route("/v1/keys/:id", delete(delete_key))
        .route("/v1/keys/:id/test", post(test_key))
        .route("/v1/health", get(health))
        .route("/v1/usage", get(usage))
        .merge(admin::router())
        .merge(admin_extra::router())
        .merge(search::router())
        .merge(media::router())
        .merge(compat::router())
        .fallback(crate::dashboard::rust_dashboard_fallback)
}

async fn list_models(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let models = state.db.list_models().await.unwrap_or_default();
    let anthropic_client =
        headers.contains_key("anthropic-version") || headers.contains_key("x-api-key");
    if anthropic_client {
        let data = [
            ("claude-opus-4-5", "Claude Opus · routed by ExoLlmAI"),
            ("claude-sonnet-4-5", "Claude Sonnet · routed by ExoLlmAI"),
            ("claude-haiku-4-5", "Claude Haiku · routed by ExoLlmAI"),
        ]
        .into_iter()
        .map(|(id, display_name)| {
            json!({
                "type": "model", "id": id, "display_name": display_name,
                "created_at": "2025-01-01T00:00:00Z"
            })
        })
        .collect::<Vec<_>>();
        return Json(json!({ "data": data, "has_more": false, "first_id": "claude-opus-4-5", "last_id": "claude-haiku-4-5" })).into_response();
    }
    let mut data = models
        .iter()
        .map(|model| {
            json!({
                "id": model.model_id,
                "object": "model",
                "created": 0,
                "owned_by": model.platform.as_str()
            })
        })
        .collect::<Vec<_>>();
    for alias in ["claude-opus-4-5", "claude-sonnet-4-5", "claude-haiku-4-5"] {
        if !models.iter().any(|model| model.model_id == alias) {
            data.push(
                json!({ "id": alias, "object": "model", "created": 0, "owned_by": "exollmai" }),
            );
        }
    }
    (
        StatusCode::OK,
        Json(json!({ "object": "list", "data": data })),
    )
        .into_response()
}

async fn get_model(State(state): State<AppState>, Path(id): Path<String>) -> impl IntoResponse {
    match state.db.get_model(&id).await {
        Ok(Some(model)) => (StatusCode::OK, Json(json!({ "model": model }))),
        Ok(None) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": { "message": format!("Model '{}' not found", id) } })),
        ),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": { "message": e.to_string() } })),
        ),
    }
}

fn api_error(e: &exollmapi_core::Error) -> Response {
    let status = StatusCode::from_u16(e.status_code()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let (kind, code) = match e {
        exollmapi_core::Error::NoVisionModel(_) => {
            ("invalid_request_error", Some("no_vision_model"))
        }
        _ => ("provider_error", None),
    };
    let mut error = json!({ "message": e.to_string(), "type": kind });
    if let Some(code) = code {
        error["code"] = json!(code);
    }
    (status, Json(json!({ "error": error }))).into_response()
}

async fn chat_completions(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    if body.get("stream").and_then(Value::as_bool).unwrap_or(false) {
        return match crate::routes::handlers::handle_chat_stream(&state, &body).await {
            Ok(upstream) => Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "text/event-stream")
                .header(header::CACHE_CONTROL, "no-cache")
                .body(Body::from(upstream))
                .unwrap(),
            Err(e) => api_error(&e),
        };
    }

    match crate::routes::handlers::handle_chat(&state, &body).await {
        Ok(response) => (StatusCode::OK, Json(response)).into_response(),
        Err(e) => api_error(&e),
    }
}

async fn embeddings(State(state): State<AppState>, Json(body): Json<Value>) -> impl IntoResponse {
    match crate::routes::handlers::handle_embeddings(&state, &body).await {
        Ok(response) => (StatusCode::OK, Json(response)),
        Err(e) => (
            StatusCode::from_u16(e.status_code()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
            Json(json!({ "error": { "message": e.to_string(), "type": "provider_error" } })),
        ),
    }
}

async fn list_keys(State(state): State<AppState>) -> impl IntoResponse {
    let keys = state.db.list_keys().await.unwrap_or_default();
    (
        StatusCode::OK,
        Json(json!({
            "object": "list",
            "data": keys,
        })),
    )
}

async fn add_key(State(state): State<AppState>, Json(body): Json<Value>) -> impl IntoResponse {
    match crate::routes::handlers::handle_add_key(&state, &body).await {
        Ok(key) => (StatusCode::CREATED, Json(json!({ "key": key }))),
        Err(e) => (
            StatusCode::from_u16(e.status_code()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
            Json(json!({ "error": { "message": e.to_string() } })),
        ),
    }
}

async fn delete_key(State(state): State<AppState>, Path(id): Path<String>) -> impl IntoResponse {
    match state.db.delete_key(&id).await {
        Ok(true) => (StatusCode::OK, Json(json!({ "deleted": true, "id": id }))),
        Ok(false) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": { "message": format!("Key '{}' not found", id) } })),
        ),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": { "message": e.to_string() } })),
        ),
    }
}

async fn test_key(State(state): State<AppState>, Path(id): Path<String>) -> impl IntoResponse {
    match state.db.test_key(&id).await {
        Ok(valid) => (StatusCode::OK, Json(json!({ "id": id, "valid": valid }))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": { "message": e.to_string() } })),
        ),
    }
}

async fn health(State(state): State<AppState>) -> impl IntoResponse {
    (
        StatusCode::OK,
        Json(json!({
            "status": "ok",
            "uptime_secs": state.uptime_secs(),
            "memory_kb": crate::dashboard::rss_kb(),
        })),
    )
}

async fn usage(State(state): State<AppState>) -> impl IntoResponse {
    match state.db.get_usage_summary().await {
        Ok(summary) => (StatusCode::OK, Json(json!(summary))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": { "message": e.to_string() } })),
        ),
    }
}

pub mod handlers {
    use crate::state::AppState;
    use exollmapi_core::wire::ChatCompletionRequest;
    use exollmapi_db::repository::NewRequest;
    use exollmapi_providers::{ProviderDef, ProviderError, ProviderKind};
    use serde_json::{Value, json};
    use std::{
        future::Future,
        time::{Duration, Instant},
    };

    const AUTO_PROVIDER_TIMEOUT: Duration = Duration::from_secs(8);
    const AUTO_ROUTING_TIMEOUT: Duration = Duration::from_secs(18);
    const MAX_AUTO_PROVIDER_ATTEMPTS: usize = 3;

    #[derive(Clone, Debug)]
    struct Candidate {
        platform: String,
        model_id: String,
        model_db_id: Option<i64>,
    }

    pub struct ChatRoutingMetadata {
        pub platform: String,
        pub model_id: String,
        pub fallbacks: usize,
    }

    async fn resolve_platform(
        state: &AppState,
        model: &str,
    ) -> Result<Candidate, exollmapi_core::Error> {
        if let Ok(Some(row)) = state.db.get_model(model).await {
            return Ok(Candidate {
                platform: row.platform.as_str().to_string(),
                model_id: row.model_id,
                model_db_id: Some(row.id),
            });
        }

        let def = state.providers.resolve(model).ok_or_else(|| {
            exollmapi_core::Error::ModelUnavailable(format!("No provider for model: {}", model))
        })?;

        let model_id = model
            .strip_prefix(&format!("{}/", def.platform))
            .or_else(|| model.strip_prefix(&format!("{}:", def.platform)))
            .unwrap_or(model)
            .to_string();

        Ok(Candidate {
            platform: def.platform.to_string(),
            model_id,
            model_db_id: None,
        })
    }

    /// Builds the fallback chain: the requested model first (when it is in the
    /// catalog), then the configured fallback entries in priority order.
    async fn build_chain(
        state: &AppState,
        requested: &str,
    ) -> Result<Vec<Candidate>, exollmapi_core::Error> {
        let mut chain: Vec<Candidate> = Vec::new();

        if requested != "auto" {
            if let Ok(Some(row)) = state.db.get_model(requested).await {
                if row.enabled {
                    chain.push(Candidate {
                        platform: row.platform.as_str().to_string(),
                        model_id: row.model_id,
                        model_db_id: Some(row.id),
                    });
                }
            } else {
                chain.push(resolve_platform(state, requested).await?);
            }
        }

        for entry in state.db.list_fallback().await? {
            if !entry.enabled {
                continue;
            }
            let platform = entry.platform.as_str().to_string();
            if chain.iter().any(|c| {
                c.platform == platform
                    && c.model_id
                        == entry
                            .canonical_id
                            .clone()
                            .unwrap_or_else(|| c.model_id.clone())
            }) {
                continue;
            }
            if let Ok(Some(row)) = state.db.get_model(&entry.model_id.to_string()).await {
                if row.enabled {
                    chain.push(Candidate {
                        platform: row.platform.as_str().to_string(),
                        model_id: row.model_id,
                        model_db_id: Some(row.id),
                    });
                }
            }
        }

        if requested == "auto" {
            for model in state.db.list_models().await? {
                if !model.enabled {
                    continue;
                }
                let platform = model.platform.as_str().to_string();
                if chain.iter().any(|candidate| {
                    candidate.platform == platform && candidate.model_id == model.model_id
                }) {
                    continue;
                }
                chain.push(Candidate {
                    platform,
                    model_id: model.model_id,
                    model_db_id: Some(model.id),
                });
            }

            let mut platform_ready = std::collections::HashMap::<String, bool>::new();
            let mut ready_chain = Vec::with_capacity(chain.len());
            for candidate in chain {
                let ready = if let Some(ready) = platform_ready.get(&candidate.platform) {
                    *ready
                } else {
                    let ready = match state.providers.get(&candidate.platform) {
                        Some(def) if def.supports_chat => {
                            def.keyless || key_for(state, &def).await?.is_some()
                        }
                        _ => false,
                    };
                    platform_ready.insert(candidate.platform.clone(), ready);
                    ready
                };
                if ready {
                    ready_chain.push(candidate);
                }
            }
            chain = ready_chain;
        }

        Ok(chain)
    }

    async fn order_auto_candidates(state: &AppState, chain: &mut Vec<Candidate>, requested: &str) {
        if requested != "auto" || chain.len() < 2 {
            return;
        }

        let models: Vec<exollmapi_core::types::CatalogModel> = chain
            .iter()
            .map(|candidate| exollmapi_core::types::CatalogModel {
                id: scoring_id(candidate),
                name: candidate.model_id.clone(),
                provider: candidate.platform.clone(),
                capabilities: vec![exollmapi_core::types::Capability::Chat { params: None }],
                context_window: 0,
                family: candidate.platform.clone(),
                retired: Some(false),
                ..Default::default()
            })
            .collect();
        let context = exollmapi_core::types::RoutingContext {
            required_capabilities: Some(vec![exollmapi_core::types::CapabilityType::Chat]),
            ..Default::default()
        };
        let scores = state.router.rank_models(&models, &context).await;
        let rank: std::collections::HashMap<String, usize> = scores
            .into_iter()
            .enumerate()
            .map(|(index, score)| (score.model_id, index))
            .collect();
        chain.sort_by_key(|candidate| {
            rank.get(&scoring_id(candidate))
                .copied()
                .unwrap_or(usize::MAX)
        });
        let mut providers = std::collections::HashSet::new();
        chain.retain(|candidate| providers.insert(candidate.platform.clone()));
    }

    fn limit_auto_candidates(chain: &mut Vec<Candidate>, requested: &str) {
        if requested == "auto" {
            chain.truncate(MAX_AUTO_PROVIDER_ATTEMPTS);
        }
    }

    fn auto_attempt_timeout(elapsed: Duration) -> Option<Duration> {
        let remaining = AUTO_ROUTING_TIMEOUT.saturating_sub(elapsed);
        (!remaining.is_zero()).then(|| AUTO_PROVIDER_TIMEOUT.min(remaining))
    }

    async fn with_auto_timeout<T>(
        future: impl Future<Output = Result<T, ProviderError>>,
        timeout: Duration,
    ) -> Result<T, ProviderError> {
        match tokio::time::timeout(timeout, future).await {
            Ok(result) => result,
            Err(_) => Err(ProviderError::Timeout),
        }
    }

    fn scoring_id(candidate: &Candidate) -> String {
        format!("{}:{}", candidate.platform, candidate.model_id)
    }

    async fn key_for(
        state: &AppState,
        def: &ProviderDef,
    ) -> Result<Option<(i64, String, Option<String>)>, exollmapi_core::Error> {
        if def.keyless {
            return Ok(None);
        }
        state
            .db
            .active_key_for_platform(def.platform)
            .await
            .map_err(|e| exollmapi_core::Error::Internal(e.to_string()))
    }

    fn classify(error: &ProviderError) -> &'static str {
        match error {
            ProviderError::RateLimited(_) => "rate_limited",
            ProviderError::Auth(_) => "auth",
            ProviderError::Api { status, .. } if *status == 429 => "rate_limited",
            ProviderError::Api { status, .. } if *status == 401 || *status == 403 => "auth",
            _ => "error",
        }
    }

    /// Resolve Claude Code family aliases through the persisted Anthropic map.
    /// Ordinary catalog model ids pass through unchanged.
    pub async fn resolve_claude_alias(state: &AppState, requested: &str) -> String {
        let model = requested
            .strip_prefix("claude/")
            .unwrap_or(requested)
            .trim();
        if let Ok(Some(row)) = state.db.get_model(model).await {
            return format!("{}/{}", row.platform.as_str(), row.model_id);
        }
        let normalized = model.to_ascii_lowercase();
        let family = if normalized.starts_with("opusplan") {
            Some("default")
        } else if normalized.contains("opus") {
            Some("opus")
        } else if normalized.contains("sonnet") {
            Some("sonnet")
        } else if normalized.contains("haiku") {
            Some("haiku")
        } else if normalized.is_empty()
            || ["auto", "default", "claude", "freellmapi-auto"].contains(&normalized.as_str())
            || normalized.starts_with("claude-")
        {
            Some("default")
        } else {
            None
        };
        let Some(family) = family else {
            return model.to_string();
        };

        let mapped = state
            .db
            .get_setting("anthropic_model_map")
            .await
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
            .and_then(|map| map.get(family).and_then(Value::as_str).map(str::to_string))
            .unwrap_or_else(|| "auto".to_string());
        if mapped == "auto" {
            return "auto".into();
        }

        let models = state.db.list_models().await.unwrap_or_default();
        let selected = if mapped.starts_with("tier:") {
            let allowed: &[&str] = match mapped.as_str() {
                "tier:pro" => &["frontier"],
                "tier:mid" => &["large"],
                "tier:normal" => &["medium", "small"],
                _ => &[],
            };
            models
                .into_iter()
                .filter(|candidate| {
                    candidate.enabled
                        && allowed.contains(&candidate.size_label.to_ascii_lowercase().as_str())
                })
                .max_by_key(|candidate| candidate.intelligence_rank)
        } else {
            models
                .into_iter()
                .find(|candidate| candidate.enabled && candidate.model_id == mapped)
        };
        selected
            .map(|candidate| format!("{}/{}", candidate.platform.as_str(), candidate.model_id))
            .unwrap_or_else(|| "auto".into())
    }

    fn wants_json(body: &Value) -> bool {
        matches!(
            body.pointer("/response_format/type")
                .and_then(Value::as_str),
            Some("json_object" | "json_schema")
        )
    }

    /// True when any message content block is an image (`image_url` or
    /// `image`), matching `lib/vision-gate.ts` `contentHasImage`.
    fn content_has_image(content: &Value) -> bool {
        content
            .as_array()
            .map(|blocks| {
                blocks.iter().any(|block| {
                    matches!(
                        block.get("type").and_then(Value::as_str),
                        Some("image_url" | "image")
                    )
                })
            })
            .unwrap_or(false)
    }

    fn request_has_image(body: &Value) -> bool {
        body.get("messages")
            .and_then(Value::as_array)
            .map(|messages| {
                messages
                    .iter()
                    .any(|message| message.get("content").is_some_and(content_has_image))
            })
            .unwrap_or(false)
    }

    /// Keep only candidates whose catalog row advertises vision support. An
    /// image request that leaves nothing routable returns 422 `no_vision_model`
    /// instead of surfacing "all models exhausted".
    async fn filter_vision_chain(
        state: &AppState,
        body: &Value,
        chain: Vec<Candidate>,
    ) -> Result<Vec<Candidate>, exollmapi_core::Error> {
        if !request_has_image(body) {
            return Ok(chain);
        }
        let mut kept = Vec::new();
        for candidate in chain {
            let mut vision = false;
            if let Some(id) = candidate.model_db_id {
                if let Ok(Some(row)) = state.db.get_model(&id.to_string()).await {
                    vision = row.supports_vision;
                }
            }
            if !vision {
                if let Ok(Some(row)) = state.db.get_model(&candidate.model_id).await {
                    vision = row.supports_vision;
                }
            }
            if vision {
                kept.push(candidate);
            }
        }
        if kept.is_empty() {
            return Err(exollmapi_core::Error::NoVisionModel(
                "This request includes an image, but no vision-capable model is enabled or has a usable API key. Enable a vision model or remove the image."
                    .into(),
            ));
        }
        Ok(kept)
    }

    /// Apply the non-streaming response transforms: split a leading think block
    /// and, for JSON requests, verify/heal the content. Returns `None` when the
    /// model ignored a JSON `response_format` so the caller can fail over.
    fn transform_response(body: &Value, mut response: Value) -> Option<Value> {
        let Some(content) = response
            .pointer("/choices/0/message/content")
            .and_then(Value::as_str)
            .map(str::to_string)
        else {
            return Some(response);
        };
        let (content, reasoning) = crate::transform::split_think_tags(&content);
        let content = if wants_json(body) {
            match crate::transform::enforce_json_content(&content) {
                crate::transform::JsonEnforcement::Ok { content, .. } => content,
                crate::transform::JsonEnforcement::Fail => return None,
            }
        } else {
            content
        };
        if let Some(message) = response.pointer_mut("/choices/0/message") {
            message["content"] = json!(content);
            if let Some(reasoning) = reasoning {
                message["reasoning_content"] = json!(reasoning);
            }
        }
        Some(response)
    }

    pub async fn handle_chat(
        state: &AppState,
        body: &Value,
    ) -> Result<Value, exollmapi_core::Error> {
        handle_chat_with_metadata(state, body)
            .await
            .map(|(response, _)| response)
    }

    pub async fn handle_chat_with_metadata(
        state: &AppState,
        body: &Value,
    ) -> Result<(Value, ChatRoutingMetadata), exollmapi_core::Error> {
        let request: ChatCompletionRequest = serde_json::from_value(body.clone())
            .map_err(|e| exollmapi_core::Error::InvalidRequest(e.to_string()))?;
        let requested =
            resolve_claude_alias(state, request.model.as_deref().unwrap_or("auto")).await;

        let mut chain = build_chain(state, &requested).await?;
        order_auto_candidates(state, &mut chain, &requested).await;
        let mut chain = filter_vision_chain(state, body, chain).await?;
        limit_auto_candidates(&mut chain, &requested);
        if chain.is_empty() {
            return Err(exollmapi_core::Error::ModelUnavailable(format!(
                "No usable model for: {}",
                requested
            )));
        }

        let started = Instant::now();
        let mut attempts: Vec<(
            i64,
            String,
            String,
            String,
            i64,
            Option<String>,
            Option<String>,
        )> = Vec::new();
        let mut last_error = String::from("no provider attempts were made");
        let estimated_tokens = estimate_request_tokens(body);

        for (index, candidate) in chain.iter().enumerate() {
            let Some(def) = state.providers.get(&candidate.platform) else {
                last_error = format!("unknown platform: {}", candidate.platform);
                continue;
            };

            let key = match key_for(state, def).await? {
                Some(key) => Some(key),
                None if def.keyless => None,
                None => {
                    attempts.push((
                        index as i64,
                        candidate.platform.clone(),
                        candidate.model_id.clone(),
                        "no_key".into(),
                        0,
                        None,
                        None,
                    ));
                    last_error =
                        format!("no API key configured for platform: {}", candidate.platform);
                    continue;
                }
            };

            let _budget_reservation = if let Some((key_id, _, _)) = key.as_ref() {
                match crate::budget::reserve(state, *key_id, estimated_tokens).await {
                    Ok(reservation) => Some(reservation),
                    Err(error @ exollmapi_core::Error::Quota(_)) => {
                        last_error = error.to_string();
                        attempts.push((
                            index as i64,
                            candidate.platform.clone(),
                            candidate.model_id.clone(),
                            "quota_exceeded".into(),
                            0,
                            Some(last_error.clone()),
                            None,
                        ));
                        continue;
                    }
                    Err(error) => return Err(error),
                }
            } else {
                None
            };

            let mut upstream_body = body.clone();
            if let Some(obj) = upstream_body.as_object_mut() {
                obj.insert("model".into(), json!(candidate.model_id));
                if let Some(cap) = crate::helpers::learned_output_cap(
                    &candidate.platform,
                    &candidate.model_id,
                    None,
                ) {
                    for field in ["max_tokens", "max_completion_tokens", "max_output_tokens"] {
                        if obj
                            .get(field)
                            .and_then(Value::as_i64)
                            .is_some_and(|requested| requested > cap)
                        {
                            obj.insert(field.to_string(), json!(cap));
                        }
                    }
                }
                if let Some(cap) = crate::helpers::learned_output_cap(
                    &candidate.platform,
                    &candidate.model_id,
                    None,
                ) {
                    for field in ["max_tokens", "max_completion_tokens", "max_output_tokens"] {
                        if obj
                            .get(field)
                            .and_then(Value::as_i64)
                            .is_some_and(|requested| requested > cap)
                        {
                            obj.insert(field.to_string(), json!(cap));
                        }
                    }
                }
            }

            let attempt_started = Instant::now();
            let completion = async {
                if def.kind == ProviderKind::Google {
                    match key.as_ref() {
                        Some((_id, secret, _base)) => {
                            state
                                .providers
                                .google_generate_content(def, secret, &upstream_body, false)
                                .await
                        }
                        None => Err(ProviderError::Auth("Google requires an API key".into())),
                    }
                } else {
                    state
                        .providers
                        .chat_completion(
                            def,
                            key.as_ref().map(|(_, secret, _)| secret.as_str()),
                            key.as_ref().and_then(|(_, _, base)| base.as_deref()),
                            &upstream_body,
                        )
                        .await
                }
            };
            let result = if requested == "auto" {
                let Some(timeout) = auto_attempt_timeout(started.elapsed()) else {
                    last_error = format!(
                        "Automatic routing timed out after {} seconds",
                        AUTO_ROUTING_TIMEOUT.as_secs()
                    );
                    break;
                };
                with_auto_timeout(completion, timeout).await
            } else {
                completion.await
            };
            let duration_ms = attempt_started.elapsed().as_millis() as i64;

            match result {
                Ok(response) => {
                    let Some(response) = transform_response(body, response) else {
                        attempts.push((
                            index as i64,
                            candidate.platform.clone(),
                            candidate.model_id.clone(),
                            "invalid_response".into(),
                            duration_ms,
                            Some("Model did not return valid JSON for response_format".into()),
                            key.as_ref()
                                .map(|(_, secret, _)| exollmapi_core::util::mask_api_key(secret)),
                        ));
                        last_error = format!(
                            "{} ignored the requested JSON response format",
                            candidate.platform
                        );
                        continue;
                    };
                    let latency_ms = started.elapsed().as_millis() as i64;
                    let (input_tokens, output_tokens) = usage_from_response(&response);
                    state.router.record_model_outcome(
                        &scoring_id(candidate),
                        duration_ms.max(0) as u64,
                        true,
                        input_tokens.saturating_add(output_tokens).max(0) as u32,
                    );
                    attempts.push((
                        index as i64,
                        candidate.platform.clone(),
                        candidate.model_id.clone(),
                        "success".into(),
                        duration_ms,
                        None,
                        key.as_ref()
                            .map(|(_, secret, _)| exollmapi_core::util::mask_api_key(secret)),
                    ));

                    let request_id = exollmapi_db::repository::log_request(
                        state.db.pool(),
                        &NewRequest {
                            platform: &candidate.platform,
                            model_id: &candidate.model_id,
                            key_id: key.as_ref().map(|(id, _, _)| *id),
                            status: "success",
                            input_tokens,
                            output_tokens,
                            latency_ms,
                            error: None,
                            requested_model: Some(&requested),
                            ttfb_ms: None,
                            served_model: response.get("model").and_then(Value::as_str),
                            model_db_id: candidate.model_db_id,
                            caller: Some("api"),
                            request_type: "chat",
                            media_model_db_id: None,
                            client_ip: None,
                            client_user_agent: None,
                            failure_attribution: None,
                        },
                    )
                    .await
                    .unwrap_or(0);

                    log_attempts(state, request_id, &attempts).await;
                    if let Some((key_id, _, _)) = key.as_ref() {
                        let _ = state.db.touch_key(&key_id.to_string(), true, None).await;
                    }
                    return Ok((
                        response,
                        ChatRoutingMetadata {
                            platform: candidate.platform.clone(),
                            model_id: candidate.model_id.clone(),
                            fallbacks: attempts.len().saturating_sub(1),
                        },
                    ));
                }
                Err(error) => {
                    match &error {
                        ProviderError::Api { status, message } => {
                            crate::helpers::learn_output_cap(
                                &candidate.platform,
                                &candidate.model_id,
                                None,
                                *status,
                                message,
                            );
                        }
                        ProviderError::Auth(message) => {
                            crate::helpers::learn_output_cap(
                                &candidate.platform,
                                &candidate.model_id,
                                None,
                                401,
                                message,
                            );
                        }
                        _ => {}
                    }
                    state.router.record_model_outcome(
                        &scoring_id(candidate),
                        duration_ms.max(0) as u64,
                        false,
                        0,
                    );
                    let outcome = classify(&error);
                    let automatic_cooldowns = state
                        .db
                        .get_setting("routing_cooldowns_enabled")
                        .await
                        .ok()
                        .flatten()
                        .as_deref()
                        != Some("0");
                    let cooldown_ceiling = state
                        .db
                        .get_setting("routing_cooldown_ceiling_ms")
                        .await
                        .ok()
                        .flatten()
                        .and_then(|v| v.parse::<i64>().ok());
                    if automatic_cooldowns {
                        if let (Some((key_id, _, _)), ProviderError::RateLimited(secs)) =
                            (key.as_ref(), &error)
                        {
                            let retry_ms = (*secs as i64).saturating_mul(1000);
                            let delay_ms = cooldown_ceiling
                                .map(|cap| retry_ms.min(cap))
                                .unwrap_or(retry_ms);
                            let expires =
                                chrono::Utc::now().timestamp_millis() + delay_ms.max(1_000);
                            let _ = exollmapi_db::repository::set_cooldown(
                                state.db.pool(),
                                &candidate.platform,
                                &candidate.model_id,
                                *key_id,
                                expires,
                                "429",
                            )
                            .await;
                        }
                    }
                    if matches!(error, ProviderError::Auth(_)) {
                        if let Some((key_id, _, _)) = key.as_ref() {
                            let _ = exollmapi_db::repository::update_key_status(
                                &state.db,
                                *key_id,
                                exollmapi_core::wire::KeyStatus::Invalid,
                                Some(&error.to_string()),
                            )
                            .await;
                        }
                    }
                    attempts.push((
                        index as i64,
                        candidate.platform.clone(),
                        candidate.model_id.clone(),
                        outcome.into(),
                        duration_ms,
                        Some(error.to_string()),
                        key.as_ref()
                            .map(|(_, secret, _)| exollmapi_core::util::mask_api_key(secret)),
                    ));
                    last_error = error.to_string();
                }
            }
        }

        let latency_ms = started.elapsed().as_millis() as i64;
        let request_id = exollmapi_db::repository::log_request(
            state.db.pool(),
            &NewRequest {
                platform: chain.first().map(|c| c.platform.as_str()).unwrap_or(""),
                model_id: chain.first().map(|c| c.model_id.as_str()).unwrap_or(""),
                key_id: None,
                status: "error",
                input_tokens: 0,
                output_tokens: 0,
                latency_ms,
                error: Some(&last_error),
                requested_model: Some(&requested),
                ttfb_ms: None,
                served_model: None,
                model_db_id: chain.first().and_then(|c| c.model_db_id),
                caller: Some("api"),
                request_type: "chat",
                media_model_db_id: None,
                client_ip: None,
                client_user_agent: None,
                failure_attribution: None,
            },
        )
        .await
        .unwrap_or(0);
        log_attempts(state, request_id, &attempts).await;

        Err(exollmapi_core::Error::Provider {
            provider: chain
                .first()
                .map(|c| c.platform.clone())
                .unwrap_or_else(|| "unknown".into()),
            message: last_error,
        })
    }

    async fn log_attempts(
        state: &AppState,
        request_id: i64,
        attempts: &[(
            i64,
            String,
            String,
            String,
            i64,
            Option<String>,
            Option<String>,
        )],
    ) {
        if request_id == 0 {
            return;
        }
        for (ordinal, platform, model_id, outcome, duration, error, key_label) in attempts {
            let _ = exollmapi_db::repository::log_request_attempt(
                state.db.pool(),
                request_id,
                *ordinal,
                platform,
                model_id,
                ordinal + 1,
                outcome,
                0,
                *duration,
                error.as_deref(),
                key_label.as_deref(),
            )
            .await;
        }
    }

    pub async fn handle_chat_stream(
        state: &AppState,
        body: &Value,
    ) -> Result<Vec<u8>, exollmapi_core::Error> {
        use futures::StreamExt as _;
        let model = body
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();

        let mut chain = build_chain(state, &model).await?;
        order_auto_candidates(state, &mut chain, &model).await;
        let chain = filter_vision_chain(state, body, chain).await?;
        let mut last_error = String::from("no provider attempts were made");

        for candidate in chain {
            let Some(def) = state.providers.get(&candidate.platform) else {
                continue;
            };
            if def.kind == ProviderKind::Google {
                last_error = "Streaming is not yet supported for Google".into();
                continue;
            }

            let key = match key_for(state, def).await? {
                Some(key) => Some(key),
                None if def.keyless => None,
                None => {
                    last_error =
                        format!("no API key configured for platform: {}", candidate.platform);
                    continue;
                }
            };

            let mut upstream_body = body.clone();
            if let Some(obj) = upstream_body.as_object_mut() {
                obj.insert("model".into(), json!(candidate.model_id));
            }

            let attempt_started = Instant::now();
            match state
                .providers
                .chat_completion_stream(
                    def,
                    key.as_ref().map(|(_, secret, _)| secret.as_str()),
                    key.as_ref().and_then(|(_, _, base)| base.as_deref()),
                    &upstream_body,
                )
                .await
            {
                Ok(response) => {
                    let mut collected = Vec::new();
                    let mut stream = response.bytes_stream();
                    let mut too_large = false;
                    while let Some(chunk) = stream.next().await {
                        match chunk {
                            Ok(chunk) => {
                                if collected.len().saturating_add(chunk.len()) > 16 * 1024 * 1024 {
                                    too_large = true;
                                    break;
                                }
                                collected.extend_from_slice(&chunk);
                            }
                            Err(_) => {
                                last_error = "stream read failed".into();
                                too_large = true;
                                break;
                            }
                        }
                    }
                    if too_large {
                        continue;
                    }
                    let wants_json = wants_json(body);
                    let Some(transformed) =
                        crate::transform::transform_sse_stream(&collected, wants_json)
                    else {
                        last_error = "model ignored the requested JSON response format".into();
                        continue;
                    };
                    state.router.record_model_outcome(
                        &scoring_id(&candidate),
                        attempt_started.elapsed().as_millis() as u64,
                        true,
                        0,
                    );
                    if let Some((key_id, _, _)) = key.as_ref() {
                        let _ = state.db.touch_key(&key_id.to_string(), true, None).await;
                    }
                    return Ok(transformed);
                }
                Err(e) => {
                    state.router.record_model_outcome(
                        &scoring_id(&candidate),
                        attempt_started.elapsed().as_millis() as u64,
                        false,
                        0,
                    );
                    last_error = e.to_string();
                    continue;
                }
            }
        }

        Err(exollmapi_core::Error::Provider {
            provider: "unknown".into(),
            message: last_error,
        })
    }

    fn usage_from_response(response: &Value) -> (i64, i64) {
        let usage = response.get("usage");
        let input = usage
            .and_then(|u| u.get("prompt_tokens"))
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let output = usage
            .and_then(|u| u.get("completion_tokens"))
            .and_then(Value::as_i64)
            .unwrap_or(0);
        (input, output)
    }

    fn estimate_request_tokens(body: &Value) -> u64 {
        let prompt = serde_json::to_vec(body)
            .map(|bytes| (bytes.len() as u64).saturating_add(3) / 4)
            .unwrap_or(0);
        let completion = body
            .get("max_tokens")
            .or_else(|| body.get("max_completion_tokens"))
            .and_then(Value::as_u64)
            .unwrap_or(1024);
        prompt.saturating_add(completion)
    }

    pub async fn handle_embeddings(
        state: &AppState,
        body: &Value,
    ) -> Result<Value, exollmapi_core::Error> {
        let model = body
            .get("model")
            .and_then(|m| m.as_str())
            .unwrap_or("default")
            .to_string();

        let candidate = resolve_platform(state, &model).await?;
        let def = state.providers.get(&candidate.platform).ok_or_else(|| {
            exollmapi_core::Error::ModelUnavailable(format!(
                "Unknown platform: {}",
                candidate.platform
            ))
        })?;
        let key = key_for(state, def).await?;

        let mut upstream_body = body.clone();
        if let Some(obj) = upstream_body.as_object_mut() {
            obj.insert("model".into(), json!(candidate.model_id));
        }

        let url = format!(
            "{}/embeddings",
            key.as_ref()
                .and_then(|(_, _, base)| base.clone())
                .or_else(|| def.base_url.map(str::to_string))
                .unwrap_or_default()
                .trim_end_matches('/')
        );

        let client = reqwest::Client::new();
        let mut request = client.post(&url).json(&upstream_body);
        if let Some((_, secret, _)) = key {
            request = request.bearer_auth(secret);
        }
        let response = request
            .send()
            .await
            .map_err(|e| exollmapi_core::Error::Provider {
                provider: candidate.platform.clone(),
                message: e.to_string(),
            })?;

        let status = response.status();
        let text = response.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(exollmapi_core::Error::Provider {
                provider: candidate.platform,
                message: format!("{} {}", status, text),
            });
        }
        serde_json::from_str(&text).map_err(|e| exollmapi_core::Error::Provider {
            provider: candidate.platform,
            message: e.to_string(),
        })
    }

    pub async fn handle_add_key(
        state: &AppState,
        body: &Value,
    ) -> Result<Value, exollmapi_core::Error> {
        let platform = body
            .get("platform")
            .or_else(|| body.get("provider"))
            .and_then(|p| p.as_str())
            .unwrap_or("custom")
            .to_string();
        let label = body
            .get("label")
            .or_else(|| body.get("name"))
            .and_then(|n| n.as_str())
            .unwrap_or("")
            .to_string();
        let secret = body
            .get("key")
            .and_then(|k| k.as_str())
            .ok_or_else(|| exollmapi_core::Error::InvalidRequest("Missing 'key' field".into()))?;
        let base_url = body.get("baseUrl").and_then(|v| v.as_str());

        let id = state
            .db
            .add_key(&platform, &label, secret, base_url)
            .await
            .map_err(|e| exollmapi_core::Error::Internal(format!("Failed to add key: {}", e)))?;

        Ok(json!({
            "id": id,
            "platform": platform,
            "label": label,
            "added": true,
        }))
    }

    #[cfg(test)]
    mod tests {
        use super::{
            Candidate, auto_attempt_timeout, build_chain, limit_auto_candidates,
            order_auto_candidates, with_auto_timeout,
        };
        use crate::state::AppState;
        use exollmapi_core::{Config, platform::Platform, wire::Model};
        use exollmapi_db::{Database, run_migrations};
        use exollmapi_providers::{ProviderError, ProviderRegistry};
        use exollmapi_router::{ModelScorer, Router, ScoringConfig};
        use parking_lot::Mutex;
        use std::{collections::HashMap, sync::Arc};

        #[tokio::test]
        async fn auto_chain_uses_ready_chat_providers_and_one_model_per_provider() {
            let db = Database::new_in_memory().await.unwrap();
            run_migrations(db.pool()).await.unwrap();
            db.add_key("groq", "test", "gsk-test-key", None)
                .await
                .unwrap();
            db.upsert_model(&model("enabled-model", true))
                .await
                .unwrap();
            db.upsert_model(&model("another-model", true))
                .await
                .unwrap();
            db.upsert_model(&model("disabled-model", false))
                .await
                .unwrap();
            let scorer = Arc::new(ModelScorer::new(ScoringConfig::default()));
            let state = AppState {
                config: Arc::new(Config::default()),
                db: Arc::new(db),
                router: Arc::new(Router::new(scorer)),
                providers: Arc::new(ProviderRegistry::new()),
                budget_reservations: Arc::new(Mutex::new(HashMap::new())),
                undo_key_clear: Arc::new(tokio::sync::Mutex::new(None)),
                started_at: std::time::Instant::now(),
            };

            let chain = build_chain(&state, "auto").await.unwrap();

            assert_eq!(chain.len(), 2);
            assert_eq!(chain[0].platform, "groq");
            let mut chain = chain;
            order_auto_candidates(&state, &mut chain, "auto").await;
            assert_eq!(chain.len(), 1);
            assert_eq!(chain[0].platform, "groq");
        }

        #[test]
        fn auto_attempt_limit_does_not_change_explicit_model_fallbacks() {
            let candidates = || {
                (0..5)
                    .map(|index| Candidate {
                        platform: format!("provider-{index}"),
                        model_id: format!("model-{index}"),
                        model_db_id: None,
                    })
                    .collect::<Vec<_>>()
            };
            let mut automatic = candidates();
            limit_auto_candidates(&mut automatic, "auto");
            assert_eq!(automatic.len(), 3);

            let mut explicit = candidates();
            limit_auto_candidates(&mut explicit, "provider/model");
            assert_eq!(explicit.len(), 5);
        }

        #[test]
        fn auto_attempts_share_an_eighteen_second_deadline() {
            assert_eq!(
                auto_attempt_timeout(std::time::Duration::from_secs(0)),
                Some(std::time::Duration::from_secs(8))
            );
            assert_eq!(
                auto_attempt_timeout(std::time::Duration::from_secs(16)),
                Some(std::time::Duration::from_secs(2))
            );
            assert_eq!(
                auto_attempt_timeout(std::time::Duration::from_secs(18)),
                None
            );
        }

        #[tokio::test]
        async fn auto_timeout_returns_provider_timeout_for_slow_attempt() {
            let result = with_auto_timeout(
                std::future::pending::<Result<(), ProviderError>>(),
                std::time::Duration::from_millis(1),
            )
            .await;

            assert!(matches!(result, Err(ProviderError::Timeout)));
        }

        fn model(model_id: &str, enabled: bool) -> Model {
            Model {
                id: 0,
                platform: Platform::Groq,
                model_id: model_id.into(),
                display_name: model_id.into(),
                intelligence_rank: 50,
                speed_rank: 50,
                size_label: String::new(),
                rpm_limit: None,
                rpd_limit: None,
                tpm_limit: None,
                tpd_limit: None,
                monthly_token_budget: String::new(),
                context_window: None,
                enabled,
                supports_vision: false,
                supports_tools: true,
                source: None,
                key_id: None,
                endpoint_scope: None,
            }
        }
    }
}
