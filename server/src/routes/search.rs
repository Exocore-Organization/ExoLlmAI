//! Search surface: `POST /v1/search`, `GET /v1/search/engines` plus the
//! dashboard diagnostics at `/api/search/{status,engines}`. Engines come from
//! `media_models` rows with `modality = 'search'` (catalog sync), falling back
//! to the static search-platform registry when the catalog is empty.

use crate::state::AppState;
use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, patch, post},
};
use exollmapi_core::platform::{Platform, SEARCH_PLATFORMS};
use exollmapi_core::wire::KeyStatus;
use exollmapi_db::schema::MediaModelRow;
use serde_json::{Value, json};
use std::time::Instant;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/v1/search", post(search))
        .route("/v1/search/engines", get(v1_engines))
        .route("/api/search/status", get(status))
        .route("/api/search/engines", get(list_engines))
        .route("/api/search/engines/:id", patch(patch_engine))
        .route("/api/search/engines/:id/test", post(test_engine))
}

fn engine_id(platform: Platform) -> &'static str {
    match platform {
        Platform::Tavily => "tavily-search",
        Platform::Exa => "exa-search",
        Platform::Firecrawl => "firecrawl-search",
        Platform::Linkup => "linkup-search",
        Platform::Parallel => "parallel-search",
        Platform::Keenable => "keenable-search",
        Platform::Outcrawl => "outcrawl-search",
        Platform::Tinyfish => "tinyfish-search",
        Platform::Serpsearch => "serpsearch-search",
        Platform::Brave => "brave-search",
        _ => "search",
    }
}

#[derive(Clone)]
struct Engine {
    row_id: Option<i64>,
    platform: String,
    engine_id: String,
    display_name: String,
    priority: i64,
    enabled: bool,
    quota_label: String,
    key_id: Option<i64>,
    meta: Value,
}

impl Engine {
    fn from_row(row: MediaModelRow) -> Self {
        let meta = row
            .meta_json
            .as_deref()
            .and_then(|m| serde_json::from_str(m).ok())
            .unwrap_or(Value::Null);
        Self {
            row_id: Some(row.id),
            platform: row.platform,
            engine_id: row.model_id,
            display_name: row.display_name,
            priority: row.priority,
            enabled: row.enabled != 0,
            quota_label: row.quota_label,
            key_id: row.key_id,
            meta,
        }
    }
}

async fn engines_for(state: &AppState) -> Vec<Engine> {
    let rows = exollmapi_db::repository::list_search_engines(state.db.pool())
        .await
        .unwrap_or_default();
    if !rows.is_empty() {
        return rows.into_iter().map(Engine::from_row).collect();
    }
    SEARCH_PLATFORMS
        .iter()
        .enumerate()
        .map(|(index, platform)| Engine {
            row_id: None,
            platform: platform.as_str().to_string(),
            engine_id: engine_id(*platform).to_string(),
            display_name: state
                .providers
                .get(platform.as_str())
                .map(|d| d.name.to_string())
                .unwrap_or_else(|| platform.as_str().to_string()),
            priority: index as i64,
            enabled: true,
            quota_label: String::new(),
            key_id: None,
            meta: Value::Null,
        })
        .collect()
}

fn error(status: StatusCode, message: impl Into<String>) -> Response {
    (
        status,
        Json(json!({ "error": { "message": message.into() } })),
    )
        .into_response()
}

fn engine_view(engine: &Engine, key_count: i64, healthy_key_count: i64, searches: i64) -> Value {
    let credits = engine.meta.get("creditsPerQuery").and_then(Value::as_f64);
    let features = engine
        .meta
        .get("features")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let premium_since = engine
        .meta
        .get("premiumSince")
        .and_then(Value::as_str)
        .map(str::to_string);
    let free_from = premium_since.as_ref().and_then(|since| {
        chrono::DateTime::parse_from_rfc3339(since)
            .ok()
            .map(|dt| (dt + chrono::Duration::days(30)).to_rfc3339())
    });
    json!({
        "id": engine.row_id.unwrap_or(0),
        "platform": engine.platform,
        "engineId": engine.engine_id,
        "displayName": engine.display_name,
        "priority": engine.priority,
        "enabled": engine.enabled,
        "quotaLabel": engine.quota_label,
        "creditsPerQuery": credits,
        "features": features,
        "premiumSince": premium_since,
        "freeFrom": free_from,
        "isCustom": engine.platform == "custom",
        "keyCount": key_count,
        "healthyKeyCount": healthy_key_count,
        "searchesThisMonth": searches,
    })
}

async fn list_engines(State(state): State<AppState>) -> Response {
    let engines = engines_for(&state).await;
    let keys = state.db.list_keys().await.unwrap_or_default();
    let month = exollmapi_db::repository::search_month_counts(state.db.pool())
        .await
        .unwrap_or_default();

    let healthy = |key: &exollmapi_core::wire::ApiKey| {
        key.enabled && matches!(key.status, KeyStatus::Healthy | KeyStatus::Unknown)
    };
    let views: Vec<Value> = engines
        .iter()
        .map(|engine| {
            let own: Vec<_> = keys
                .iter()
                .filter(|k| {
                    if engine.platform == "custom" {
                        Some(k.id) == engine.key_id
                    } else {
                        k.platform.as_str() == engine.platform
                    }
                })
                .collect();
            let searches = month
                .iter()
                .find(|(platform, engine_id, _)| {
                    platform == &engine.platform && engine_id == &engine.engine_id
                })
                .map(|(_, _, count)| *count)
                .unwrap_or(0);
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

async fn status(State(state): State<AppState>) -> Response {
    let engines = engines_for(&state).await;
    let keys = state.db.list_keys().await.unwrap_or_default();
    let cooldowns = exollmapi_db::repository::list_active_cooldowns(state.db.pool())
        .await
        .unwrap_or_default();
    let now = chrono::Utc::now().timestamp_millis();

    let mut any_ready = false;
    let mut any_cooling = false;
    let mut engine_states = Vec::new();

    for engine in &engines {
        if engine.row_id.is_none()
            && !SEARCH_PLATFORMS
                .iter()
                .any(|p| p.as_str() == engine.platform)
        {
            continue;
        }
        let own: Vec<_> = keys
            .iter()
            .filter(|k| {
                if engine.platform == "custom" {
                    Some(k.id) == engine.key_id
                } else {
                    k.platform.as_str() == engine.platform
                }
            })
            .collect();
        let usable: Vec<_> = own
            .iter()
            .filter(|k| matches!(k.status, KeyStatus::Healthy | KeyStatus::Unknown))
            .collect();
        let cooling = !usable.is_empty()
            && usable.iter().all(|k| {
                cooldowns.iter().any(|c| {
                    c.platform == engine.platform
                        && c.model_id == engine.engine_id
                        && c.key_id == k.id
                        && c.expires_at_ms > now
                })
            });
        let state_name = if !engine.enabled {
            "disabled"
        } else if own.is_empty() {
            "needs_key"
        } else if usable.is_empty() {
            "key_error"
        } else if cooling {
            "cooling_down"
        } else {
            "ready"
        };
        if state_name == "ready" {
            any_ready = true;
        }
        if state_name == "cooling_down" {
            any_cooling = true;
        }
        engine_states.push(json!({
            "engine": engine.engine_id,
            "platform": engine.platform,
            "state": state_name,
        }));
    }

    let in_catalog: Vec<&str> = engines.iter().map(|e| e.platform.as_str()).collect();
    let mut missing: Vec<String> = keys
        .iter()
        .map(|k| k.platform.as_str().to_string())
        .filter(|p| {
            exollmapi_core::platform::is_search_platform(p) && !in_catalog.contains(&p.as_str())
        })
        .collect();
    missing.sort();
    missing.dedup();

    let overall = if any_ready {
        "ready"
    } else if any_cooling {
        "cooling_down"
    } else {
        "needs_configuration"
    };

    Json(json!({
        "status": overall,
        "engines": engine_states,
        "missing_from_catalog": missing,
    }))
    .into_response()
}

async fn patch_engine(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(body): Json<Value>,
) -> Response {
    let enabled = body.get("enabled").and_then(Value::as_bool);
    let priority = body.get("priority").and_then(Value::as_i64);
    if enabled.is_none() && priority.is_none() {
        return error(StatusCode::BAD_REQUEST, "Provide enabled and/or priority");
    }
    match exollmapi_db::repository::update_search_engine(state.db.pool(), id, enabled, priority)
        .await
    {
        Ok(true) => {}
        Ok(false) => return error(StatusCode::NOT_FOUND, "Search engine not found"),
        Err(e) => return error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
    match exollmapi_db::repository::get_search_engine(state.db.pool(), id).await {
        Ok(Some(row)) => {
            let engine = Engine::from_row(row);
            Json(engine_view(&engine, 0, 0, 0)).into_response()
        }
        _ => error(StatusCode::NOT_FOUND, "Search engine not found"),
    }
}

async fn test_engine(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(body): Json<Value>,
) -> Response {
    let Some(query) = body.get("query").and_then(Value::as_str) else {
        return error(
            StatusCode::BAD_REQUEST,
            "A valid engine and query are required",
        );
    };
    let Some(row) = exollmapi_db::repository::get_search_engine(state.db.pool(), id)
        .await
        .ok()
        .flatten()
    else {
        return error(StatusCode::NOT_FOUND, "Search engine not found");
    };
    let engine = Engine::from_row(row);
    match run_engine_for(&state, &engine, query, 1, false, None).await {
        Ok((results, answer)) => {
            let mut response = json!({
                "query": query,
                "results": results,
                "provider": engine.platform,
                "engine": engine.engine_id,
            });
            if let Some(answer) = answer {
                response["answer"] = json!(answer);
            }
            Json(response).into_response()
        }
        Err(e) => error(StatusCode::BAD_GATEWAY, e),
    }
}

async fn v1_engines(State(state): State<AppState>) -> Response {
    let keys = state.db.list_keys().await.unwrap_or_default();
    let data: Vec<Value> = SEARCH_PLATFORMS
        .iter()
        .map(|platform| {
            let def = state.providers.get(platform.as_str());
            let configured = keys
                .iter()
                .any(|k| k.platform == *platform && k.enabled && k.status != KeyStatus::Invalid);
            let keyless = def.map(|d| d.keyless).unwrap_or(false);
            json!({
                "id": engine_id(*platform),
                "object": "search_engine",
                "provider": platform.as_str(),
                "name": def.map(|d| d.name).unwrap_or_else(|| platform.as_str()),
                "available": configured || keyless,
            })
        })
        .collect();
    Json(json!({ "object": "list", "data": data })).into_response()
}

async fn search(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    let Some(query) = body.get("query").and_then(Value::as_str) else {
        return error(
            StatusCode::BAD_REQUEST,
            "Invalid request: `query` is required",
        );
    };
    let max_results = body
        .get("max_results")
        .and_then(Value::as_u64)
        .unwrap_or(5)
        .min(20) as usize;
    let include_answer = body
        .get("include_answer")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let pinned_engine = body.get("engine").and_then(Value::as_str);
    let topic = body.get("topic").and_then(Value::as_str);

    let mut engines = engines_for(&state).await;
    engines.sort_by_key(|e| (e.priority, e.row_id.unwrap_or(i64::MAX)));

    let mut last_error = String::from("no search engine available");

    for engine in &engines {
        if !engine.enabled {
            continue;
        }
        if let Some(pinned) = pinned_engine {
            if engine.engine_id != pinned
                && engine.platform != pinned
                && engine_id(Platform::Custom) != pinned
            {
                continue;
            }
        }
        match run_engine_for(&state, engine, query, max_results, include_answer, topic).await {
            Ok((results, answer)) => {
                let mut response = json!({
                    "query": query,
                    "results": results,
                    "provider": engine.platform,
                    "engine": engine.engine_id,
                });
                if let Some(answer) = answer {
                    response["answer"] = json!(answer);
                }
                return Json(response).into_response();
            }
            Err(e) => {
                last_error = e;
                continue;
            }
        }
    }

    error(
        StatusCode::BAD_GATEWAY,
        format!("search error: {}", last_error),
    )
}

pub async fn search_for_playground(state: &AppState, query: &str) -> Result<Value, String> {
    let mut engines = engines_for(state).await;
    engines.sort_by_key(|engine| (engine.priority, engine.row_id.unwrap_or(i64::MAX)));
    let mut last_error = String::from("no search engine available");

    for engine in &engines {
        if !engine.enabled {
            continue;
        }
        match run_engine_for(state, engine, query, 5, false, None).await {
            Ok((results, answer)) => {
                let mut response = json!({
                    "query": query,
                    "results": results,
                    "provider": engine.platform,
                    "engine": engine.engine_id,
                });
                if let Some(answer) = answer {
                    response["answer"] = json!(answer);
                }
                return Ok(response);
            }
            Err(error) => last_error = error,
        }
    }

    Err(format!("search error: {last_error}"))
}

async fn run_engine_for(
    state: &AppState,
    engine: &Engine,
    query: &str,
    max_results: usize,
    include_answer: bool,
    topic: Option<&str>,
) -> Result<(Vec<Value>, Option<String>), String> {
    let def = state
        .providers
        .get(&engine.platform)
        .ok_or_else(|| format!("unknown search platform: {}", engine.platform))?;

    let key = if let Some(key_id) = engine.key_id {
        let row = exollmapi_db::repository::get_key_row(&state.db, key_id)
            .await
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("key {} not found", key_id))?;
        Some(
            exollmapi_db::repository::decrypt_key_row(&row, &state.db)
                .map_err(|e| e.to_string())?,
        )
    } else {
        match state.db.active_key_for_platform(&engine.platform).await {
            Ok(Some((_id, secret, _base))) => Some(secret),
            Ok(None) if def.keyless => None,
            Ok(None) => {
                return Err(format!(
                    "no API key configured for platform: {}",
                    engine.platform
                ));
            }
            Err(e) => return Err(e.to_string()),
        }
    };

    let started = Instant::now();
    let outcome = run_engine(
        Platform::from_str(&engine.platform).unwrap_or(Platform::Custom),
        key.as_deref(),
        query,
        max_results,
        include_answer,
        topic,
    )
    .await;
    let latency = started.elapsed().as_millis() as i64;

    match &outcome {
        Ok((results, _)) => {
            let _ = exollmapi_db::repository::log_search_request(
                state.db.pool(),
                &engine.engine_id,
                &engine.platform,
                engine.key_id,
                "ok",
                latency,
                results.len() as i64,
                None,
            )
            .await;
        }
        Err(e) => {
            let _ = exollmapi_db::repository::log_search_request(
                state.db.pool(),
                &engine.engine_id,
                &engine.platform,
                engine.key_id,
                "error",
                latency,
                0,
                Some(e),
            )
            .await;
        }
    }
    outcome
}

fn hit(title: &str, url: &str, content: &str, score: f64) -> Value {
    json!({ "title": title, "url": url, "content": content, "score": score })
}

/// Engines that do not score hits keep their own ranking: 1.0 down to ~0.
fn rank_score(index: usize, total: usize) -> f64 {
    let total = total.max(1) as f64;
    ((1.0 - index as f64 / total) * 1000.0).round() / 1000.0
}

/// Read a search response body, accepting MCP servers that answer a POST as a
/// single SSE event instead of plain JSON.
async fn read_search_body(response: reqwest::Response) -> Result<Value, String> {
    let is_sse = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(|value| value.contains("text/event-stream"))
        .unwrap_or(false);
    let text = response.text().await.map_err(|e| e.to_string())?;
    if is_sse {
        let last = text
            .lines()
            .filter_map(|line| line.strip_prefix("data:"))
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .last()
            .ok_or_else(|| "upstream sent an empty event stream".to_string())?;
        return serde_json::from_str(last)
            .map_err(|e| format!("upstream sent non-JSON event data: {e}"));
    }
    serde_json::from_str(&text).map_err(|e| format!("upstream sent non-JSON body: {e}"))
}

async fn run_engine(
    platform: Platform,
    key: Option<&str>,
    query: &str,
    max_results: usize,
    include_answer: bool,
    topic: Option<&str>,
) -> Result<(Vec<Value>, Option<String>), String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| e.to_string())?;
    let news = topic == Some("news");

    match platform {
        Platform::Tavily => {
            let response = client
                .post("https://api.tavily.com/search")
                .json(&json!({
                    "api_key": key,
                    "query": query,
                    "max_results": max_results,
                    "include_answer": include_answer,
                }))
                .send()
                .await
                .map_err(|e| e.to_string())?;
            let status = response.status();
            let body: Value = response.json().await.map_err(|e| e.to_string())?;
            if !status.is_success() {
                return Err(format!("tavily {} {}", status, body));
            }
            let results = body
                .get("results")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .map(|item| {
                            hit(
                                item.get("title").and_then(Value::as_str).unwrap_or(""),
                                item.get("url").and_then(Value::as_str).unwrap_or(""),
                                item.get("content").and_then(Value::as_str).unwrap_or(""),
                                item.get("score").and_then(Value::as_f64).unwrap_or(0.0),
                            )
                        })
                        .collect()
                })
                .unwrap_or_default();
            let answer = body
                .get("answer")
                .and_then(Value::as_str)
                .map(str::to_string);
            Ok((results, answer))
        }
        Platform::Exa => {
            let mut request_body = json!({
                "query": query,
                "numResults": max_results,
                "type": "auto",
                "contents": { "text": { "maxCharacters": 1500 } },
            });
            if news {
                request_body["category"] = json!("news");
            }
            let response = client
                .post("https://api.exa.ai/search")
                .header("x-api-key", key.unwrap_or_default())
                .json(&request_body)
                .send()
                .await
                .map_err(|e| e.to_string())?;
            let status = response.status();
            let body: Value = response.json().await.map_err(|e| e.to_string())?;
            if !status.is_success() {
                return Err(format!("exa {} {}", status, body));
            }
            let rows: Vec<Value> = body
                .get("results")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .map(|item| {
                            let content = item
                                .get("text")
                                .and_then(Value::as_str)
                                .filter(|value| !value.is_empty())
                                .or_else(|| item.get("summary").and_then(Value::as_str))
                                .map(str::to_string)
                                .or_else(|| {
                                    item.get("highlights").and_then(Value::as_array).map(
                                        |highlights| {
                                            highlights
                                                .iter()
                                                .filter_map(Value::as_str)
                                                .collect::<Vec<_>>()
                                                .join(" … ")
                                        },
                                    )
                                })
                                .unwrap_or_default();
                            json!({
                                "title": item.get("title").and_then(Value::as_str).unwrap_or(""),
                                "url": item.get("url").and_then(Value::as_str).unwrap_or(""),
                                "content": content,
                                "score": item.get("score").cloned().unwrap_or(Value::Null),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            Ok((
                collect_hits(&rows, max_results, &["title"], "url", &["content"]),
                None,
            ))
        }
        Platform::Firecrawl => {
            let source = if news { "news" } else { "web" };
            let response = client
                .post("https://api.firecrawl.dev/v2/search")
                .bearer_auth(key.unwrap_or_default())
                .json(&json!({ "query": query, "limit": max_results, "sources": [source] }))
                .send()
                .await
                .map_err(|e| e.to_string())?;
            let status = response.status();
            let body: Value = response.json().await.map_err(|e| e.to_string())?;
            if !status.is_success() {
                return Err(format!("firecrawl {} {}", status, body));
            }
            let rows: Vec<Value> = match body.get("data") {
                Some(Value::Array(items)) => items.clone(),
                Some(data) => data
                    .get(source)
                    .or_else(|| data.get("web"))
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default(),
                None => Vec::new(),
            };
            Ok((
                collect_hits(
                    &rows,
                    max_results,
                    &["title"],
                    "url",
                    &["description", "snippet", "markdown"],
                ),
                None,
            ))
        }
        Platform::Brave => {
            let vertical = if news { "news" } else { "web" };
            let response = client
                .get(format!(
                    "https://api.search.brave.com/res/v1/{vertical}/search"
                ))
                .header("x-subscription-token", key.unwrap_or_default())
                .query(&[
                    ("q", query),
                    ("count", &max_results.to_string()),
                    ("text_decorations", "false"),
                ])
                .send()
                .await
                .map_err(|e| e.to_string())?;
            let status = response.status();
            let body: Value = response.json().await.map_err(|e| e.to_string())?;
            if !status.is_success() {
                return Err(format!("brave {} {}", status, body));
            }
            let rows: Vec<Value> = if news {
                body.get("results")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default()
            } else {
                body.get("web")
                    .and_then(|w| w.get("results"))
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default()
            };
            Ok((
                collect_hits(&rows, max_results, &["title"], "url", &["description"]),
                None,
            ))
        }
        Platform::Linkup => {
            let response = client
                .post("https://api.linkup.so/v1/search")
                .bearer_auth(key.unwrap_or_default())
                .json(&json!({
                    "q": query,
                    "depth": "standard",
                    "outputType": if include_answer { "sourcedAnswer" } else { "searchResults" },
                    "maxResults": max_results,
                }))
                .send()
                .await
                .map_err(|e| e.to_string())?;
            let status = response.status();
            let body: Value = response.json().await.map_err(|e| e.to_string())?;
            if !status.is_success() {
                return Err(format!("linkup {} {}", status, body));
            }
            if include_answer {
                let rows: Vec<Value> = body
                    .get("sources")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let answer = body
                    .get("answer")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                return Ok((
                    collect_hits(&rows, max_results, &["name"], "url", &["snippet"]),
                    answer,
                ));
            }
            let rows: Vec<Value> = body
                .get("results")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter(|item| {
                            item.get("type")
                                .and_then(Value::as_str)
                                .map(|kind| kind == "text")
                                .unwrap_or(true)
                        })
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
            Ok((
                collect_hits(&rows, max_results, &["name"], "url", &["content"]),
                None,
            ))
        }
        Platform::Serpsearch => {
            let path = if news { "news" } else { "search" };
            let response = client
                .get(format!("https://api.serpsearch.com/api/v1/{path}"))
                .bearer_auth(key.unwrap_or_default())
                .query(&[("query", query)])
                .send()
                .await
                .map_err(|e| e.to_string())?;
            let status = response.status();
            let body = read_search_body(response).await?;
            if !status.is_success() {
                return Err(format!("serpsearch {} {}", status, body));
            }
            let rows: Vec<Value> = if news {
                body.as_array()
                    .map(|groups| {
                        groups
                            .iter()
                            .filter_map(|group| group.get("articles").and_then(Value::as_array))
                            .flatten()
                            .cloned()
                            .collect()
                    })
                    .unwrap_or_default()
            } else {
                body.get("organic_results")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default()
            };
            Ok((
                collect_hits(&rows, max_results, &["title"], "url", &["description"]),
                None,
            ))
        }
        Platform::Parallel => {
            let anonymous = key.is_none() || key == Some("no-key");
            let parsed = if anonymous {
                let response = client
                    .post("https://search.parallel.ai/mcp")
                    .header("Accept", "application/json, text/event-stream")
                    .json(&json!({
                        "jsonrpc": "2.0",
                        "id": 1,
                        "method": "tools/call",
                        "params": {
                            "name": "web_search",
                            "arguments": {
                                "objective": query,
                                "search_queries": [query],
                                "session_id": "freellmapi-rust-search",
                            }
                        }
                    }))
                    .send()
                    .await
                    .map_err(|e| e.to_string())?;
                let status = response.status();
                let rpc = read_search_body(response).await?;
                if !status.is_success() {
                    return Err(format!("parallel MCP {} {}", status, rpc));
                }
                let text = rpc
                    .pointer("/result/content")
                    .and_then(Value::as_array)
                    .and_then(|items| {
                        items
                            .iter()
                            .find(|item| item.get("type").and_then(Value::as_str) == Some("text"))
                    })
                    .and_then(|item| item.get("text"))
                    .and_then(Value::as_str)
                    .ok_or_else(|| "parallel MCP returned no text content".to_string())?;
                serde_json::from_str::<Value>(text)
                    .map_err(|_| "parallel MCP returned non-JSON content".to_string())?
            } else {
                let response = client
                    .post("https://api.parallel.ai/v1/search")
                    .header("x-api-key", key.unwrap_or_default().trim())
                    .json(&json!({
                        "objective": query,
                        "search_queries": [query],
                        "mode": "fast",
                        "advanced_settings": { "max_results": max_results },
                    }))
                    .send()
                    .await
                    .map_err(|e| e.to_string())?;
                let status = response.status();
                let body = read_search_body(response).await?;
                if !status.is_success() {
                    return Err(format!("parallel {} {}", status, body));
                }
                body
            };
            let rows: Vec<Value> = parsed
                .get("results")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .take(max_results)
                        .map(|item| {
                            let title = item
                                .get("title")
                                .and_then(Value::as_str)
                                .filter(|value| !value.is_empty())
                                .or_else(|| item.get("url").and_then(Value::as_str))
                                .unwrap_or("")
                                .to_string();
                            let content = item
                                .get("excerpts")
                                .and_then(Value::as_array)
                                .map(|excerpts| {
                                    excerpts
                                        .iter()
                                        .filter_map(Value::as_str)
                                        .collect::<Vec<_>>()
                                        .join(" … ")
                                })
                                .unwrap_or_default();
                            json!({
                                "title": title,
                                "url": item.get("url").and_then(Value::as_str).unwrap_or(""),
                                "content": content,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            Ok((
                collect_hits(&rows, max_results, &["title"], "url", &["content"]),
                None,
            ))
        }
        Platform::Keenable => {
            let anonymous = key.is_none() || key == Some("no-key");
            let path = if anonymous {
                "/search/public"
            } else {
                "/search"
            };
            let mut request = client
                .post(format!("https://api.keenable.ai/v1{path}"))
                .header("X-Keenable-Title", "freellmapi")
                .json(&json!({ "query": query, "max_results": max_results }));
            if !anonymous {
                request = request.header("X-API-Key", key.unwrap_or_default().trim());
            }
            let response = request.send().await.map_err(|e| e.to_string())?;
            let status = response.status();
            let body = read_search_body(response).await?;
            if !status.is_success() {
                return Err(format!("keenable {} {}", status, body));
            }
            let rows: Vec<Value> = body
                .get("results")
                .and_then(Value::as_array)
                .map(|items| items.iter().take(max_results).cloned().collect())
                .unwrap_or_default();
            Ok((
                collect_hits(
                    &rows,
                    max_results,
                    &["title"],
                    "url",
                    &["snippet", "description"],
                ),
                None,
            ))
        }
        Platform::Outcrawl => {
            let response = client
                .post("https://api.outcrawl.ai/v1/search")
                .bearer_auth(key.unwrap_or_default())
                .json(&json!({ "query": query, "limit": max_results }))
                .send()
                .await
                .map_err(|e| e.to_string())?;
            let status = response.status();
            let body = read_search_body(response).await?;
            if !status.is_success() {
                return Err(format!("outcrawl {} {}", status, body));
            }
            let rows: Vec<Value> = body
                .get("hits")
                .and_then(Value::as_array)
                .map(|items| items.iter().take(max_results).cloned().collect())
                .unwrap_or_default();
            Ok((
                collect_hits(&rows, max_results, &["title"], "url", &["snippet"]),
                None,
            ))
        }
        Platform::Tinyfish => {
            let domain = if news { "news" } else { "web" };
            let response = client
                .get("https://api.search.tinyfish.ai/")
                .header("X-API-Key", key.unwrap_or_default().trim())
                .header("Accept", "application/json")
                .query(&[("query", query), ("domain_type", domain)])
                .send()
                .await
                .map_err(|e| e.to_string())?;
            let status = response.status();
            let body = read_search_body(response).await?;
            if !status.is_success() {
                return Err(format!("tinyfish {} {}", status, body));
            }
            let rows: Vec<Value> = body
                .get("results")
                .and_then(Value::as_array)
                .map(|items| items.iter().take(max_results).cloned().collect())
                .unwrap_or_default();
            Ok((
                collect_hits(&rows, max_results, &["title"], "url", &["snippet"]),
                None,
            ))
        }
        other => Err(format!("search engine {} has no adapter", other.as_str())),
    }
}

/// Map provider rows to the shared hit shape. Rows without a URL are dropped;
/// a numeric `score` is kept, otherwise hits are scored by rank position.
fn collect_hits(
    rows: &[Value],
    max_results: usize,
    title_keys: &[&str],
    url_key: &str,
    content_keys: &[&str],
) -> Vec<Value> {
    let valid: Vec<&Value> = rows
        .iter()
        .filter(|row| {
            row.get(url_key)
                .and_then(Value::as_str)
                .map(|url| !url.is_empty())
                .unwrap_or(false)
        })
        .collect();
    let total = valid.len();
    valid
        .iter()
        .take(max_results)
        .enumerate()
        .map(|(index, row)| {
            let url = row.get(url_key).and_then(Value::as_str).unwrap_or("");
            let title = title_keys
                .iter()
                .find_map(|key| {
                    row.get(*key)
                        .and_then(Value::as_str)
                        .filter(|value| !value.is_empty())
                })
                .unwrap_or(url);
            let content = content_keys
                .iter()
                .find_map(|key| row.get(*key).and_then(Value::as_str))
                .unwrap_or("");
            let score = row
                .get("score")
                .and_then(Value::as_f64)
                .unwrap_or_else(|| rank_score(index, total));
            hit(title, url, content, score)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collect_hits_drops_url_less_rows_and_ranks_unscored() {
        let rows = vec![
            json!({ "title": "A", "url": "https://a", "snippet": "alpha" }),
            json!({ "title": "No url", "snippet": "dropped" }),
            json!({ "title": "B", "url": "https://b", "score": 0.25 }),
        ];
        let hits = collect_hits(&rows, 5, &["title"], "url", &["snippet"]);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0]["url"], "https://a");
        assert_eq!(hits[0]["content"], "alpha");
        assert!(hits[0]["score"].as_f64().unwrap() >= hits[1]["score"].as_f64().unwrap());
        assert_eq!(hits[1]["score"], 0.25);
    }

    #[test]
    fn collect_hits_falls_back_to_url_for_title_and_caps_results() {
        let rows = vec![
            json!({ "url": "https://a" }),
            json!({ "url": "https://b" }),
            json!({ "url": "https://c" }),
        ];
        let hits = collect_hits(&rows, 2, &["title"], "url", &["snippet"]);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0]["title"], "https://a");
    }
}
