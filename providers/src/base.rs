//! Provider transport layer — the Rust equivalent of `server/src/providers/base.ts`
//! plus `openai-compat.ts`, with native handling for Google and Cloudflare.

use crate::registry::{PROVIDERS, ProviderDef, ProviderKind};
use reqwest::{Client, Response};
use serde_json::{Value, json};
use std::time::Duration;

#[derive(Debug, thiserror::Error)]
pub enum ProviderError {
    #[error("HTTP error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("Serialization error: {0}")]
    Serde(#[from] serde_json::Error),
    #[error("Authentication failed: {0}")]
    Auth(String),
    #[error("Rate limited: retry after {0}s")]
    RateLimited(u64),
    #[error("Provider error: {status} - {message}")]
    Api { status: u16, message: String },
    #[error("Timeout")]
    Timeout,
    #[error("Invalid response: {0}")]
    InvalidResponse(String),
    #[error("Unsupported by provider: {0}")]
    Unsupported(String),
}

pub type ProviderResult<T> = Result<T, ProviderError>;

pub struct ProviderRegistry {
    client: Client,
}

impl ProviderRegistry {
    pub fn new() -> Self {
        let client = Client::builder()
            .connect_timeout(Duration::from_secs(20))
            .build()
            .expect("failed to build provider HTTP client");
        Self { client }
    }

    pub fn list(&self) -> &'static [ProviderDef] {
        PROVIDERS
    }

    pub fn get(&self, platform: &str) -> Option<&'static ProviderDef> {
        ProviderDef::find(platform)
    }

    /// Resolve a provider from an OpenAI-style model id (`provider/model`,
    /// `provider:model`) or an exact platform name. Falls back to scanning for
    /// a model-id prefix, mirroring the original router's resolution order.
    pub fn resolve(&self, model: &str) -> Option<&'static ProviderDef> {
        if let Some(def) = ProviderDef::find(model) {
            return Some(def);
        }
        if let Some((prefix, _)) = model.split_once('/').or_else(|| model.split_once(':')) {
            if let Some(def) = ProviderDef::find(prefix) {
                return Some(def);
            }
        }
        PROVIDERS.iter().find(|def| model.starts_with(def.platform))
    }

    pub async fn chat_completion(
        &self,
        def: &ProviderDef,
        api_key: Option<&str>,
        base_url: Option<&str>,
        body: &Value,
    ) -> ProviderResult<Value> {
        let (url, headers) = self.endpoint(def, api_key, base_url, "/chat/completions")?;
        let body = prepare_body(def, body);

        let mut request = self
            .client
            .post(&url)
            .timeout(Duration::from_millis(def.timeout_ms))
            .json(&body);

        for (name, value) in headers {
            request = request.header(name, value);
        }

        let response = request.send().await?;
        let status = response.status();
        let text = response.text().await?;

        if !status.is_success() {
            return Err(api_error(status.as_u16(), text));
        }

        serde_json::from_str(&text).map_err(|e| {
            ProviderError::InvalidResponse(format!("{} (body: {})", e, truncate(&text, 300)))
        })
    }

    /// Streams the upstream response body through unchanged (SSE passthrough).
    pub async fn chat_completion_stream(
        &self,
        def: &ProviderDef,
        api_key: Option<&str>,
        base_url: Option<&str>,
        body: &Value,
    ) -> ProviderResult<Response> {
        let (url, headers) = self.endpoint(def, api_key, base_url, "/chat/completions")?;
        let mut body = prepare_body(def, body);
        if let Some(obj) = body.as_object_mut() {
            obj.insert("stream".into(), json!(true));
        }

        let mut request = self
            .client
            .post(&url)
            .timeout(Duration::from_millis(def.timeout_ms))
            .json(&body);

        for (name, value) in headers {
            request = request.header(name, value);
        }

        let response = request.send().await?;
        let status = response.status();
        if !status.is_success() {
            let text = response.text().await.unwrap_or_default();
            return Err(api_error(status.as_u16(), text));
        }
        Ok(response)
    }

    pub async fn list_models(
        &self,
        def: &ProviderDef,
        api_key: Option<&str>,
        base_url: Option<&str>,
    ) -> ProviderResult<Vec<String>> {
        let url = def
            .validate_url
            .map(str::to_string)
            .or_else(|| {
                let base = base_url.or(def.base_url)?;
                Some(format!("{}/models", base.trim_end_matches('/')))
            })
            .ok_or_else(|| ProviderError::Unsupported("provider has no model listing".into()))?;

        let mut request = self
            .client
            .get(&url)
            .timeout(Duration::from_millis(def.timeout_ms.min(30_000)));

        if let Some(key) = api_key {
            if !def.keyless {
                request = request.bearer_auth(key);
            }
        }

        let response = request.send().await?;
        let status = response.status();
        let text = response.text().await?;
        if !status.is_success() {
            return Err(api_error(status.as_u16(), text));
        }

        let value: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        let mut models = Vec::new();
        if let Some(list) = value.get("data").and_then(Value::as_array) {
            for item in list {
                if let Some(id) = item.get("id").and_then(Value::as_str) {
                    models.push(id.to_string());
                }
            }
        } else if let Some(list) = value.get("models").and_then(Value::as_array) {
            for item in list {
                let id = item
                    .get("name")
                    .or_else(|| item.get("id"))
                    .and_then(Value::as_str);
                if let Some(id) = id {
                    models.push(id.trim_start_matches("models/").to_string());
                }
            }
        }
        Ok(models)
    }

    pub async fn validate_key(&self, def: &ProviderDef, api_key: &str) -> ProviderResult<bool> {
        if def.keyless {
            return Ok(true);
        }
        match self.list_models(def, Some(api_key), None).await {
            Ok(_) => Ok(true),
            Err(ProviderError::Api { status, .. }) if status == 401 || status == 403 => Ok(false),
            Err(ProviderError::Api { status, .. }) if status == 429 => {
                Err(ProviderError::RateLimited(60))
            }
            Err(e) => Err(e),
        }
    }

    fn endpoint(
        &self,
        def: &ProviderDef,
        api_key: Option<&str>,
        base_url: Option<&str>,
        path: &str,
    ) -> ProviderResult<(String, Vec<(&'static str, String)>)> {
        if def.kind == ProviderKind::Google {
            return Err(ProviderError::Unsupported(
                "Google uses the native generateContent API".into(),
            ));
        }
        if def.kind == ProviderKind::Cloudflare {
            let key = api_key.unwrap_or_default();
            let (account_id, token) = key.split_once(':').ok_or_else(|| {
                ProviderError::Auth("Cloudflare key must be account_id:token".into())
            })?;
            let base = base_url
                .unwrap_or(
                    def.base_url
                        .unwrap_or("https://api.cloudflare.com/client/v4"),
                )
                .trim_end_matches('/');
            let url = format!("{}/accounts/{}/ai/v1{}", base, account_id, path);
            return Ok((url, vec![("authorization", format!("Bearer {}", token))]));
        }
        if !def.supports_chat {
            return Err(ProviderError::Unsupported(format!(
                "{} does not serve chat completions",
                def.name
            )));
        }

        let base = base_url
            .or(def.base_url)
            .ok_or_else(|| ProviderError::Unsupported(format!("{} has no base URL", def.name)))?;
        let url = format!("{}{}", base.trim_end_matches('/'), path);

        let mut headers: Vec<(&'static str, String)> = Vec::new();
        if !def.keyless {
            if let Some(key) = api_key {
                headers.push(("authorization", format!("Bearer {}", key)));
            }
        }
        if def.platform == "openrouter" {
            headers.push(("http-referer", "http://localhost:8080".into()));
            headers.push(("x-title", "ExoLlmAI".into()));
        }

        Ok((url, headers))
    }

    pub async fn google_generate_content(
        &self,
        def: &ProviderDef,
        api_key: &str,
        body: &Value,
        stream: bool,
    ) -> ProviderResult<Value> {
        let model = body
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or("gemini-2.0-flash")
            .trim_start_matches("models/");

        let base = def
            .base_url
            .unwrap_or("https://generativelanguage.googleapis.com/v1beta");
        let method = if stream {
            "streamGenerateContent"
        } else {
            "generateContent"
        };
        let url = format!(
            "{}/models/{}:{}?key={}",
            base.trim_end_matches('/'),
            model,
            method,
            api_key
        );

        let gemini_body = to_gemini_body(body);
        let response = self
            .client
            .post(&url)
            .timeout(Duration::from_millis(def.timeout_ms))
            .json(&gemini_body)
            .send()
            .await?;

        let status = response.status();
        let text = response.text().await?;
        if !status.is_success() {
            return Err(api_error(status.as_u16(), text));
        }
        if stream {
            let value: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
            return Ok(value);
        }

        let gemini: Value = serde_json::from_str(&text).map_err(|e| {
            ProviderError::InvalidResponse(format!("{} (body: {})", e, truncate(&text, 300)))
        })?;
        Ok(from_gemini_response(model, &gemini))
    }
}

impl Default for ProviderRegistry {
    fn default() -> Self {
        Self::new()
    }
}

fn api_error(status: u16, body: String) -> ProviderError {
    if status == 401 || status == 403 {
        return ProviderError::Auth(truncate(&body, 500));
    }
    if status == 429 {
        return ProviderError::RateLimited(60);
    }
    ProviderError::Api {
        status,
        message: truncate(&body, 1000),
    }
}

fn truncate(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        text.to_string()
    } else {
        format!(
            "{}…",
            &text[..text
                .char_indices()
                .take(limit)
                .last()
                .map(|(i, _)| i)
                .unwrap_or(0)]
        )
    }
}

fn prepare_body(def: &ProviderDef, body: &Value) -> Value {
    let mut body = body.clone();
    if let Some(obj) = body.as_object_mut() {
        if def.force_single_tool_call && obj.get("tools").map(|t| !t.is_null()).unwrap_or(false) {
            obj.insert("parallel_tool_calls".into(), json!(false));
        }
        obj.remove("provider");
    }
    body
}

fn to_gemini_body(body: &Value) -> Value {
    let mut contents: Vec<Value> = Vec::new();
    let mut system: Option<String> = None;
    let mut tool_names = std::collections::HashMap::<String, String>::new();

    if let Some(messages) = body.get("messages").and_then(Value::as_array) {
        for message in messages {
            let role = message
                .get("role")
                .and_then(Value::as_str)
                .unwrap_or("user");
            if role == "system" {
                let text = message_text(message.get("content"));
                system = Some(match system {
                    Some(existing) => format!("{}\n{}", existing, text),
                    None => text,
                });
                continue;
            }

            if role == "tool" {
                let call_id = message
                    .get("tool_call_id")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let name = tool_names
                    .get(call_id)
                    .cloned()
                    .unwrap_or_else(|| "tool".into());
                let response = message.get("content").cloned().unwrap_or(Value::Null);
                contents.push(json!({
                    "role": "user",
                    "parts": [{ "functionResponse": { "name": name, "response": { "content": response } } }],
                }));
                continue;
            }

            let mut parts = gemini_parts(message.get("content"));
            if let Some(calls) = message.get("tool_calls").and_then(Value::as_array) {
                for call in calls {
                    let id = call
                        .get("id")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let name = call
                        .pointer("/function/name")
                        .and_then(Value::as_str)
                        .unwrap_or("tool");
                    if !id.is_empty() {
                        tool_names.insert(id, name.to_string());
                    }
                    let args_text = call
                        .pointer("/function/arguments")
                        .and_then(Value::as_str)
                        .unwrap_or("{}");
                    let args = serde_json::from_str::<Value>(args_text)
                        .unwrap_or_else(|_| json!({"raw": args_text}));
                    parts.push(json!({ "functionCall": { "name": name, "args": args } }));
                }
            }
            if !parts.is_empty() {
                contents.push(json!({
                    "role": if role == "assistant" { "model" } else { "user" },
                    "parts": parts,
                }));
            }
        }
    }

    let mut result = json!({ "contents": contents });
    if let Some(system) = system {
        result["systemInstruction"] = json!({ "parts": [{ "text": system }] });
    }

    let mut generation = serde_json::Map::new();
    if let Some(temp) = body.get("temperature") {
        generation.insert("temperature".into(), temp.clone());
    }
    if let Some(max) = body
        .get("max_tokens")
        .or_else(|| body.get("max_completion_tokens"))
    {
        generation.insert("maxOutputTokens".into(), max.clone());
    }
    if let Some(top_p) = body.get("top_p") {
        generation.insert("topP".into(), top_p.clone());
    }
    if let Some(top_k) = body.get("top_k") {
        generation.insert("topK".into(), top_k.clone());
    }
    if let Some(stop) = body.get("stop") {
        generation.insert("stopSequences".into(), stop.clone());
    }
    if let Some(tools) = body.get("tools").and_then(Value::as_array) {
        let declarations: Vec<Value> = tools
            .iter()
            .filter_map(|tool| {
                let function = tool.get("function")?;
                Some(json!({
                    "name": function.get("name")?.clone(),
                    "description": function.get("description").cloned().unwrap_or(Value::Null),
                    "parameters": function.get("parameters").cloned().unwrap_or_else(|| json!({"type": "object"})),
                }))
            })
            .collect();
        if !declarations.is_empty() {
            result["tools"] = json!([{ "functionDeclarations": declarations }]);
        }
    }

    if let Some(choice) = body.get("tool_choice") {
        let (mode, allowed) = match choice {
            Value::String(value) if value == "none" => ("NONE", Vec::new()),
            Value::String(value) if value == "required" => ("ANY", Vec::new()),
            Value::Object(value)
                if value.get("type").and_then(Value::as_str) == Some("function") =>
            {
                let name = value
                    .get("function")
                    .and_then(|function| function.get("name"))
                    .or_else(|| value.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                (
                    "ANY",
                    if name.is_empty() {
                        Vec::new()
                    } else {
                        vec![name.to_string()]
                    },
                )
            }
            _ => ("AUTO", Vec::new()),
        };
        let mut config = json!({ "functionCallingConfig": { "mode": mode } });
        if !allowed.is_empty() {
            config["functionCallingConfig"]["allowedFunctionNames"] = json!(allowed);
        }
        result["toolConfig"] = config;
    }

    if let Some(format) = body.get("response_format") {
        match format.get("type").and_then(Value::as_str) {
            Some("json_object") => {
                generation.insert("responseMimeType".into(), json!("application/json"))
            }
            Some("json_schema") => {
                generation.insert("responseMimeType".into(), json!("application/json"))
            }
            _ => None,
        };
    }
    if !generation.is_empty() {
        result["generationConfig"] = Value::Object(generation);
    }

    result
}

fn message_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    }
}

fn gemini_parts(content: Option<&Value>) -> Vec<Value> {
    match content {
        Some(Value::String(text)) => vec![json!({ "text": text })],
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| match item.get("type").and_then(Value::as_str) {
                Some("text") | Some("input_text") | Some("output_text") => item
                    .get("text")
                    .and_then(Value::as_str)
                    .map(|text| json!({"text":text})),
                Some("image_url") | Some("input_image") | Some("image") => {
                    let url = item
                        .pointer("/image_url/url")
                        .and_then(Value::as_str)
                        .or_else(|| item.get("image_url").and_then(Value::as_str))
                        .or_else(|| item.get("url").and_then(Value::as_str))
                        .or_else(|| item.pointer("/source/url").and_then(Value::as_str))?;
                    gemini_inline_image(url)
                }
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn gemini_inline_image(url: &str) -> Option<Value> {
    let data = url.strip_prefix("data:")?;
    let (metadata, encoded) = data.split_once(',')?;
    let mime = metadata.strip_suffix(";base64")?;
    if !mime.starts_with("image/") || encoded.len() > 20 * 1024 * 1024 {
        return None;
    }
    Some(json!({ "inlineData": { "mimeType": mime, "data": encoded } }))
}

fn from_gemini_response(model: &str, gemini: &Value) -> Value {
    let candidate = gemini
        .get("candidates")
        .and_then(|c| c.as_array())
        .and_then(|c| c.first());

    let mut text = String::new();
    let mut tool_calls: Vec<Value> = Vec::new();

    if let Some(parts) = candidate
        .and_then(|c| c.get("content"))
        .and_then(|c| c.get("parts"))
        .and_then(Value::as_array)
    {
        for (index, part) in parts.iter().enumerate() {
            if let Some(chunk) = part.get("text").and_then(Value::as_str) {
                text.push_str(chunk);
            }
            if let Some(call) = part.get("functionCall") {
                tool_calls.push(json!({
                    "id": format!("call_{}", index + 1),
                    "type": "function",
                    "function": {
                        "name": call.get("name").cloned().unwrap_or(Value::Null),
                        "arguments": call.get("args").cloned().unwrap_or_else(|| json!({})).to_string(),
                    }
                }));
            }
        }
    }

    let mut message = json!({ "role": "assistant", "content": text });
    if !tool_calls.is_empty() {
        message["tool_calls"] = Value::Array(tool_calls);
    }

    let usage = gemini.get("usageMetadata");
    json!({
        "id": format!("chatcmpl-{}", uuid_like()),
        "object": "chat.completion",
        "created": chrono_like_now(),
        "model": model,
        "choices": [{
            "index": 0,
            "message": message,
            "finish_reason": candidate
                .and_then(|c| c.get("finishReason"))
                .and_then(Value::as_str)
                .map(|r| match r {
                    "MAX_TOKENS" => "length",
                    "SAFETY" | "RECITATION" => "content_filter",
                    _ => "stop",
                })
                .unwrap_or("stop"),
        }],
        "usage": {
            "prompt_tokens": usage.and_then(|u| u.get("promptTokenCount")).cloned().unwrap_or(json!(0)),
            "completion_tokens": usage.and_then(|u| u.get("candidatesTokenCount")).cloned().unwrap_or(json!(0)),
            "total_tokens": usage.and_then(|u| u.get("totalTokenCount")).cloned().unwrap_or(json!(0)),
        }
    })
}

fn uuid_like() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{:x}", nanos)
}

fn chrono_like_now() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::ProviderDef;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn leaked(value: String) -> &'static str {
        Box::leak(value.into_boxed_str())
    }

    fn compat_def(base: &'static str) -> ProviderDef {
        ProviderDef {
            platform: "groq",
            name: "Groq",
            kind: ProviderKind::OpenAiCompat,
            base_url: Some(base),
            validate_url: None,
            keyless: false,
            supports_chat: true,
            force_single_tool_call: false,
            timeout_ms: 10_000,
        }
    }

    #[tokio::test]
    async fn openai_compat_chat_sends_auth_and_body() {
        let mock = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .and(header("authorization", "Bearer test-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "chatcmpl-1",
                "object": "chat.completion",
                "choices": [{
                    "index": 0,
                    "message": { "role": "assistant", "content": "hello" },
                    "finish_reason": "stop"
                }],
                "usage": { "prompt_tokens": 1, "completion_tokens": 2, "total_tokens": 3 }
            })))
            .mount(&mock)
            .await;

        let base = leaked(format!("{}/v1", mock.uri()));
        let registry = ProviderRegistry::new();
        let response = registry
            .chat_completion(
                &compat_def(base),
                Some("test-key"),
                None,
                &json!({ "model": "llama", "messages": [{ "role": "user", "content": "hi" }] }),
            )
            .await
            .unwrap();

        assert_eq!(response["choices"][0]["message"]["content"], "hello");
    }

    #[tokio::test]
    async fn openai_compat_stream_passthrough() {
        let mock = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string("data: {\"choices\":[]}\n\ndata: [DONE]\n\n"),
            )
            .mount(&mock)
            .await;

        let base = leaked(format!("{}/v1", mock.uri()));
        let registry = ProviderRegistry::new();
        let response = registry
            .chat_completion_stream(
                &compat_def(base),
                Some("test-key"),
                None,
                &json!({ "model": "llama", "messages": [], "stream": true }),
            )
            .await
            .unwrap();
        let text = response.text().await.unwrap();
        assert!(text.contains("data: [DONE]"));
    }

    #[tokio::test]
    async fn keyless_provider_omits_authorization() {
        let mock = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "choices": [{ "message": { "role": "assistant", "content": "ok" } }]
            })))
            .mount(&mock)
            .await;

        let mut def = compat_def(leaked(format!("{}/v1", mock.uri())));
        def.keyless = true;
        let registry = ProviderRegistry::new();
        registry
            .chat_completion(&def, None, None, &json!({ "model": "m", "messages": [] }))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn api_errors_map_to_provider_errors() {
        let mock = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(429).set_body_string("rate limited"))
            .mount(&mock)
            .await;

        let base = leaked(format!("{}/v1", mock.uri()));
        let registry = ProviderRegistry::new();
        let error = registry
            .chat_completion(
                &compat_def(base),
                Some("test-key"),
                None,
                &json!({ "model": "m", "messages": [] }),
            )
            .await
            .unwrap_err();
        assert!(matches!(error, ProviderError::RateLimited(_)));
    }

    #[test]
    fn registry_lists_all_providers() {
        let registry = ProviderRegistry::new();
        assert_eq!(registry.list().len(), 105);
        assert!(registry.get("groq").is_some());
        assert!(registry.get("openai").is_none());
    }

    #[test]
    fn resolves_model_prefixes() {
        let registry = ProviderRegistry::new();
        assert_eq!(
            registry.resolve("groq/llama-3.3-70b").unwrap().platform,
            "groq"
        );
        assert_eq!(
            registry
                .resolve("openrouter/meta-llama/llama-3.3-70b")
                .unwrap()
                .platform,
            "openrouter"
        );
        assert!(registry.resolve("unknown-model").is_none());
    }

    #[test]
    fn gemini_body_translation() {
        let body = json!({
            "model": "gemini-2.0-flash",
            "messages": [
                {"role": "system", "content": "be brief"},
                {"role": "user", "content": "hello"}
            ],
            "temperature": 0.2,
            "max_tokens": 128
        });
        let gemini = to_gemini_body(&body);
        assert_eq!(gemini["contents"][0]["parts"][0]["text"], "hello");
        assert_eq!(gemini["systemInstruction"]["parts"][0]["text"], "be brief");
        assert_eq!(gemini["generationConfig"]["maxOutputTokens"], 128);
    }

    #[test]
    fn gemini_response_translation() {
        let gemini = json!({
            "candidates": [{
                "content": { "parts": [{ "text": "hi there" }] },
                "finishReason": "STOP"
            }],
            "usageMetadata": { "promptTokenCount": 3, "candidatesTokenCount": 2, "totalTokenCount": 5 }
        });
        let openai = from_gemini_response("gemini-2.0-flash", &gemini);
        assert_eq!(openai["choices"][0]["message"]["content"], "hi there");
        assert_eq!(openai["usage"]["total_tokens"], 5);
    }
}
