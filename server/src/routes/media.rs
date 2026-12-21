//! Media, rerank, decisions and legacy completions surfaces, mirroring the
//! original `proxy.ts` + `routes/{media,embeddings,decisions}.ts` modules.

use crate::state::AppState;
use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Multipart, Path, Query, State},
    http::{StatusCode, header, header::CONTENT_TYPE},
    response::{IntoResponse, Response},
    routing::{delete, get, patch, post, put},
};
use base64::Engine as _;
use exollmapi_core::platform::Platform;
use exollmapi_core::wire::{ChatCompletionRequest, KeyStatus};
use exollmapi_db::repository::{self, NewRequest};
use exollmapi_db::schema::{EmbeddingModelRow, MediaModelRow};
use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::time::Instant;
use tokio_tungstenite::{
    connect_async,
    tungstenite::{
        Message,
        client::IntoClientRequest,
        http::{HeaderValue, header::AUTHORIZATION},
    },
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/v1/rerank", post(rerank))
        .route("/v1/images/generations", post(images))
        .route("/v1/videos/generations", post(videos))
        .route("/v1/audio/speech", post(speech))
        .route(
            "/v1/audio/transcriptions",
            post(transcriptions).layer(DefaultBodyLimit::max(25 * 1024 * 1024)),
        )
        .route("/v1/completions", post(completions))
        .route("/v1/decisions", post(decisions))
        .route("/v1/systemone", post(decisions))
        .route("/v1/decisions/models", get(v1_decision_models))
        .route("/api/media", get(list_media))
        .route("/api/media/usage", get(media_usage))
        .route("/api/media/custom", post(add_custom_media))
        .route("/api/media/custom/:id", delete(delete_custom_media))
        .route("/api/media/:id", put(update_media))
        .route(
            "/api/embeddings",
            get(list_embeddings).put(update_embeddings),
        )
        .route("/api/embeddings/usage", get(embedding_usage))
        .route("/api/embeddings/custom", post(add_custom_embedding))
        .route(
            "/api/embeddings/custom/:id",
            delete(delete_custom_embedding),
        )
        .route("/api/decisions/models", get(list_decision_models))
        .route("/api/decisions/models/:id", patch(patch_decision_model))
        .route("/api/decisions/models/:id/test", post(test_decision_model))
        .route("/api/decisions/try", post(try_decision))
}

// ── shared helpers ──────────────────────────────────────────────────────────

fn err_type(status: StatusCode) -> &'static str {
    match status.as_u16() {
        400 | 413 | 422 => "invalid_request_error",
        401 => "authentication_error",
        429 => "rate_limit_error",
        503 => "service_unavailable",
        _ => "server_error",
    }
}

fn media_error(
    kind: &str,
    status: StatusCode,
    message: impl Into<String>,
    code: Option<&str>,
) -> Response {
    let mut error = json!({
        "message": format!("{} error: {}", kind, message.into()),
        "type": err_type(status),
    });
    if let Some(code) = code {
        error["code"] = json!(code);
    }
    (status, Json(json!({ "error": error }))).into_response()
}

async fn bounded_response_bytes(
    mut response: reqwest::Response,
    maximum: usize,
    provider: &str,
) -> Result<Bytes, String> {
    if response
        .content_length()
        .is_some_and(|length| length > maximum as u64)
    {
        return Err(format!("{provider} response exceeds the size limit"));
    }
    let mut collected = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
        if collected.len().saturating_add(chunk.len()) > maximum {
            return Err(format!("{provider} response exceeds the size limit"));
        }
        collected.extend_from_slice(&chunk);
    }
    Ok(Bytes::from(collected))
}

fn media_client() -> reqwest::Client {
    reqwest::Client::builder()
        // Provider redirects are not followed: signed URLs and API keys must
        // stay on the explicitly configured provider origin.
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("failed to build media HTTP client")
}

fn rime_pcm(file: &[u8]) -> Result<Vec<u8>, String> {
    if file.len() < 44 || &file[0..4] != b"RIFF" || &file[8..12] != b"WAVE" {
        return Err("transcription requires a PCM16 WAV file (mono/stereo, 8-48 kHz)".to_string());
    }
    let mut fmt = None;
    let mut data = None;
    let mut offset = 12;
    while offset + 8 <= file.len() {
        let id = &file[offset..offset + 4];
        let size = u32::from_le_bytes(file[offset + 4..offset + 8].try_into().unwrap()) as usize;
        let end = offset + 8 + size;
        if id == b"fmt " {
            if end > file.len() || size < 16 {
                return Err(
                    "transcription requires a PCM16 WAV file (mono/stereo, 8-48 kHz)".to_string(),
                );
            }
            fmt = Some(&file[offset + 8..end]);
        } else if id == b"data" {
            if end > file.len() {
                return Err(
                    "transcription requires a PCM16 WAV file (mono/stereo, 8-48 kHz)".to_string(),
                );
            }
            data = Some(&file[offset + 8..end]);
        }
        offset = end + (size % 2);
    }
    let fmt = fmt.ok_or_else(|| {
        "transcription requires a PCM16 WAV file (mono/stereo, 8-48 kHz)".to_string()
    })?;
    let data = data.ok_or_else(|| {
        "transcription requires a PCM16 WAV file (mono/stereo, 8-48 kHz)".to_string()
    })?;
    let audio_format = u16::from_le_bytes(fmt[0..2].try_into().unwrap());
    let channels = u16::from_le_bytes(fmt[2..4].try_into().unwrap());
    let sample_rate = u32::from_le_bytes(fmt[4..8].try_into().unwrap());
    let block_align = u16::from_le_bytes(fmt[12..14].try_into().unwrap());
    let bits = u16::from_le_bytes(fmt[14..16].try_into().unwrap());
    if audio_format != 1
        || !matches!(channels, 1 | 2)
        || !(8_000..=48_000).contains(&sample_rate)
        || block_align != channels * 2
        || bits != 16
        || data.len() % block_align as usize != 0
    {
        return Err("transcription requires a PCM16 WAV file (mono/stereo, 8-48 kHz)".to_string());
    }
    let frames = data.len() / block_align as usize;
    let output_frames = frames * 16_000 / sample_rate as usize;
    if output_frames == 0 || output_frames * 2 > 16 * 1024 * 1024 {
        return Err("transcription exceeds the 16 MiB decoded-audio limit".to_string());
    }
    let mut output = Vec::with_capacity(output_frames * 2);
    for i in 0..output_frames {
        let position = i as f64 * sample_rate as f64 / 16_000.0;
        let left = position.floor() as usize;
        let fraction = position - left as f64;
        let sample = |frame: usize| -> f64 {
            let frame = frame.min(frames.saturating_sub(1));
            let start = frame * block_align as usize;
            let first = i16::from_le_bytes(data[start..start + 2].try_into().unwrap()) as f64;
            if channels == 1 {
                first
            } else {
                let second =
                    i16::from_le_bytes(data[start + 2..start + 4].try_into().unwrap()) as f64;
                (first + second) / 2.0
            }
        };
        let right = left.saturating_add(1).min(frames.saturating_sub(1));
        let interpolated = sample(left) * (1.0 - fraction) + sample(right) * fraction;
        let interpolated = interpolated.round().clamp(-32_768.0, 32_767.0) as i16;
        output.extend_from_slice(&interpolated.to_le_bytes());
    }
    Ok(output)
}

fn normalize_image_png(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| "image format could not be identified".to_string())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let decoded = reader
        .decode()
        .map_err(|_| "image is invalid or exceeds the decode limit".to_string())?;
    let (width, height) = (decoded.width(), decoded.height());
    if u64::from(width) * u64::from(height) > 16 * 1024 * 1024 {
        return Err("image exceeds the pixel limit".into());
    }
    let mut normalized = std::io::Cursor::new(Vec::new());
    decoded
        .write_to(&mut normalized, image::ImageFormat::Png)
        .map_err(|_| "image could not be normalized".to_string())?;
    let normalized = normalized.into_inner();
    if normalized.len() > 16 * 1024 * 1024 {
        return Err("normalized image exceeds the size limit".into());
    }
    Ok(normalized)
}

fn estimate_tokens(text: &str) -> i64 {
    (text.chars().count() as i64 / 4).max(1)
}

async fn log_media(
    state: &AppState,
    row: &MediaModelRow,
    key_id: Option<i64>,
    status: &str,
    latency_ms: i64,
    error: Option<&str>,
    request_type: &str,
) {
    let _ = repository::log_request(
        state.db.pool(),
        &NewRequest {
            platform: &row.platform,
            model_id: &row.model_id,
            key_id,
            status,
            input_tokens: 0,
            output_tokens: 0,
            latency_ms,
            error,
            requested_model: Some(&row.model_id),
            ttfb_ms: None,
            served_model: None,
            model_db_id: None,
            caller: Some("api"),
            request_type,
            media_model_db_id: Some(row.id),
            client_ip: None,
            client_user_agent: None,
            failure_attribution: None,
        },
    )
    .await;
}

async fn media_chain(
    state: &AppState,
    modality: &str,
    model: Option<&str>,
) -> Result<Vec<MediaModelRow>, Response> {
    let rows: Vec<MediaModelRow> = state
        .db
        .list_media_models()
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|row| row.modality == modality && row.enabled != 0)
        .collect();

    let Some(model) = model else {
        return if rows.is_empty() {
            Err(media_error(
                modality,
                StatusCode::SERVICE_UNAVAILABLE,
                format!("No enabled {} providers configured.", modality),
                None,
            ))
        } else {
            Ok(rows)
        };
    };

    if model.is_empty() || model == "auto" || model.starts_with("auto:") {
        return if rows.is_empty() {
            Err(media_error(
                modality,
                StatusCode::SERVICE_UNAVAILABLE,
                format!("No enabled {} providers configured.", modality),
                None,
            ))
        } else {
            Ok(rows)
        };
    }

    let filtered: Vec<MediaModelRow> = rows
        .into_iter()
        .filter(|row| row.model_id == model)
        .collect();
    if filtered.is_empty() {
        return Err(media_error(
            modality,
            StatusCode::BAD_REQUEST,
            format!(
                "Unknown {} model '{}'. Use 'auto' or a provider model id.",
                modality, model
            ),
            None,
        ));
    }
    Ok(filtered)
}

async fn key_for_row(
    state: &AppState,
    row: &MediaModelRow,
) -> Result<Option<(i64, String, Option<String>)>, String> {
    if let Some(key_id) = row.key_id {
        let key = repository::get_key_row(&state.db, key_id)
            .await
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("key {} not found", key_id))?;
        let secret = repository::decrypt_key_row(&key, &state.db).map_err(|e| e.to_string())?;
        return Ok(Some((key_id, secret, key.base_url.clone())));
    }
    match state.db.active_key_for_platform(&row.platform).await {
        Ok(Some(key)) => Ok(Some(key)),
        Ok(None) => {
            let keyless = state
                .providers
                .get(&row.platform)
                .map(|d| d.keyless)
                .unwrap_or(false);
            if keyless {
                Ok(None)
            } else {
                Err(format!(
                    "no API key configured for platform: {}",
                    row.platform
                ))
            }
        }
        Err(e) => Err(e.to_string()),
    }
}

fn base_for(
    state: &AppState,
    row: &MediaModelRow,
    key: Option<&(i64, String, Option<String>)>,
) -> Option<String> {
    key.and_then(|(_, _, base)| base.clone()).or_else(|| {
        state
            .providers
            .get(&row.platform)
            .and_then(|d| d.base_url.map(str::to_string))
    })
}

fn bearer(
    client: reqwest::RequestBuilder,
    key: Option<&(i64, String, Option<String>)>,
) -> reqwest::RequestBuilder {
    match key {
        Some((_, secret, _)) if secret != "no-key" => client.bearer_auth(secret),
        _ => client,
    }
}

// ── rerank ──────────────────────────────────────────────────────────────────

async fn rerank(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    let Some(query) = body.get("query").and_then(Value::as_str) else {
        return media_error(
            "rerank",
            StatusCode::BAD_REQUEST,
            "Invalid request: `query` and `documents` are required",
            None,
        );
    };
    let Some(documents) = body.get("documents").and_then(Value::as_array) else {
        return media_error(
            "rerank",
            StatusCode::BAD_REQUEST,
            "Invalid request: `query` and `documents` are required",
            None,
        );
    };
    let model = body.get("model").and_then(Value::as_str);
    let top_n = body.get("top_n").and_then(Value::as_i64);

    let rows = match media_chain(&state, "rerank", model).await {
        Ok(rows) => rows,
        Err(response) => return response,
    };

    let client = media_client();
    let mut last_error = String::from("no rerank provider available");

    for row in rows {
        let key = match key_for_row(&state, &row).await {
            Ok(key) => key,
            Err(e) => {
                last_error = e;
                continue;
            }
        };
        let base = base_for(&state, &row, key.as_ref());
        let started = Instant::now();

        let payload = json!({
            "model": row.model_id,
            "query": query,
            "documents": documents,
            "top_n": top_n,
        });

        let result = match Platform::from_str(&row.platform) {
            Some(Platform::Cohere) => {
                bearer(
                    client
                        .post("https://api.cohere.com/v2/rerank")
                        .json(&payload),
                    key.as_ref(),
                )
                .send()
                .await
            }
            Some(Platform::Custom) => match &base {
                Some(base) => {
                    bearer(
                        client
                            .post(format!("{}/rerank", base.trim_end_matches('/')))
                            .json(&payload),
                        key.as_ref(),
                    )
                    .send()
                    .await
                }
                None => {
                    last_error = "custom rerank provider has no base URL".into();
                    continue;
                }
            },
            _ => {
                last_error = format!("no rerank adapter for platform '{}'", row.platform);
                continue;
            }
        };

        let latency = started.elapsed().as_millis() as i64;
        match result {
            Ok(response) if response.status().is_success() => {
                let upstream: Value = match response.json().await {
                    Ok(value) => value,
                    Err(e) => {
                        last_error = e.to_string();
                        continue;
                    }
                };
                let results: Vec<Value> = upstream
                    .get("results")
                    .and_then(Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .map(|item| {
                                let text = item
                                    .get("document")
                                    .and_then(|d| d.get("text"))
                                    .and_then(Value::as_str)
                                    .or_else(|| item.get("document").and_then(Value::as_str))
                                    .unwrap_or("");
                                json!({
                                    "index": item.get("index").cloned().unwrap_or(json!(0)),
                                    "relevance_score": item.get("relevance_score").cloned().unwrap_or(json!(0.0)),
                                    "document": { "text": text },
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default();

                log_media(
                    &state,
                    &row,
                    key.as_ref().map(|(id, _, _)| *id),
                    "success",
                    latency,
                    None,
                    "rerank",
                )
                .await;
                return Json(json!({
                    "results": results,
                    "model": row.model_id,
                    "provider": row.platform,
                }))
                .into_response();
            }
            Ok(response) => {
                let status = response.status();
                let text = response.text().await.unwrap_or_default();
                last_error = format!("{} {} {}", row.platform, status, text);
            }
            Err(e) => last_error = e.to_string(),
        }
        log_media(
            &state,
            &row,
            key.as_ref().map(|(id, _, _)| *id),
            "error",
            latency,
            Some(&last_error),
            "rerank",
        )
        .await;
    }

    media_error("rerank", StatusCode::BAD_GATEWAY, last_error, None)
}

// ── images ──────────────────────────────────────────────────────────────────

fn parse_size(size: Option<&str>) -> (u32, u32) {
    size.and_then(|s| {
        let (w, h) = s.split_once('x')?;
        Some((w.parse().ok()?, h.parse().ok()?))
    })
    .unwrap_or((1024, 1024))
}

async fn aihorde_image(
    client: &reqwest::Client,
    model: &str,
    prompt: &str,
    n: u64,
    size: Option<&str>,
) -> Result<Vec<Value>, String> {
    let supported = [
        "Flat-2D Animerge",
        "stable_diffusion",
        "Deliberate",
        "Dreamshaper",
        "AbsoluteReality",
    ];
    if !supported.contains(&model) || n != 1 || size.is_some_and(|size| size != "512x512") {
        return Err("aihorde requires one 512x512 image on a supported route".into());
    }
    let base = "https://aihorde.net/api/v2/generate/";
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(120);
    let request = |request: reqwest::RequestBuilder| {
        request
            .header("apikey", "0000000000")
            .header("Client-Agent", "ExoLlmAI:1")
            .header(header::CONTENT_TYPE, "application/json")
    };
    let submission = request(client.post(format!("{base}async")).json(&json!({
        "prompt": prompt,
        "models": [model],
        "params": { "width": 512, "height": 512, "steps": 10, "n": 1 },
        "nsfw": false,
        "censor_nsfw": true,
        "r2": false,
        "shared": false,
    })))
    .timeout(std::time::Duration::from_secs(30))
    .send()
    .await
    .map_err(|e| e.to_string())?;
    if !submission.status().is_success() {
        return Err(format!(
            "aihorde image submission failed ({})",
            submission.status()
        ));
    }
    let bytes = bounded_response_bytes(submission, 256 * 1024, "AI Horde").await?;
    let job: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    let Some(id) = job.get("id").and_then(Value::as_str) else {
        return Err("AI Horde returned no image job id".into());
    };
    if !(4..=120).contains(&id.len())
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    {
        return Err("AI Horde returned an invalid image job id".into());
    }
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err("AI Horde image generation timed out".into());
        }
        tokio::time::sleep(remaining.min(std::time::Duration::from_secs(5))).await;
        let check = request(client.get(format!("{base}check/{id}")))
            .timeout(
                deadline
                    .saturating_duration_since(tokio::time::Instant::now())
                    .min(std::time::Duration::from_secs(15)),
            )
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if !check.status().is_success() {
            return Err(format!("AI Horde image check failed ({})", check.status()));
        }
        let bytes = bounded_response_bytes(check, 256 * 1024, "AI Horde").await?;
        let state: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        if state.get("faulted").and_then(Value::as_bool) == Some(true) {
            return Err("AI Horde image job failed".into());
        }
        if state.get("done").and_then(Value::as_bool) != Some(true) {
            continue;
        }
        let status = request(client.get(format!("{base}status/{id}")))
            .timeout(
                deadline
                    .saturating_duration_since(tokio::time::Instant::now())
                    .min(std::time::Duration::from_secs(15)),
            )
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if !status.status().is_success() {
            return Err(format!(
                "AI Horde image result failed ({})",
                status.status()
            ));
        }
        let bytes = bounded_response_bytes(status, 16 * 1024 * 1024, "AI Horde").await?;
        let result: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        let Some(image) = result
            .get("generations")
            .and_then(Value::as_array)
            .and_then(|images| images.first())
        else {
            return Err("AI Horde returned no image generation".into());
        };
        let Some(encoded) = image.get("img").and_then(Value::as_str) else {
            return Err("AI Horde returned no inline image".into());
        };
        if image.get("censored").and_then(Value::as_bool) == Some(true)
            || image.get("model").and_then(Value::as_str) != Some(model)
        {
            return Err("AI Horde returned a censored or substituted image".into());
        }
        let raw = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .map_err(|_| "AI Horde returned invalid image data".to_string())?;
        if raw.len() > 16 * 1024 * 1024 {
            return Err("AI Horde image output is too large".into());
        }
        let png = raw.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]);
        let jpeg = raw.len() >= 4
            && raw.starts_with(&[0xff, 0xd8, 0xff])
            && raw[raw.len() - 2..] == [0xff, 0xd9];
        let webp = raw.len() > 12 && &raw[0..4] == b"RIFF" && &raw[8..12] == b"WEBP";
        if !png && !jpeg && !webp {
            return Err("AI Horde returned an unrecognized image".into());
        }
        let normalized = normalize_image_png(&raw)?;
        return Ok(vec![json!({
            "b64_json": base64::engine::general_purpose::STANDARD.encode(normalized),
        })]);
    }
}

async fn xkiro_image(
    client: &reqwest::Client,
    key: Option<&str>,
    model: &str,
    prompt: &str,
    n: u64,
    size: Option<&str>,
) -> Result<Vec<Value>, String> {
    if model != "sensenova/sensenova-u1.5-lite"
        || n != 1
        || size.is_some_and(|size| size != "1024x1024")
    {
        return Err("xKiro requires one 1024x1024 image on a supported route".into());
    }
    let Some(key) = key.map(str::trim).filter(|key| !key.is_empty()) else {
        return Err("xKiro key required".into());
    };
    let base = "https://api.xkiro.com/v1/images/generations";
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(120);
    let request = |builder: reqwest::RequestBuilder| {
        builder
            .bearer_auth(key)
            .header(header::CONTENT_TYPE, "application/json")
    };
    let submission = request(client.post(base).json(&json!({
        "prompt": prompt,
        "model": model,
        "n": 1,
        "size": "1024x1024",
    })))
    .timeout(std::time::Duration::from_secs(30))
    .send()
    .await
    .map_err(|e| e.to_string())?;
    if !submission.status().is_success() {
        return Err(format!(
            "xKiro image submission failed ({})",
            submission.status()
        ));
    }
    let bytes = bounded_response_bytes(submission, 256 * 1024, "xKiro").await?;
    let job: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    let Some(id) = job.get("id").and_then(Value::as_str) else {
        return Err("xKiro returned no image job id".into());
    };
    if job.get("model").and_then(Value::as_str) != Some(model)
        || !(4..=120).contains(&id.len())
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    {
        return Err("xKiro returned an invalid image job".into());
    }
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err("xKiro image generation timed out".into());
        }
        tokio::time::sleep(remaining.min(std::time::Duration::from_secs(3))).await;
        let check = request(client.get(format!("{base}/{id}")))
            .timeout(
                deadline
                    .saturating_duration_since(tokio::time::Instant::now())
                    .min(std::time::Duration::from_secs(15)),
            )
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if !check.status().is_success() {
            return Err(format!("xKiro image check failed ({})", check.status()));
        }
        let bytes = bounded_response_bytes(check, 256 * 1024, "xKiro").await?;
        let state: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        if matches!(
            state.get("status").and_then(Value::as_str),
            Some("pending" | "processing" | "queued")
        ) {
            continue;
        }
        if state.get("status").and_then(Value::as_str) != Some("succeeded")
            || state.get("model").and_then(Value::as_str) != Some(model)
        {
            return Err("xKiro image job did not produce the requested model".into());
        }
        let Some(url) = state.pointer("/data/0/url").and_then(Value::as_str) else {
            return Err("xKiro returned no image URL".into());
        };
        let parsed = reqwest::Url::parse(url)
            .map_err(|_| "xKiro returned an invalid image URL".to_string())?;
        if parsed.scheme() != "https"
            || parsed.host_str() != Some("cdn.xkiro.com")
            || !parsed.username().is_empty()
            || parsed.password().is_some()
        {
            return Err("xKiro returned an unsafe image URL".into());
        }
        let download = client
            .get(parsed)
            .timeout(
                deadline
                    .saturating_duration_since(tokio::time::Instant::now())
                    .min(std::time::Duration::from_secs(30)),
            )
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if !download.status().is_success() {
            return Err(format!(
                "xKiro image download failed ({})",
                download.status()
            ));
        }
        let raw = bounded_response_bytes(download, 16 * 1024 * 1024, "xKiro")
            .await?
            .to_vec();
        let png = raw.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]);
        let jpeg = raw.len() >= 4
            && raw.starts_with(&[0xff, 0xd8, 0xff])
            && raw[raw.len() - 2..] == [0xff, 0xd9];
        let webp = raw.len() > 12 && &raw[0..4] == b"RIFF" && &raw[8..12] == b"WEBP";
        if !png && !jpeg && !webp {
            return Err("xKiro returned an unrecognized image".into());
        }
        let normalized = normalize_image_png(&raw)?;
        return Ok(vec![json!({
            "b64_json": base64::engine::general_purpose::STANDARD.encode(normalized),
        })]);
    }
}

fn varosity_output_allowed(url: &reqwest::Url) -> bool {
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.fragment().is_some()
    {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    let path = url.path();
    let storage = host == "nkluppgbrrxbfkaktnks.supabase.co"
        && (path.starts_with("/storage/v1/object/public/varosity-assets/")
            || path.starts_with("/storage/v1/object/public/varosity-audio/"));
    let fal = path.starts_with("/files/")
        && host.strip_suffix(".fal.media").is_some_and(|label| {
            let label = label.strip_prefix('v').unwrap_or(label);
            let (digits, suffix) = label.split_at(
                label
                    .find(|c: char| !c.is_ascii_digit())
                    .unwrap_or(label.len()),
            );
            !digits.is_empty()
                && (suffix.is_empty()
                    || (suffix.len() == 1 && suffix.chars().all(|c| c.is_ascii_alphabetic())))
        });
    storage || fal
}

async fn varosity_image(
    client: &reqwest::Client,
    key: Option<&str>,
    model: &str,
    prompt: &str,
    n: u64,
    size: Option<&str>,
) -> Result<Vec<Value>, String> {
    const IMAGES: [&str; 4] = [
        "flux-3-klein",
        "flux-2-pro",
        "qwen-image-3.0",
        "gpt-image-2.5-flare",
    ];
    if !IMAGES.contains(&model) {
        return Err("Varosity image model is not a tested route".into());
    }
    if n != 1 || size.is_some_and(|size| size != "1024x1024") {
        return Err("Varosity supports one square image per request through this adapter".into());
    }
    let Some(key) = key.map(str::trim).filter(|key| !key.is_empty()) else {
        return Err("Varosity API key required".into());
    };
    let mut body = json!({ "model": model, "prompt": prompt, "aspect_ratio": "1:1" });
    if model == "gpt-image-2.5-flare" {
        body["providerOptions"] = json!({ "quality": "low" });
    }
    let response = client
        .post("https://varosity.ai/api/v1/images")
        .bearer_auth(key)
        .header("Idempotency-Key", uuid::Uuid::new_v4().to_string())
        .json(&body)
        .timeout(std::time::Duration::from_secs(120))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(format!("Varosity returned HTTP {}", response.status()));
    }
    let bytes = bounded_response_bytes(response, 1024 * 1024, "Varosity").await?;
    let parsed: Value =
        serde_json::from_slice(&bytes).map_err(|_| "Varosity returned invalid JSON".to_string())?;
    if parsed.get("code").and_then(Value::as_str) == Some("insufficient_credits") {
        return Err("Varosity credits exhausted; generation is held by the provider".into());
    }
    let served_model = parsed.get("model").and_then(Value::as_str);
    if parsed.get("ok").and_then(Value::as_bool) != Some(true)
        || parsed.get("error").is_some_and(|value| !value.is_null())
        || served_model != Some(model)
        || parsed
            .get("billing_mode")
            .or_else(|| parsed.get("billingMode"))
            .and_then(Value::as_str)
            .is_some_and(|mode| mode != "platform")
    {
        return Err("Varosity returned an unsuccessful or unexpected billing response".into());
    }
    let Some(url) = parsed.get("imageUrl").and_then(Value::as_str) else {
        return Err("Varosity returned no valid output URL".into());
    };
    let parsed_url = reqwest::Url::parse(url)
        .map_err(|_| "Varosity returned no valid output URL".to_string())?;
    if !varosity_output_allowed(&parsed_url) {
        return Err("Varosity returned an unsafe output URL".into());
    }
    let download = client
        .get(parsed_url)
        .timeout(std::time::Duration::from_secs(120))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !download.status().is_success() {
        return Err(format!(
            "Varosity download returned HTTP {}",
            download.status()
        ));
    }
    let raw = bounded_response_bytes(download, 16 * 1024 * 1024, "Varosity")
        .await?
        .to_vec();
    let normalized = normalize_image_png(&raw)
        .map_err(|_| "Varosity returned an invalid or oversized image".to_string())?;
    Ok(vec![json!({
        "b64_json": base64::engine::general_purpose::STANDARD.encode(normalized),
    })])
}

async fn cloudflare_image(
    client: &reqwest::Client,
    row: &MediaModelRow,
    key: Option<&str>,
    prompt: &str,
    width: u32,
    height: u32,
) -> Result<Vec<Value>, String> {
    let Some((account_id, token)) = key.and_then(|key| key.split_once(':')) else {
        return Err("Cloudflare key must use account_id:token format".into());
    };
    if account_id.is_empty() || token.is_empty() {
        return Err("Cloudflare key must use account_id:token format".into());
    }
    let url = format!(
        "https://api.cloudflare.com/client/v4/accounts/{account_id}/ai/run/{}",
        row.model_id
    );
    let mut request = client.post(url).bearer_auth(token);
    let request_style = row
        .meta_json
        .as_deref()
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        .and_then(|meta| {
            meta.get("requestStyle")
                .and_then(Value::as_str)
                .map(str::to_owned)
        });
    if request_style.as_deref() == Some("multipart") {
        let form = reqwest::multipart::Form::new()
            .text("prompt", prompt.to_string())
            .text("width", width.to_string())
            .text("height", height.to_string());
        request = request.multipart(form);
    } else {
        let body = if row.model_id == "@cf/black-forest-labs/flux-1-schnell" {
            json!({ "prompt": prompt })
        } else {
            json!({ "prompt": prompt, "width": width, "height": height })
        };
        request = request.json(&body);
    }
    let response = request.send().await.map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(format!("cloudflare {}", response.status()));
    }
    let is_json = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.contains("application/json"));
    let raw = if is_json {
        let body = bounded_response_bytes(response, 24 * 1024 * 1024, "Cloudflare").await?;
        let body: Value = serde_json::from_slice(&body).map_err(|e| e.to_string())?;
        let Some(encoded) = body.pointer("/result/image").and_then(Value::as_str) else {
            return Err("Cloudflare returned no image".into());
        };
        base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .map_err(|_| "Cloudflare returned invalid image data".to_string())?
    } else {
        bounded_response_bytes(response, 16 * 1024 * 1024, "Cloudflare")
            .await?
            .to_vec()
    };
    let png = raw.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]);
    let jpeg = raw.len() >= 4
        && raw.starts_with(&[0xff, 0xd8, 0xff])
        && raw[raw.len() - 2..] == [0xff, 0xd9];
    let webp = raw.len() > 12 && &raw[0..4] == b"RIFF" && &raw[8..12] == b"WEBP";
    if !png && !jpeg && !webp {
        return Err("Cloudflare returned an unrecognized image".into());
    }
    let normalized = normalize_image_png(&raw)?;
    Ok(vec![json!({
        "b64_json": base64::engine::general_purpose::STANDARD.encode(normalized),
    })])
}

async fn images(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    let Some(prompt) = body.get("prompt").and_then(Value::as_str) else {
        return media_error(
            "image generation",
            StatusCode::BAD_REQUEST,
            "Invalid request: `prompt` is required",
            None,
        );
    };
    let model = body.get("model").and_then(Value::as_str);
    let n = body
        .get("n")
        .and_then(Value::as_u64)
        .unwrap_or(1)
        .clamp(1, 4);
    let size = body.get("size").and_then(Value::as_str);

    let rows = match media_chain(&state, "image", model).await {
        Ok(rows) => rows,
        Err(response) => return response,
    };

    let client = media_client();
    let mut last_error = String::from("no image provider available");

    for row in rows {
        let key = match key_for_row(&state, &row).await {
            Ok(key) => key,
            Err(e) => {
                last_error = e;
                continue;
            }
        };
        let base = base_for(&state, &row, key.as_ref());
        let started = Instant::now();

        let result: Result<Vec<Value>, String> = match Platform::from_str(&row.platform) {
            Some(Platform::Cloudflare) => {
                let (width, height) = parse_size(size);
                cloudflare_image(
                    &client,
                    &row,
                    key.as_ref().map(|(_, secret, _)| secret.as_str()),
                    prompt,
                    width,
                    height,
                )
                .await
            }
            Some(Platform::Aihorde) => aihorde_image(&client, &row.model_id, prompt, n, size).await,
            Some(Platform::Xkiro) => {
                xkiro_image(
                    &client,
                    key.as_ref().map(|(_, secret, _)| secret.as_str()),
                    &row.model_id,
                    prompt,
                    n,
                    size,
                )
                .await
            }
            Some(Platform::Pollinations) => {
                let (width, height) = parse_size(size);
                let encoded: String = urlencoding(&prompt);
                let url = format!(
                    "https://image.pollinations.ai/prompt/{}?width={}&height={}&nologo=true&model={}",
                    encoded, width, height, row.model_id
                );
                match client.get(url).send().await {
                    Ok(response) if response.status().is_success() => {
                        match response.bytes().await {
                            Ok(bytes) => Ok(vec![json!({
                                "b64_json": base64::engine::general_purpose::STANDARD.encode(bytes),
                            })]),
                            Err(e) => Err(e.to_string()),
                        }
                    }
                    Ok(response) => Err(format!("pollinations {}", response.status())),
                    Err(e) => Err(e.to_string()),
                }
            }
            Some(Platform::Custom) => {
                let Some(base) = base else {
                    last_error = "custom image provider has no base URL".into();
                    continue;
                };
                let mut payload = json!({ "model": row.model_id, "prompt": prompt, "n": n });
                if let Some(size) = size {
                    payload["size"] = json!(size);
                }
                match bearer(
                    client
                        .post(format!("{}/images/generations", base.trim_end_matches('/')))
                        .json(&payload),
                    key.as_ref(),
                )
                .send()
                .await
                {
                    Ok(response) if response.status().is_success() => {
                        match response.json::<Value>().await {
                            Ok(upstream) => Ok(upstream
                                .get("data")
                                .and_then(Value::as_array)
                                .cloned()
                                .unwrap_or_default()),
                            Err(e) => Err(e.to_string()),
                        }
                    }
                    Ok(response) => Err(format!("custom {}", response.status())),
                    Err(e) => Err(e.to_string()),
                }
            }
            Some(Platform::Varosity) => {
                varosity_image(
                    &client,
                    key.as_ref().map(|(_, secret, _)| secret.as_str()),
                    &row.model_id,
                    prompt,
                    n,
                    size,
                )
                .await
            }
            Some(Platform::Novai) => {
                let payload = json!({
                    "model": row.model_id,
                    "prompt": prompt,
                    "size": "1024x1024",
                    "n": 1,
                });
                match bearer(
                    client
                        .post("https://aiapi-pro.com/v1/images/generations")
                        .json(&payload),
                    key.as_ref(),
                )
                .send()
                .await
                {
                    Ok(response) if response.status().is_success() => {
                        match response.json::<Value>().await {
                            Ok(upstream) => Ok(upstream
                                .get("data")
                                .and_then(Value::as_array)
                                .cloned()
                                .unwrap_or_default()),
                            Err(e) => Err(e.to_string()),
                        }
                    }
                    Ok(response) => Err(format!("novai {}", response.status())),
                    Err(e) => Err(e.to_string()),
                }
            }
            Some(Platform::Nvidia) => {
                let (width, height) = parse_size(size);
                let payload = json!({
                    "prompt": prompt,
                    "mode": "base",
                    "steps": 4,
                    "width": width,
                    "height": height,
                });
                let url = format!("https://ai.api.nvidia.com/v1/genai/{}", row.model_id);
                match bearer(client.post(url).json(&payload), key.as_ref())
                    .send()
                    .await
                {
                    Ok(response) if response.status().is_success() => match response
                        .json::<Value>()
                        .await
                    {
                        Ok(upstream) => Ok(upstream
                            .get("artifacts")
                            .and_then(Value::as_array)
                            .map(|items| {
                                items
                                    .iter()
                                    .filter_map(|item| item.get("base64").and_then(Value::as_str))
                                    .map(|b64| json!({ "b64_json": b64 }))
                                    .collect()
                            })
                            .unwrap_or_default()),
                        Err(e) => Err(e.to_string()),
                    },
                    Ok(response) => Err(format!("nvidia {}", response.status())),
                    Err(e) => Err(e.to_string()),
                }
            }
            Some(Platform::Siliconflow) => {
                let payload = json!({
                    "model": row.model_id,
                    "prompt": prompt,
                    "image_size": size.unwrap_or("1024x1024"),
                });
                match bearer(
                    client
                        .post("https://api.siliconflow.com/v1/images/generations")
                        .json(&payload),
                    key.as_ref(),
                )
                .send()
                .await
                {
                    Ok(response) if response.status().is_success() => {
                        match response.json::<Value>().await {
                            Ok(upstream) => Ok(upstream
                                .get("images")
                                .or_else(|| upstream.get("data"))
                                .and_then(Value::as_array)
                                .cloned()
                                .unwrap_or_default()),
                            Err(e) => Err(e.to_string()),
                        }
                    }
                    Ok(response) => Err(format!("siliconflow {}", response.status())),
                    Err(e) => Err(e.to_string()),
                }
            }
            Some(
                platform @ (Platform::Electronhub
                | Platform::Blaze
                | Platform::Plugsky
                | Platform::Kenari),
            ) => {
                let supported = match platform {
                    Platform::Blaze => [
                        "free/gpt-image-2",
                        "free/nano-banana",
                        "free/nano-banana-2",
                        "free/nano-banana-2-lite",
                        "free/nano-banana-2.1",
                        "free/nano-banana-pro",
                    ]
                    .contains(&row.model_id.as_str()),
                    Platform::Electronhub => [
                        "qwen-image-2512",
                        "flux-2-flex",
                        "realvisxl-5.0",
                        "flux-2-klein-base-4b",
                    ]
                    .contains(&row.model_id.as_str()),
                    Platform::Plugsky => {
                        matches!(row.model_id.as_str(), "plugsky-flux" | "dall-e-3")
                    }
                    Platform::Kenari => row.model_id.ends_with(":free"),
                    _ => false,
                };
                if !supported {
                    last_error = format!(
                        "{} has no supported image route for this model",
                        row.platform
                    );
                    continue;
                }
                if platform == Platform::Blaze && n != 1 {
                    last_error = "BlazeAPI supports one image per request".into();
                    continue;
                }
                let Some(base) = base else {
                    last_error = format!("{} has no base URL", row.platform);
                    continue;
                };
                let payload = json!({
                    "model": row.model_id,
                    "prompt": prompt,
                    "n": n,
                    "size": size.unwrap_or("1024x1024"),
                    "response_format": "b64_json",
                });
                let _ = platform;
                match bearer(
                    client
                        .post(format!("{}/images/generations", base.trim_end_matches('/')))
                        .json(&payload),
                    key.as_ref(),
                )
                .send()
                .await
                {
                    Ok(response) if response.status().is_success() => {
                        match response.json::<Value>().await {
                            Ok(upstream) => Ok(upstream
                                .get("data")
                                .and_then(Value::as_array)
                                .cloned()
                                .unwrap_or_default()),
                            Err(e) => Err(e.to_string()),
                        }
                    }
                    Ok(response) => Err(format!("{} {}", row.platform, response.status())),
                    Err(e) => Err(e.to_string()),
                }
            }
            _ => {
                last_error = format!("no image adapter for platform '{}'", row.platform);
                continue;
            }
        };

        let latency = started.elapsed().as_millis() as i64;
        match result {
            Ok(data) => {
                log_media(
                    &state,
                    &row,
                    key.as_ref().map(|(id, _, _)| *id),
                    "success",
                    latency,
                    None,
                    "image",
                )
                .await;
                return Json(json!({
                    "created": chrono::Utc::now().timestamp(),
                    "data": data,
                    "model": row.model_id,
                    "provider": row.platform,
                }))
                .into_response();
            }
            Err(e) => {
                log_media(
                    &state,
                    &row,
                    key.as_ref().map(|(id, _, _)| *id),
                    "error",
                    latency,
                    Some(&e),
                    "image",
                )
                .await;
                last_error = e;
            }
        }
    }

    media_error(
        "image generation",
        StatusCode::BAD_GATEWAY,
        last_error,
        None,
    )
}

fn urlencoding(input: &str) -> String {
    let mut out = String::new();
    for byte in input.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{:02X}", byte)),
        }
    }
    out
}

/// SpeechFlow is a create/poll transcription API, not an OpenAI-compatible
/// `/audio/transcriptions` endpoint. Keep its credentials in headers and its
/// long-running job state local to this request, matching the TypeScript
/// `speechFlowTranscription` service.
async fn speechflow_transcription(
    key: Option<&str>,
    model: &str,
    filename: &str,
    audio: &Bytes,
    language: Option<&str>,
    prompt: Option<&str>,
    temperature: Option<f64>,
    response_format: &str,
) -> Result<Value, String> {
    let Some(key) = key else {
        return Err("SpeechFlow requires keyId:keySecret".into());
    };
    let Some((key_id, key_secret)) = key.split_once(':') else {
        return Err("SpeechFlow requires keyId:keySecret".into());
    };
    let valid_part = |part: &str| {
        !part.is_empty()
            && part.len() <= 256
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.~-".contains(&b))
    };
    if !valid_part(key_id) || !valid_part(key_secret) || key.matches(':').count() != 1 {
        return Err("SpeechFlow requires keyId:keySecret".into());
    }
    if model != "speechflow-asr"
        || !matches!(response_format, "text" | "json" | "verbose_json")
        || prompt.is_some()
        || temperature.unwrap_or(0.0) != 0.0
    {
        return Err("Unsupported SpeechFlow model or transcription options".into());
    }
    let language = language.unwrap_or("en").to_ascii_lowercase();
    if language.len() != 2 || !language.bytes().all(|b| b.is_ascii_lowercase()) {
        return Err("SpeechFlow requires a two-letter language code".into());
    }

    let safe_filename = filename
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        .collect::<String>();
    let safe_filename = if safe_filename.len() > 128 {
        safe_filename[safe_filename.len() - 128..].to_string()
    } else if safe_filename.is_empty() {
        "audio.wav".to_string()
    } else {
        safe_filename
    };
    let form = reqwest::multipart::Form::new().part(
        "file",
        reqwest::multipart::Part::bytes(audio.to_vec()).file_name(safe_filename),
    );
    let job_client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(120);
    let base = "https://api.speechflow.io/asr/file/v1/";
    let headers = |request: reqwest::RequestBuilder| {
        request
            .header("keyId", key_id)
            .header("keySecret", key_secret)
    };
    let request_timeout = deadline
        .saturating_duration_since(tokio::time::Instant::now())
        .min(std::time::Duration::from_secs(30));
    let job = headers(
        job_client
            .post(format!("{base}create?lang={language}"))
            .multipart(form)
            .timeout(request_timeout),
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    if !job.status().is_success() {
        return Err(format!(
            "SpeechFlow did not accept the transcription job ({})",
            job.status()
        ));
    }
    let job_bytes = bounded_response_bytes(job, 4 * 1024 * 1024, "SpeechFlow").await?;
    let job: Value = serde_json::from_slice(&job_bytes).map_err(|e| e.to_string())?;
    if job.get("code").and_then(Value::as_i64) != Some(10000) {
        return Err("SpeechFlow did not accept the transcription job".into());
    }
    let Some(task_id) = job.get("taskId").and_then(Value::as_str) else {
        return Err("SpeechFlow returned an invalid task id".into());
    };
    if task_id.is_empty()
        || task_id.len() > 160
        || !task_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
    {
        return Err("SpeechFlow returned an invalid task id".into());
    }

    loop {
        if tokio::time::Instant::now() >= deadline {
            return Err("SpeechFlow transcription timed out".into());
        }
        let request_timeout = deadline
            .saturating_duration_since(tokio::time::Instant::now())
            .min(std::time::Duration::from_secs(30));
        let query = headers(
            job_client
                .get(format!("{base}query?taskId={task_id}&resultType=4"))
                .timeout(request_timeout),
        )
        .send()
        .await
        .map_err(|e| e.to_string())?;
        if !query.status().is_success() {
            return Err(format!(
                "SpeechFlow transcription query failed ({})",
                query.status()
            ));
        }
        let bytes = bounded_response_bytes(query, 4 * 1024 * 1024, "SpeechFlow").await?;
        let state: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        match state.get("code").and_then(Value::as_i64) {
            Some(11000) => {
                let Some(text) = state.get("result").and_then(Value::as_str) else {
                    return Err("SpeechFlow returned an invalid transcription".into());
                };
                return Ok(json!({ "text": text, "language": language }));
            }
            Some(11001) => {
                tokio::time::sleep(std::time::Duration::from_secs(3)).await;
            }
            _ => return Err("SpeechFlow returned an unsuccessful transcription".into()),
        }
    }
}

async fn cloudflare_transcription(
    client: &reqwest::Client,
    row: &MediaModelRow,
    key: Option<&str>,
    audio: &Bytes,
    language: Option<&str>,
    prompt: Option<&str>,
    response_format: &str,
) -> Result<Value, String> {
    let Some((account_id, token)) = key.and_then(|key| key.split_once(':')) else {
        return Err("Cloudflare key must use account_id:token format".into());
    };
    if account_id.is_empty() || token.is_empty() {
        return Err("Cloudflare key must use account_id:token format".into());
    }
    let request_style = row
        .meta_json
        .as_deref()
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        .and_then(|meta| {
            meta.get("requestStyle")
                .and_then(Value::as_str)
                .map(str::to_owned)
        });
    let url = format!(
        "https://api.cloudflare.com/client/v4/accounts/{account_id}/ai/run/{}",
        row.model_id
    );
    let mut request = client.post(url).bearer_auth(token);
    if request_style.as_deref() == Some("json") {
        let mut body = json!({ "audio": base64::engine::general_purpose::STANDARD.encode(audio) });
        if let Some(language) = language {
            body["language"] = json!(language);
        }
        if let Some(prompt) = prompt {
            body["initial_prompt"] = json!(prompt);
        }
        request = request.json(&body);
    } else {
        request = request
            .header(header::CONTENT_TYPE, "application/octet-stream")
            .body(audio.to_vec());
    }
    let response = request.send().await.map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(format!("cloudflare {}", response.status()));
    }
    let bytes = bounded_response_bytes(response, 4 * 1024 * 1024, "Cloudflare").await?;
    let body: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    let result = body
        .get("result")
        .ok_or_else(|| "Cloudflare returned no transcription result".to_string())?;
    let text = result
        .get("text")
        .and_then(Value::as_str)
        .or_else(|| {
            result
                .pointer("/results/channels/0/alternatives/0/transcript")
                .and_then(Value::as_str)
        })
        .ok_or_else(|| "Cloudflare returned no transcription text".to_string())?;
    let info = result.get("transcription_info");
    let mut output = json!({ "text": text });
    if let Some(value) = info.and_then(|v| v.get("language")) {
        output["language"] = value.clone();
    }
    if let Some(value) = info.and_then(|v| v.get("duration")) {
        output["duration"] = value.clone();
    }
    if let Some(value) = result.get("segments") {
        output["segments"] = value.clone();
    }
    if let Some(value) = result.get("vtt").and_then(Value::as_str) {
        output["vtt"] = json!(value);
    }
    if response_format == "vtt" && output.get("vtt").and_then(Value::as_str).is_none() {
        return Err("Cloudflare returned no VTT transcription".into());
    }
    Ok(output)
}

async fn google_transcription(
    client: &reqwest::Client,
    key: Option<&str>,
    model: &str,
    audio: &Bytes,
) -> Result<Value, String> {
    if model != "gemini-3.5-transcribe" {
        return Err("Unknown Google transcription model".into());
    }
    let Some(key) = key else {
        return Err("Google API key required".into());
    };
    let response = client
        .post("https://generativelanguage.googleapis.com/v1beta/interactions")
        .header("x-goog-api-key", key)
        .json(&json!({
            "model": model,
            "store": false,
            "input": [{
                "type": "audio",
                "data": base64::engine::general_purpose::STANDARD.encode(audio),
                "mime_type": "audio/wav",
            }],
        }))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(format!(
            "Google transcription failed ({})",
            response.status()
        ));
    }
    let bytes = bounded_response_bytes(response, 4 * 1024 * 1024, "Google").await?;
    let body: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    if body.get("status").and_then(Value::as_str) != Some("completed")
        || body
            .get("model")
            .and_then(Value::as_str)
            .is_some_and(|served_model| served_model != model)
    {
        return Err("Google returned an incomplete or substituted transcription".into());
    }
    let text = body
        .get("steps")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|step| step.get("type").and_then(Value::as_str) == Some("model_output"))
        .flat_map(|step| {
            step.get("content")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
        })
        .filter(|part| part.get("type").and_then(Value::as_str) == Some("text"))
        .filter_map(|part| part.get("text").and_then(Value::as_str))
        .collect::<String>();
    if text.is_empty() {
        return Err("Google returned no transcription text".into());
    }
    Ok(json!({ "text": text }))
}

async fn rime_transcription(
    key: Option<&str>,
    model: &str,
    audio: &Bytes,
    language: Option<&str>,
    prompt: Option<&str>,
    temperature: Option<f64>,
    response_format: &str,
) -> Result<Value, String> {
    let Some(key) = key.map(str::trim).filter(|key| !key.is_empty()) else {
        return Err("Rime API key required".into());
    };
    if model != "rime-stt" {
        return Err("Unknown Rime transcription model".into());
    }
    let language = language.unwrap_or("en").to_lowercase();
    if !matches!(language.as_str(), "en" | "es") {
        return Err("Rime transcription supports en and es languages".into());
    }
    if prompt.is_some() || temperature.is_some_and(|value| value != 0.0) || response_format == "vtt"
    {
        return Err(
            "Rime transcription does not support prompt, temperature or subtitles through this adapter"
                .into(),
        );
    }
    let pcm = rime_pcm(audio)?;
    let mut request = "wss://stt.api.rime.ai/ws"
        .into_client_request()
        .map_err(|_| "Rime transcription connection failed".to_string())?;
    request.headers_mut().insert(
        AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {key}"))
            .map_err(|_| "Rime API key is invalid".to_string())?,
    );
    let (mut socket, _) = connect_async(request)
        .await
        .map_err(|_| "Rime transcription connection or authentication failed".to_string())?;
    socket
        .send(Message::Text(
            json!({
                "start": {
                    "language": language,
                    "outputContract": "STREAMING_OUTPUT_CONTRACT_APPEND_FRAGMENTS"
                }
            })
            .to_string()
            .into(),
        ))
        .await
        .map_err(|_| "Rime transcription upload failed".to_string())?;
    let mut offset = 0;
    while offset < pcm.len() {
        let end = (offset + 32 * 1024).min(pcm.len());
        let chunk = base64::engine::general_purpose::STANDARD.encode(&pcm[offset..end]);
        socket
            .send(Message::Text(json!({ "audio": chunk }).to_string().into()))
            .await
            .map_err(|_| "Rime transcription upload failed".to_string())?;
        offset = end;
    }
    socket
        .send(Message::Text(json!({ "end": {} }).to_string().into()))
        .await
        .map_err(|_| "Rime transcription upload failed".to_string())?;

    tokio::time::timeout(tokio::time::Duration::from_millis(115_000), async {
        while let Some(frame) = socket.next().await {
            let frame = frame.map_err(|_| {
                "Rime transcription connection or authentication failed".to_string()
            })?;
            let Message::Text(text) = frame else {
                continue;
            };
            if text.len() > 2 * 1024 * 1024 {
                return Err("Rime returned an invalid transcription response".into());
            }
            let message: Value = serde_json::from_str(&text)
                .map_err(|_| "Rime returned an invalid transcription response".to_string())?;
            if let Some(done) = message.get("done") {
                if done.get("text").is_some() && done.get("text").and_then(Value::as_str).is_none()
                {
                    return Err("Rime returned an invalid transcription response".into());
                }
                let text = done.get("text").and_then(Value::as_str).unwrap_or("");
                let done_language = done
                    .pointer("/language/tag")
                    .and_then(Value::as_str)
                    .unwrap_or(&language);
                if done_language != language {
                    return Err("Rime returned an invalid transcription response".into());
                }
                let _ = socket.close(None).await;
                return Ok(json!({
                    "text": text,
                    "language": language,
                    "duration": pcm.len() as f64 / 32000.0,
                }));
            }
            if let Some(error) = message.get("error") {
                let kind = error
                    .get("kind")
                    .and_then(Value::as_str)
                    .unwrap_or("internal");
                if kind == "resource_exhausted" {
                    return Err("Rime transcription failed (resource_exhausted)|429".into());
                }
                return Err(format!("Rime transcription failed ({kind})"));
            }
        }
        Err("Rime closed before a final transcript".into())
    })
    .await
    .map_err(|_| "Rime transcription timed out".to_string())?
}

async fn cartesia_ink2_transcription(
    key: &str,
    audio: &Bytes,
    language: Option<&str>,
) -> Result<Value, String> {
    let language = language.unwrap_or("en").to_lowercase();
    if !matches!(language.as_str(), "en" | "fr" | "hi" | "ja" | "es") {
        return Err("Ink 2 supports en, fr, hi, ja and es".into());
    }
    let pcm = rime_pcm(audio)?;
    let url = format!(
        "wss://api.cartesia.ai/stt/websocket?model=ink-2&encoding=pcm_s16le&sample_rate=16000&cartesia_version=2026-08-14&language={}",
        language
    );
    let mut request = url
        .into_client_request()
        .map_err(|error| format!("Cartesia Ink 2 connection failed: {error}"))?;
    request.headers_mut().insert(
        "X-API-Key",
        HeaderValue::from_str(key).map_err(|_| "Cartesia Ink 2 API key is invalid".to_string())?,
    );
    let (mut socket, _) = connect_async(request)
        .await
        .map_err(|_| "Cartesia Ink 2 connection or authentication failed".to_string())?;
    let mut offset = 0;
    while offset < pcm.len() {
        let end = (offset + 3200).min(pcm.len());
        socket
            .send(Message::Binary(Bytes::from(pcm[offset..end].to_vec())))
            .await
            .map_err(|_| "Cartesia Ink 2 upload failed".to_string())?;
        offset = end;
    }
    socket
        .send(Message::Text("finalize".to_string().into()))
        .await
        .map_err(|_| "Cartesia Ink 2 upload failed".to_string())?;

    let timeout = tokio::time::Duration::from_millis(115_000);
    tokio::time::timeout(timeout, async {
        let mut transcript = Vec::new();
        let mut flushed = false;
        let mut pending_partial = false;
        let mut chars: usize = 0;
        while let Some(frame) = socket.next().await {
            let frame = frame
                .map_err(|_| "Cartesia Ink 2 connection or authentication failed".to_string())?;
            if matches!(frame, Message::Close(_)) {
                return Err("Cartesia Ink 2 closed before completion".into());
            }
            if matches!(frame, Message::Ping(_)) {
                continue;
            }
            if matches!(frame, Message::Binary(_)) {
                return Err("Cartesia Ink 2 returned an invalid transcription response".into());
            }
            let Message::Text(text) = frame else {
                continue;
            };
            if text.len() > 1024 * 1024 {
                return Err("Cartesia Ink 2 returned an invalid transcription response".into());
            }
            let message: Value = serde_json::from_str(&text).map_err(|_| {
                "Cartesia Ink 2 returned an invalid transcription response".to_string()
            })?;
            if message.get("model").is_some()
                && message.get("model").and_then(Value::as_str) != Some("ink-2")
            {
                return Err("Cartesia Ink 2 returned an invalid transcription response".into());
            }
            match message.get("type").and_then(Value::as_str) {
                Some("transcript") => {
                    if flushed
                        || message.get("text").and_then(Value::as_str).is_none()
                        || message.get("is_final").and_then(Value::as_bool).is_none()
                    {
                        return Err(
                            "Cartesia Ink 2 returned an invalid transcription response".into()
                        );
                    }
                    let text = message["text"].as_str().unwrap();
                    let is_final = message["is_final"].as_bool().unwrap();
                    if is_final {
                        chars = chars.saturating_add(text.len());
                        if chars > 1024 * 1024 {
                            return Err(
                                "Cartesia Ink 2 returned an invalid transcription response".into(),
                            );
                        }
                        transcript.push(text.to_string());
                        pending_partial = false;
                    } else {
                        pending_partial = !text.trim().is_empty();
                    }
                }
                Some("flush_done") => {
                    if flushed || pending_partial {
                        return Err(
                            "Cartesia Ink 2 returned an unexpected or incomplete flush".into()
                        );
                    }
                    flushed = true;
                    socket
                        .send(Message::Text("close".to_string().into()))
                        .await
                        .map_err(|_| "Cartesia Ink 2 upload failed".to_string())?;
                }
                Some("done") => {
                    if !flushed {
                        return Err("Cartesia Ink 2 returned an incomplete transcript".into());
                    }
                    let _ = socket.close(None).await;
                    return Ok(json!({
                        "text": transcript.join(" ").trim(),
                        "language": language,
                        "duration": pcm.len() as f64 / 32000.0,
                    }));
                }
                Some("error") => {
                    return Err("Cartesia Ink 2 transcription failed".into());
                }
                _ => {
                    return Err("Cartesia Ink 2 returned an invalid transcription response".into());
                }
            }
        }
        Err("Cartesia Ink 2 closed before completion".into())
    })
    .await
    .map_err(|_| "Cartesia Ink 2 transcription timed out".to_string())?
}

async fn cartesia_transcription(
    client: &reqwest::Client,
    key: Option<&str>,
    model: &str,
    filename: &str,
    audio: &Bytes,
    language: Option<&str>,
    prompt: Option<&str>,
    temperature: Option<f64>,
    response_format: &str,
) -> Result<Value, String> {
    let Some(key) = key.map(str::trim).filter(|key| !key.is_empty()) else {
        return Err("Cartesia API key required".into());
    };
    if !matches!(model, "ink-whisper" | "ink-2") {
        return Err("Unknown Cartesia transcription model".into());
    }
    if audio.is_empty() || audio.len() > 25 * 1024 * 1024 {
        return Err("Cartesia transcription requires a nonempty file up to 25 MiB".into());
    }
    if prompt.is_some()
        || temperature.is_some_and(|value| value != 0.0)
        || !matches!(response_format, "json" | "text" | "verbose_json")
    {
        return Err(
            "Cartesia transcription does not support prompts, temperature or subtitles through this adapter"
                .into(),
        );
    }
    if let Some(language) = language {
        if language.len() != 2 || !language.chars().all(|c| c.is_ascii_alphabetic()) {
            return Err("Cartesia requires a two-letter language code".into());
        }
    }
    if model == "ink-2" {
        return cartesia_ink2_transcription(key, audio, language).await;
    }

    let sanitized: String = filename
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .take(128)
        .collect();
    let filename = if sanitized.is_empty() {
        "audio.wav".to_string()
    } else {
        sanitized
    };
    let mut form = reqwest::multipart::Form::new()
        .text("model", model.to_string())
        .part(
            "file",
            reqwest::multipart::Part::bytes(audio.to_vec())
                .file_name(filename)
                .mime_str("application/octet-stream")
                .map_err(|e| e.to_string())?,
        );
    if let Some(language) = language {
        form = form.text("language", language.to_string());
    }

    let response = client
        .post("https://api.cartesia.ai/stt")
        .bearer_auth(key)
        .header("Cartesia-Version", "2026-08-14")
        .multipart(form)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(format!("cartesia {}", response.status()));
    }
    let bytes = bounded_response_bytes(response, 1024 * 1024, "Cartesia").await?;
    let body: Value = serde_json::from_slice(&bytes)
        .map_err(|_| "Cartesia returned invalid transcription JSON".to_string())?;
    let text = body
        .get("text")
        .and_then(Value::as_str)
        .filter(|_| body.get("error").is_none_or(Value::is_null))
        .ok_or_else(|| {
            "Cartesia returned invalid or substituted transcription metadata".to_string()
        })?;
    if body
        .get("model")
        .and_then(Value::as_str)
        .is_some_and(|served| served != model)
        || body.get("language").is_some_and(|value| !value.is_string())
        || body.get("duration").is_some_and(|value| {
            !value
                .as_f64()
                .is_some_and(|duration| duration.is_finite() && duration >= 0.0)
        })
    {
        return Err("Cartesia returned invalid or substituted transcription metadata".into());
    }
    let mut output = json!({ "text": text });
    if let Some(value) = body.get("language") {
        output["language"] = value.clone();
    }
    if let Some(value) = body.get("duration") {
        output["duration"] = value.clone();
    }
    Ok(output)
}

fn supports_native_vtt(meta_json: Option<&str>) -> bool {
    meta_json
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        .and_then(|meta| {
            meta.get("subtitleFormats")
                .and_then(Value::as_array)
                .cloned()
        })
        .is_some_and(|formats| formats.iter().any(|value| value.as_str() == Some("vtt")))
}

// ── videos ──────────────────────────────────────────────────────────────────

fn safe_public_https_url(url: &reqwest::Url) -> bool {
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    let host = host.to_ascii_lowercase();
    if host == "localhost" || host.ends_with(".local") || host.ends_with(".internal") {
        return false;
    }
    if let Ok(ip) = host.trim_matches(['[', ']']).parse::<std::net::IpAddr>() {
        return !(ip.is_loopback()
            || ip.is_unspecified()
            || match ip {
                std::net::IpAddr::V4(v4) => {
                    v4.is_private() || v4.is_link_local() || v4.is_broadcast()
                }
                std::net::IpAddr::V6(v6) => v6.is_unique_local() || v6.is_unicast_link_local(),
            });
    }
    true
}

async fn novai_video(
    client: &reqwest::Client,
    key: Option<&str>,
    model: &str,
    prompt: &str,
    duration: Option<u64>,
    aspect: Option<&str>,
    image: Option<&str>,
    audio: Option<bool>,
    seed: Option<i64>,
) -> Result<(Bytes, String), String> {
    let Some(key) = key.map(str::trim).filter(|key| !key.is_empty()) else {
        return Err("NovAI API key required".into());
    };
    if model != "cogvideox-flash" {
        return Err("NovAI supports only the tested free CogVideoX Flash route".into());
    }
    if duration.is_some_and(|value| value != 5)
        || image.is_some()
        || audio == Some(true)
        || aspect.is_some_and(|value| value != "16:9")
        || seed.is_some()
    {
        return Err(
            "NovAI CogVideoX Flash supports five-second landscape text-to-video through this adapter"
                .into(),
        );
    }
    let base = "https://aiapi-pro.com/v1/video/generations";
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(300);
    let request = |builder: reqwest::RequestBuilder| {
        builder
            .bearer_auth(key)
            .header(header::CONTENT_TYPE, "application/json")
    };
    let submitted = request(client.post(base).json(&json!({
        "model": model,
        "prompt": prompt,
        "duration": 5,
    })))
    .timeout(std::time::Duration::from_secs(60))
    .send()
    .await
    .map_err(|e| e.to_string())?;
    if !submitted.status().is_success() {
        return Err(format!("novai {} {}", "video", submitted.status()));
    }
    let bytes = bounded_response_bytes(submitted, 256 * 1024, "NovAI").await?;
    let mut job: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    let Some(id) = job.get("id").and_then(Value::as_str) else {
        return Err("NovAI returned no valid video job id".into());
    };
    if !(1..=200).contains(&id.len())
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
    {
        return Err("NovAI returned no valid video job id".into());
    }
    let job_id = id.to_string();
    loop {
        if job.get("error").is_some_and(|value| !value.is_null())
            || job
                .get("model")
                .and_then(Value::as_str)
                .is_some_and(|value| value != model)
            || job
                .get("id")
                .and_then(Value::as_str)
                .is_some_and(|value| value != job_id)
        {
            return Err("NovAI returned an invalid video job".into());
        }
        let status = job
            .get("task_status")
            .or_else(|| job.get("status"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_ascii_uppercase();
        if matches!(status.as_str(), "SUCCESS" | "SUCCEEDED" | "COMPLETED") {
            break;
        }
        if !matches!(
            status.as_str(),
            "PROCESSING" | "QUEUED" | "PENDING" | "RUNNING" | "IN_PROGRESS"
        ) {
            return Err("NovAI video job failed or returned an unknown status".into());
        }
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err("NovAI video generation timed out".into());
        }
        tokio::time::sleep(remaining.min(std::time::Duration::from_secs(12))).await;
        let polled = request(client.get(format!(
            "{base}/{}?model=cogvideox-flash",
            urlencoding(&job_id)
        )))
        .timeout(
            deadline
                .saturating_duration_since(tokio::time::Instant::now())
                .min(std::time::Duration::from_secs(30)),
        )
        .send()
        .await
        .map_err(|e| e.to_string())?;
        if !polled.status().is_success() {
            return Err(format!("novai video poll failed ({})", polled.status()));
        }
        let bytes = bounded_response_bytes(polled, 256 * 1024, "NovAI").await?;
        job = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    }
    let Some(raw_url) = job
        .pointer("/video_result/0/url")
        .or_else(|| job.get("video_url"))
        .and_then(Value::as_str)
    else {
        return Err("NovAI returned no video URL".into());
    };
    let url =
        reqwest::Url::parse(raw_url).map_err(|_| "NovAI returned no video URL".to_string())?;
    let host = url.host_str().unwrap_or("");
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.fragment().is_some()
        || !(host == "aiapi-pro.com" || host.ends_with(".ufileos.com"))
    {
        return Err("NovAI returned an unsafe video URL".into());
    }
    let download = client
        .get(url)
        .timeout(
            deadline
                .saturating_duration_since(tokio::time::Instant::now())
                .min(std::time::Duration::from_secs(60)),
        )
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !download.status().is_success() {
        return Err(format!(
            "novai video download failed ({})",
            download.status()
        ));
    }
    let video = bounded_response_bytes(download, 100 * 1024 * 1024, "NovAI")
        .await?
        .to_vec();
    if video.len() < 24 || &video[4..8] != b"ftyp" {
        return Err("NovAI returned no recognized MP4 video".into());
    }
    Ok((Bytes::from(video), "video/mp4".to_string()))
}

async fn huggingface_video(
    client: &reqwest::Client,
    row: &MediaModelRow,
    key: Option<&str>,
    prompt: &str,
    seed: Option<i64>,
) -> Result<(Bytes, String), String> {
    let Some(key) = key.map(str::trim).filter(|key| !key.is_empty()) else {
        return Err("huggingface key required".into());
    };
    let provider_model_id = row
        .meta_json
        .as_deref()
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        .and_then(|meta| {
            meta.get("providerModelId")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .ok_or_else(|| {
            format!(
                "huggingface video model '{}' is missing providerModelId metadata",
                row.model_id
            )
        })?;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(300);
    let queue_url =
        format!("https://router.huggingface.co/fal-ai/{provider_model_id}?_subdomain=queue");
    let mut body = json!({ "prompt": prompt });
    if let Some(seed) = seed {
        body["seed"] = json!(seed);
    }
    let submitted = client
        .post(&queue_url)
        .bearer_auth(key)
        .json(&body)
        .timeout(std::time::Duration::from_secs(60))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !submitted.status().is_success() {
        return Err(format!("huggingface {} {}", "video", submitted.status()));
    }
    let bytes = bounded_response_bytes(submitted, 256 * 1024, "Hugging Face").await?;
    let queue: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    let response_url = queue
        .get("response_url")
        .and_then(Value::as_str)
        .ok_or_else(|| "huggingface returned no video job id".to_string())?;
    if queue.get("request_id").and_then(Value::as_str).is_none() {
        return Err("huggingface returned no video job id".into());
    }
    let base = reqwest::Url::parse("https://queue.fal.run").map_err(|e| e.to_string())?;
    let response_path = base
        .join(response_url)
        .map(|url| url.path().to_string())
        .map_err(|_| "huggingface returned an invalid video job URL".to_string())?;
    let routed_job_url = format!("https://router.huggingface.co/fal-ai{response_path}");
    let mut status = queue
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("IN_QUEUE")
        .to_string();
    let client_check = |builder: reqwest::RequestBuilder| {
        builder.bearer_auth(key).timeout(
            deadline
                .saturating_duration_since(tokio::time::Instant::now())
                .min(std::time::Duration::from_secs(60)),
        )
    };
    while status != "COMPLETED" {
        if matches!(status.as_str(), "FAILED" | "CANCELLED") {
            return Err(format!(
                "huggingface video job {}",
                status.to_ascii_lowercase()
            ));
        }
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err("huggingface video generation timed out".into());
        }
        tokio::time::sleep(remaining.min(std::time::Duration::from_millis(500))).await;
        let polled = client_check(client.get(format!("{routed_job_url}/status?_subdomain=queue")))
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if !polled.status().is_success() {
            return Err(format!(
                "huggingface video poll failed ({})",
                polled.status()
            ));
        }
        let bytes = bounded_response_bytes(polled, 256 * 1024, "Hugging Face").await?;
        let state: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        status = state
            .get("status")
            .and_then(Value::as_str)
            .ok_or_else(|| "huggingface returned an invalid video job status".to_string())?
            .to_string();
    }
    let completed = client_check(client.get(format!("{routed_job_url}?_subdomain=queue")))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !completed.status().is_success() {
        return Err(format!(
            "huggingface video result failed ({})",
            completed.status()
        ));
    }
    let bytes = bounded_response_bytes(completed, 256 * 1024, "Hugging Face").await?;
    let result: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    let content_type = result
        .pointer("/video/content_type")
        .and_then(Value::as_str)
        .unwrap_or("video/mp4")
        .to_string();
    let Some(video_url) = result.pointer("/video/url").and_then(Value::as_str) else {
        return Err("huggingface returned no video URL".into());
    };
    let url = reqwest::Url::parse(video_url)
        .map_err(|_| "huggingface returned no video URL".to_string())?;
    if !safe_public_https_url(&url) {
        return Err("huggingface returned an unsafe video URL".into());
    }
    let download = client_check(client.get(url))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !download.status().is_success() {
        return Err(format!(
            "huggingface video download failed ({})",
            download.status()
        ));
    }
    let content_type = download
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string)
        .unwrap_or(content_type);
    let video = bounded_response_bytes(download, 100 * 1024 * 1024, "Hugging Face").await?;
    Ok((video, content_type))
}

async fn varosity_video(
    client: &reqwest::Client,
    key: Option<&str>,
    model: &str,
    prompt: &str,
    duration: Option<u64>,
    aspect: Option<&str>,
    image: Option<&str>,
    audio: Option<bool>,
    seed: Option<i64>,
) -> Result<(Bytes, String), String> {
    let Some(key) = key.map(str::trim).filter(|key| !key.is_empty()) else {
        return Err("Varosity API key required".into());
    };
    if model != "grok-imagine-video" {
        return Err("Varosity video model is not a tested route".into());
    }
    if duration.is_some_and(|value| value != 1)
        || aspect.is_some_and(|value| value != "16:9")
        || image.is_some()
        || seed.is_some()
        || audio == Some(false)
    {
        return Err(
            "Varosity video supports one-second landscape text-to-video with audio through this adapter"
                .into(),
        );
    }
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(300);
    let request = |builder: reqwest::RequestBuilder, idempotent: bool| {
        let builder = builder
            .bearer_auth(key)
            .header(header::CONTENT_TYPE, "application/json")
            .timeout(
                deadline
                    .saturating_duration_since(tokio::time::Instant::now())
                    .min(std::time::Duration::from_secs(60)),
            );
        if idempotent {
            builder.header("Idempotency-Key", uuid::Uuid::new_v4().to_string())
        } else {
            builder
        }
    };
    let submitted = request(
        client
            .post("https://varosity.ai/api/v1/video/generate")
            .json(&json!({
                "modelId": model,
                "prompt": prompt,
                "durationSec": 1,
                "aspectRatio": "16:9",
                "authPreference": "platform",
            })),
        true,
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    if !submitted.status().is_success() {
        return Err(format!("Varosity returned HTTP {}", submitted.status()));
    }
    let bytes = bounded_response_bytes(submitted, 1024 * 1024, "Varosity").await?;
    let mut job: Value =
        serde_json::from_slice(&bytes).map_err(|_| "Varosity returned invalid JSON".to_string())?;
    let Some(id) = job
        .get("jobId")
        .and_then(Value::as_str)
        .filter(|id| uuid::Uuid::parse_str(id).is_ok())
    else {
        return Err("Varosity returned no valid video job ID".into());
    };
    let job_id = id.to_string();
    loop {
        if job.get("code").and_then(Value::as_str) == Some("insufficient_credits") {
            return Err("Varosity credits exhausted; generation is held by the provider".into());
        }
        if job.get("ok").and_then(Value::as_bool) != Some(true)
            || job.get("error").is_some_and(|value| !value.is_null())
            || job
                .get("billing_mode")
                .or_else(|| job.get("billingMode"))
                .and_then(Value::as_str)
                .is_some_and(|mode| mode != "platform")
            || job.get("jobId").and_then(Value::as_str) != Some(job_id.as_str())
        {
            return Err("Varosity returned a different or invalid video job".into());
        }
        match job.get("status").and_then(Value::as_str) {
            Some("succeeded") => break,
            Some("queued" | "rendering") => {}
            _ => return Err("Varosity video job failed or returned an unknown status".into()),
        }
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err("Varosity generation timed out".into());
        }
        tokio::time::sleep(remaining.min(std::time::Duration::from_secs(2))).await;
        let polled = request(
            client.get(format!("https://varosity.ai/api/v1/jobs/{job_id}")),
            false,
        )
        .send()
        .await
        .map_err(|e| e.to_string())?;
        if !polled.status().is_success() {
            return Err(format!("Varosity returned HTTP {}", polled.status()));
        }
        let bytes = bounded_response_bytes(polled, 1024 * 1024, "Varosity").await?;
        job = serde_json::from_slice(&bytes)
            .map_err(|_| "Varosity returned invalid JSON".to_string())?;
    }
    let output_url = job
        .get("outputUrl")
        .and_then(Value::as_str)
        .ok_or_else(|| "Varosity returned no valid output URL".to_string())?;
    let url = reqwest::Url::parse(output_url)
        .map_err(|_| "Varosity returned no valid output URL".to_string())?;
    if !varosity_output_allowed(&url) {
        return Err("Varosity returned an unsafe output URL".into());
    }
    let download = client
        .get(url)
        .timeout(
            deadline
                .saturating_duration_since(tokio::time::Instant::now())
                .min(std::time::Duration::from_secs(120)),
        )
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !download.status().is_success() {
        return Err(format!(
            "Varosity download returned HTTP {}",
            download.status()
        ));
    }
    let video = bounded_response_bytes(download, 100 * 1024 * 1024, "Varosity").await?;
    if video.len() < 16 || &video[4..8] != b"ftyp" {
        return Err("Varosity returned no valid MP4 video".into());
    }
    Ok((video, "video/mp4".to_string()))
}

async fn videos(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    let Some(prompt) = body.get("prompt").and_then(Value::as_str) else {
        return media_error(
            "video generation",
            StatusCode::BAD_REQUEST,
            "Invalid request: `prompt` is required",
            None,
        );
    };
    let model = body.get("model").and_then(Value::as_str);
    let duration = body.get("duration").and_then(Value::as_u64);
    let aspect = body.get("aspect_ratio").and_then(Value::as_str);
    let image = body.get("image").and_then(Value::as_str);
    let seed = body.get("seed").and_then(Value::as_i64);
    let audio = body.get("audio").and_then(Value::as_bool);

    let rows = match media_chain(&state, "video", model).await {
        Ok(rows) => rows,
        Err(response) => return response,
    };

    let client = media_client();
    let mut last_error = String::from("no video provider available");

    for row in rows {
        let key = match key_for_row(&state, &row).await {
            Ok(key) => key,
            Err(e) => {
                last_error = e;
                continue;
            }
        };
        let started = Instant::now();

        let result: Result<(Bytes, String), String> = match Platform::from_str(&row.platform) {
            Some(Platform::Pollinations) => {
                let Some(key) = key.as_ref() else {
                    last_error = "pollinations video requires an API key".into();
                    continue;
                };
                if row.model_id == "nova-reel"
                    && duration.is_some_and(|value| value < 6 || value > 120 || value % 6 != 0)
                {
                    last_error =
                        "nova-reel duration must be a multiple of 6 between 6 and 120 seconds"
                            .into();
                    continue;
                }
                let mut url = format!(
                    "https://gen.pollinations.ai/video/{}?model={}",
                    urlencoding(prompt),
                    row.model_id
                );
                if let Some(duration) = duration {
                    url.push_str(&format!("&duration={}", duration));
                }
                if let Some(aspect) = aspect {
                    url.push_str(&format!("&aspectRatio={}", aspect));
                }
                if let Some(image) = image {
                    url.push_str(&format!("&image={}", urlencoding(image)));
                }
                if let Some(seed) = seed {
                    url.push_str(&format!("&seed={}", seed));
                }
                if let Some(audio) = audio {
                    url.push_str(&format!("&audio={}", audio));
                }
                match client.get(url).bearer_auth(&key.1).send().await {
                    Ok(response) if response.status().is_success() => {
                        let content_type = response
                            .headers()
                            .get(header::CONTENT_TYPE)
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or("video/mp4")
                            .to_string();
                        match response.bytes().await {
                            Ok(bytes) => Ok((bytes, content_type)),
                            Err(e) => Err(e.to_string()),
                        }
                    }
                    Ok(response) => Err(format!("pollinations {}", response.status())),
                    Err(e) => Err(e.to_string()),
                }
            }
            Some(Platform::Varosity) => {
                varosity_video(
                    &client,
                    key.as_ref().map(|(_, secret, _)| secret.as_str()),
                    &row.model_id,
                    prompt,
                    duration,
                    aspect,
                    image,
                    audio,
                    seed,
                )
                .await
            }
            Some(Platform::Novai) => {
                novai_video(
                    &client,
                    key.as_ref().map(|(_, secret, _)| secret.as_str()),
                    &row.model_id,
                    prompt,
                    duration,
                    aspect,
                    image,
                    audio,
                    seed,
                )
                .await
            }
            Some(Platform::Huggingface) => {
                huggingface_video(
                    &client,
                    &row,
                    key.as_ref().map(|(_, secret, _)| secret.as_str()),
                    prompt,
                    seed,
                )
                .await
            }
            Some(Platform::Custom) => {
                let Some(base) = base_for(&state, &row, key.as_ref()) else {
                    last_error = "custom video provider has no base URL".into();
                    continue;
                };
                let payload = json!({
                    "model": row.model_id,
                    "prompt": prompt,
                    "duration": duration,
                    "aspect_ratio": aspect,
                    "image": image,
                    "seed": seed,
                    "audio": audio,
                });
                match bearer(
                    client
                        .post(format!("{}/video/generations", base.trim_end_matches('/')))
                        .json(&payload),
                    key.as_ref(),
                )
                .send()
                .await
                {
                    Ok(response) if response.status().is_success() => {
                        let content_type = response
                            .headers()
                            .get(header::CONTENT_TYPE)
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or("video/mp4")
                            .to_string();
                        if content_type.contains("json") {
                            match response.json::<Value>().await {
                                Ok(upstream) => {
                                    let url = upstream
                                        .get("url")
                                        .or_else(|| upstream.get("outputUrl"))
                                        .and_then(Value::as_str)
                                        .map(str::to_string);
                                    match url {
                                        Some(url) => match client.get(url).send().await {
                                            Ok(download) if download.status().is_success() => {
                                                match download.bytes().await {
                                                    Ok(bytes) => Ok((bytes, "video/mp4".into())),
                                                    Err(e) => Err(e.to_string()),
                                                }
                                            }
                                            Ok(download) => {
                                                Err(format!("download {}", download.status()))
                                            }
                                            Err(e) => Err(e.to_string()),
                                        },
                                        None => Err("custom video response had no URL".into()),
                                    }
                                }
                                Err(e) => Err(e.to_string()),
                            }
                        } else {
                            match response.bytes().await {
                                Ok(bytes) => Ok((bytes, content_type)),
                                Err(e) => Err(e.to_string()),
                            }
                        }
                    }
                    Ok(response) => Err(format!("custom {}", response.status())),
                    Err(e) => Err(e.to_string()),
                }
            }
            _ => {
                last_error = format!("no video adapter for platform '{}'", row.platform);
                continue;
            }
        };

        let latency = started.elapsed().as_millis() as i64;
        match result {
            Ok((bytes, content_type)) => {
                log_media(
                    &state,
                    &row,
                    key.as_ref().map(|(id, _, _)| *id),
                    "success",
                    latency,
                    None,
                    "video",
                )
                .await;
                return Response::builder()
                    .status(StatusCode::OK)
                    .header(header::CONTENT_TYPE, content_type)
                    .header(header::CACHE_CONTROL, "no-store")
                    .header("x-provider", row.platform.clone())
                    .header("x-model", row.model_id.clone())
                    .body(axum::body::Body::from(bytes))
                    .unwrap();
            }
            Err(e) => {
                log_media(
                    &state,
                    &row,
                    key.as_ref().map(|(id, _, _)| *id),
                    "error",
                    latency,
                    Some(&e),
                    "video",
                )
                .await;
                last_error = e;
            }
        }
    }

    media_error(
        "video generation",
        StatusCode::BAD_GATEWAY,
        last_error,
        None,
    )
}

// ── speech ──────────────────────────────────────────────────────────────────

async fn speechify_speech(
    client: &reqwest::Client,
    key: Option<&str>,
    model: &str,
    input: &str,
    voice: Option<&str>,
    format: Option<&str>,
) -> Result<(Bytes, String), String> {
    let Some(key) = key else {
        return Err("Speechify API key required".into());
    };
    let fmt = format.unwrap_or("mp3");
    if !matches!(fmt, "mp3" | "wav" | "ogg" | "aac") {
        return Err("Speechify supports mp3, wav, ogg and aac audio formats".into());
    }
    let voice_aliases = [
        "alloy", "ash", "ballad", "coral", "echo", "fable", "nova", "onyx", "sage", "shimmer",
        "verse", "marin", "cedar",
    ];
    let voice_id = if voice.is_none()
        || voice_aliases
            .iter()
            .any(|alias| voice.is_some_and(|v| alias.eq_ignore_ascii_case(v)))
    {
        "alec"
    } else {
        voice.unwrap_or("alec")
    };
    let response = client
        .post("https://api.speechify.ai/v1/audio/speech")
        .bearer_auth(key)
        .header("Speechify-Version", "2026-09-08")
        .json(&json!({ "model": model, "input": input, "voice_id": voice_id, "audio_format": fmt }))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(format!("speechify {}", response.status()));
    }
    let body = bounded_response_bytes(response, 32 * 1024 * 1024, "Speechify").await?;
    let body: Value = serde_json::from_slice(&body).map_err(|e| e.to_string())?;
    let Some(encoded) = body.get("audio_data").and_then(Value::as_str) else {
        return Err("Speechify returned missing audio data".into());
    };
    if body.get("audio_format").and_then(Value::as_str) != Some(fmt) {
        return Err("Speechify returned a different audio format".into());
    }
    let audio = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|_| "Speechify returned invalid base64 audio".to_string())?;
    if audio.is_empty() {
        return Err("Speechify returned empty audio".into());
    }
    let content_type = match fmt {
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "aac" => "audio/aac",
        _ => "audio/mpeg",
    };
    Ok((Bytes::from(audio), content_type.into()))
}

async fn rime_speech(
    client: &reqwest::Client,
    key: Option<&str>,
    model: &str,
    input: &str,
    voice: Option<&str>,
    format: Option<&str>,
) -> Result<(Bytes, String), String> {
    let Some(key) = key else {
        return Err("Rime API key required".into());
    };
    let endpoint = match model {
        "coda" => "https://coda.api.rime.ai/",
        "mistv3" => "https://mist.api.rime.ai/",
        _ => return Err("Unknown Rime speech model".into()),
    };
    if format.is_some_and(|value| value != "wav") {
        return Err("Rime speech currently supports wav output through this adapter".into());
    }
    if input.trim().is_empty() || input.chars().count() > 1000 {
        return Err("Rime speech requires 1–1000 characters per request".into());
    }
    let standard_voices = [
        "alloy", "ash", "ballad", "coral", "echo", "fable", "nova", "onyx", "sage", "shimmer",
        "verse", "marin", "cedar",
    ];
    let speaker = if voice.is_none()
        || standard_voices
            .iter()
            .any(|alias| voice.is_some_and(|v| alias.eq_ignore_ascii_case(v)))
    {
        if model == "coda" { "celeste" } else { "cove" }
    } else {
        voice.unwrap_or("celeste")
    };
    let response = client
        .post(endpoint)
        .bearer_auth(key)
        .header(header::ACCEPT, "audio/wav")
        .json(&json!({ "text": input, "speaker": speaker, "lang": "en", "samplingRate": 24000 }))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(format!("Rime speech failed ({})", response.status()));
    }
    if response
        .content_length()
        .is_some_and(|length| length > 20 * 1024 * 1024)
    {
        return Err("Rime speech output is too large".into());
    }
    let audio = bounded_response_bytes(response, 20 * 1024 * 1024, "Rime").await?;
    if audio.len() <= 44 || audio.get(0..4) != Some(b"RIFF") || audio.get(8..12) != Some(b"WAVE") {
        return Err("Rime returned no recognized WAV audio".into());
    }
    Ok((audio, "audio/wav".into()))
}

async fn mistral_speech(
    client: &reqwest::Client,
    key: Option<&str>,
    model: &str,
    input: &str,
    voice: Option<&str>,
    format: Option<&str>,
) -> Result<(Bytes, String), String> {
    let Some(key) = key else {
        return Err("Mistral API key required".into());
    };
    if model != "voxtral-mini-tts-3-0" {
        return Err("Unknown Mistral speech model".into());
    }
    if format.is_some_and(|value| value != "mp3") {
        return Err("Mistral speech supports mp3 output through this adapter".into());
    }
    let standard_voices = ["alloy", "echo", "fable", "onyx", "nova", "shimmer"];
    let voice_id = if voice.is_none()
        || standard_voices
            .iter()
            .any(|alias| voice.is_some_and(|v| alias.eq_ignore_ascii_case(v)))
    {
        "gb_jane_neutral"
    } else {
        voice.unwrap_or("gb_jane_neutral")
    };
    let response = client
        .post("https://api.mistral.ai/v1/audio/speech")
        .bearer_auth(key)
        .json(&json!({
            "model": model,
            "input": input,
            "voice_id": voice_id,
            "response_format": "mp3",
        }))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(format!("mistral {}", response.status()));
    }
    let body = bounded_response_bytes(response, 32 * 1024 * 1024, "Mistral").await?;
    let body: Value = serde_json::from_slice(&body).map_err(|e| e.to_string())?;
    let Some(encoded) = body.get("audio_data").and_then(Value::as_str) else {
        return Err("Mistral returned no audio data".into());
    };
    let audio = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|_| "Mistral returned invalid base64 audio".to_string())?;
    if audio.len() < 10
        || !(audio.get(0..3) == Some(b"ID3")
            || (audio.first() == Some(&0xff) && audio.get(1).is_some_and(|b| b & 0xe0 == 0xe0)))
    {
        return Err("Mistral returned no recognized MP3 audio".into());
    }
    Ok((Bytes::from(audio), "audio/mpeg".into()))
}

fn valid_mp3(audio: &[u8]) -> bool {
    let mut offset = 0usize;
    if audio.get(0..3) == Some(b"ID3") {
        if audio.len() < 10 || !matches!(audio[3], 2..=4) || audio[6..10].iter().any(|b| b > &127) {
            return false;
        }
        offset = 10
            + (((audio[6] as usize) << 21)
                | ((audio[7] as usize) << 14)
                | ((audio[8] as usize) << 7)
                | audio[9] as usize);
        if audio[3] == 4 && audio[5] & 0x10 != 0 {
            offset += 10;
        }
    }
    for _ in 0..2 {
        if offset + 4 > audio.len() || audio[offset] != 0xff || audio[offset + 1] & 0xe0 != 0xe0 {
            return false;
        }
        let version = (audio[offset + 1] >> 3) & 3;
        let layer = (audio[offset + 1] >> 1) & 3;
        let bitrate_index = (audio[offset + 2] >> 4) as usize;
        let sample_index = ((audio[offset + 2] >> 2) & 3) as usize;
        if version == 1
            || layer != 1
            || bitrate_index == 0
            || bitrate_index == 15
            || sample_index == 3
        {
            return false;
        }
        let rates = if version == 3 {
            [
                0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
            ]
        } else {
            [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160]
        };
        let sample_rate = [44100usize, 48000, 32000][sample_index]
            / if version == 3 {
                1
            } else if version == 2 {
                2
            } else {
                4
            };
        let frame_len = (if version == 3 { 144 } else { 72 }) * rates[bitrate_index] * 1000
            / sample_rate
            + ((audio[offset + 2] >> 1) & 1) as usize;
        if offset + frame_len > audio.len() {
            return false;
        }
        offset += frame_len;
    }
    true
}

fn valid_freetts_voice(voice: &str) -> bool {
    voice.strip_suffix("Neural").is_some_and(|prefix| {
        let mut parts = prefix.split('-');
        let language = parts.next().unwrap_or_default();
        let region = parts.next().unwrap_or_default();
        let voice_name = parts.next().unwrap_or_default();
        (2..=3).contains(&language.len())
            && language.bytes().all(|byte| byte.is_ascii_lowercase())
            && region.len() == 2
            && region.bytes().all(|byte| byte.is_ascii_uppercase())
            && !voice_name.is_empty()
            && voice_name.bytes().all(|byte| byte.is_ascii_alphanumeric())
            && parts.next().is_none()
    })
}

async fn freetts_speech(
    client: &reqwest::Client,
    key: Option<&str>,
    model: &str,
    input: &str,
    voice: Option<&str>,
    format: Option<&str>,
) -> Result<(Bytes, String), String> {
    let Some(key) = key.filter(|key| !key.trim().is_empty()) else {
        return Err("FreeTTS API key required".into());
    };
    if model != "neural-tts" {
        return Err("Unknown FreeTTS speech model".into());
    }
    if input.trim().is_empty()
        || input.chars().count() > 1000
        || input.to_ascii_lowercase().contains("<speak")
        || input.to_ascii_lowercase().contains("</speak")
    {
        return Err("FreeTTS requires 1–1000 plain-text characters per request".into());
    }
    if format.is_some_and(|format| format != "mp3") {
        return Err("FreeTTS Free supports mp3 output through this adapter".into());
    }
    let standard_voices = [
        "alloy", "ash", "ballad", "coral", "echo", "fable", "nova", "onyx", "sage", "shimmer",
        "verse", "marin", "cedar",
    ];
    let supplied = voice.map(str::trim).filter(|voice| !voice.is_empty());
    let voice = if supplied.is_none()
        || standard_voices
            .iter()
            .any(|alias| supplied.is_some_and(|voice| alias.eq_ignore_ascii_case(voice)))
    {
        "en-US-JennyNeural"
    } else {
        supplied.unwrap()
    };
    if !valid_freetts_voice(voice) {
        return Err("FreeTTS requires a native neural voice name".into());
    }
    let base = "https://freetts.org";
    let response = client
        .post(format!("{base}/api/v1/tts"))
        .header("x-api-key", key)
        .json(&json!({ "text": input, "voice": voice, "rate": "+0%", "pitch": "+0Hz", "output_format": "mp3" }))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(format!("FreeTTS generation failed ({})", response.status()));
    }
    let metadata_bytes = bounded_response_bytes(response, 64 * 1024, "FreeTTS").await?;
    let metadata: Value = serde_json::from_slice(&metadata_bytes).map_err(|e| e.to_string())?;
    let Some(file_id) = metadata.get("file_id").and_then(Value::as_str) else {
        return Err("FreeTTS returned invalid generation metadata".into());
    };
    let uuid = uuid::Uuid::parse_str(file_id).is_ok();
    if !uuid
        || metadata.get("voice").and_then(Value::as_str) != Some(voice)
        || metadata.get("downgraded").and_then(Value::as_bool) == Some(true)
        || metadata.get("format").and_then(Value::as_str) != Some("mp3")
        || metadata.get("error").is_some_and(|error| !error.is_null())
    {
        return Err("FreeTTS returned invalid or substituted speech metadata".into());
    }
    let response = client
        .get(format!("{base}/api/audio/{file_id}"))
        .header("x-api-key", key)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(format!(
            "FreeTTS audio download failed ({})",
            response.status()
        ));
    }
    if response
        .content_length()
        .is_some_and(|length| length > 20 * 1024 * 1024)
    {
        return Err("FreeTTS response is too large".into());
    }
    let audio = bounded_response_bytes(response, 20 * 1024 * 1024, "FreeTTS").await?;
    if !valid_mp3(&audio) {
        return Err("FreeTTS returned no valid MP3 audio".into());
    }
    Ok((audio, "audio/mpeg".into()))
}

async fn speech(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    let Some(input) = body.get("input").and_then(Value::as_str) else {
        return media_error(
            "speech",
            StatusCode::BAD_REQUEST,
            "Invalid request: `input` is required",
            None,
        );
    };
    let model = body.get("model").and_then(Value::as_str);
    let voice = body.get("voice").and_then(Value::as_str);
    let format = body.get("response_format").and_then(Value::as_str);

    let rows = match media_chain(&state, "audio", model).await {
        Ok(rows) => rows,
        Err(response) => return response,
    };

    let client = media_client();
    let mut last_error = String::from("no speech provider available");

    for row in rows {
        let key = match key_for_row(&state, &row).await {
            Ok(key) => key,
            Err(e) => {
                last_error = e;
                continue;
            }
        };
        let base = base_for(&state, &row, key.as_ref());
        let started = Instant::now();

        let result: Result<(Bytes, String), String> = match Platform::from_str(&row.platform) {
            Some(Platform::Mistral) => {
                mistral_speech(
                    &client,
                    key.as_ref().map(|(_, secret, _)| secret.as_str()),
                    &row.model_id,
                    input,
                    voice,
                    format,
                )
                .await
            }
            Some(Platform::Freetts) => {
                freetts_speech(
                    &client,
                    key.as_ref().map(|(_, secret, _)| secret.as_str()),
                    &row.model_id,
                    input,
                    voice,
                    format,
                )
                .await
            }
            Some(Platform::Speechify) => {
                speechify_speech(
                    &client,
                    key.as_ref().map(|(_, secret, _)| secret.as_str()),
                    &row.model_id,
                    input,
                    voice,
                    format,
                )
                .await
            }
            Some(Platform::Rime) => {
                rime_speech(
                    &client,
                    key.as_ref().map(|(_, secret, _)| secret.as_str()),
                    &row.model_id,
                    input,
                    voice,
                    format,
                )
                .await
            }
            Some(Platform::Pollinations) => {
                let payload = json!({
                    "model": row.model_id,
                    "modalities": ["text", "audio"],
                    "audio": { "voice": voice.unwrap_or("alloy"), "format": format.unwrap_or("mp3") },
                    "messages": [{ "role": "user", "content": input }],
                });
                let mut request = client
                    .post("https://gen.pollinations.ai/v1/chat/completions")
                    .json(&payload);
                if let Some(key) = key.as_ref() {
                    if key.1.starts_with("sk_") {
                        request = request.bearer_auth(&key.1);
                    }
                }
                match request.send().await {
                    Ok(response) if response.status().is_success() => {
                        match response.json::<Value>().await {
                            Ok(upstream) => {
                                let b64 = upstream
                                    .pointer("/choices/0/message/audio/data")
                                    .and_then(Value::as_str);
                                match b64 {
                                    Some(b64) => match base64::engine::general_purpose::STANDARD
                                        .decode(b64)
                                    {
                                        Ok(bytes) => Ok((Bytes::from(bytes), "audio/mpeg".into())),
                                        Err(e) => Err(e.to_string()),
                                    },
                                    None => Err("pollinations returned no audio".into()),
                                }
                            }
                            Err(e) => Err(e.to_string()),
                        }
                    }
                    Ok(response) => Err(format!("pollinations {}", response.status())),
                    Err(e) => Err(e.to_string()),
                }
            }
            _ => {
                let Some(base) = base else {
                    last_error = format!("{} has no base URL", row.platform);
                    continue;
                };
                let payload = json!({
                    "model": row.model_id,
                    "input": input,
                    "voice": voice.unwrap_or("alloy"),
                    "response_format": format.unwrap_or("mp3"),
                });
                match bearer(
                    client
                        .post(format!("{}/audio/speech", base.trim_end_matches('/')))
                        .json(&payload),
                    key.as_ref(),
                )
                .send()
                .await
                {
                    Ok(response) if response.status().is_success() => {
                        let content_type = response
                            .headers()
                            .get(header::CONTENT_TYPE)
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or("audio/mpeg")
                            .to_string();
                        match response.bytes().await {
                            Ok(bytes) => Ok((bytes, content_type)),
                            Err(e) => Err(e.to_string()),
                        }
                    }
                    Ok(response) => Err(format!("{} {}", row.platform, response.status())),
                    Err(e) => Err(e.to_string()),
                }
            }
        };

        let latency = started.elapsed().as_millis() as i64;
        match result {
            Ok((bytes, content_type)) => {
                log_media(
                    &state,
                    &row,
                    key.as_ref().map(|(id, _, _)| *id),
                    "success",
                    latency,
                    None,
                    "audio",
                )
                .await;
                return Response::builder()
                    .status(StatusCode::OK)
                    .header(header::CONTENT_TYPE, content_type)
                    .header("x-provider", row.platform.clone())
                    .body(axum::body::Body::from(bytes))
                    .unwrap();
            }
            Err(e) => {
                log_media(
                    &state,
                    &row,
                    key.as_ref().map(|(id, _, _)| *id),
                    "error",
                    latency,
                    Some(&e),
                    "audio",
                )
                .await;
                last_error = e;
            }
        }
    }

    media_error("speech", StatusCode::BAD_GATEWAY, last_error, None)
}

// ── transcriptions ──────────────────────────────────────────────────────────

async fn transcriptions(State(state): State<AppState>, mut multipart: Multipart) -> Response {
    let mut file: Option<(String, Bytes)> = None;
    let mut model: Option<String> = None;
    let mut response_format = String::from("json");
    let mut language: Option<String> = None;
    let mut prompt: Option<String> = None;
    let mut temperature: Option<f64> = None;

    while let Ok(Some(field)) = multipart.next_field().await {
        let name = field.name().unwrap_or("").to_string();
        match name.as_str() {
            "file" => {
                let filename = field.file_name().unwrap_or("audio.wav").to_string();
                match field.bytes().await {
                    Ok(bytes) => file = Some((filename, bytes)),
                    Err(e) => {
                        return media_error(
                            "transcription",
                            StatusCode::BAD_REQUEST,
                            e.to_string(),
                            None,
                        );
                    }
                }
            }
            "model" => model = field.text().await.ok(),
            "response_format" => {
                if let Ok(value) = field.text().await {
                    response_format = value;
                }
            }
            "language" => language = field.text().await.ok(),
            "prompt" => prompt = field.text().await.ok(),
            "temperature" => {
                temperature = field.text().await.ok().and_then(|v| v.parse().ok());
            }
            _ => {
                let _ = field.bytes().await;
            }
        }
    }

    let Some((filename, bytes)) = file else {
        return media_error(
            "transcription",
            StatusCode::BAD_REQUEST,
            "Invalid request: `file` is required",
            None,
        );
    };
    if response_format == "srt" {
        return media_error(
            "transcription",
            StatusCode::BAD_REQUEST,
            "srt output is not supported by any configured provider",
            Some("unsupported_format"),
        );
    }

    let model = match model.as_deref() {
        Some("auto") | Some("whisper-1") | None => None,
        other => other,
    };

    let mut rows = match media_chain(&state, "transcription", model).await {
        Ok(rows) => rows,
        Err(response) => return response,
    };
    if response_format == "vtt" {
        rows.retain(|row| supports_native_vtt(row.meta_json.as_deref()));
        if rows.is_empty() {
            return media_error(
                "transcription",
                StatusCode::BAD_REQUEST,
                "response_format 'vtt' is only served by providers that produce it natively",
                Some("unsupported_format"),
            );
        }
    }

    let client = media_client();
    let mut last_error = String::from("no transcription provider available");

    for row in rows {
        let key = match key_for_row(&state, &row).await {
            Ok(key) => key,
            Err(e) => {
                last_error = e;
                continue;
            }
        };

        let started = Instant::now();
        let result: Result<(String, String), String> = if Platform::from_str(&row.platform)
            == Some(Platform::Speechflow)
        {
            speechflow_transcription(
                key.as_ref().map(|(_, secret, _)| secret.as_str()),
                &row.model_id,
                &filename,
                &bytes,
                language.as_deref(),
                prompt.as_deref(),
                temperature,
                &response_format,
            )
            .await
            .map(|value| (value.to_string(), "application/json".to_string()))
        } else if Platform::from_str(&row.platform) == Some(Platform::Cloudflare) {
            cloudflare_transcription(
                &client,
                &row,
                key.as_ref().map(|(_, secret, _)| secret.as_str()),
                &bytes,
                language.as_deref(),
                prompt.as_deref(),
                &response_format,
            )
            .await
            .map(|value| (value.to_string(), "application/json".to_string()))
        } else if Platform::from_str(&row.platform) == Some(Platform::Google) {
            google_transcription(
                &client,
                key.as_ref().map(|(_, secret, _)| secret.as_str()),
                &row.model_id,
                &bytes,
            )
            .await
            .map(|value| (value.to_string(), "application/json".to_string()))
        } else if Platform::from_str(&row.platform) == Some(Platform::Cartesia) {
            cartesia_transcription(
                &client,
                key.as_ref().map(|(_, secret, _)| secret.as_str()),
                &row.model_id,
                &filename,
                &bytes,
                language.as_deref(),
                prompt.as_deref(),
                temperature,
                &response_format,
            )
            .await
            .map(|value| (value.to_string(), "application/json".to_string()))
        } else if Platform::from_str(&row.platform) == Some(Platform::Rime) {
            rime_transcription(
                key.as_ref().map(|(_, secret, _)| secret.as_str()),
                &row.model_id,
                &bytes,
                language.as_deref(),
                prompt.as_deref(),
                temperature,
                &response_format,
            )
            .await
            .map(|value| (value.to_string(), "application/json".to_string()))
        } else {
            let endpoint = match Platform::from_str(&row.platform) {
                Some(Platform::Cohere) => {
                    "https://api.cohere.com/v2/audio/transcriptions".to_string()
                }
                Some(Platform::Rime) => {
                    last_error = "Rime transcription requires the streaming WebSocket adapter, which is not implemented yet".to_string();
                    continue;
                }
                _ => {
                    let Some(base) = base_for(&state, &row, key.as_ref()) else {
                        last_error = format!("{} has no base URL", row.platform);
                        continue;
                    };
                    format!("{}/audio/transcriptions", base.trim_end_matches('/'))
                }
            };

            let mut form = reqwest::multipart::Form::new()
                .part(
                    "file",
                    reqwest::multipart::Part::bytes(bytes.to_vec())
                        .file_name(filename.clone())
                        .mime_str("application/octet-stream")
                        .unwrap(),
                )
                .text("model", row.model_id.clone())
                .text("response_format", response_format.clone());
            if let Some(language) = &language {
                form = form.text("language", language.clone());
            }
            if let Some(prompt) = &prompt {
                form = form.text("prompt", prompt.clone());
            }
            if let Some(temperature) = temperature {
                form = form.text("temperature", temperature.to_string());
            }

            let request = bearer(client.post(&endpoint).multipart(form), key.as_ref());
            match request.send().await {
                Ok(response) if response.status().is_success() => {
                    let content_type = response
                        .headers()
                        .get(header::CONTENT_TYPE)
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("application/json")
                        .to_string();
                    match response.text().await {
                        Ok(text) => Ok((text, content_type)),
                        Err(e) => Err(e.to_string()),
                    }
                }
                Ok(response) => Err(format!("{} {}", row.platform, response.status())),
                Err(e) => Err(e.to_string()),
            }
        };

        let latency = started.elapsed().as_millis() as i64;
        match result {
            Ok((text, content_type)) => {
                log_media(
                    &state,
                    &row,
                    key.as_ref().map(|(id, _, _)| *id),
                    "success",
                    latency,
                    None,
                    "transcription",
                )
                .await;
                let body = match response_format.as_str() {
                    "text" => text,
                    "vtt" => serde_json::from_str::<Value>(&text)
                        .ok()
                        .and_then(|upstream| {
                            upstream
                                .get("vtt")
                                .and_then(Value::as_str)
                                .map(str::to_string)
                        })
                        .unwrap_or(text),
                    _ => {
                        if content_type.contains("json") {
                            match serde_json::from_str::<Value>(&text) {
                                Ok(upstream) => {
                                    let plain = upstream
                                        .get("text")
                                        .and_then(Value::as_str)
                                        .unwrap_or("")
                                        .to_string();
                                    if response_format == "verbose_json" {
                                        let mut out = upstream;
                                        out["text"] = json!(plain);
                                        out.to_string()
                                    } else {
                                        json!({ "text": plain }).to_string()
                                    }
                                }
                                Err(_) => json!({ "text": text }).to_string(),
                            }
                        } else {
                            text
                        }
                    }
                };
                let content_type = match response_format.as_str() {
                    "text" => "text/plain; charset=utf-8",
                    "vtt" => "text/vtt; charset=utf-8",
                    _ => "application/json",
                };
                return Response::builder()
                    .status(StatusCode::OK)
                    .header(header::CONTENT_TYPE, content_type)
                    .header("x-provider", row.platform.clone())
                    .header("x-model", row.model_id.clone())
                    .body(axum::body::Body::from(body))
                    .unwrap();
            }
            Err(e) => {
                log_media(
                    &state,
                    &row,
                    key.as_ref().map(|(id, _, _)| *id),
                    "error",
                    latency,
                    Some(&e),
                    "transcription",
                )
                .await;
                last_error = e;
            }
        }
    }

    media_error("transcription", StatusCode::BAD_GATEWAY, last_error, None)
}

// ── completions ─────────────────────────────────────────────────────────────

async fn completions(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    let Some(prompt) = body.get("prompt").and_then(Value::as_str) else {
        return media_error(
            "completion",
            StatusCode::BAD_REQUEST,
            "Invalid request: `prompt` is required",
            None,
        );
    };
    let suffix = body.get("suffix").and_then(Value::as_str);
    let model = body.get("model").and_then(Value::as_str).unwrap_or("auto");

    let user_content = match suffix {
        Some(suffix) => format!(
            "{}\n\nComplete the text before this suffix:\n{}",
            prompt, suffix
        ),
        None => prompt.to_string(),
    };

    let chat_body = json!({
        "model": model,
        "messages": [
            { "role": "system", "content": "You are a helpful text completion engine. Continue the user's text." },
            { "role": "user", "content": user_content }
        ],
        "max_tokens": body.get("max_tokens").cloned().unwrap_or(json!(128)),
        "temperature": body.get("temperature").cloned().unwrap_or(json!(0.7)),
        "top_p": body.get("top_p").cloned().unwrap_or(json!(1.0)),
        "stream": false,
    });

    match crate::routes::handlers::handle_chat(&state, &chat_body).await {
        Ok(response) => {
            let id = format!("cmpl-{}", uuid_like());
            let text = response
                .pointer("/choices/0/message/content")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let finish_reason = response
                .pointer("/choices/0/finish_reason")
                .cloned()
                .unwrap_or(json!("stop"));
            let usage = response.get("usage").cloned().unwrap_or(json!({}));
            Json(json!({
                "id": id,
                "object": "text_completion",
                "created": chrono::Utc::now().timestamp(),
                "model": response.get("model").cloned().unwrap_or(json!(model)),
                "choices": [{
                    "text": text,
                    "index": 0,
                    "logprobs": null,
                    "finish_reason": finish_reason,
                }],
                "usage": usage,
                "execution_id": id,
            }))
            .into_response()
        }
        Err(e) => {
            let status = StatusCode::from_u16(e.status_code()).unwrap_or(StatusCode::BAD_GATEWAY);
            media_error("completion", status, e.to_string(), None)
        }
    }
}

fn uuid_like() -> String {
    use rand::RngCore;
    let mut bytes = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut bytes);
    bytes.iter().map(|b| format!("{:02x}", b)).collect()
}

// ── decisions ───────────────────────────────────────────────────────────────

async fn decisions(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    let Some(state_text) = body.get("state").and_then(Value::as_str) else {
        return media_error(
            "decision",
            StatusCode::BAD_REQUEST,
            "Invalid request: `state` is required",
            None,
        );
    };
    let has_questions = body.get("questions").is_some();
    let has_fields = body.get("fields").is_some();
    if has_questions == has_fields {
        return media_error(
            "decision",
            StatusCode::BAD_REQUEST,
            "Provide exactly one of `questions` or `fields`",
            None,
        );
    }

    match run_decision(
        &state,
        body.get("model").and_then(Value::as_str),
        state_text,
        &body,
    )
    .await
    {
        Ok((model_id, platform, answers, usage)) => Json(json!({
            "object": "decision",
            "model": model_id,
            "provider": platform,
            "answers": answers,
            "usage": usage,
        }))
        .into_response(),
        Err(e) => media_error("decision", StatusCode::BAD_GATEWAY, e, None),
    }
}

fn decision_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => serde_json::to_string(other).unwrap_or_else(|_| other.to_string()),
    }
}

fn decision_payload(
    platform: Option<Platform>,
    model_id: &str,
    state_text: &str,
    body: &Value,
) -> Result<Value, String> {
    let questions = body.get("questions").cloned().unwrap_or_else(|| json!({}));
    match platform {
        Some(Platform::Google) => {
            if model_id != "gemini-decision-1" {
                return Err("Unsupported Google decision model".into());
            }
            Ok(json!({
                "model": model_id,
                "input": state_text,
                "questions": questions,
            }))
        }
        Some(Platform::Silvr) => {
            if model_id != "gemini-decision-1" {
                return Err("Unsupported SilvR decision model".into());
            }
            let Some(question_map) = questions.as_object() else {
                return Err("SilvR requires a questions object".into());
            };
            let mut predicates = Vec::new();
            for (name, question) in question_map {
                if question.get("type").and_then(Value::as_str) != Some("noul") {
                    return Err(
                        "SilvR decisions currently support noul predicate questions only".into(),
                    );
                }
                let instructions = decision_text(
                    question
                        .get("instructions")
                        .unwrap_or(&Value::String(String::new())),
                );
                let criteria = question
                    .get("criteria")
                    .map(decision_text)
                    .unwrap_or_default();
                predicates.push(json!({
                    "name": name,
                    "type": "predicate",
                    "instructions": if criteria.is_empty() {
                        instructions
                    } else {
                        format!("{instructions}\nCriteria: {criteria}")
                    },
                }));
            }
            Ok(json!({
                "model": model_id,
                "input": state_text,
                "questions": predicates,
            }))
        }
        Some(Platform::Classifierdev) => {
            if model_id != "jev-latest" {
                return Err("Unsupported classifier.dev model".into());
            }
            Ok(json!({
                "model": model_id,
                "state": body.get("state").cloned().unwrap_or_else(|| json!(state_text)),
                "questions": questions,
                "share_data": false,
            }))
        }
        Some(Platform::Halx) => {
            if model_id != "THX-01" {
                return Err("Unsupported HAL-X decision model".into());
            }
            let Some(question_map) = questions.as_object() else {
                return Err("HAL-X requires a questions object".into());
            };
            let mut translated = serde_json::Map::new();
            for (id, question) in question_map {
                let mut translated_question = serde_json::Map::new();
                translated_question.insert(
                    "type".into(),
                    question.get("type").cloned().unwrap_or(Value::Null),
                );
                translated_question.insert(
                    "question".into(),
                    Value::String(decision_text(
                        question
                            .get("instructions")
                            .unwrap_or(&Value::String(String::new())),
                    )),
                );
                if let Some(criteria) = question.get("criteria") {
                    translated_question.insert("criteria".into(), criteria.clone());
                }
                translated.insert(id.clone(), Value::Object(translated_question));
            }
            Ok(json!({
                "model": model_id,
                "state": body.get("state").cloned().unwrap_or_else(|| json!(state_text)),
                "questions": Value::Object(translated),
            }))
        }
        Some(Platform::Aisense) => {
            if !["clef", "nimble", "tev1"].contains(&model_id) {
                return Err("Unsupported AI SENSE model".into());
            }
            let state = if body.get("state").is_some_and(|value| value.is_object()) {
                body.get("state").cloned().unwrap_or_else(|| json!({}))
            } else {
                json!({ "message": state_text })
            };
            Ok(json!({
                "model": model_id,
                "state": state,
                "questions": questions,
            }))
        }
        Some(Platform::Blockrun) => {
            if model_id != "gpt-6-luna" {
                return Err("Unsupported BlockRun decision model".into());
            }
            let Some(question_map) = questions.as_object() else {
                return Err("BlockRun requires a questions object".into());
            };
            let mut translated = Vec::new();
            for (name, question) in question_map {
                let instructions = decision_text(
                    question
                        .get("instructions")
                        .unwrap_or(&Value::String(String::new())),
                );
                let mut item = json!({ "name": name, "instructions": instructions });
                match question.get("type").and_then(Value::as_str) {
                    Some("noul") => {
                        item["type"] = json!("predicate");
                        if let Some(criteria) = question.get("criteria") {
                            item["instructions"] = json!(format!(
                                "{instructions}\nCriteria: {}",
                                decision_text(criteria)
                            ));
                        }
                    }
                    Some("choice") => {
                        let Some(criteria) = question.get("criteria").and_then(Value::as_object)
                        else {
                            return Err("BlockRun choice requires a criteria map".into());
                        };
                        let choices = criteria
                            .iter()
                            .map(|(value, description)| {
                                json!({
                                    "value": value,
                                    "description": if description.is_null() {
                                        value.clone()
                                    } else {
                                        decision_text(description)
                                    },
                                })
                            })
                            .collect::<Vec<_>>();
                        item["type"] = json!("choice");
                        item["choices"] = json!(choices);
                    }
                    Some("score") => {
                        let Some(levels) = question.get("criteria").and_then(Value::as_array)
                        else {
                            return Err("BlockRun score requires an ordered criteria array".into());
                        };
                        item["type"] = json!("score");
                        item["levels"] = json!(
                            levels
                                .iter()
                                .enumerate()
                                .map(|(index, level)| json!({
                                    "label": index.to_string(),
                                    "description": decision_text(level),
                                }))
                                .collect::<Vec<_>>()
                        );
                    }
                    _ => return Err("Unsupported BlockRun decision question type".into()),
                }
                translated.push(item);
            }
            Ok(json!({
                "model": model_id,
                "input": state_text,
                "questions": translated,
            }))
        }
        Some(Platform::Cloudflare) => Ok(json!({
            "model": model_id.rsplit('/').next().unwrap_or(model_id),
            "state": body.get("state"),
            "questions": body.get("questions"),
        })),
        _ => {
            if let Some(questions) = body.get("questions") {
                Ok(json!({
                    "model": model_id,
                    "state": state_text,
                    "questions": questions,
                }))
            } else {
                Ok(json!({
                    "model": model_id,
                    "state": state_text,
                    "fields": body.get("fields"),
                }))
            }
        }
    }
}

fn custom_decision_choices(id: &str, question: &Value) -> Result<Vec<String>, String> {
    match question.get("type").and_then(Value::as_str) {
        Some("choice") => {
            let Some(criteria) = question.get("criteria").and_then(Value::as_object) else {
                return Err(format!(
                    "Custom decision question '{id}' needs a criteria map of options"
                ));
            };
            if criteria.is_empty() {
                return Err(format!(
                    "Custom decision question '{id}' needs at least one option"
                ));
            }
            Ok(criteria.keys().cloned().collect())
        }
        Some("noul") => Ok(vec!["yes".into(), "no".into()]),
        Some("score") => {
            let Some(levels) = question.get("criteria").and_then(Value::as_array) else {
                return Err(format!(
                    "Custom decision question '{id}' needs an ordered criteria array of score levels"
                ));
            };
            if levels.is_empty() {
                return Err(format!(
                    "Custom decision question '{id}' needs an ordered criteria array of score levels"
                ));
            }
            Ok((0..levels.len()).map(|index| index.to_string()).collect())
        }
        _ => Err(format!(
            "Custom decision question '{id}' has an unsupported type"
        )),
    }
}

fn custom_decision_answer(id: &str, question: &Value, upstream: &Value) -> Result<Value, String> {
    if upstream.get("error").is_some() {
        return Err("custom decision endpoint returned an error or no answer".into());
    }
    let decision = upstream
        .get("decision")
        .and_then(|value| match value {
            Value::String(text) => Some(text.clone()),
            Value::Number(number) => Some(number.to_string()),
            _ => None,
        })
        .filter(|decision| !decision.is_empty())
        .ok_or_else(|| format!("custom decision endpoint returned no decision for '{id}'"))?;
    let confidence = match upstream.get("confidence") {
        None => 1.0,
        Some(Value::Number(number)) => number
            .as_f64()
            .filter(|value| (0.0..=1.0).contains(value))
            .ok_or_else(|| "custom decision endpoint returned an invalid confidence".to_string())?,
        _ => return Err("custom decision endpoint returned an invalid confidence".into()),
    };
    let options = custom_decision_choices(id, question)?;
    let mut probabilities = serde_json::Map::new();
    let rest = ((1.0 - confidence) / (options.len().saturating_sub(1) as f64) * 1_000_000.0)
        .round()
        / 1_000_000.0;
    for option in &options {
        probabilities.insert(
            option.clone(),
            json!(if option == &decision {
                confidence
            } else {
                rest
            }),
        );
    }
    let mut answer = serde_json::Map::new();
    match question.get("type").and_then(Value::as_str) {
        Some("choice") => {
            if !options.contains(&decision) {
                return Err(format!(
                    "custom decision endpoint returned '{decision}' for '{id}', which is not one of its options"
                ));
            }
            answer.insert("type".into(), json!("choice"));
            answer.insert("choice".into(), json!(decision));
        }
        Some("noul") => {
            if decision != "yes" && decision != "no" {
                return Err(format!(
                    "custom decision endpoint returned '{decision}' for '{id}', expected 'yes' or 'no'"
                ));
            }
            answer.insert("type".into(), json!("noul"));
            answer.insert(
                "noul".into(),
                json!(if decision == "yes" {
                    confidence
                } else {
                    1.0 - confidence
                }),
            );
        }
        Some("score") => {
            let score = decision
                .parse::<i64>()
                .ok()
                .filter(|score| *score >= 0 && (*score as usize) < options.len());
            let Some(score) = score else {
                return Err(format!(
                    "custom decision endpoint returned '{decision}' for '{id}', expected a level 0-{}",
                    options.len().saturating_sub(1)
                ));
            };
            answer.insert("type".into(), json!("score"));
            answer.insert("score".into(), json!(score));
        }
        _ => {
            return Err(format!(
                "Custom decision question '{id}' has an unsupported type"
            ));
        }
    }
    answer.insert("confidence".into(), json!(confidence));
    answer.insert("probabilities".into(), Value::Object(probabilities));
    if let Some(reasoning) = upstream
        .get("reasoning")
        .and_then(Value::as_str)
        .filter(|reasoning| !reasoning.is_empty())
    {
        answer.insert("reasoning".into(), json!(reasoning));
    }
    Ok(Value::Object(answer))
}

fn validate_decision_response(
    platform: Option<Platform>,
    model_id: &str,
    body: &Value,
    upstream: &Value,
) -> Result<(Value, Value), String> {
    if upstream.get("error").is_some() {
        return Err(format!(
            "{} returned an error",
            platform.map(|p| p.as_str()).unwrap_or("decision")
        ));
    }
    if matches!(platform, Some(Platform::Silvr)) {
        if upstream.get("model").and_then(Value::as_str) != Some(model_id)
            || !upstream.get("answers").is_some_and(Value::is_array)
        {
            return Err("SilvR returned an invalid or substituted decision response".into());
        }
        let answers_array = upstream["answers"].as_array().unwrap();
        let question_map = body
            .get("questions")
            .and_then(Value::as_object)
            .ok_or_else(|| "SilvR requires a questions object".to_string())?;
        if answers_array.len() != question_map.len() {
            return Err("SilvR returned an invalid predicate answer count".into());
        }
        let mut answers = serde_json::Map::new();
        let mut seen = HashSet::new();
        for raw in answers_array {
            let name = raw.get("name").and_then(Value::as_str);
            let probability = raw.get("probability").and_then(Value::as_f64);
            if name.is_none()
                || !question_map.contains_key(name.unwrap())
                || seen.contains(name.unwrap())
                || raw.get("type").and_then(Value::as_str) != Some("predicate")
                || !probability.is_some_and(|value| (0.0..=1.0).contains(&value))
            {
                return Err("SilvR returned an invalid or duplicate predicate answer".into());
            }
            let name = name.unwrap();
            seen.insert(name);
            answers.insert(
                name.to_string(),
                json!({ "type": "noul", "noul": probability.unwrap() }),
            );
        }
        let usage = upstream
            .get("usage")
            .cloned()
            .unwrap_or_else(|| json!({ "input_tokens": 0, "output_tokens": 0 }));
        if !usage
            .get("input_tokens")
            .is_some_and(|value| value.is_i64() || value.is_u64())
            || !usage
                .get("output_tokens")
                .is_some_and(|value| value.as_i64() == Some(0))
        {
            return Err("SilvR returned an invalid or substituted decision response".into());
        }
        return Ok((Value::Object(answers), usage));
    }
    let answers = upstream.get("answers").cloned().ok_or_else(|| {
        format!(
            "{} returned no answers",
            platform.map(|p| p.as_str()).unwrap_or("decision")
        )
    })?;
    if !answers.is_object() {
        return Err(format!(
            "{} returned no answers",
            platform.map(|p| p.as_str()).unwrap_or("decision")
        ));
    }
    if let Some(question_map) = body.get("questions").and_then(Value::as_object) {
        let answer_map = answers.as_object().unwrap();
        for (id, question) in question_map {
            let answer_type = question.get("type").and_then(Value::as_str);
            let answer = answer_map.get(id);
            if answer_type.is_none()
                || answer.is_none()
                || answer
                    .and_then(|value| value.get("type"))
                    .and_then(Value::as_str)
                    != answer_type
            {
                return Err(format!(
                    "{} omitted a typed answer",
                    platform.map(|p| p.as_str()).unwrap_or("decision")
                ));
            }
            let answer = answer.unwrap();
            match answer_type {
                Some("choice") => {
                    let choice = answer.get("choice").and_then(Value::as_str);
                    let choices = question.get("criteria").and_then(Value::as_object);
                    if choice.is_none()
                        || choices
                            .map(|criteria| !criteria.contains_key(choice.unwrap()))
                            .unwrap_or(true)
                    {
                        return Err(format!(
                            "{} returned an invalid answer",
                            platform.map(|p| p.as_str()).unwrap_or("decision")
                        ));
                    }
                }
                Some("noul") => {
                    if !answer
                        .get("noul")
                        .and_then(Value::as_f64)
                        .is_some_and(|value| (0.0..=1.0).contains(&value))
                    {
                        return Err(format!(
                            "{} returned an invalid answer",
                            platform.map(|p| p.as_str()).unwrap_or("decision")
                        ));
                    }
                }
                Some("score") => {
                    if !answer
                        .get("score")
                        .and_then(Value::as_f64)
                        .is_some_and(|value| value.is_finite())
                    {
                        return Err(format!(
                            "{} returned an invalid answer",
                            platform.map(|p| p.as_str()).unwrap_or("decision")
                        ));
                    }
                }
                _ => {}
            }
        }
    }
    let usage = upstream
        .get("usage")
        .cloned()
        .unwrap_or_else(|| json!({ "input_tokens": 0, "output_tokens": 0 }));
    Ok((answers, usage))
}

async fn run_custom_decision(
    state: &AppState,
    client: &reqwest::Client,
    row: &MediaModelRow,
    key: &Option<(i64, String, Option<String>)>,
    state_text: &str,
    body: &Value,
) -> Result<(Value, Value), String> {
    let base = base_for(state, row, key.as_ref())
        .ok_or_else(|| "custom decision provider has no base URL".to_string())?;
    let question_map = body
        .get("questions")
        .and_then(Value::as_object)
        .ok_or_else(|| "Custom decisions require a questions object".to_string())?;
    let mut answers = serde_json::Map::new();
    let mut input_tokens = 0_i64;
    let mut output_tokens = 0_i64;
    for (id, question) in question_map {
        let choices = custom_decision_choices(id, question)?;
        let instructions = decision_text(
            question
                .get("instructions")
                .unwrap_or(&Value::String(String::new())),
        );
        let prompt = if state_text.is_empty() {
            instructions.clone()
        } else {
            format!("{instructions}\n\nState: {state_text}")
        };
        let mut request = client
            .post(format!("{}/decide", base.trim_end_matches('/')))
            .header(CONTENT_TYPE, "application/json");
        if let Some((_, secret, _)) = key {
            if secret != "no-key" {
                request = request.bearer_auth(secret);
            }
        }
        let payload = json!({
            "model": row.model_id,
            "prompt": prompt,
            "choices": choices,
            "context": body.get("state"),
        });
        let response = request
            .json(&payload)
            .send()
            .await
            .map_err(|error| error.to_string())?;
        if !response.status().is_success() {
            return Err(format!("{} {}", row.platform, response.status()));
        }
        let upstream: Value = response.json().await.unwrap_or(json!({}));
        if let Some(usage) = upstream.get("usage") {
            input_tokens += usage
                .get("input_tokens")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            output_tokens += usage
                .get("output_tokens")
                .and_then(Value::as_i64)
                .unwrap_or(0);
        }
        answers.insert(id.clone(), custom_decision_answer(id, question, &upstream)?);
    }
    Ok((
        Value::Object(answers),
        json!({
            "input_tokens": input_tokens,
            "output_tokens": output_tokens,
        }),
    ))
}

async fn run_decision(
    state: &AppState,
    model: Option<&str>,
    state_text: &str,
    body: &Value,
) -> Result<(String, String, Value, Value), String> {
    let rows = media_chain(state, "decision", model)
        .await
        .map_err(|_| "no decision provider available".to_string())?;

    let client = media_client();
    let mut last_error = String::from("no decision provider available");

    for row in rows {
        let key = match key_for_row(state, &row).await {
            Ok(key) => key,
            Err(e) => {
                last_error = e;
                continue;
            }
        };

        if Platform::from_str(&row.platform) == Some(Platform::Custom) {
            let started = Instant::now();
            match run_custom_decision(state, &client, &row, &key, state_text, body).await {
                Ok((answers, usage)) => {
                    let latency = started.elapsed().as_millis() as i64;
                    let _ = repository::log_decision_request(
                        state.db.pool(),
                        &row.model_id,
                        &row.platform,
                        key.as_ref().map(|(id, _, _)| *id),
                        "ok",
                        latency,
                        body.get("questions")
                            .and_then(Value::as_object)
                            .map(|map| map.len() as i64)
                            .unwrap_or(1),
                        usage
                            .get("input_tokens")
                            .and_then(Value::as_i64)
                            .unwrap_or(0),
                        None,
                    )
                    .await;
                    return Ok((row.model_id, row.platform, answers, usage));
                }
                Err(error) => {
                    last_error = error;
                    continue;
                }
            }
        }

        let (endpoint, mut request) = match Platform::from_str(&row.platform) {
            Some(Platform::Custom) => {
                let Some(base) = base_for(state, &row, key.as_ref()) else {
                    last_error = "custom decision provider has no base URL".into();
                    continue;
                };
                (
                    format!("{}/decide", base.trim_end_matches('/')),
                    client.post(format!("{}/decide", base.trim_end_matches('/'))),
                )
            }
            Some(Platform::Nutrient) => (
                "https://api.nutrient.io/ai/v1/systemone".to_string(),
                client.post("https://api.nutrient.io/ai/v1/systemone"),
            ),
            Some(Platform::Tanod) => (
                "https://tanod.dev/v1/classify/zero-shot".to_string(),
                client
                    .post("https://tanod.dev/v1/classify/zero-shot")
                    .header("x-tanod-free", "1"),
            ),
            Some(Platform::Silvr) => (
                "https://api.silvrai.net/v1/decisions".to_string(),
                client.post("https://api.silvrai.net/v1/decisions"),
            ),
            Some(Platform::Google) => (
                "https://generativelanguage.googleapis.com/v1beta/decisions".to_string(),
                client.post("https://generativelanguage.googleapis.com/v1beta/decisions"),
            ),
            Some(Platform::Classifierdev) => (
                "https://classifier.dev/v1/systemone".to_string(),
                client
                    .post("https://classifier.dev/v1/systemone")
                    .header("x-classifier-share-data", "false"),
            ),
            Some(Platform::Halx) => (
                "https://api.hal-x.ai/v1/systemone".to_string(),
                client.post("https://api.hal-x.ai/v1/systemone"),
            ),
            Some(Platform::Aisense) => (
                "https://aisenseapi.com/services/v1/decide".to_string(),
                client.post("https://aisenseapi.com/services/v1/decide"),
            ),
            Some(Platform::Blockrun) => (
                "https://api.blockrun.ai/v1/decisions".to_string(),
                client.post("https://api.blockrun.ai/v1/decisions"),
            ),
            Some(Platform::Apinex) => (
                "https://api.apinex.bond/v1/decisions".to_string(),
                client.post("https://api.apinex.bond/v1/decisions"),
            ),
            Some(Platform::Cloudflare) => {
                let Some((account_id, _token)) = key
                    .as_ref()
                    .and_then(|(_, secret, _)| secret.split_once(':'))
                else {
                    last_error = "Cloudflare key must be in format \"account_id:api_token\"".into();
                    continue;
                };
                let url = format!(
                    "https://api.cloudflare.com/client/v4/accounts/{}/ai/run/{}",
                    urlencoding(account_id),
                    row.model_id
                );
                (url.clone(), client.post(url))
            }
            Some(Platform::Beatapi) => (
                "https://api.beatapi.io/v1/systemone".to_string(),
                client.post("https://api.beatapi.io/v1/systemone"),
            ),
            Some(Platform::Openrouter) => (
                "https://openrouter.ai/api/alpha/decisions".to_string(),
                client
                    .post("https://openrouter.ai/api/alpha/decisions")
                    .header("http-referer", "https://github.com/ExoLlmAI")
                    .header("x-title", "ExoLlmAI"),
            ),
            _ => {
                last_error = format!("no decision adapter for platform '{}'", row.platform);
                continue;
            }
        };
        let _ = endpoint;

        let platform = Platform::from_str(&row.platform);
        let payload = match decision_payload(platform, &row.model_id, state_text, body) {
            Ok(payload) => payload,
            Err(error) => {
                last_error = error;
                continue;
            }
        };

        request = request.json(&payload);
        if let Some(key) = key.as_ref() {
            if key.1 != "no-key" {
                request = match platform {
                    Some(Platform::Google) => request.header("x-goog-api-key", &key.1),
                    Some(Platform::Cloudflare) => {
                        let token = key
                            .1
                            .split_once(':')
                            .map(|(_, token)| token)
                            .unwrap_or(&key.1);
                        request.header("Authorization", format!("Bearer {token}"))
                    }
                    _ => request.bearer_auth(&key.1),
                };
            }
        }

        let started = Instant::now();
        match request.send().await {
            Ok(response) if response.status().is_success() => {
                let mut upstream: Value = response.json().await.unwrap_or(json!({}));
                if platform == Some(Platform::Cloudflare) {
                    if upstream.get("success").and_then(Value::as_bool) == Some(false) {
                        let message = upstream
                            .pointer("/errors/0/message")
                            .and_then(Value::as_str)
                            .unwrap_or("no result");
                        last_error = format!("cloudflare: {message}");
                        continue;
                    }
                    upstream = upstream.get("result").cloned().unwrap_or(json!({}));
                }
                if platform == Some(Platform::Google)
                    && let Some(total) = upstream
                        .get("usage")
                        .and_then(|usage| usage.get("total_input_tokens"))
                        .and_then(Value::as_i64)
                {
                    upstream["usage"] = json!({ "input_tokens": total, "output_tokens": 0 });
                }
                let (answers, usage) =
                    match validate_decision_response(platform, &row.model_id, body, &upstream) {
                        Ok(result) => result,
                        Err(error) => {
                            last_error = error;
                            continue;
                        }
                    };
                let latency = started.elapsed().as_millis() as i64;
                let _ = repository::log_decision_request(
                    state.db.pool(),
                    &row.model_id,
                    &row.platform,
                    key.as_ref().map(|(id, _, _)| *id),
                    "ok",
                    latency,
                    body.get("questions")
                        .and_then(Value::as_object)
                        .map(|m| m.len() as i64)
                        .unwrap_or(1),
                    estimate_tokens(state_text),
                    None,
                )
                .await;
                return Ok((row.model_id, row.platform, answers, usage));
            }
            Ok(response) => {
                last_error = format!("{} {}", row.platform, response.status());
            }
            Err(e) => last_error = e.to_string(),
        }
    }

    Err(last_error)
}

// ── admin: media ────────────────────────────────────────────────────────────

async fn list_media(State(state): State<AppState>) -> Response {
    let rows = state.db.list_media_models().await.unwrap_or_default();
    let keys = state.db.list_keys().await.unwrap_or_default();
    let models: Vec<Value> = rows
        .into_iter()
        .filter(|row| {
            !matches!(
                row.modality.as_str(),
                "search" | "decision" | "translation" | "summarization"
            )
        })
        .map(|row| {
            let key_count = if row.platform == "custom" {
                keys.iter().filter(|k| Some(k.id) == row.key_id).count()
            } else {
                keys.iter()
                    .filter(|k| k.platform.as_str() == row.platform)
                    .count()
            };
            json!({
                "id": row.id,
                "platform": row.platform,
                "modelId": row.model_id,
                "displayName": row.display_name,
                "modality": row.modality,
                "enabled": row.enabled != 0,
                "quotaLabel": row.quota_label,
                "keyCount": key_count,
                "isCustom": row.platform == "custom",
            })
        })
        .collect();
    Json(json!({ "models": models })).into_response()
}

async fn media_usage(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let modality = params
        .get("modality")
        .cloned()
        .unwrap_or_else(|| "image".into());
    if !matches!(
        modality.as_str(),
        "image" | "video" | "audio" | "transcription"
    ) {
        return media_error("media", StatusCode::BAD_REQUEST, "Unknown modality", None);
    }
    let rows: Vec<MediaModelRow> = state
        .db
        .list_media_models()
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|row| row.modality == modality && row.enabled != 0)
        .collect();
    let counts = repository::media_usage_counts(state.db.pool())
        .await
        .unwrap_or_default();
    let by_model = repository::media_usage_by_model(state.db.pool())
        .await
        .unwrap_or_default();

    let mut total_today = 0;
    let mut total_month = 0;
    let models: Vec<Value> = rows
        .iter()
        .map(|row| {
            let (today, month) = counts
                .iter()
                .find(|(id, _, _)| *id == row.id)
                .map(|(_, today, month)| (*today, *month))
                .or_else(|| {
                    by_model
                        .iter()
                        .find(|(platform, model, _, _)| {
                            platform == &row.platform && model == &row.model_id
                        })
                        .map(|(_, _, today, month)| (*today, *month))
                })
                .unwrap_or((0, 0));
            total_today += today;
            total_month += month;
            json!({
                "id": row.id,
                "platform": row.platform,
                "modelId": row.model_id,
                "displayName": row.display_name,
                "quotaLabel": row.quota_label,
                "requestsToday": today,
                "requestsMonth": month,
            })
        })
        .collect();

    Json(json!({
        "modality": modality,
        "models": models,
        "totalRequestsToday": total_today,
        "totalRequestsMonth": total_month,
    }))
    .into_response()
}

async fn add_custom_media(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    let Some(base_url) = body.get("baseUrl").and_then(Value::as_str) else {
        return media_error(
            "media",
            StatusCode::BAD_REQUEST,
            "baseUrl is required",
            None,
        );
    };
    let Some(model) = body.get("model").and_then(Value::as_str) else {
        return media_error("media", StatusCode::BAD_REQUEST, "model is required", None);
    };
    let modality = body
        .get("modality")
        .and_then(Value::as_str)
        .unwrap_or("image");
    if !matches!(
        modality,
        "image" | "audio" | "transcription" | "search" | "decision"
    ) {
        return media_error(
            "media",
            StatusCode::BAD_REQUEST,
            "modality must be image, audio, transcription, search or decision",
            None,
        );
    }
    let display_name = body
        .get("displayName")
        .and_then(Value::as_str)
        .unwrap_or(model);
    let label = body.get("label").and_then(Value::as_str).unwrap_or("");
    let quota_label = body.get("quotaLabel").and_then(Value::as_str).unwrap_or("");
    let api_key = body
        .get("apiKey")
        .and_then(Value::as_str)
        .unwrap_or("no-key");

    let key_id = match state
        .db
        .add_key("custom", label, api_key, Some(base_url))
        .await
    {
        Ok(id) => id,
        Err(e) => return media_error("media", StatusCode::BAD_REQUEST, e.to_string(), None),
    };
    let row_id = match repository::insert_media_model(
        state.db.pool(),
        "custom",
        model,
        display_name,
        modality,
        true,
        quota_label,
        Some(key_id),
        None,
        "custom",
    )
    .await
    {
        Ok(id) => id,
        Err(e) => {
            return media_error(
                "media",
                StatusCode::INTERNAL_SERVER_ERROR,
                e.to_string(),
                None,
            );
        }
    };

    let masked = exollmapi_core::util::mask_api_key(api_key);
    (
        StatusCode::CREATED,
        Json(json!({
            "success": true,
            "keyId": key_id,
            "modelDbId": row_id,
            "platform": "custom",
            "baseUrl": base_url,
            "model": model,
            "displayName": display_name,
            "modality": modality,
            "maskedKey": masked,
        })),
    )
        .into_response()
}

async fn update_media(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(body): Json<Value>,
) -> Response {
    let Some(enabled) = body.get("enabled").and_then(Value::as_bool) else {
        return media_error(
            "media",
            StatusCode::BAD_REQUEST,
            "enabled is required",
            None,
        );
    };
    match repository::update_media_model_enabled(state.db.pool(), id, enabled).await {
        Ok(true) => Json(json!({ "success": true })).into_response(),
        Ok(false) => media_error(
            "media",
            StatusCode::NOT_FOUND,
            "Media model not found",
            None,
        ),
        Err(e) => media_error(
            "media",
            StatusCode::INTERNAL_SERVER_ERROR,
            e.to_string(),
            None,
        ),
    }
}

async fn delete_custom_media(State(state): State<AppState>, Path(id): Path<i64>) -> Response {
    let rows = state.db.list_media_models().await.unwrap_or_default();
    let Some(row) = rows.into_iter().find(|row| row.id == id) else {
        return media_error(
            "media",
            StatusCode::NOT_FOUND,
            "Media model not found",
            None,
        );
    };
    if row.platform != "custom" {
        return media_error(
            "media",
            StatusCode::BAD_REQUEST,
            "Only custom media models can be deleted",
            None,
        );
    }
    let _ = repository::delete_media_model(state.db.pool(), id).await;
    if let Some(key_id) = row.key_id {
        let refs = repository::count_key_references(state.db.pool(), key_id)
            .await
            .unwrap_or(1);
        if refs == 0 {
            let _ = state.db.delete_key(&key_id.to_string()).await;
        }
    }
    Json(json!({ "success": true })).into_response()
}

// ── admin: embeddings ───────────────────────────────────────────────────────

async fn list_embeddings(State(state): State<AppState>) -> Response {
    let rows = state.db.list_embedding_models().await.unwrap_or_default();
    let keys = state.db.list_keys().await.unwrap_or_default();
    let default_family = repository::get_setting(state.db.pool(), "embeddings_default_family")
        .await
        .ok()
        .flatten();

    let mut families: Vec<(String, Vec<EmbeddingModelRow>)> = Vec::new();
    for row in rows {
        match families
            .iter_mut()
            .find(|(family, _)| family == &row.family)
        {
            Some((_, items)) => items.push(row),
            None => families.push((row.family.clone(), vec![row])),
        }
    }
    let first_family = families.first().map(|(f, _)| f.clone());
    let default_family = default_family.or(first_family);

    let data: Vec<Value> = families
        .iter()
        .map(|(family, items)| {
            let first = &items[0];
            let providers: Vec<Value> = items
                .iter()
                .map(|row| {
                    let key_count = if row.platform == "custom" {
                        keys.iter().filter(|k| Some(k.id) == row.key_id).count()
                    } else {
                        keys.iter()
                            .filter(|k| k.platform.as_str() == row.platform)
                            .count()
                    };
                    json!({
                        "id": row.id,
                        "platform": row.platform,
                        "modelId": row.model_id,
                        "displayName": row.display_name,
                        "priority": row.priority,
                        "enabled": row.enabled != 0,
                        "quotaLabel": row.quota_label,
                        "rpmLimit": row.rpm_limit,
                        "rpdLimit": row.rpd_limit,
                        "tpmLimit": row.tpm_limit,
                        "tpdLimit": row.tpd_limit,
                        "keyCount": key_count,
                        "isCustom": row.platform == "custom",
                        "inputType": row.input_type,
                    })
                })
                .collect();
            json!({
                "family": family,
                "dimensions": first.dimensions,
                "maxInputTokens": first.max_input_tokens,
                "isDefault": Some(family.clone()) == default_family,
                "providers": providers,
            })
        })
        .collect();

    Json(json!({ "defaultFamily": default_family, "families": data })).into_response()
}

async fn embedding_usage(State(state): State<AppState>) -> Response {
    let rows = state.db.list_embedding_models().await.unwrap_or_default();
    let counts = repository::embedding_usage_counts(state.db.pool())
        .await
        .unwrap_or_default();

    let mut families: Vec<(String, Vec<EmbeddingModelRow>)> = Vec::new();
    for row in rows {
        match families
            .iter_mut()
            .find(|(family, _)| family == &row.family)
        {
            Some((_, items)) => items.push(row),
            None => families.push((row.family.clone(), vec![row])),
        }
    }

    let mut total_today = 0;
    let mut total_month = 0;
    let data: Vec<Value> = families
        .iter()
        .map(|(family, items)| {
            let mut today = 0;
            let mut month = 0;
            for row in items {
                if let Some((_, _, t, m)) = counts.iter().find(|(platform, model, _, _)| {
                    platform == &row.platform && model == &row.model_id
                }) {
                    today += t;
                    month += m;
                }
            }
            total_today += today;
            total_month += month;
            json!({
                "family": family,
                "requestsToday": today,
                "tokensMonth": 0,
                "platform": items.first().map(|r| r.platform.clone()),
                "quotaLabel": items.first().map(|r| r.quota_label.clone()),
            })
        })
        .collect();

    Json(json!({
        "families": data,
        "totalRequestsToday": total_today,
        "totalRequestsMonth": total_month,
        "totalTokensMonth": 0,
    }))
    .into_response()
}

async fn add_custom_embedding(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    let Some(base_url) = body.get("baseUrl").and_then(Value::as_str) else {
        return media_error(
            "embedding",
            StatusCode::BAD_REQUEST,
            "baseUrl is required",
            None,
        );
    };
    let Some(model) = body.get("model").and_then(Value::as_str) else {
        return media_error(
            "embedding",
            StatusCode::BAD_REQUEST,
            "model is required",
            None,
        );
    };
    let api_key = body
        .get("apiKey")
        .and_then(Value::as_str)
        .unwrap_or("no-key");
    let display_name = body
        .get("displayName")
        .and_then(Value::as_str)
        .unwrap_or(model);
    let family = body.get("family").and_then(Value::as_str).unwrap_or(model);
    let label = body.get("label").and_then(Value::as_str).unwrap_or("");
    let quota_label = body.get("quotaLabel").and_then(Value::as_str).unwrap_or("");
    let input_type = body.get("inputType").and_then(Value::as_str);

    let client = media_client();
    let probe_url = format!("{}/embeddings", base_url.trim_end_matches('/'));
    let mut probe = client
        .post(&probe_url)
        .json(&json!({ "model": model, "input": "probe" }));
    if api_key != "no-key" {
        probe = probe.bearer_auth(api_key);
    }
    let dimensions = match probe.send().await {
        Ok(response) if response.status().is_success() => match response.json::<Value>().await {
            Ok(upstream) => upstream
                .pointer("/data/0/embedding")
                .and_then(Value::as_array)
                .map(|v| v.len() as i64)
                .unwrap_or(0),
            Err(e) => {
                return media_error("embedding", StatusCode::BAD_REQUEST, e.to_string(), None);
            }
        },
        Ok(response) => {
            return media_error(
                "embedding",
                StatusCode::BAD_REQUEST,
                format!("probe failed with status {}", response.status()),
                None,
            );
        }
        Err(e) => return media_error("embedding", StatusCode::BAD_REQUEST, e.to_string(), None),
    };
    if dimensions <= 0 {
        return media_error(
            "embedding",
            StatusCode::BAD_REQUEST,
            "could not determine embedding dimensions",
            None,
        );
    }

    let key_id = match state
        .db
        .add_key("custom", label, api_key, Some(base_url))
        .await
    {
        Ok(id) => id,
        Err(e) => return media_error("embedding", StatusCode::BAD_REQUEST, e.to_string(), None),
    };

    let row_id = match repository::insert_embedding_model(
        state.db.pool(),
        family,
        "custom",
        model,
        display_name,
        dimensions,
        body.get("maxInputTokens").and_then(Value::as_i64),
        true,
        quota_label,
        Some(key_id),
        body.get("rpmLimit").and_then(Value::as_i64),
        body.get("rpdLimit").and_then(Value::as_i64),
        body.get("tpmLimit").and_then(Value::as_i64),
        body.get("tpdLimit").and_then(Value::as_i64),
        input_type,
        "custom",
    )
    .await
    {
        Ok(id) => id,
        Err(e) => {
            return media_error(
                "embedding",
                StatusCode::INTERNAL_SERVER_ERROR,
                e.to_string(),
                None,
            );
        }
    };

    (
        StatusCode::CREATED,
        Json(json!({
            "success": true,
            "keyId": key_id,
            "modelDbId": row_id,
            "platform": "custom",
            "baseUrl": base_url,
            "model": model,
            "displayName": display_name,
            "family": family,
            "dimensions": dimensions,
            "inputType": input_type,
            "maskedKey": exollmapi_core::util::mask_api_key(api_key),
        })),
    )
        .into_response()
}

async fn update_embeddings(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    if let Some(family) = body.get("defaultFamily").and_then(Value::as_str) {
        if let Err(e) =
            repository::set_setting(state.db.pool(), "embeddings_default_family", family).await
        {
            return media_error(
                "embedding",
                StatusCode::INTERNAL_SERVER_ERROR,
                e.to_string(),
                None,
            );
        }
    }
    if let Some(providers) = body.get("providers").and_then(Value::as_array) {
        for provider in providers {
            let Some(id) = provider.get("id").and_then(Value::as_i64) else {
                continue;
            };
            let _ = repository::update_embedding_model(
                state.db.pool(),
                id,
                provider.get("priority").and_then(Value::as_i64),
                provider.get("enabled").and_then(Value::as_bool),
            )
            .await;
        }
    }
    Json(json!({ "success": true })).into_response()
}

async fn delete_custom_embedding(State(state): State<AppState>, Path(id): Path<i64>) -> Response {
    let rows = state.db.list_embedding_models().await.unwrap_or_default();
    let Some(row) = rows.iter().find(|row| row.id == id).cloned() else {
        return media_error(
            "embedding",
            StatusCode::NOT_FOUND,
            "Embedding model not found",
            None,
        );
    };
    if row.platform != "custom" {
        return media_error(
            "embedding",
            StatusCode::BAD_REQUEST,
            "Only custom embedding models can be deleted",
            None,
        );
    }
    let _ = repository::delete_embedding_model(state.db.pool(), id).await;
    if let Some(key_id) = row.key_id {
        let refs = repository::count_key_references(state.db.pool(), key_id)
            .await
            .unwrap_or(1);
        if refs == 0 {
            let _ = state.db.delete_key(&key_id.to_string()).await;
        }
    }

    let default_family = repository::get_setting(state.db.pool(), "embeddings_default_family")
        .await
        .ok()
        .flatten();
    if default_family.as_deref() == Some(row.family.as_str()) {
        let remaining = state.db.list_embedding_models().await.unwrap_or_default();
        if let Some(next) = remaining.first() {
            let _ =
                repository::set_setting(state.db.pool(), "embeddings_default_family", &next.family)
                    .await;
        }
    }

    Json(json!({ "success": true })).into_response()
}

// ── admin: decisions ────────────────────────────────────────────────────────

async fn decision_rows(state: &AppState) -> Vec<MediaModelRow> {
    state
        .db
        .list_media_models()
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|row| row.modality == "decision")
        .collect()
}

fn decision_view(row: &MediaModelRow, key_count: i64, healthy_count: i64, month: i64) -> Value {
    json!({
        "id": row.id,
        "platform": row.platform,
        "modelId": row.model_id,
        "displayName": row.display_name,
        "priority": row.priority,
        "enabled": row.enabled != 0,
        "quotaLabel": row.quota_label,
        "contextWindow": 0,
        "keyCount": key_count,
        "healthyKeyCount": healthy_count,
        "decisionsThisMonth": month,
    })
}

async fn list_decision_models(State(state): State<AppState>) -> Response {
    let rows = decision_rows(&state).await;
    let keys = state.db.list_keys().await.unwrap_or_default();
    let month = repository::decision_month_counts(state.db.pool())
        .await
        .unwrap_or_default();

    let data: Vec<Value> = rows
        .iter()
        .map(|row| {
            let own: Vec<_> = keys
                .iter()
                .filter(|k| {
                    if row.platform == "custom" {
                        Some(k.id) == row.key_id
                    } else {
                        k.platform.as_str() == row.platform
                    }
                })
                .collect();
            let healthy = own
                .iter()
                .filter(|k| matches!(k.status, KeyStatus::Healthy | KeyStatus::Unknown))
                .count() as i64;
            let count = month
                .iter()
                .find(|(model, _)| model == &row.model_id)
                .map(|(_, n)| *n)
                .unwrap_or(0);
            decision_view(row, own.len() as i64, healthy, count)
        })
        .collect();
    Json(Value::Array(data)).into_response()
}

async fn patch_decision_model(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(body): Json<Value>,
) -> Response {
    let Some(enabled) = body.get("enabled").and_then(Value::as_bool) else {
        return media_error(
            "decision",
            StatusCode::BAD_REQUEST,
            "enabled is required",
            None,
        );
    };
    match repository::update_media_model_enabled(state.db.pool(), id, enabled).await {
        Ok(true) => {}
        Ok(false) => {
            return media_error(
                "decision",
                StatusCode::NOT_FOUND,
                "Decision model not found",
                None,
            );
        }
        Err(e) => {
            return media_error(
                "decision",
                StatusCode::INTERNAL_SERVER_ERROR,
                e.to_string(),
                None,
            );
        }
    }
    let rows = decision_rows(&state).await;
    match rows.into_iter().find(|row| row.id == id) {
        Some(row) => Json(decision_view(&row, 0, 0, 0)).into_response(),
        None => media_error(
            "decision",
            StatusCode::NOT_FOUND,
            "Decision model not found",
            None,
        ),
    }
}

async fn test_decision_model(State(state): State<AppState>, Path(id): Path<i64>) -> Response {
    let rows = decision_rows(&state).await;
    let Some(row) = rows.into_iter().find(|row| row.id == id) else {
        return media_error(
            "decision",
            StatusCode::NOT_FOUND,
            "Decision model not found",
            None,
        );
    };
    let body = json!({
        "model": row.model_id,
        "state": "The user said: I love this product, it is amazing!",
        "questions": {
            "q": {
                "type": "choice",
                "instructions": "Is the sentiment positive?",
                "options": ["yes", "no"]
            }
        }
    });
    let started = Instant::now();
    match run_decision(
        &state,
        Some(&row.model_id),
        body["state"].as_str().unwrap(),
        &body,
    )
    .await
    {
        Ok((model_id, platform, answers, _)) => Json(json!({
            "success": true,
            "model": model_id,
            "provider": platform,
            "latencyMs": started.elapsed().as_millis() as i64,
            "answer": answers.get("q").cloned().unwrap_or(answers),
        }))
        .into_response(),
        Err(e) => media_error("decision", StatusCode::BAD_GATEWAY, e, None),
    }
}

async fn try_decision(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    let Some(state_text) = body.get("state").and_then(Value::as_str) else {
        return media_error(
            "decision",
            StatusCode::BAD_REQUEST,
            "state is required",
            None,
        );
    };
    let Some(question) = body.get("question").and_then(Value::as_str) else {
        return media_error(
            "decision",
            StatusCode::BAD_REQUEST,
            "question is required",
            None,
        );
    };
    let options = body.get("options").cloned().unwrap_or(json!([]));
    let decision_body = json!({
        "model": body.get("model").cloned().unwrap_or(json!("auto")),
        "state": state_text,
        "questions": {
            "q": {
                "type": "choice",
                "instructions": question,
                "options": options,
            }
        }
    });
    match run_decision(
        &state,
        body.get("model").and_then(Value::as_str),
        state_text,
        &decision_body,
    )
    .await
    {
        Ok((model_id, platform, answers, usage)) => Json(json!({
            "model": model_id,
            "provider": platform,
            "answers": answers,
            "usage": usage,
        }))
        .into_response(),
        Err(e) => media_error("decision", StatusCode::BAD_GATEWAY, e, None),
    }
}

// ── v1 decision models listing ──────────────────────────────────────────────

async fn v1_decision_models(State(state): State<AppState>) -> Response {
    let rows = decision_rows(&state).await;
    let keys = state.db.list_keys().await.unwrap_or_default();
    let data: Vec<Value> = rows
        .iter()
        .map(|row| {
            let available = row.enabled != 0
                && (keys.iter().any(|k| {
                    k.platform.as_str() == row.platform
                        && k.enabled
                        && matches!(k.status, KeyStatus::Healthy | KeyStatus::Unknown)
                }) || state
                    .providers
                    .get(&row.platform)
                    .map(|d| d.keyless)
                    .unwrap_or(false));
            json!({
                "id": row.model_id,
                "object": "decision_model",
                "provider": row.platform,
                "name": row.display_name,
                "context_window": 0,
                "available": available,
            })
        })
        .collect();
    Json(json!({ "object": "list", "data": data })).into_response()
}

// Keep ChatCompletionRequest referenced for future adapter work.
#[allow(dead_code)]
fn _chat_type_check(_: ChatCompletionRequest) {}

#[cfg(test)]
mod adapter_tests {
    use super::*;

    #[tokio::test]
    async fn speechflow_rejects_invalid_credentials_and_options_before_network() {
        let audio = Bytes::from_static(b"audio");
        let err = speechflow_transcription(
            None,
            "speechflow-asr",
            "clip.wav",
            &audio,
            Some("en"),
            None,
            None,
            "json",
        )
        .await
        .unwrap_err();
        assert!(err.contains("keyId:keySecret"));

        let err = speechflow_transcription(
            Some("id:secret"),
            "other-model",
            "clip.wav",
            &audio,
            Some("en"),
            None,
            None,
            "json",
        )
        .await
        .unwrap_err();
        assert!(err.contains("Unsupported SpeechFlow"));
    }

    #[tokio::test]
    async fn aihorde_rejects_unlisted_models_and_unsupported_image_shapes() {
        let client = media_client();
        assert!(
            aihorde_image(&client, "unlisted-model", "test", 1, None)
                .await
                .unwrap_err()
                .contains("supported route")
        );
        assert!(
            aihorde_image(&client, "stable_diffusion", "test", 2, None)
                .await
                .unwrap_err()
                .contains("one 512x512")
        );
        assert!(
            aihorde_image(&client, "stable_diffusion", "test", 1, Some("1024x1024"))
                .await
                .unwrap_err()
                .contains("one 512x512")
        );
    }

    #[test]
    fn vtt_is_only_enabled_for_models_that_advertise_native_subtitles() {
        assert!(supports_native_vtt(Some(r#"{"subtitleFormats":["vtt"]}"#)));
        assert!(!supports_native_vtt(Some(
            r#"{"subtitleFormats":["text"]}"#
        )));
        assert!(!supports_native_vtt(Some("not json")));
        assert!(!supports_native_vtt(None));
    }

    #[test]
    fn mp3_validator_requires_two_complete_mpeg_layer_three_frames() {
        let frame = [0xff, 0xfb, 0x90, 0x64]; // MPEG-1 Layer III, 128 kbps, 44.1 kHz.
        let mut audio = vec![0u8; 417 * 2];
        audio[0..4].copy_from_slice(&frame);
        audio[417..421].copy_from_slice(&frame);
        assert!(valid_mp3(&audio));
        audio.truncate(500);
        assert!(!valid_mp3(&audio));
        assert!(!valid_mp3(b"not audio"));
    }

    #[test]
    fn freetts_only_accepts_native_neural_voice_names() {
        assert!(valid_freetts_voice("en-US-JennyNeural"));
        assert!(valid_freetts_voice("zh-CN-XiaoxiaoNeural"));
        assert!(!valid_freetts_voice("EN-US-JennyNeural"));
        assert!(!valid_freetts_voice("en-US-Jenny-ExtraNeural"));
    }

    #[test]
    fn image_normalization_decodes_and_reencodes_bounded_png() {
        let image = image::DynamicImage::ImageRgb8(image::ImageBuffer::from_pixel(
            2,
            3,
            image::Rgb([120, 80, 40]),
        ));
        let mut encoded = std::io::Cursor::new(Vec::new());
        image
            .write_to(&mut encoded, image::ImageFormat::Jpeg)
            .unwrap();
        let normalized = normalize_image_png(&encoded.into_inner()).unwrap();
        assert_eq!(&normalized[0..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
        let decoded = image::load_from_memory(&normalized).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (2, 3));
    }

    #[tokio::test]
    async fn cartesia_transcription_validates_before_network() {
        let client = reqwest::Client::new();
        let audio = Bytes::from_static(&[0u8; 4]);

        let missing_key = cartesia_transcription(
            &client,
            None,
            "ink-whisper",
            "a.wav",
            &audio,
            None,
            None,
            None,
            "json",
        )
        .await
        .unwrap_err();
        assert!(missing_key.contains("API key"));

        let ink2 = cartesia_transcription(
            &client,
            Some("key"),
            "ink-2",
            "a.wav",
            &audio,
            None,
            None,
            None,
            "json",
        )
        .await
        .unwrap_err();
        assert!(ink2.contains("PCM16 WAV"));

        let bad_language = cartesia_transcription(
            &client,
            Some("key"),
            "ink-whisper",
            "a.wav",
            &audio,
            Some("english"),
            None,
            None,
            "json",
        )
        .await
        .unwrap_err();
        assert!(bad_language.contains("two-letter"));

        let prompt = cartesia_transcription(
            &client,
            Some("key"),
            "ink-whisper",
            "a.wav",
            &audio,
            None,
            Some("hint"),
            None,
            "json",
        )
        .await
        .unwrap_err();
        assert!(prompt.contains("does not support prompts"));
    }

    #[test]
    fn varosity_output_urls_are_allowlisted() {
        for allowed in [
            "https://nkluppgbrrxbfkaktnks.supabase.co/storage/v1/object/public/varosity-assets/a.png",
            "https://v3.fal.media/files/x/a.png",
            "https://v12b.fal.media/files/x/a.png",
        ] {
            let url = reqwest::Url::parse(allowed).unwrap();
            assert!(varosity_output_allowed(&url), "{allowed} should be allowed");
        }
        for denied in [
            "http://nkluppgbrrxbfkaktnks.supabase.co/storage/v1/object/public/varosity-assets/a.png",
            "https://nkluppgbrrxbfkaktnks.supabase.co/storage/v1/object/private/varosity-assets/a.png",
            "https://evil.fal.media/files/x/a.png",
            "https://v3.fal.media/other/a.png",
            "https://user:pass@v3.fal.media/files/x/a.png",
            "https://v3.fal.media/files/x/a.png#frag",
        ] {
            let url = reqwest::Url::parse(denied).unwrap();
            assert!(!varosity_output_allowed(&url), "{denied} should be denied");
        }
    }

    #[tokio::test]
    async fn xkiro_image_validates_before_network() {
        let client = reqwest::Client::new();
        let wrong_model = xkiro_image(&client, Some("key"), "other", "prompt", 1, None)
            .await
            .unwrap_err();
        assert!(wrong_model.contains("supported route"));
        let missing_key = xkiro_image(
            &client,
            None,
            "sensenova/sensenova-u1.5-lite",
            "prompt",
            1,
            None,
        )
        .await
        .unwrap_err();
        assert!(missing_key.contains("key required"));
    }

    #[test]
    fn rime_pcm_rejects_malformed_and_resamples_valid_wav() {
        assert!(rime_pcm(b"not wav").is_err());
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&36u32.to_le_bytes());
        wav.extend_from_slice(b"WAVE");
        wav.extend_from_slice(b"fmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&16_000u32.to_le_bytes());
        wav.extend_from_slice(&32_000u32.to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&4u32.to_le_bytes());
        wav.extend_from_slice(&[0, 0, 0, 112]);
        let pcm = rime_pcm(&wav).unwrap();
        assert_eq!(pcm.len(), 4);
    }

    #[test]
    fn public_video_urls_reject_private_hosts() {
        for allowed in ["https://cdn.example.com/v.mp4", "https://8.8.8.8/v.mp4"] {
            assert!(safe_public_https_url(
                &reqwest::Url::parse(allowed).unwrap()
            ));
        }
        for denied in [
            "http://cdn.example.com/v.mp4",
            "https://localhost/v.mp4",
            "https://127.0.0.1/v.mp4",
            "https://10.0.0.1/v.mp4",
            "https://192.168.1.1/v.mp4",
            "https://169.254.169.254/latest/meta-data",
            "https://[::1]/v.mp4",
            "https://user:pass@cdn.example.com/v.mp4",
        ] {
            assert!(
                !safe_public_https_url(&reqwest::Url::parse(denied).unwrap()),
                "{denied} should be denied"
            );
        }
    }

    #[tokio::test]
    async fn novai_video_validates_before_network() {
        let client = reqwest::Client::new();
        let wrong_model = novai_video(
            &client,
            Some("key"),
            "other",
            "p",
            None,
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap_err();
        assert!(wrong_model.contains("CogVideoX"));
        let bad_duration = novai_video(
            &client,
            Some("key"),
            "cogvideox-flash",
            "p",
            Some(10),
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap_err();
        assert!(bad_duration.contains("five-second"));
    }

    #[tokio::test]
    async fn varosity_video_validates_before_network() {
        let client = reqwest::Client::new();
        let wrong_model = varosity_video(
            &client,
            Some("key"),
            "other",
            "p",
            None,
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap_err();
        assert!(wrong_model.contains("tested route"));
        let bad_duration = varosity_video(
            &client,
            Some("key"),
            "grok-imagine-video",
            "p",
            Some(5),
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap_err();
        assert!(bad_duration.contains("one-second"));
    }

    #[test]
    fn decision_payloads_match_native_platform_shapes() {
        let body = json!({
            "state": "Positive review",
            "questions": {
                "answer": {
                    "type": "noul",
                    "instructions": "Is this positive?",
                    "criteria": "Use the review"
                }
            }
        });
        let silvr = decision_payload(
            Some(Platform::Silvr),
            "gemini-decision-1",
            "Positive review",
            &body,
        )
        .unwrap();
        assert_eq!(silvr["input"], "Positive review");
        assert_eq!(silvr["questions"][0]["type"], "predicate");

        let halx =
            decision_payload(Some(Platform::Halx), "THX-01", "Positive review", &body).unwrap();
        assert!(halx["questions"]["answer"].get("question").is_some());

        let aisense =
            decision_payload(Some(Platform::Aisense), "clef", "Positive review", &body).unwrap();
        assert_eq!(aisense["state"]["message"], "Positive review");

        let classifier = decision_payload(
            Some(Platform::Classifierdev),
            "jev-latest",
            "Positive review",
            &body,
        )
        .unwrap();
        assert_eq!(classifier["share_data"], false);
    }

    #[test]
    fn custom_decision_answers_are_validated_per_question() {
        let choice = json!({
            "type": "choice",
            "instructions": "Choose",
            "criteria": { "yes": null, "no": null }
        });
        let answer = custom_decision_answer(
            "answer",
            &choice,
            &json!({
                "decision": "yes",
                "confidence": 0.9,
                "reasoning": "clear"
            }),
        )
        .unwrap();
        assert_eq!(answer["choice"], "yes");
        assert_eq!(answer["confidence"], 0.9);

        let invalid = custom_decision_answer(
            "answer",
            &choice,
            &json!({ "decision": "maybe", "confidence": 0.8 }),
        );
        assert!(invalid.unwrap_err().contains("not one of its options"));
    }
}
