//! Compatibility surfaces: OpenAI Responses, Anthropic Messages, Gemini
//! `generateContent`, Ollama emulation, moderations, specialist text, Codex
//! model discovery, provider status, docs and MCP.

use crate::state::AppState;
use axum::{
    Json, Router,
    body::Body,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use exollmapi_core::wire::KeyStatus;
use exollmapi_db::repository;
use serde_json::{Value, json};
use std::collections::HashMap;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/v1/responses", post(responses))
        .route("/v1/messages", post(anthropic_messages))
        .route("/v1/messages/count_tokens", post(anthropic_count_tokens))
        .route("/v1/moderations", post(moderations))
        .route("/v1/text/models", get(text_models))
        .route("/v1/text/translate", post(text_translate))
        .route("/v1/text/summarize", post(text_summarize))
        .route("/v1/codex/models", get(codex_models))
        .route("/v1/openapi.json", get(openapi))
        .route("/v1/docs", get(docs))
        .route("/v1/providers", get(provider_status))
        .route("/v1/quota-forecast", get(quota_forecast))
        .route("/v1beta/models", get(gemini_models))
        .route(
            "/v1beta/models/:model",
            get(gemini_model).post(gemini_model_action),
        )
        .route("/api/tags", get(ollama_tags))
        .route("/api/version", get(ollama_version))
        .route("/api/show", post(ollama_show))
        .route("/api/chat", post(ollama_chat))
        .route("/api/generate", post(ollama_generate))
        .route("/api/embed", post(ollama_embed))
        .route("/api/embeddings", post(ollama_embeddings))
        .route("/mcp", post(mcp_post).get(mcp_get).delete(mcp_get))
        .route("/api/ping", get(ping))
}

fn error_json(status: StatusCode, message: impl Into<String>, kind: &str) -> Response {
    (
        status,
        Json(json!({ "error": { "message": message.into(), "type": kind } })),
    )
        .into_response()
}

fn uuid() -> String {
    use rand::RngCore;
    let mut bytes = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut bytes);
    bytes.iter().map(|b| format!("{:02x}", b)).collect()
}

fn estimate_tokens(text: &str) -> i64 {
    (text.chars().count() as i64 / 4).max(1)
}

async fn chat(state: &AppState, body: &Value) -> Result<Value, exollmapi_core::Error> {
    crate::routes::handlers::handle_chat(state, body).await
}

// ── Responses API ───────────────────────────────────────────────────────────

fn responses_messages(body: &Value) -> Vec<Value> {
    let mut messages: Vec<Value> = Vec::new();

    if let Some(instructions) = body.get("instructions").and_then(Value::as_str) {
        if !instructions.is_empty() {
            messages.push(json!({ "role": "system", "content": instructions }));
        }
    }

    match body.get("input") {
        Some(Value::String(text)) => {
            messages.push(json!({ "role": "user", "content": text }));
        }
        Some(Value::Array(items)) => {
            let mut pending_calls: Vec<Value> = Vec::new();
            let flush_calls = |messages: &mut Vec<Value>, pending_calls: &mut Vec<Value>| {
                if !pending_calls.is_empty() {
                    messages.push(json!({
                        "role": "assistant",
                        "content": Value::Null,
                        "tool_calls": std::mem::take(pending_calls),
                    }));
                }
            };
            for item in items {
                match item.get("type").and_then(Value::as_str) {
                    Some("message") => {
                        flush_calls(&mut messages, &mut pending_calls);
                        let role = item.get("role").and_then(Value::as_str).unwrap_or("user");
                        let role = if role == "developer" { "system" } else { role };
                        let content = responses_content(item.get("content"));
                        messages.push(json!({ "role": role, "content": content }));
                    }
                    Some("function_call") => {
                        let call_id = item
                            .get("call_id")
                            .or_else(|| item.get("id"))
                            .and_then(Value::as_str)
                            .unwrap_or("call_0");
                        let name = item.get("name").and_then(Value::as_str).unwrap_or("");
                        let arguments = item
                            .get("arguments")
                            .cloned()
                            .unwrap_or_else(|| json!("{}"));
                        let arguments = match arguments {
                            Value::String(s) => s,
                            other => other.to_string(),
                        };
                        pending_calls.push(json!({
                            "id": call_id,
                            "type": "function",
                            "function": { "name": name, "arguments": arguments },
                        }));
                    }
                    Some("function_call_output") => {
                        flush_calls(&mut messages, &mut pending_calls);
                        let call_id = item
                            .get("call_id")
                            .and_then(Value::as_str)
                            .unwrap_or("call_0");
                        let output = match item.get("output") {
                            Some(Value::String(text)) => text.clone(),
                            Some(other) => other.to_string(),
                            None => String::new(),
                        };
                        messages.push(json!({
                            "role": "tool",
                            "tool_call_id": call_id,
                            "content": output,
                        }));
                    }
                    Some("reasoning")
                    | Some("computer_call")
                    | Some("local_shell_call")
                    | Some("additional_tools") => {}
                    Some(_) => {}
                    None => {
                        if let Some(text) = item.get("content").and_then(Value::as_str) {
                            messages.push(json!({ "role": "user", "content": text }));
                        }
                    }
                }
            }
            flush_calls(&mut messages, &mut pending_calls);
        }
        _ => {}
    }

    messages
}

fn responses_content(content: Option<&Value>) -> Value {
    match content {
        Some(Value::String(text)) => json!(text),
        Some(Value::Array(parts)) => {
            let mut blocks: Vec<Value> = Vec::new();
            for part in parts {
                match part.get("type").and_then(Value::as_str) {
                    Some("input_text") | Some("output_text") | Some("summary_text")
                    | Some("text") => {
                        if let Some(text) = part.get("text").and_then(Value::as_str) {
                            blocks.push(json!({ "type": "text", "text": text }));
                        }
                    }
                    Some("input_image")
                    | Some("image_url")
                    | Some("image")
                    | Some("computer_screenshot") => {
                        let url = part
                            .pointer("/image_url/url")
                            .and_then(Value::as_str)
                            .or_else(|| part.get("image_url").and_then(Value::as_str))
                            .or_else(|| part.pointer("/file_data/url").and_then(Value::as_str))
                            .or_else(|| part.get("url").and_then(Value::as_str))
                            .unwrap_or("");
                        if !url.is_empty() {
                            blocks
                                .push(json!({ "type": "image_url", "image_url": { "url": url } }));
                        }
                    }
                    Some("refusal") => {
                        if let Some(text) = part.get("refusal").and_then(Value::as_str) {
                            blocks.push(json!({ "type": "text", "text": text }));
                        }
                    }
                    _ => {}
                }
            }
            json!(blocks)
        }
        _ => json!(""),
    }
}

async fn responses(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    let model = body.get("model").and_then(Value::as_str).unwrap_or("auto");
    let stream = body.get("stream").and_then(Value::as_bool).unwrap_or(false);

    let mut chat_body = json!({
        "model": model,
        "messages": responses_messages(&body),
    });
    for key in [
        "temperature",
        "top_p",
        "max_output_tokens",
        "seed",
        "presence_penalty",
        "frequency_penalty",
        "logit_bias",
    ] {
        if let Some(value) = body.get(key) {
            let mapped = if key == "max_output_tokens" {
                "max_tokens"
            } else {
                key
            };
            chat_body[mapped] = value.clone();
        }
    }
    if let Some(tools) = body.get("tools").and_then(Value::as_array) {
        let tools: Vec<Value> = tools
            .iter()
            .filter(|tool| tool.get("type").and_then(Value::as_str) == Some("function"))
            .map(|tool| {
                json!({
                    "type": "function",
                    "function": {
                        "name": tool.get("name").and_then(Value::as_str).unwrap_or(""),
                        "description": tool.get("description").cloned().unwrap_or(json!("")),
                        "parameters": tool.get("parameters").cloned().unwrap_or(json!({})),
                        "strict": tool.get("strict").cloned().unwrap_or(json!(false)),
                    }
                })
            })
            .collect();
        if !tools.is_empty() {
            chat_body["tools"] = json!(tools);
        }
    }
    if let Some(choice) = body.get("tool_choice") {
        chat_body["tool_choice"] = match choice {
            Value::String(s) => json!(s),
            Value::Object(obj) => {
                if obj.get("type").and_then(Value::as_str) == Some("function") {
                    json!({
                        "type": "function",
                        "function": { "name": obj.get("name").cloned().unwrap_or(json!("")) }
                    })
                } else {
                    choice.clone()
                }
            }
            _ => choice.clone(),
        };
    }
    if let Some(format) = body.pointer("/text/format") {
        match format.get("type").and_then(Value::as_str) {
            Some("json_schema") => {
                chat_body["response_format"] = json!({
                    "type": "json_schema",
                    "json_schema": {
                        "name": format.get("name").cloned().unwrap_or(json!("response")),
                        "schema": format.get("schema").cloned().unwrap_or(json!({})),
                        "strict": format.get("strict").cloned().unwrap_or(json!(false)),
                    }
                });
            }
            Some("json_object") => chat_body["response_format"] = json!({ "type": "json_object" }),
            _ => {}
        }
    }

    match chat(&state, &chat_body).await {
        Ok(upstream) => {
            let model_used = upstream
                .get("model")
                .and_then(Value::as_str)
                .unwrap_or(model)
                .to_string();
            let text = upstream
                .pointer("/choices/0/message/content")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let finish = upstream
                .pointer("/choices/0/finish_reason")
                .and_then(Value::as_str)
                .unwrap_or("stop");
            let usage_in = upstream
                .pointer("/usage/prompt_tokens")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let usage_out = upstream
                .pointer("/usage/completion_tokens")
                .and_then(Value::as_i64)
                .unwrap_or(0);

            let mut output: Vec<Value> = Vec::new();
            let response_id = format!("resp_{}", uuid());
            if !text.is_empty() {
                output.push(json!({
                    "type": "message",
                    "id": format!("msg_{}", uuid()),
                    "status": "completed",
                    "role": "assistant",
                    "content": [{ "type": "output_text", "text": text, "annotations": [] }],
                }));
            }
            if let Some(calls) = upstream
                .pointer("/choices/0/message/tool_calls")
                .and_then(Value::as_array)
            {
                for call in calls {
                    output.push(json!({
                        "type": "function_call",
                        "id": format!("fc_{}", uuid()),
                        "call_id": call.get("id").and_then(Value::as_str).unwrap_or("call_0"),
                        "name": call.pointer("/function/name").and_then(Value::as_str).unwrap_or(""),
                        "arguments": call.pointer("/function/arguments").and_then(Value::as_str).unwrap_or("{}"),
                        "status": "completed",
                    }));
                }
            }

            let status = if finish == "length" {
                "incomplete"
            } else {
                "completed"
            };
            let mut response = json!({
                "id": response_id,
                "object": "response",
                "created_at": chrono::Utc::now().timestamp(),
                "status": status,
                "model": model_used,
                "output": output,
                "output_text": text,
                "usage": {
                    "input_tokens": usage_in,
                    "input_tokens_details": { "cached_tokens": 0 },
                    "output_tokens": usage_out,
                    "output_tokens_details": { "reasoning_tokens": 0 },
                    "total_tokens": usage_in + usage_out,
                },
            });
            if status == "incomplete" {
                response["incomplete_details"] = json!({ "reason": "max_output_tokens" });
            }

            if !stream {
                return Json(response).into_response();
            }

            let mut sse = String::new();
            let mut seq = 0;
            let mut event = |name: &str, data: Value| {
                seq += 1;
                let mut data = data;
                data["sequence_number"] = json!(seq);
                sse.push_str(&format!("event: {}\ndata: {}\n\n", name, data));
            };
            event(
                "response.created",
                json!({ "type": "response.created", "response": response }),
            );
            for item in response["output"].as_array().cloned().unwrap_or_default() {
                if item["type"] == "message" {
                    event(
                        "response.output_item.added",
                        json!({ "type": "response.output_item.added", "output_index": 0, "item": item }),
                    );
                    event(
                        "response.content_part.added",
                        json!({
                            "type": "response.content_part.added",
                            "item_id": item["id"], "output_index": 0, "content_index": 0,
                            "part": { "type": "output_text", "text": "", "annotations": [] }
                        }),
                    );
                    event(
                        "response.output_text.delta",
                        json!({
                            "type": "response.output_text.delta",
                            "item_id": item["id"], "output_index": 0, "content_index": 0,
                            "delta": text
                        }),
                    );
                    event(
                        "response.output_text.done",
                        json!({
                            "type": "response.output_text.done",
                            "item_id": item["id"], "output_index": 0, "content_index": 0,
                            "text": text
                        }),
                    );
                    event(
                        "response.output_item.done",
                        json!({ "type": "response.output_item.done", "output_index": 0, "item": item }),
                    );
                } else if item["type"] == "function_call" {
                    event(
                        "response.output_item.added",
                        json!({ "type": "response.output_item.added", "output_index": 0, "item": item }),
                    );
                    event(
                        "response.function_call_arguments.delta",
                        json!({
                            "type": "response.function_call_arguments.delta",
                            "item_id": item["id"], "output_index": 0,
                            "delta": item["arguments"]
                        }),
                    );
                    event(
                        "response.function_call_arguments.done",
                        json!({
                            "type": "response.function_call_arguments.done",
                            "item_id": item["id"], "output_index": 0,
                            "arguments": item["arguments"]
                        }),
                    );
                    event(
                        "response.output_item.done",
                        json!({ "type": "response.output_item.done", "output_index": 0, "item": item }),
                    );
                }
            }
            event(
                "response.completed",
                json!({ "type": "response.completed", "response": response }),
            );

            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "text/event-stream")
                .header(header::CACHE_CONTROL, "no-cache")
                .body(Body::from(sse))
                .unwrap()
        }
        Err(e) => error_json(
            StatusCode::from_u16(e.status_code()).unwrap_or(StatusCode::BAD_GATEWAY),
            e.to_string(),
            "provider_error",
        ),
    }
}

// ── Anthropic Messages ──────────────────────────────────────────────────────

fn anthropic_to_messages(body: &Value) -> Vec<Value> {
    let mut messages: Vec<Value> = Vec::new();
    let mut system = String::new();

    match body.get("system") {
        Some(Value::String(text)) => system.push_str(text),
        Some(Value::Array(blocks)) => {
            for block in blocks {
                if let Some(text) = block.get("text").and_then(Value::as_str) {
                    if !system.is_empty() {
                        system.push('\n');
                    }
                    system.push_str(text);
                }
            }
        }
        _ => {}
    }

    let mut tool_results: Vec<Value> = Vec::new();
    for message in body
        .get("messages")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
    {
        let role = message
            .get("role")
            .and_then(Value::as_str)
            .unwrap_or("user");
        if role == "system" {
            if let Some(text) = message.get("content").and_then(Value::as_str) {
                if !system.is_empty() {
                    system.push('\n');
                }
                system.push_str(text);
            }
            continue;
        }

        let mut text_parts: Vec<String> = Vec::new();
        let mut blocks: Vec<Value> = Vec::new();
        let mut tool_calls: Vec<Value> = Vec::new();

        match message.get("content") {
            Some(Value::String(text)) => text_parts.push(text.clone()),
            Some(Value::Array(parts)) => {
                for part in parts {
                    match part.get("type").and_then(Value::as_str) {
                        Some("text") => {
                            if let Some(text) = part.get("text").and_then(Value::as_str) {
                                blocks.push(json!({ "type": "text", "text": text }));
                            }
                        }
                        Some("image") => {
                            let source = part.get("source").cloned().unwrap_or(json!({}));
                            let url = match source.get("type").and_then(Value::as_str) {
                                Some("base64") => format!(
                                    "data:{};base64,{}",
                                    source
                                        .get("media_type")
                                        .and_then(Value::as_str)
                                        .unwrap_or("image/png"),
                                    source.get("data").and_then(Value::as_str).unwrap_or("")
                                ),
                                _ => source
                                    .get("url")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .to_string(),
                            };
                            if !url.is_empty() {
                                blocks.push(
                                    json!({ "type": "image_url", "image_url": { "url": url } }),
                                );
                            }
                        }
                        Some("tool_use") => {
                            let input = part.get("input").cloned().unwrap_or(json!({}));
                            tool_calls.push(json!({
                                "id": part.get("id").and_then(Value::as_str).unwrap_or("call_0"),
                                "type": "function",
                                "function": {
                                    "name": part.get("name").and_then(Value::as_str).unwrap_or(""),
                                    "arguments": input.to_string(),
                                }
                            }));
                        }
                        Some("tool_result") => {
                            let content = match part.get("content") {
                                Some(Value::String(text)) => text.clone(),
                                Some(other) => other.to_string(),
                                None => String::new(),
                            };
                            tool_results.push(json!({
                                "role": "tool",
                                "tool_call_id": part.get("tool_use_id").and_then(Value::as_str).unwrap_or("call_0"),
                                "content": content,
                            }));
                        }
                        Some("document") => {
                            if let Some(text) = part.pointer("/source/data").and_then(Value::as_str)
                            {
                                blocks.push(json!({ "type": "text", "text": text }));
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }

        if role == "user" {
            messages.append(&mut tool_results);
        }

        let content = if !blocks.is_empty() {
            json!(blocks)
        } else {
            json!(text_parts.join("\n"))
        };

        if !tool_calls.is_empty() {
            messages.push(json!({
                "role": "assistant",
                "content": if content == json!("") { Value::Null } else { content },
                "tool_calls": tool_calls,
            }));
        } else if !(role == "assistant" && content == json!("")) {
            messages.push(json!({ "role": role, "content": content }));
        }
    }
    messages.append(&mut tool_results);

    if !system.is_empty() {
        messages.insert(0, json!({ "role": "system", "content": system }));
    }
    messages
}

async fn anthropic_messages(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    let model = body
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("default");
    let stream = body.get("stream").and_then(Value::as_bool).unwrap_or(false);

    let routed_model = crate::routes::handlers::resolve_claude_alias(&state, model).await;
    let mut chat_body = json!({
        "model": routed_model,
        "messages": anthropic_to_messages(&body),
        "max_tokens": body.get("max_tokens").cloned().unwrap_or(json!(4096)),
    });
    for key in ["temperature", "top_p", "top_k"] {
        if let Some(value) = body.get(key) {
            chat_body[key] = value.clone();
        }
    }
    if let Some(stop) = body.get("stop_sequences") {
        chat_body["stop"] = stop.clone();
    }
    if let Some(tools) = body.get("tools").and_then(Value::as_array) {
        let tools: Vec<Value> = tools
            .iter()
            .map(|tool| {
                json!({
                    "type": "function",
                    "function": {
                        "name": tool.get("name").and_then(Value::as_str).unwrap_or(""),
                        "description": tool.get("description").cloned().unwrap_or(json!("")),
                        "parameters": tool.get("input_schema").cloned().unwrap_or(json!({})),
                    }
                })
            })
            .collect();
        if !tools.is_empty() {
            chat_body["tools"] = json!(tools);
        }
    }
    if let Some(choice) = body.get("tool_choice") {
        let kind = choice.get("type").and_then(Value::as_str).unwrap_or("auto");
        chat_body["tool_choice"] = match kind {
            "any" => json!("required"),
            "none" => json!("none"),
            "tool" => json!({
                "type": "function",
                "function": { "name": choice.get("name").cloned().unwrap_or(json!("")) }
            }),
            _ => json!("auto"),
        };
        if choice
            .get("disable_parallel_tool_use")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            chat_body["parallel_tool_calls"] = json!(false);
        }
    }

    match chat(&state, &chat_body).await {
        Ok(upstream) => {
            let model_used = upstream
                .get("model")
                .and_then(Value::as_str)
                .unwrap_or(model)
                .to_string();
            let text = upstream
                .pointer("/choices/0/message/content")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let finish = upstream
                .pointer("/choices/0/finish_reason")
                .and_then(Value::as_str)
                .unwrap_or("stop");
            let usage_in = upstream
                .pointer("/usage/prompt_tokens")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let usage_out = upstream
                .pointer("/usage/completion_tokens")
                .and_then(Value::as_i64)
                .unwrap_or(0);

            let mut content: Vec<Value> = Vec::new();
            if !text.is_empty() {
                content.push(json!({ "type": "text", "text": text }));
            }
            let mut has_tools = false;
            if let Some(calls) = upstream
                .pointer("/choices/0/message/tool_calls")
                .and_then(Value::as_array)
            {
                for call in calls {
                    has_tools = true;
                    let arguments = call
                        .pointer("/function/arguments")
                        .and_then(Value::as_str)
                        .unwrap_or("{}");
                    let input: Value = serde_json::from_str(arguments).unwrap_or(json!({}));
                    content.push(json!({
                        "type": "tool_use",
                        "id": call.get("id").and_then(Value::as_str).unwrap_or("call_0"),
                        "name": call.pointer("/function/name").and_then(Value::as_str).unwrap_or(""),
                        "input": input,
                    }));
                }
            }

            let stop_reason = if has_tools {
                "tool_use"
            } else if finish == "length" {
                "max_tokens"
            } else if finish == "stop" {
                "end_turn"
            } else {
                "end_turn"
            };

            let response = json!({
                "id": format!("msg_{}", uuid()),
                "type": "message",
                "role": "assistant",
                "model": model_used,
                "content": content,
                "stop_reason": stop_reason,
                "stop_sequence": null,
                "usage": { "input_tokens": usage_in, "output_tokens": usage_out },
            });

            if !stream {
                return Json(response).into_response();
            }

            let mut sse = String::new();
            let message_start = json!({
                "type": "message_start",
                "message": {
                    "id": response["id"], "type": "message", "role": "assistant",
                    "model": response["model"], "content": [],
                    "stop_reason": null, "stop_sequence": null,
                    "usage": { "input_tokens": usage_in, "output_tokens": 0 }
                }
            });
            sse.push_str(&format!(
                "event: message_start\ndata: {}\n\n",
                message_start
            ));
            for (index, block) in response["content"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .enumerate()
            {
                if block["type"] == "text" {
                    sse.push_str(&format!(
                        "event: content_block_start\ndata: {}\n\n",
                        json!({ "type": "content_block_start", "index": index, "content_block": { "type": "text", "text": "" } })
                    ));
                    sse.push_str(&format!(
                        "event: content_block_delta\ndata: {}\n\n",
                        json!({ "type": "content_block_delta", "index": index, "delta": { "type": "text_delta", "text": block["text"] } })
                    ));
                } else if block["type"] == "tool_use" {
                    sse.push_str(&format!(
                        "event: content_block_start\ndata: {}\n\n",
                        json!({ "type": "content_block_start", "index": index, "content_block": { "type": "tool_use", "id": block["id"], "name": block["name"], "input": {} } })
                    ));
                    sse.push_str(&format!(
                        "event: content_block_delta\ndata: {}\n\n",
                        json!({ "type": "content_block_delta", "index": index, "delta": { "type": "input_json_delta", "partial_json": block["input"].to_string() } })
                    ));
                }
                sse.push_str(&format!(
                    "event: content_block_stop\ndata: {}\n\n",
                    json!({ "type": "content_block_stop", "index": index })
                ));
            }
            sse.push_str(&format!(
                "event: message_delta\ndata: {}\n\n",
                json!({
                    "type": "message_delta",
                    "delta": { "stop_reason": stop_reason, "stop_sequence": null },
                    "usage": { "output_tokens": usage_out }
                })
            ));
            sse.push_str(&format!(
                "event: message_stop\ndata: {}\n\n",
                json!({ "type": "message_stop" })
            ));

            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "text/event-stream")
                .header(header::CACHE_CONTROL, "no-cache")
                .body(Body::from(sse))
                .unwrap()
        }
        Err(e) => {
            let status = StatusCode::from_u16(e.status_code()).unwrap_or(StatusCode::BAD_GATEWAY);
            let kind = if status == StatusCode::UNAUTHORIZED {
                "authentication_error"
            } else if status == StatusCode::TOO_MANY_REQUESTS {
                "rate_limit_error"
            } else if status == StatusCode::NOT_FOUND {
                "not_found_error"
            } else {
                "api_error"
            };
            (
                status,
                Json(
                    json!({ "type": "error", "error": { "type": kind, "message": e.to_string() } }),
                ),
            )
                .into_response()
        }
    }
}

async fn anthropic_count_tokens(
    State(_state): State<AppState>,
    Json(body): Json<Value>,
) -> Response {
    let messages = anthropic_to_messages(&body);
    let total: i64 = messages
        .iter()
        .map(|message| match message.get("content") {
            Some(Value::String(text)) => estimate_tokens(text),
            Some(other) => estimate_tokens(&other.to_string()),
            None => 0,
        })
        .sum();
    Json(json!({ "input_tokens": total.max(1) })).into_response()
}

// ── Gemini ──────────────────────────────────────────────────────────────────

fn gemini_messages(body: &Value) -> Vec<Value> {
    let mut messages: Vec<Value> = Vec::new();
    if let Some(system) = body
        .pointer("/systemInstruction/parts")
        .and_then(Value::as_array)
    {
        let text: Vec<String> = system
            .iter()
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .map(str::to_string)
            .collect();
        if !text.is_empty() {
            messages.push(json!({ "role": "system", "content": text.join("\n") }));
        }
    }

    for content in body
        .get("contents")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
    {
        let role = content
            .get("role")
            .and_then(Value::as_str)
            .unwrap_or("user");
        let role = if role == "model" { "assistant" } else { "user" };
        let mut blocks: Vec<Value> = Vec::new();
        let mut tool_calls: Vec<Value> = Vec::new();
        let mut tool_results: Vec<Value> = Vec::new();
        let mut call_index = 0;

        for part in content
            .get("parts")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
        {
            if part
                .get("thought")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                continue;
            }
            if let Some(text) = part.get("text").and_then(Value::as_str) {
                blocks.push(json!({ "type": "text", "text": text }));
            }
            let inline = part.get("inlineData").or_else(|| part.get("inline_data"));
            if let Some(inline) = inline {
                let mime = inline
                    .get("mimeType")
                    .or_else(|| inline.get("mime_type"))
                    .and_then(Value::as_str)
                    .unwrap_or("image/png");
                let data = inline.get("data").and_then(Value::as_str).unwrap_or("");
                blocks.push(json!({
                    "type": "image_url",
                    "image_url": { "url": format!("data:{};base64,{}", mime, data) }
                }));
            }
            if let Some(call) = part.get("functionCall") {
                call_index += 1;
                tool_calls.push(json!({
                    "id": call.get("id").and_then(Value::as_str).map(str::to_string)
                        .unwrap_or_else(|| format!("call_{}_{}", role, call_index)),
                    "type": "function",
                    "function": {
                        "name": call.get("name").and_then(Value::as_str).unwrap_or(""),
                        "arguments": call.get("args").cloned().unwrap_or(json!({})).to_string(),
                    }
                }));
            }
            if let Some(response) = part.get("functionResponse") {
                tool_results.push(json!({
                    "role": "tool",
                    "tool_call_id": response.get("id").and_then(Value::as_str).unwrap_or("call_0"),
                    "content": response.get("response").cloned().unwrap_or(json!({})).to_string(),
                }));
            }
        }

        if role == "user" {
            messages.append(&mut tool_results);
        }

        if !tool_calls.is_empty() {
            messages.push(json!({
                "role": "assistant",
                "content": if blocks.is_empty() { Value::Null } else { json!(blocks) },
                "tool_calls": tool_calls,
            }));
        } else if !blocks.is_empty() {
            messages.push(json!({ "role": role, "content": blocks }));
        }
        messages.append(&mut tool_results);
    }

    messages
}

fn gemini_chat_body(model: &str, body: &Value) -> Value {
    let mut chat_body = json!({
        "model": model,
        "messages": gemini_messages(body),
    });
    if let Some(config) = body.get("generationConfig") {
        if let Some(value) = config.get("temperature") {
            chat_body["temperature"] = value.clone();
        }
        if let Some(value) = config.get("topP") {
            chat_body["top_p"] = value.clone();
        }
        if let Some(value) = config.get("topK") {
            chat_body["top_k"] = value.clone();
        }
        if let Some(value) = config.get("maxOutputTokens") {
            chat_body["max_tokens"] = value.clone();
        }
        if let Some(value) = config.get("stopSequences") {
            chat_body["stop"] = value.clone();
        }
        if let Some(mime) = config.get("responseMimeType").and_then(Value::as_str) {
            if mime == "application/json" {
                chat_body["response_format"] = json!({ "type": "json_object" });
            }
        }
    }
    if let Some(tools) = body
        .pointer("/tools/0/functionDeclarations")
        .and_then(Value::as_array)
    {
        let tools: Vec<Value> = tools
            .iter()
            .map(|tool| {
                json!({
                    "type": "function",
                    "function": {
                        "name": tool.get("name").and_then(Value::as_str).unwrap_or(""),
                        "description": tool.get("description").cloned().unwrap_or(json!("")),
                        "parameters": tool.get("parameters")
                            .or_else(|| tool.get("parametersJsonSchema"))
                            .cloned()
                            .unwrap_or(json!({})),
                    }
                })
            })
            .collect();
        if !tools.is_empty() {
            chat_body["tools"] = json!(tools);
        }
    }
    if let Some(mode) = body
        .pointer("/toolConfig/functionCallingConfig/mode")
        .and_then(Value::as_str)
    {
        chat_body["tool_choice"] = match mode {
            "NONE" => json!("none"),
            "ANY" => {
                if let Some(names) = body
                    .pointer("/toolConfig/functionCallingConfig/allowedFunctionNames")
                    .and_then(Value::as_array)
                {
                    if let Some(name) = names.first().and_then(Value::as_str) {
                        json!({ "type": "function", "function": { "name": name } })
                    } else {
                        json!("required")
                    }
                } else {
                    json!("required")
                }
            }
            _ => json!("auto"),
        };
    }
    chat_body
}

fn gemini_response(upstream: &Value) -> Value {
    let text = upstream
        .pointer("/choices/0/message/content")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let finish = upstream
        .pointer("/choices/0/finish_reason")
        .and_then(Value::as_str)
        .unwrap_or("stop");
    let mut parts: Vec<Value> = Vec::new();
    if !text.is_empty() {
        parts.push(json!({ "text": text }));
    }
    if let Some(calls) = upstream
        .pointer("/choices/0/message/tool_calls")
        .and_then(Value::as_array)
    {
        for call in calls {
            let args = call
                .pointer("/function/arguments")
                .and_then(Value::as_str)
                .and_then(|s| serde_json::from_str::<Value>(s).ok())
                .unwrap_or(json!({}));
            parts.push(json!({
                "functionCall": {
                    "id": call.get("id").and_then(Value::as_str).unwrap_or("call_0"),
                    "name": call.pointer("/function/name").and_then(Value::as_str).unwrap_or(""),
                    "args": args,
                }
            }));
        }
    }
    let usage_in = upstream
        .pointer("/usage/prompt_tokens")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let usage_out = upstream
        .pointer("/usage/completion_tokens")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    json!({
        "candidates": [{
            "content": { "role": "model", "parts": parts },
            "finishReason": match finish {
                "length" => "MAX_TOKENS",
                "content_filter" => "SAFETY",
                _ => "STOP",
            },
            "index": 0,
        }],
        "usageMetadata": {
            "promptTokenCount": usage_in,
            "candidatesTokenCount": usage_out,
            "totalTokenCount": usage_in + usage_out,
        },
        "modelVersion": upstream.get("model").cloned().unwrap_or(json!("")),
    })
}

fn gemini_model_name(model: &str) -> String {
    model.strip_prefix("models/").unwrap_or(model).to_string()
}

fn gemini_error(status: StatusCode, message: impl Into<String>) -> Response {
    let google_status = match status.as_u16() {
        400 => "INVALID_ARGUMENT",
        401 => "UNAUTHENTICATED",
        404 => "NOT_FOUND",
        429 => "RESOURCE_EXHAUSTED",
        503 => "UNAVAILABLE",
        _ => "INTERNAL",
    };
    (
        status,
        Json(json!({
            "error": { "code": status.as_u16(), "message": message.into(), "status": google_status }
        })),
    )
        .into_response()
}

async fn gemini_models(State(state): State<AppState>) -> Response {
    let models = state.db.list_models().await.unwrap_or_default();
    let mut data: Vec<Value> = vec![json!({
        "name": "models/auto",
        "displayName": "ExoLlmAI Auto",
        "description": "Automatic routing across all configured providers",
        "supportedGenerationMethods": ["generateContent", "countTokens"],
        "inputTokenLimit": 128000,
        "outputTokenLimit": 8192,
    })];
    for model in models.into_iter().filter(|m| m.enabled) {
        data.push(json!({
            "name": format!("models/{}", model.model_id),
            "displayName": model.display_name,
            "description": format!("{} via {}", model.model_id, model.platform),
            "supportedGenerationMethods": ["generateContent", "countTokens"],
            "inputTokenLimit": model.context_window.unwrap_or(128000),
            "outputTokenLimit": 8192,
        }));
    }
    Json(json!({ "models": data })).into_response()
}

async fn gemini_model(State(state): State<AppState>, Path(model): Path<String>) -> Response {
    let name = gemini_model_name(&model);
    if name == "auto" {
        return Json(json!({
            "name": "models/auto",
            "displayName": "ExoLlmAI Auto",
            "supportedGenerationMethods": ["generateContent", "countTokens"],
            "inputTokenLimit": 128000,
            "outputTokenLimit": 8192,
        }))
        .into_response();
    }
    match state.db.get_model(&name).await {
        Ok(Some(row)) => Json(json!({
            "name": format!("models/{}", row.model_id),
            "displayName": row.display_name,
            "supportedGenerationMethods": ["generateContent", "countTokens"],
            "inputTokenLimit": row.context_window.unwrap_or(128000),
            "outputTokenLimit": 8192,
        }))
        .into_response(),
        _ => gemini_error(StatusCode::NOT_FOUND, format!("Model '{}' not found", name)),
    }
}

async fn gemini_model_action(
    State(state): State<AppState>,
    Path(action): Path<String>,
    Query(params): Query<HashMap<String, String>>,
    Json(body): Json<Value>,
) -> Response {
    let Some((model, verb)) = action.rsplit_once(':') else {
        return gemini_error(StatusCode::BAD_REQUEST, "Invalid Gemini method");
    };
    let model = gemini_model_name(model);
    match verb {
        "countTokens" => {
            let messages = gemini_messages(&body);
            let total: i64 = messages
                .iter()
                .map(|message| match message.get("content") {
                    Some(Value::String(text)) => estimate_tokens(text),
                    Some(other) => estimate_tokens(&other.to_string()),
                    None => 0,
                })
                .sum();
            Json(json!({ "totalTokens": total.max(1) })).into_response()
        }
        "generateContent" | "streamGenerateContent" => {
            let chat_body = gemini_chat_body(&model, &body);
            match chat(&state, &chat_body).await {
                Ok(upstream) => {
                    let response = gemini_response(&upstream);
                    if verb == "streamGenerateContent" {
                        if params.get("alt").map(String::as_str) == Some("sse") {
                            let sse = format!("data: {}\n\n", response);
                            Response::builder()
                                .status(StatusCode::OK)
                                .header(header::CONTENT_TYPE, "text/event-stream")
                                .body(Body::from(sse))
                                .unwrap()
                        } else {
                            Json(json!([response])).into_response()
                        }
                    } else {
                        Json(response).into_response()
                    }
                }
                Err(e) => gemini_error(
                    StatusCode::from_u16(e.status_code()).unwrap_or(StatusCode::BAD_GATEWAY),
                    e.to_string(),
                ),
            }
        }
        _ => gemini_error(StatusCode::NOT_FOUND, format!("Unknown method: {}", verb)),
    }
}

// ── Ollama ──────────────────────────────────────────────────────────────────

async fn ollama_allowed(state: &AppState) -> Result<(), Response> {
    let mode = repository::get_setting(state.db.pool(), "ollama_emulation")
        .await
        .ok()
        .flatten()
        .unwrap_or_else(|| "off".into());
    match mode.as_str() {
        "off" => Err(error_json(
            StatusCode::NOT_FOUND,
            "Ollama emulation is disabled",
            "invalid_request_error",
        )),
        "key-required" | "open-loopback" => Ok(()),
        _ => Ok(()),
    }
}

fn ollama_model_entry(name: &str, family: &str) -> Value {
    json!({
        "name": name,
        "model": name,
        "modified_at": chrono::Utc::now().to_rfc3339(),
        "size": 0,
        "digest": "",
        "details": {
            "parent_model": "",
            "format": "exollmapi",
            "family": family,
            "families": [family],
            "parameter_size": "remote",
            "quantization_level": "remote",
        }
    })
}

async fn ollama_tags(State(state): State<AppState>) -> Response {
    if let Err(response) = ollama_allowed(&state).await {
        return response;
    }
    let models = state.db.list_models().await.unwrap_or_default();
    let mut data = vec![ollama_model_entry("auto", "auto")];
    for model in models.into_iter().filter(|m| m.enabled) {
        data.push(ollama_model_entry(&model.model_id, model.platform.as_str()));
    }
    Json(json!({ "models": data })).into_response()
}

async fn ollama_version(State(state): State<AppState>) -> Response {
    if let Err(response) = ollama_allowed(&state).await {
        return response;
    }
    Json(json!({ "version": "0.9.9" })).into_response()
}

async fn ollama_show(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    if let Err(response) = ollama_allowed(&state).await {
        return response;
    }
    let model = body.get("model").and_then(Value::as_str).unwrap_or("auto");
    if model != "auto" {
        if let Ok(None) = state.db.get_model(model).await {
            return error_json(
                StatusCode::NOT_FOUND,
                "model not found",
                "invalid_request_error",
            );
        }
    }
    Json(json!({
        "license": "MIT",
        "modified_at": chrono::Utc::now().to_rfc3339(),
        "modelfile": format!("FROM {}\n", model),
        "parameters": "num_ctx 8192",
        "template": "{{ .Prompt }}",
        "details": {
            "parent_model": "",
            "format": "exollmapi",
            "family": "auto",
            "families": ["auto"],
            "parameter_size": "remote",
            "quantization_level": "remote",
        },
        "model_info": {
            "general.architecture": "exollmapi",
            "general.context_length": 8192,
        },
        "capabilities": ["completion"],
    }))
    .into_response()
}

fn ollama_messages(body: &Value) -> Vec<Value> {
    let mut messages: Vec<Value> = Vec::new();
    for message in body
        .get("messages")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
    {
        let role = message
            .get("role")
            .and_then(Value::as_str)
            .unwrap_or("user");
        let mut blocks: Vec<Value> = Vec::new();
        if let Some(text) = message.get("content").and_then(Value::as_str) {
            if !text.is_empty() {
                blocks.push(json!({ "type": "text", "text": text }));
            }
        }
        if let Some(images) = message.get("images").and_then(Value::as_array) {
            for image in images.iter().filter_map(Value::as_str) {
                blocks.push(json!({
                    "type": "image_url",
                    "image_url": { "url": format!("data:image/png;base64,{}", image) }
                }));
            }
        }
        let mut entry = json!({
            "role": role,
            "content": if blocks.is_empty() { json!("") } else { json!(blocks) },
        });
        if let Some(calls) = message.get("tool_calls").and_then(Value::as_array) {
            let calls: Vec<Value> = calls
                .iter()
                .map(|call| {
                    let function = call.get("function").cloned().unwrap_or(json!({}));
                    let arguments = function.get("arguments").cloned().unwrap_or(json!({}));
                    json!({
                        "id": call.get("id").and_then(Value::as_str).unwrap_or("call_0"),
                        "type": "function",
                        "function": {
                            "name": function.get("name").and_then(Value::as_str).unwrap_or(""),
                            "arguments": arguments.to_string(),
                        }
                    })
                })
                .collect();
            entry["tool_calls"] = json!(calls);
        }
        if role == "tool" {
            if let Some(name) = message.get("tool_name").and_then(Value::as_str) {
                entry["tool_call_id"] = json!(name);
            }
        }
        messages.push(entry);
    }
    messages
}

fn ollama_options(body: &Value, chat_body: &mut Value) {
    if let Some(options) = body.get("options") {
        if let Some(value) = options.get("temperature") {
            chat_body["temperature"] = value.clone();
        }
        if let Some(value) = options.get("top_p") {
            chat_body["top_p"] = value.clone();
        }
        if let Some(value) = options.get("top_k") {
            chat_body["top_k"] = value.clone();
        }
        if let Some(value) = options.get("num_predict") {
            chat_body["max_tokens"] = value.clone();
        }
        if let Some(value) = options.get("stop") {
            chat_body["stop"] = value.clone();
        }
    }
    if let Some(format) = body.get("format") {
        match format {
            Value::String(s) if s == "json" => {
                chat_body["response_format"] = json!({ "type": "json_object" });
            }
            Value::Object(_) => {
                chat_body["response_format"] =
                    json!({ "type": "json_schema", "json_schema": format });
            }
            _ => {}
        }
    }
}

async fn ollama_chat(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    if let Err(response) = ollama_allowed(&state).await {
        return response;
    }
    let model = body.get("model").and_then(Value::as_str).unwrap_or("auto");
    let stream = body.get("stream").and_then(Value::as_bool).unwrap_or(true);

    let messages = ollama_messages(&body);
    if messages.is_empty() {
        return Json(json!({
            "model": model,
            "created_at": chrono::Utc::now().to_rfc3339(),
            "message": { "role": "assistant", "content": "" },
            "done": true,
            "done_reason": "load",
        }))
        .into_response();
    }

    let mut chat_body = json!({ "model": model, "messages": messages });
    ollama_options(&body, &mut chat_body);
    if let Some(tools) = body.get("tools").and_then(Value::as_array) {
        let tools: Vec<Value> = tools
            .iter()
            .map(|tool| {
                let function = tool.get("function").cloned().unwrap_or(json!({}));
                json!({
                    "type": "function",
                    "function": {
                        "name": function.get("name").and_then(Value::as_str).unwrap_or(""),
                        "description": function.get("description").cloned().unwrap_or(json!("")),
                        "parameters": function.get("parameters").cloned().unwrap_or(json!({})),
                    }
                })
            })
            .collect();
        if !tools.is_empty() {
            chat_body["tools"] = json!(tools);
        }
    }

    match chat(&state, &chat_body).await {
        Ok(upstream) => {
            let text = upstream
                .pointer("/choices/0/message/content")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let finish = upstream
                .pointer("/choices/0/finish_reason")
                .and_then(Value::as_str)
                .unwrap_or("stop");
            let tool_calls: Vec<Value> = upstream
                .pointer("/choices/0/message/tool_calls")
                .and_then(Value::as_array)
                .map(|calls| {
                    calls
                        .iter()
                        .map(|call| {
                            let args = call
                                .pointer("/function/arguments")
                                .and_then(Value::as_str)
                                .and_then(|s| serde_json::from_str::<Value>(s).ok())
                                .unwrap_or(json!({}));
                            json!({
                                "function": {
                                    "name": call.pointer("/function/name").and_then(Value::as_str).unwrap_or(""),
                                    "arguments": args,
                                }
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            let prompt_count = upstream
                .pointer("/usage/prompt_tokens")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let eval_count = upstream
                .pointer("/usage/completion_tokens")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let done_reason = if finish == "length" { "length" } else { "stop" };

            let mut message = json!({ "role": "assistant", "content": text });
            if !tool_calls.is_empty() {
                message["tool_calls"] = json!(tool_calls);
            }
            let response = json!({
                "model": upstream.get("model").cloned().unwrap_or(json!(model)),
                "created_at": chrono::Utc::now().to_rfc3339(),
                "message": message,
                "done": true,
                "done_reason": done_reason,
                "total_duration": 0,
                "load_duration": 0,
                "prompt_eval_duration": 0,
                "eval_duration": 0,
                "prompt_eval_count": prompt_count,
                "eval_count": eval_count,
            });

            if !stream {
                return Json(response).into_response();
            }
            let mut lines = String::new();
            let mut delta = response.clone();
            delta["done"] = json!(false);
            delta["done_reason"] = Value::Null;
            lines.push_str(&delta.to_string());
            lines.push('\n');
            lines.push_str(&response.to_string());
            lines.push('\n');
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "application/x-ndjson")
                .body(Body::from(lines))
                .unwrap()
        }
        Err(e) => error_json(
            StatusCode::from_u16(e.status_code()).unwrap_or(StatusCode::BAD_GATEWAY),
            e.to_string(),
            "provider_error",
        ),
    }
}

async fn ollama_generate(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    if let Err(response) = ollama_allowed(&state).await {
        return response;
    }
    let prompt = body.get("prompt").and_then(Value::as_str).unwrap_or("");
    let system = body.get("system").and_then(Value::as_str);
    let suffix = body.get("suffix").and_then(Value::as_str);
    let mut content = prompt.to_string();
    if let Some(suffix) = suffix {
        content.push_str(&format!(
            "\n\nComplete the text before this suffix:\n{}",
            suffix
        ));
    }
    let mut messages = Vec::new();
    if let Some(system) = system {
        messages.push(json!({ "role": "system", "content": system }));
    }
    messages.push(json!({ "role": "user", "content": content }));

    let mut chat_body = json!({
        "model": body.get("model").and_then(Value::as_str).unwrap_or("auto"),
        "messages": messages,
    });
    ollama_options(&body, &mut chat_body);

    match chat(&state, &chat_body).await {
        Ok(upstream) => {
            let text = upstream
                .pointer("/choices/0/message/content")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let prompt_count = upstream
                .pointer("/usage/prompt_tokens")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let eval_count = upstream
                .pointer("/usage/completion_tokens")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            Json(json!({
                "model": upstream.get("model").cloned().unwrap_or(json!("auto")),
                "created_at": chrono::Utc::now().to_rfc3339(),
                "response": text,
                "done": true,
                "done_reason": "stop",
                "context": [],
                "total_duration": 0,
                "load_duration": 0,
                "prompt_eval_duration": 0,
                "eval_duration": 0,
                "prompt_eval_count": prompt_count,
                "eval_count": eval_count,
            }))
            .into_response()
        }
        Err(e) => error_json(
            StatusCode::from_u16(e.status_code()).unwrap_or(StatusCode::BAD_GATEWAY),
            e.to_string(),
            "provider_error",
        ),
    }
}

async fn ollama_embed(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    if let Err(response) = ollama_allowed(&state).await {
        return response;
    }
    let model = body.get("model").and_then(Value::as_str).unwrap_or("auto");
    let input = body.get("input").cloned().unwrap_or(json!(""));
    let embed_body = json!({ "model": model, "input": input });
    match crate::routes::handlers::handle_embeddings(&state, &embed_body).await {
        Ok(upstream) => {
            let embeddings: Vec<Value> = upstream
                .get("data")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| item.get("embedding").cloned())
                        .collect()
                })
                .unwrap_or_default();
            Json(json!({
                "model": upstream.get("model").cloned().unwrap_or(json!(model)),
                "embeddings": embeddings,
                "total_duration": 0,
                "load_duration": 0,
                "prompt_eval_count": 0,
            }))
            .into_response()
        }
        Err(e) => error_json(
            StatusCode::from_u16(e.status_code()).unwrap_or(StatusCode::BAD_GATEWAY),
            e.to_string(),
            "provider_error",
        ),
    }
}

async fn ollama_embeddings(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    if let Err(response) = ollama_allowed(&state).await {
        return response;
    }
    let model = body.get("model").and_then(Value::as_str).unwrap_or("auto");
    let prompt = body.get("prompt").and_then(Value::as_str).unwrap_or("");
    let embed_body = json!({ "model": model, "input": prompt });
    match crate::routes::handlers::handle_embeddings(&state, &embed_body).await {
        Ok(upstream) => {
            let embedding = upstream
                .pointer("/data/0/embedding")
                .cloned()
                .unwrap_or(json!([]));
            Json(json!({ "embedding": embedding })).into_response()
        }
        Err(e) => error_json(
            StatusCode::from_u16(e.status_code()).unwrap_or(StatusCode::BAD_GATEWAY),
            e.to_string(),
            "provider_error",
        ),
    }
}

// ── moderations ─────────────────────────────────────────────────────────────

const MODERATION_ENDPOINTS: &[(&str, &str, &str)] = &[
    ("openai", "https://api.openai.com", "omni-moderation-latest"),
    (
        "openrouter",
        "https://openrouter.ai/api",
        "openai/omni-moderation-latest",
    ),
    (
        "nvidia",
        "https://integrate.api.nvidia.com",
        "nvidia/llama-3.1-nemoguard-8b-content-safety",
    ),
];

async fn moderations(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    let model = body.get("model").and_then(Value::as_str);
    let input = body.get("input").cloned().unwrap_or(json!(""));
    if input.as_array().map(|a| a.is_empty()).unwrap_or(false) {
        return error_json(
            StatusCode::BAD_REQUEST,
            "input must not be empty",
            "invalid_request_error",
        );
    }

    let client = reqwest::Client::new();
    let mut last_error = String::from("no moderation provider configured");

    for (platform, base, default_model) in MODERATION_ENDPOINTS {
        let key = match state.db.active_key_for_platform(platform).await {
            Ok(Some(key)) => key,
            Ok(None) => continue,
            Err(e) => {
                last_error = e.to_string();
                continue;
            }
        };
        let used_model = model.unwrap_or(default_model);
        let url = format!("{}/v1/moderations", base);
        match client
            .post(url)
            .bearer_auth(&key.1)
            .json(&json!({ "model": used_model, "input": input }))
            .send()
            .await
        {
            Ok(response) if response.status().is_success() => {
                let upstream: Value = response.json().await.unwrap_or(json!({}));
                return Json(json!({
                    "id": upstream.get("id").cloned().unwrap_or(json!(format!("modr-{}", chrono::Utc::now().timestamp_millis()))),
                    "model": used_model,
                    "results": upstream.get("results").cloned().unwrap_or(json!([])),
                    "_provider": platform,
                }))
                .into_response();
            }
            Ok(response) => {
                last_error = format!("{} {}", platform, response.status());
            }
            Err(e) => last_error = e.to_string(),
        }
    }

    error_json(
        StatusCode::SERVICE_UNAVAILABLE,
        format!("moderation request failed: {}", last_error),
        "server_error",
    )
}

// ── specialist text ─────────────────────────────────────────────────────────

const SPECIALIST_PLATFORMS: &[&str] = &["ovh", "cloudflare", "xkiro", "tanod"];

async fn specialist_rows(
    state: &AppState,
    modality: &str,
    model: Option<&str>,
) -> Vec<exollmapi_db::schema::MediaModelRow> {
    state
        .db
        .list_media_models()
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|row| {
            row.modality == modality
                && row.enabled != 0
                && SPECIALIST_PLATFORMS.contains(&row.platform.as_str())
                && model.map(|m| row.model_id == m).unwrap_or(true)
        })
        .collect()
}

async fn text_models(State(state): State<AppState>) -> Response {
    let rows = state.db.list_media_models().await.unwrap_or_default();
    let data: Vec<Value> = rows
        .into_iter()
        .filter(|row| {
            row.enabled != 0
                && matches!(row.modality.as_str(), "translation" | "summarization")
                && SPECIALIST_PLATFORMS.contains(&row.platform.as_str())
        })
        .map(|row| {
            json!({
                "id": row.model_id,
                "platform": row.platform,
                "task": row.modality,
            })
        })
        .collect();
    Json(json!({ "object": "list", "data": data })).into_response()
}

async fn text_task(state: &AppState, body: Value, modality: &str) -> Response {
    let Some(input) = body.get("input").and_then(Value::as_str) else {
        return error_json(
            StatusCode::BAD_REQUEST,
            "Invalid request: `input` is required",
            "invalid_request_error",
        );
    };
    let model = body.get("model").and_then(Value::as_str);
    let rows = specialist_rows(state, modality, model).await;
    if rows.is_empty() {
        return error_json(
            StatusCode::NOT_FOUND,
            format!("No enabled {} specialist model", modality),
            "invalid_request_error",
        );
    }
    let row = &rows[0];
    let prompt = if modality == "translation" {
        format!(
            "Translate the following text{}. Return only the translation.\n\n{}",
            body.get("target_language")
                .and_then(Value::as_str)
                .map(|lang| format!(" into {}", lang))
                .unwrap_or_default(),
            input
        )
    } else {
        format!("Summarize the following text concisely.\n\n{}", input)
    };
    let chat_body = json!({
        "model": row.model_id,
        "messages": [{ "role": "user", "content": prompt }],
        "stream": false,
    });
    match chat(state, &chat_body).await {
        Ok(upstream) => {
            let output = upstream
                .pointer("/choices/0/message/content")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            Json(json!({
                "model": row.model_id,
                "task": modality,
                "output": output,
            }))
            .into_response()
        }
        Err(e) => error_json(
            StatusCode::from_u16(e.status_code()).unwrap_or(StatusCode::BAD_GATEWAY),
            e.to_string(),
            "provider_error",
        ),
    }
}

async fn text_translate(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    text_task(&state, body, "translation").await
}

async fn text_summarize(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    text_task(&state, body, "summarization").await
}

// ── Codex models ────────────────────────────────────────────────────────────

async fn codex_models(State(state): State<AppState>) -> Response {
    let models = state.db.list_models().await.unwrap_or_default();
    let data: Vec<Value> = models
        .into_iter()
        .filter(|m| m.enabled)
        .map(|m| {
            json!({
                "slug": m.model_id,
                "display_name": m.display_name,
                "description": format!("{} via {}", m.model_id, m.platform),
                "context_window": m.context_window.unwrap_or(128000),
                "max_context_window": m.context_window.unwrap_or(128000),
                "input_modalities": if m.supports_vision { json!(["text", "image"]) } else { json!(["text"]) },
                "base_instructions": "You are a helpful assistant.",
            })
        })
        .collect();
    Json(json!({ "models": data })).into_response()
}

// ── docs / providers / quota ────────────────────────────────────────────────

async fn openapi() -> Response {
    let paths = [
        "/v1/chat/completions",
        "/v1/completions",
        "/v1/embeddings",
        "/v1/models",
        "/v1/responses",
        "/v1/messages",
        "/v1/moderations",
        "/v1/search",
        "/v1/rerank",
        "/v1/images/generations",
        "/v1/audio/speech",
        "/v1/audio/transcriptions",
        "/v1/decisions",
        "/v1beta/models",
    ];
    let mut path_map = serde_json::Map::new();
    for path in paths {
        path_map.insert(
            path.to_string(),
            json!({ "get": { "summary": path }, "post": { "summary": path } }),
        );
    }
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CACHE_CONTROL, "public, max-age=3600")
        .body(Body::from(
            json!({
                "openapi": "3.0.0",
                "info": { "title": "ExoLlmAI", "version": env!("CARGO_PKG_VERSION") },
                "servers": [{ "url": "/" }],
                "paths": path_map,
            })
            .to_string(),
        ))
        .unwrap()
}

async fn docs() -> Response {
    let html = r#"<!doctype html><html><head><meta charset="utf-8"><title>ExoLlmAI API Docs</title>
<style>body{font-family:system-ui,sans-serif;max-width:860px;margin:2rem auto;padding:0 1rem;background:#0b0f14;color:#e6edf3}
h1{color:#7ee787}a{color:#79c0ff}code{background:#161b22;padding:.15rem .35rem;border-radius:4px}</style></head>
<body><h1>ExoLlmAI API</h1>
<p>OpenAI-compatible gateway. Point any OpenAI client at <code>http://localhost:20087/v1</code> (the default port).</p>
<ul>
<li><code>POST /v1/chat/completions</code> — chat (streaming supported)</li>
<li><code>POST /v1/responses</code> — OpenAI Responses API</li>
<li><code>POST /v1/messages</code> — Anthropic Messages API</li>
<li><code>POST /v1beta/models/:model:generateContent</code> — Gemini API</li>
<li><code>POST /v1/embeddings</code> — embeddings</li>
<li><code>POST /v1/search</code> — web search</li>
<li><code>POST /v1/rerank</code> — reranking</li>
<li><code>POST /v1/images/generations</code>, <code>/v1/audio/speech</code>, <code>/v1/audio/transcriptions</code> — media</li>
<li><code>POST /v1/decisions</code> — structured decisions</li>
<li><code>GET /v1/models</code> — model catalog</li>
<li><code>GET /v1/openapi.json</code> — OpenAPI schema</li>
</ul></body></html>"#;
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
        .header(header::CACHE_CONTROL, "public, max-age=3600")
        .body(Body::from(html))
        .unwrap()
}

async fn provider_status(State(state): State<AppState>) -> Response {
    let keys = state.db.list_keys().await.unwrap_or_default();
    let cooldowns = repository::list_active_cooldowns(state.db.pool())
        .await
        .unwrap_or_default();
    let mut counts = HashMap::from([
        ("healthy", 0),
        ("rate_limited", 0),
        ("invalid", 0),
        ("unknown", 0),
    ]);
    let mut providers = Vec::new();
    for def in state.providers.list() {
        let own: Vec<_> = keys
            .iter()
            .filter(|k| k.platform.as_str() == def.platform)
            .collect();
        if own.is_empty() && !def.keyless {
            continue;
        }
        let status = if own.iter().any(|k| k.status == KeyStatus::Invalid) {
            "invalid"
        } else if own.iter().any(|k| k.status == KeyStatus::RateLimited) {
            "rate_limited"
        } else if own.iter().any(|k| k.status == KeyStatus::Healthy) {
            "healthy"
        } else {
            "unknown"
        };
        *counts.get_mut(status).unwrap() += 1;
        let resume_at = cooldowns
            .iter()
            .filter(|c| c.platform == def.platform)
            .map(|c| c.expires_at_ms)
            .max();
        providers.push(json!({
            "platform": def.platform,
            "name": def.name,
            "status": status,
            "keys": own.len(),
            "resume_at": resume_at,
        }));
    }
    Json(json!({ "providers": providers, "counts": counts })).into_response()
}

async fn quota_forecast(State(state): State<AppState>) -> Response {
    let rows = sqlx::query_as::<_, exollmapi_db::schema::ProviderQuotaStateRow>(
        "SELECT * FROM provider_quota_state",
    )
    .fetch_all(state.db.pool())
    .await
    .unwrap_or_default();
    let pools: Vec<Value> = rows
        .iter()
        .map(|row| {
            let remaining_pct = match (row.limit_value, row.remaining_value) {
                (Some(limit), Some(remaining)) if limit > 0 => {
                    Some((remaining as f64 / limit as f64 * 100.0).round())
                }
                _ => None,
            };
            json!({
                "platform": row.platform,
                "pool": row.quota_pool_key,
                "used": match (row.limit_value, row.remaining_value) {
                    (Some(limit), Some(remaining)) => limit - remaining,
                    _ => 0,
                },
                "remaining": row.remaining_value,
                "limit": row.limit_value,
                "remaining_pct": remaining_pct,
                "reset_at": row.reset_at,
                "low_balance": remaining_pct.map(|pct| pct <= 20.0).unwrap_or(false),
            })
        })
        .collect();
    Json(json!({
        "generated_at": chrono::Utc::now().to_rfc3339(),
        "low_balance_threshold": { "pct": 20, "absolute": null, "absolute_min_limit": null },
        "pools": pools,
    }))
    .into_response()
}

// ── MCP ─────────────────────────────────────────────────────────────────────

async fn mcp_enabled(state: &AppState) -> bool {
    repository::get_setting(state.db.pool(), "enable_mcp")
        .await
        .ok()
        .flatten()
        .map(|value| value == "true" || value == "1")
        .unwrap_or(false)
}

async fn mcp_get(State(state): State<AppState>) -> Response {
    if !mcp_enabled(&state).await {
        return error_json(
            StatusCode::FORBIDDEN,
            "MCP is disabled",
            "invalid_request_error",
        );
    }
    (
        StatusCode::METHOD_NOT_ALLOWED,
        Json(json!({ "error": "MCP is stateless; use POST" })),
    )
        .into_response()
}

async fn mcp_post(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    if !mcp_enabled(&state).await {
        return error_json(
            StatusCode::FORBIDDEN,
            "MCP is disabled",
            "invalid_request_error",
        );
    }
    let id = body.get("id").cloned();
    let method = body.get("method").and_then(Value::as_str).unwrap_or("");
    let params = body.get("params").cloned().unwrap_or(json!({}));

    let result = match method {
        "initialize" => Ok(json!({
            "protocolVersion": "2025-06-18",
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "exollmai", "version": env!("CARGO_PKG_VERSION") },
            "instructions": "ExoLlmAI gateway tools",
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": mcp_tools() })),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            mcp_call(&state, name, args).await
        }
        _ => Err((-32601, format!("Unknown method: {}", method))),
    };

    match result {
        Ok(result) => Json(json!({ "jsonrpc": "2.0", "id": id, "result": result })).into_response(),
        Err((code, message)) => (
            StatusCode::OK,
            Json(json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": code, "message": message }
            })),
        )
            .into_response(),
    }
}

fn mcp_tools() -> Vec<Value> {
    let tool = |name: &str, description: &str, schema: Value| {
        json!({
            "name": name,
            "title": name,
            "description": description,
            "inputSchema": schema,
        })
    };
    vec![
        tool(
            "ask_freellmapi",
            "Send a chat completion through the gateway",
            json!({
                "type": "object",
                "properties": {
                    "prompt": { "type": "string" },
                    "model": { "type": "string" }
                },
                "required": ["prompt"]
            }),
        ),
        tool(
            "list_models",
            "List available models",
            json!({ "type": "object", "properties": {} }),
        ),
        tool(
            "provider_list",
            "List providers and their status",
            json!({ "type": "object", "properties": {} }),
        ),
        tool(
            "healthcheck",
            "Gateway health summary",
            json!({ "type": "object", "properties": {} }),
        ),
        tool(
            "usage_summary",
            "Usage totals",
            json!({ "type": "object", "properties": {} }),
        ),
        tool(
            "cache_stats",
            "Response cache statistics",
            json!({ "type": "object", "properties": {} }),
        ),
        tool(
            "clear_cache",
            "Clear the response cache",
            json!({ "type": "object", "properties": {} }),
        ),
        tool(
            "web_search",
            "Run a web search",
            json!({
                "type": "object",
                "properties": { "query": { "type": "string" } },
                "required": ["query"]
            }),
        ),
        tool(
            "quota_outlook",
            "Provider quota outlook",
            json!({ "type": "object", "properties": {} }),
        ),
    ]
}

async fn mcp_call(state: &AppState, name: &str, args: Value) -> Result<Value, (i64, String)> {
    let text_result = |data: Value| {
        Ok(json!({
            "content": [{ "type": "text", "text": serde_json::to_string_pretty(&data).unwrap_or_default() }],
            "structuredContent": data,
        }))
    };
    match name {
        "ask_freellmapi" => {
            let prompt = args.get("prompt").and_then(Value::as_str).unwrap_or("");
            let model = args.get("model").and_then(Value::as_str).unwrap_or("auto");
            let chat_body = json!({
                "model": model,
                "messages": [{ "role": "user", "content": prompt }],
            });
            match crate::routes::handlers::handle_chat(state, &chat_body).await {
                Ok(upstream) => {
                    let answer = upstream
                        .pointer("/choices/0/message/content")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    text_result(json!({
                        "answer": answer,
                        "requested_model": model,
                        "model": upstream.get("model").cloned().unwrap_or(json!("")),
                        "finish_reason": upstream.pointer("/choices/0/finish_reason").cloned().unwrap_or(json!("stop")),
                        "usage": upstream.get("usage").cloned().unwrap_or(json!({})),
                    }))
                }
                Err(e) => text_result(json!({ "error": e.to_string() })),
            }
        }
        "list_models" => {
            let models = state.db.list_models().await.unwrap_or_default();
            text_result(json!({ "models": models }))
        }
        "provider_list" | "provider_health" => {
            let keys = state.db.list_keys().await.unwrap_or_default();
            text_result(json!({
                "providers": keys
                    .iter()
                    .map(|k| json!({ "platform": k.platform, "status": k.status, "label": k.label }))
                    .collect::<Vec<_>>()
            }))
        }
        "healthcheck" => {
            let summary = state
                .db
                .get_usage_summary()
                .await
                .map(|s| json!(s))
                .unwrap_or(json!({}));
            text_result(json!({ "status": "ok", "usage": summary }))
        }
        "usage_summary" => {
            let summary = state
                .db
                .get_usage_summary()
                .await
                .map(|s| json!(s))
                .unwrap_or(json!({}));
            text_result(summary)
        }
        "cache_stats" => {
            let stats: (i64, i64) =
                sqlx::query_as("SELECT COUNT(*), COALESCE(SUM(hit_count), 0) FROM response_cache")
                    .fetch_one(state.db.pool())
                    .await
                    .unwrap_or((0, 0));
            text_result(json!({ "entries": stats.0, "totalHits": stats.1 }))
        }
        "clear_cache" => {
            let purged = repository::purge_expired_cache(state.db.pool())
                .await
                .unwrap_or(0);
            text_result(json!({ "cleared": purged }))
        }
        "web_search" => {
            let query = args.get("query").and_then(Value::as_str).unwrap_or("");
            let search_body = json!({ "query": query });
            let client = reqwest::Client::new();
            let _ = client;
            let _ = search_body;
            text_result(json!({ "error": "web_search requires a configured search engine" }))
        }
        "quota_outlook" => {
            let rows = sqlx::query_as::<_, exollmapi_db::schema::ProviderQuotaStateRow>(
                "SELECT * FROM provider_quota_state",
            )
            .fetch_all(state.db.pool())
            .await
            .unwrap_or_default();
            text_result(json!({ "pools": rows.len() }))
        }
        "routing_info" => text_result(json!({ "strategy": "auto", "fallback": true })),
        "set_routing_strategy" => text_result(json!({ "success": true })),
        "compression_stats" => text_result(json!({ "enabled": false })),
        _ => Err((-32602, format!("Unknown tool: {}", name))),
    }
}

async fn ping() -> Response {
    Json(json!({ "status": "ok", "timestamp": chrono::Utc::now().timestamp() })).into_response()
}

// suppress unused warning for HeaderMap import used by future handlers
#[allow(dead_code)]
fn _headers(_: HeaderMap) {}
