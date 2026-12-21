pub mod app;
pub mod budget;
pub mod dashboard;
pub mod helpers;
pub mod key_lifecycle;
pub mod middleware;
pub mod routes;
pub mod state;
pub mod transform;

pub use app::{create_app, create_app_with_config, create_app_with_state, start_server};
pub use state::AppState;

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::{Body, to_bytes},
        http::Request,
    };
    use axum_test::TestServer;
    use parking_lot::Mutex;
    use std::collections::HashMap;
    use std::sync::Arc;
    use tower::ServiceExt;

    #[tokio::test]
    async fn test_server_health() {
        let app = create_app().await.unwrap();
        let server = TestServer::new(app).unwrap();

        let response = server.get("/livez").await;
        assert_eq!(response.status_code(), 200);
    }

    #[tokio::test]
    async fn test_dashboard_uses_official_exollmai_favicon() {
        let server = TestServer::new(create_app_with_state(test_state().await).unwrap()).unwrap();

        let page = server.get("/").await;
        assert!(page.text().contains("href=\"/favicon.svg\""));
        assert!(
            page.text()
                .contains("class=\"brand-mark\" src=\"/favicon.svg\"")
        );
        assert!(page.text().contains("href=\"/favicon.ico\""));

        let favicon = server.get("/favicon.svg").await;
        assert_eq!(favicon.status_code(), 200);
        assert_eq!(
            favicon.header("content-type").to_str().unwrap(),
            "image/svg+xml"
        );
        assert!(favicon.text().contains("<svg"));
        assert!(favicon.text().contains("#76F7D0"));

        let favicon = server.get("/favicon.ico").await;
        assert_eq!(favicon.status_code(), 200);
        assert_eq!(
            favicon.header("content-type").to_str().unwrap(),
            "image/x-icon"
        );
    }

    #[tokio::test]
    async fn test_desktop_quick_panel_uses_dashboard_theme_and_glass_wallpaper() {
        let state = test_state().await;
        state.db.set_setting("theme", "light").await.unwrap();
        let server = TestServer::new(create_app_with_state(state).unwrap()).unwrap();

        let panel = server.get("/tray").await;
        assert_eq!(panel.status_code(), 200);
        let html = panel.text();
        assert!(html.contains("<html lang=\"en\" data-theme=\"light\""));
        assert!(html.contains("class=\"workspace-wallpaper-layer\""));
        assert!(html.contains("class=\"tray-panel\""));
        assert!(html.contains("data-open-dashboard"));
        assert!(html.contains("data-copy-key"));
        assert!(html.contains("data-autostart"));
        assert!(html.contains("backdrop-filter:blur(26px) saturate(155%)"));
        assert!(html.contains("applyWallpaper();"));
    }

    #[tokio::test]
    async fn test_desktop_usage_summary_counts_requests_tokens_and_success_rate() {
        let state = test_state().await;
        exollmapi_db::repository::log_request(
            state.db.pool(),
            &exollmapi_db::repository::NewRequest {
                platform: "openai",
                model_id: "gpt-test",
                key_id: None,
                status: "success",
                input_tokens: 10,
                output_tokens: 5,
                latency_ms: 100,
                error: None,
                requested_model: Some("gpt-test"),
                ttfb_ms: Some(50),
                served_model: Some("gpt-test"),
                model_db_id: None,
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
        exollmapi_db::repository::log_request(
            state.db.pool(),
            &exollmapi_db::repository::NewRequest {
                platform: "openai",
                model_id: "gpt-test",
                key_id: None,
                status: "error",
                input_tokens: 3,
                output_tokens: 0,
                latency_ms: 100,
                error: Some("test failure"),
                requested_model: Some("gpt-test"),
                ttfb_ms: None,
                served_model: None,
                model_db_id: None,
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
        let server = TestServer::new(create_app_with_state(state).unwrap()).unwrap();

        let summary = server.get("/api/desktop/summary").await;
        assert_eq!(summary.status_code(), 200);
        let summary: serde_json::Value = summary.json();
        assert_eq!(summary["requestsToday"], 2);
        assert_eq!(summary["tokensToday"], 18);
        assert_eq!(summary["successRate"], 50.0);
        assert_eq!(summary["hourlyRequests"].as_array().unwrap().len(), 24);
        assert_eq!(summary["lastModel"], "gpt-test");
    }

    #[tokio::test]
    async fn test_desktop_copy_key_endpoint_initializes_and_reuses_unified_key() {
        let state = test_state().await;
        let server = TestServer::new(create_app_with_state(state.clone()).unwrap()).unwrap();

        let first = server.get("/api/settings/api-key").await;
        assert_eq!(first.status_code(), 200);
        let first_key = first.json::<serde_json::Value>()["apiKey"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(first_key.starts_with("sk-exo-"));

        let second = server.get("/api/settings/api-key").await;
        assert_eq!(second.status_code(), 200);
        assert_eq!(second.json::<serde_json::Value>()["apiKey"], first_key);
        assert_eq!(
            state
                .db
                .get_setting("unified_api_key")
                .await
                .unwrap()
                .as_deref(),
            Some(first_key.as_str())
        );
    }

    fn test_state_with_database(
        config: exollmapi_core::Config,
        db: exollmapi_db::Database,
    ) -> AppState {
        let scorer = Arc::new(exollmapi_router::ModelScorer::new(
            exollmapi_router::ScoringConfig::default(),
        ));
        AppState {
            config: Arc::new(config),
            db: Arc::new(db),
            router: Arc::new(exollmapi_router::Router::new(scorer)),
            providers: Arc::new(exollmapi_providers::ProviderRegistry::new()),
            budget_reservations: Arc::new(Mutex::new(HashMap::new())),
            undo_key_clear: Arc::new(tokio::sync::Mutex::new(None)),
            started_at: std::time::Instant::now(),
        }
    }

    async fn test_state() -> AppState {
        let config = exollmapi_core::Config::default();
        let db = exollmapi_db::Database::new_in_memory().await.unwrap();
        exollmapi_db::run_migrations(db.pool()).await.unwrap();
        test_state_with_database(config, db)
    }

    #[tokio::test]
    async fn test_playground_auto_detects_keyed_provider_without_models() {
        let state = test_state().await;
        state
            .db
            .add_key("groq", "detect", "gsk-test-1234567890", None)
            .await
            .unwrap();
        let app = create_app_with_state(state.clone()).unwrap();
        let server = TestServer::new(app).unwrap();

        let page = server.get("/legacy/playground").await;
        assert_eq!(page.status_code(), 200);
        let html = page.text();
        assert!(html.contains(".playground-shell .sidebar{display:none}"));
        assert!(html.contains("data-settings-rail"));
        assert!(html.contains("data-conversation-select"));
        assert!(html.contains("data-save-conversation"));
        assert!(html.contains("data-delete-conversation"));
        assert!(html.contains("async function saveConversation"));
        assert!(html.contains("data-wallpaper-picker"));
        assert!(html.contains("Workspace wallpaper"));
        assert!(html.contains("assets/wallpaper/default.jpg"));
        assert!(html.contains("video/webm"));
        assert!(html.contains("createObjectStore(\"wallpapers\")"));
        assert!(html.contains("/api/wallpaper/convert"));
        assert!(html.contains("/assets/wallpaper/custom.gif"));
        assert!(html.contains("backdrop-filter:blur(20px) saturate(145%)"));
        assert!(html.contains("html{min-height:100%;background:#111927}"));
        assert!(html.contains("fetchpriority=\"high\""));
        assert!(html.contains(
            "<body><div class=\"workspace-wallpaper-layer\" aria-hidden=\"true\"></div>"
        ));
        assert!(html.contains(".app-shell{position:relative;z-index:1;background:transparent}"));
        assert!(html.contains("function updateWallpaperPreviews()"));
        assert!(html.contains(
            "updateWallpaperPreviews();filterModels();filterPicker();applySettingsRail()"
        ));
        assert!(html.contains("form.id!==\"playground-form\""));
        assert!(html.contains("if(push&&hasMessages)await saveConversation(true)"));
        assert!(html.contains("!event.shiftKey&&!event.isComposing"));
        assert!(html.contains("function startNewConversation"));
        assert!(html.contains("async function deleteConversation"));
        assert!(html.contains(".playground-page .message.user{margin-left:auto;margin-right:0}"));
        assert!(html.contains("data-picker-catalog"));
        assert!(html.contains("data-picker-model-list"));
        assert!(html.contains(".settings-rail .picker-provider-list{display:flex;flex:none"));
        assert!(html.contains("function appendPendingTurn(message)"));
        assert!(html.contains("messages.querySelector(\".empty-chat\")?.remove()"));
        assert!(html.contains("Finding an available model…"));
        assert!(
            html.contains("typing.setAttribute(\"aria-label\",\"Waiting for a model response\")")
        );
        assert!(html.contains("name=\"temperature\""));
        assert!(html.contains("name=\"web_search\""));
        assert!(html.contains("groq/__detect__"));
        assert!(html.contains("Detect models"));
        assert!(html.contains("Keys are ready"));

        // Registering a model for the platform replaces the detect option with
        // the live catalog entry on the next render.
        state
            .db
            .upsert_model(&exollmapi_core::wire::Model {
                id: 0,
                platform: exollmapi_core::platform::Platform::Groq,
                model_id: "llama-3.3-70b-versatile".into(),
                display_name: "Llama 3.3 70B".into(),
                intelligence_rank: 50,
                speed_rank: 50,
                size_label: String::new(),
                rpm_limit: None,
                rpd_limit: None,
                tpm_limit: None,
                tpd_limit: None,
                monthly_token_budget: String::new(),
                context_window: None,
                enabled: true,
                supports_vision: false,
                supports_tools: true,
                source: Some("discovered".into()),
                key_id: Some(1),
                endpoint_scope: None,
            })
            .await
            .unwrap();
        let page = server.get("/legacy/playground").await;
        let html = page.text();
        assert!(html.contains("groq/llama-3.3-70b-versatile"));
        assert!(!html.contains(
            "<button type=\"button\" class=\"picker-model\" data-picker-model=\"groq/llama-3.3-70b-versatile\""
        ));
        assert!(!html.contains("groq/__detect__"));
        assert!(html.contains("data-submit-status aria-live=\"polite\""));
    }

    #[tokio::test]
    async fn test_playground_auto_without_models_prompts_for_provider_detection() {
        let app = create_app_with_state(test_state().await).unwrap();
        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/ui/playground/chat")
                    .header("content-type", "application/x-www-form-urlencoded")
                    .body(Body::from("model=auto&message=hello"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), axum::http::StatusCode::OK);
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let html = String::from_utf8_lossy(&body);
        assert!(html.contains("No models are available yet."));
        assert!(html.contains("Detect models"));
    }

    #[tokio::test]
    async fn test_search_and_decision_models_can_be_toggled() {
        let state = test_state().await;
        let search_id = exollmapi_db::repository::insert_media_model(
            state.db.pool(),
            "groq",
            "test-search",
            "Test Search",
            "search",
            true,
            "",
            None,
            None,
            "test",
        )
        .await
        .unwrap();
        let decision_id = exollmapi_db::repository::insert_media_model(
            state.db.pool(),
            "groq",
            "test-decision",
            "Test Decision",
            "decision",
            true,
            "",
            None,
            None,
            "test",
        )
        .await
        .unwrap();
        let fusion_id = exollmapi_db::repository::insert_media_model(
            state.db.pool(),
            "groq",
            "test-fusion",
            "Test Fusion",
            "fusion",
            true,
            "",
            None,
            None,
            "test",
        )
        .await
        .unwrap();

        let _ = dashboard::ui_bulk_toggle_models(
            axum::extract::State(state.clone()),
            axum::Form(HashMap::from([
                ("mode".to_owned(), "search".to_owned()),
                ("platform".to_owned(), "groq".to_owned()),
                ("enabled".to_owned(), "0".to_owned()),
            ])),
        )
        .await;
        let _ = dashboard::ui_toggle_model(
            axum::extract::State(state.clone()),
            axum::Form(HashMap::from([
                ("mode".to_owned(), "decision".to_owned()),
                ("id".to_owned(), decision_id.to_string()),
                ("enabled".to_owned(), "0".to_owned()),
            ])),
        )
        .await;
        let _ = dashboard::ui_toggle_model(
            axum::extract::State(state.clone()),
            axum::Form(HashMap::from([
                ("mode".to_owned(), "fusion".to_owned()),
                ("id".to_owned(), fusion_id.to_string()),
                ("enabled".to_owned(), "0".to_owned()),
            ])),
        )
        .await;

        let search_enabled: i64 =
            sqlx::query_scalar("SELECT enabled FROM media_models WHERE id = ?")
                .bind(search_id)
                .fetch_one(state.db.pool())
                .await
                .unwrap();
        let decision_enabled: i64 =
            sqlx::query_scalar("SELECT enabled FROM media_models WHERE id = ?")
                .bind(decision_id)
                .fetch_one(state.db.pool())
                .await
                .unwrap();
        let fusion_enabled: i64 =
            sqlx::query_scalar("SELECT enabled FROM media_models WHERE id = ?")
                .bind(fusion_id)
                .fetch_one(state.db.pool())
                .await
                .unwrap();
        assert_eq!(search_enabled, 0);
        assert_eq!(decision_enabled, 0);
        assert_eq!(fusion_enabled, 0);
    }

    #[tokio::test]
    async fn test_rust_dashboard_routes_and_api_not_found() {
        let state = test_state().await;
        let custom_key_id = state
            .db
            .add_key(
                "custom",
                "Local custom",
                "test-custom-key",
                Some("http://127.0.0.1:8080/v1"),
            )
            .await
            .unwrap();
        for (label, key) in [
            ("cheapllm-1", "test-cheapllm-key-1"),
            ("cheapllm-2", "test-cheapllm-key-2"),
        ] {
            state
                .db
                .add_key("cheapllm", label, key, None)
                .await
                .unwrap();
        }
        state
            .db
            .upsert_model(&exollmapi_core::wire::Model {
                id: 0,
                platform: exollmapi_core::platform::Platform::Groq,
                model_id: "llama-test".into(),
                display_name: "Llama Test".into(),
                intelligence_rank: 50,
                speed_rank: 50,
                size_label: String::new(),
                rpm_limit: None,
                rpd_limit: None,
                tpm_limit: None,
                tpd_limit: None,
                monthly_token_budget: String::new(),
                context_window: None,
                enabled: true,
                supports_vision: false,
                supports_tools: true,
                source: Some("test".into()),
                key_id: None,
                endpoint_scope: None,
            })
            .await
            .unwrap();
        let app = create_app_with_state(state).unwrap();
        let server = TestServer::new(app).unwrap();
        for path in ["/", "/models/chat", "/keys"] {
            let response = server.get(path).await;
            assert_eq!(
                response.status_code(),
                200,
                "dashboard path {path} returned {}: {}",
                response.status_code(),
                response.text()
            );
            assert!(response.text().contains("<div class=\"app-shell\">"));
            assert!(response.text().contains("<script>"));
            assert!(response.text().contains("navigate(url.href)"));
            assert!(response.text().contains("data-design=\"console\""));
            if path == "/models/chat" {
                assert!(response.text().contains("data-provider-group=\"groq\""));
                assert!(response.text().contains("preserveModelState"));
                assert!(response.text().contains("/assets/icons/models/meta.png"));
            }
            assert!(!response.text().contains("pixel-world"));
            assert!(!response.text().contains("/assets/fonts/"));
            assert_eq!(
                response.header("x-exollmai-dashboard").to_str().unwrap(),
                "rust"
            );
            assert_eq!(
                response.header("referrer-policy").to_str().unwrap(),
                "no-referrer"
            );
        }

        let analytics = server.get("/analytics").await;
        assert_eq!(analytics.status_code(), 200);
        assert!(analytics.text().contains("Request success"));
        assert!(analytics.text().contains("Model usage"));

        let unified_key = server.get("/keys").await;
        assert_eq!(unified_key.status_code(), 200);
        let unified_html = unified_key.text();
        assert_eq!(
            unified_html
                .matches("data-key-provider=\"cheapllm\"")
                .count(),
            1
        );
        assert!(unified_html.contains("2 keys · 0 healthy"));
        assert_eq!(
            unified_html
                .matches("class=\"key-row provider-key-row\"")
                .count(),
            3
        );
        assert!(unified_html.contains(&format!(
            "/assets/icons/providers/custom-{custom_key_id}.png"
        )));
        assert!(unified_html.contains("provider favicon is fetched automatically"));
        let endpoint_context = unified_html
            .split("Base URL")
            .nth(1)
            .map(|section| section.chars().take(100).collect::<String>())
            .unwrap_or_default();
        assert!(
            unified_html.contains("http://127.0.0.1:20087/v1"),
            "Base URL section: {endpoint_context}"
        );

        let fallback_icon = server.get("/assets/icons/providers/custom.png").await;
        assert_eq!(fallback_icon.status_code(), 200);
        assert_eq!(
            fallback_icon
                .header("content-type")
                .to_str()
                .unwrap()
                .split(';')
                .next(),
            Some("image/svg+xml")
        );
        assert!(fallback_icon.text().contains(">C</text>"));

        let custom_key_icon = server
            .get(&format!(
                "/assets/icons/providers/custom-{custom_key_id}.png"
            ))
            .await;
        assert_eq!(custom_key_icon.status_code(), 200);
        assert_eq!(
            custom_key_icon.header("content-type").to_str().unwrap(),
            "image/svg+xml"
        );
        assert!(custom_key_icon.text().contains(">C</text>"));

        for path in [
            "/assets/icons/providers/cheapllm.png?v=providers-20261213",
            "/assets/icons/providers/kilo.png?v=providers-20261213",
        ] {
            let response = server.get(path).await;
            assert_eq!(response.status_code(), 200, "icon path {path}");
            assert_eq!(
                response.header("content-type").to_str().unwrap(),
                "image/png"
            );
        }

        let model_icon = server.get("/assets/icons/models/deepseek.png").await;
        assert_eq!(model_icon.status_code(), 200);
        assert_eq!(
            model_icon
                .header("content-type")
                .to_str()
                .unwrap()
                .split(';')
                .next(),
            Some("image/png")
        );
        let ornith_icon = server.get("/assets/icons/models/ornith.png").await;
        assert_eq!(ornith_icon.status_code(), 200);
        assert_eq!(
            ornith_icon.header("content-type").to_str().unwrap(),
            "image/png"
        );
        for path in [
            "/assets/icons/models/playai.svg",
            "/assets/icons/models/reve.svg",
        ] {
            let response = server.get(path).await;
            assert_eq!(response.status_code(), 200, "icon path {path}");
            assert_eq!(
                response.header("content-type").to_str().unwrap(),
                "image/svg+xml"
            );
        }
        assert_eq!(server.get("/assets/app.js").await.status_code(), 404);
        assert_eq!(
            server.get("/assets/pixel/workshop.png").await.status_code(),
            404
        );
        assert_eq!(
            server.get("/assets/fonts/geist.woff2").await.status_code(),
            404
        );
        let missing_api = server.get("/api/not-a-route").await;
        assert_eq!(missing_api.status_code(), 404);
        assert!(!missing_api.text().contains("<div class=\"app-shell\">"));
    }

    #[tokio::test]
    async fn test_image_request_without_vision_model_is_422() {
        let state = test_state().await;
        state
            .db
            .upsert_model(&exollmapi_core::wire::Model {
                id: 0,
                platform: exollmapi_core::platform::Platform::Groq,
                model_id: "text-only".into(),
                display_name: "Text only".into(),
                intelligence_rank: 50,
                speed_rank: 50,
                size_label: String::new(),
                rpm_limit: None,
                rpd_limit: None,
                tpm_limit: None,
                tpd_limit: None,
                monthly_token_budget: String::new(),
                context_window: None,
                enabled: true,
                supports_vision: false,
                supports_tools: true,
                source: Some("discovered".into()),
                key_id: None,
                endpoint_scope: None,
            })
            .await
            .unwrap();
        let app = create_app_with_state(state).unwrap();
        let server = TestServer::new(app).unwrap();

        let response = server
            .post("/v1/chat/completions")
            .json(&serde_json::json!({
                "model": "groq/text-only",
                "messages": [{
                    "role": "user",
                    "content": [
                        { "type": "text", "text": "what is this?" },
                        { "type": "image_url", "image_url": { "url": "data:image/png;base64,AAAA" } }
                    ]
                }]
            }))
            .await;
        assert_eq!(response.status_code(), 422);
        let body: serde_json::Value = response.json();
        assert_eq!(body["error"]["code"], "no_vision_model");
        assert!(
            body["error"]["message"]
                .as_str()
                .unwrap()
                .contains("no vision-capable model")
        );
    }

    #[tokio::test]
    async fn test_admin_routes() {
        let app = create_app_with_state(test_state().await).unwrap();
        let server = TestServer::new(app).unwrap();

        let status = server.get("/api/status").await;
        assert_eq!(status.status_code(), 200);
        let body: serde_json::Value = status.json();
        assert_eq!(body["providers"], 105);

        let providers = server.get("/api/keys/providers").await;
        assert_eq!(providers.status_code(), 200);
        let body: serde_json::Value = providers.json();
        assert_eq!(body["providers"].as_array().unwrap().len(), 105);

        let created = server
            .post("/api/keys")
            .json(&serde_json::json!({
                "platform": "groq",
                "label": "test",
                "key": "gsk-test-1234567890"
            }))
            .await;
        assert_eq!(created.status_code(), 201);

        let keys = server.get("/api/keys").await;
        assert_eq!(keys.status_code(), 200);
        let body: serde_json::Value = keys.json();
        assert_eq!(body.as_array().unwrap().len(), 1);
        assert_eq!(body[0]["platform"], "groq");

        let reveal = server.post("/api/keys/1/reveal").await;
        assert_eq!(reveal.status_code(), 200);
        let body: serde_json::Value = reveal.json();
        assert_eq!(body["key"], "gsk-test-1234567890");

        let deleted = server.delete("/api/keys/1").await;
        assert_eq!(deleted.status_code(), 200);

        let created = server
            .post("/api/models")
            .json(&serde_json::json!({
                "platform": "groq",
                "modelId": "llama-3.3-70b-versatile",
                "displayName": "Llama 3.3 70B",
                "contextWindow": 128000
            }))
            .await;
        assert_eq!(created.status_code(), 201);

        let models = server.get("/api/models").await;
        assert_eq!(models.status_code(), 200);
        let body: serde_json::Value = models.json();
        assert_eq!(body.as_array().unwrap().len(), 1);
        assert_eq!(body[0]["source"], "custom");

        let profile = server
            .post("/api/profiles")
            .json(&serde_json::json!({ "name": "fallback-smoke" }))
            .await;
        assert_eq!(profile.status_code(), 201);
        let profile_id: i64 = {
            let pbody: serde_json::Value = profile.json();
            pbody["id"].as_i64().unwrap() as i64
        };

        let activated = server
            .post("/api/profiles/active")
            .json(&serde_json::json!({ "profileId": profile_id }))
            .await;
        assert_eq!(activated.status_code(), 200);

        let fallback = server
            .put("/api/fallback")
            .json(&serde_json::json!([{ "modelDbId": 1, "priority": 1, "enabled": true }]))
            .await;
        assert_eq!(fallback.status_code(), 200);

        let body: serde_json::Value = server.get("/api/fallback").await.json();
        assert_eq!(body.as_array().unwrap().len(), 1);
        assert_eq!(body[0]["modelDbId"], 1);

        // A disabled model drops out of the chain read.
        let patched = server
            .patch("/api/models/1")
            .json(&serde_json::json!({ "enabled": false }))
            .await;
        assert_eq!(patched.status_code(), 200);

        let body: serde_json::Value = server.get("/api/fallback").await.json();
        assert_eq!(body.as_array().unwrap().len(), 0);

        let settings = server
            .put("/api/settings")
            .json(&serde_json::json!({ "theme": "dark" }))
            .await;
        assert_eq!(settings.status_code(), 200);
        let body: serde_json::Value = server.get("/api/settings").await.json();
        assert_eq!(body["theme"], "dark");

        let deleted = server.delete("/api/models/1").await;
        assert_eq!(deleted.status_code(), 200);
    }

    #[tokio::test]
    async fn test_conversation_api_saves_updates_lists_and_deletes() {
        let app = create_app_with_state(test_state().await).unwrap();
        let server = TestServer::new(app).unwrap();
        let messages = serde_json::json!([
            { "role": "user", "content": "Hello" },
            { "role": "assistant", "content": "Hi there" }
        ]);

        let created = server
            .post("/api/conversations")
            .json(&serde_json::json!({
                "title": "Greeting",
                "messages": messages,
                "model": "auto",
                "systemPrompt": "Be concise."
            }))
            .await;
        assert_eq!(created.status_code(), 200);
        let created: serde_json::Value = created.json();
        let id = created["id"].as_i64().unwrap();
        assert_eq!(created["messages"], messages);
        assert_eq!(created["systemPrompt"], "Be concise.");

        let listed: serde_json::Value = server.get("/api/conversations").await.json();
        assert_eq!(listed.as_array().unwrap().len(), 1);
        assert_eq!(listed[0]["id"], id);

        let updated = server
            .put(&format!("/api/conversations/{id}"))
            .json(&serde_json::json!({
                "title": "Updated greeting",
                "messages": [{ "role": "user", "content": "Hello again" }]
            }))
            .await;
        assert_eq!(updated.status_code(), 200);
        let updated: serde_json::Value = updated.json();
        assert_eq!(updated["title"], "Updated greeting");
        assert_eq!(updated["messages"][0]["content"], "Hello again");

        let deleted = server.delete(&format!("/api/conversations/{id}")).await;
        assert_eq!(deleted.status_code(), 200);
        assert_eq!(
            server
                .get(&format!("/api/conversations/{id}"))
                .await
                .status_code(),
            404
        );
    }

    #[tokio::test]
    async fn test_conversation_api_persists_to_configured_sqlite_database() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let temp_dir = std::env::temp_dir().join(format!(
            "exollmapi-conversations-{}-{nonce}",
            std::process::id()
        ));
        let mut config = exollmapi_core::Config::default();
        config.database.path = temp_dir.join("exollmai.sqlite");
        let db = exollmapi_db::Database::new(&config.database).await.unwrap();
        exollmapi_db::run_migrations(db.pool()).await.unwrap();
        let state = test_state_with_database(config.clone(), db);
        let app = create_app_with_state(state.clone()).unwrap();
        let server = TestServer::new(app).unwrap();
        let messages = serde_json::json!([
            { "role": "user", "content": "Persist this" },
            { "role": "assistant", "content": "Saved in SQLite" }
        ]);

        let created = server
            .post("/api/conversations")
            .json(&serde_json::json!({
                "title": "SQLite persistence",
                "messages": messages
            }))
            .await;
        assert_eq!(created.status_code(), 200);

        drop(server);
        drop(state);
        let reopened = exollmapi_db::Database::new(&config.database).await.unwrap();
        let persisted: String = sqlx::query_scalar(
            "SELECT messages_json FROM playground_conversations WHERE title = ?",
        )
        .bind("SQLite persistence")
        .fetch_one(reopened.pool())
        .await
        .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&persisted).unwrap(),
            messages
        );

        reopened.close().await;
        std::fs::remove_dir_all(temp_dir).unwrap();
    }

    #[tokio::test]
    async fn test_default_wallpaper_asset_and_custom_wallpaper_controls() {
        let server = TestServer::new(create_app_with_state(test_state().await).unwrap()).unwrap();

        let wallpaper = server.get("/assets/wallpaper/default.jpg").await;
        assert_eq!(wallpaper.status_code(), 200);
        assert_eq!(
            wallpaper.header("content-type").to_str().unwrap(),
            "image/jpeg"
        );
        assert!(
            wallpaper
                .header("cache-control")
                .to_str()
                .unwrap()
                .contains("max-age=86400")
        );

        let settings = server.get("/settings").await.text();
        assert!(settings.contains("wallpaper-preview"));
        assert!(settings.contains("data-wallpaper-picker"));
        assert!(settings.contains("Use default"));
        assert!(settings.contains("aria-label=\"More navigation\""));
        assert!(settings.contains("aria-label=\"Settings\""));
        assert!(settings.contains("mobile-more-panel"));
        assert!(settings.contains("height:calc(66px + env(safe-area-inset-bottom))"));
        let playground = server.get("/playground").await.text();
        assert!(playground.contains("playground-wallpaper-file"));
        assert!(playground.contains("data-clear-wallpaper"));
        assert!(playground.contains("data-mobile-settings-trigger"));
        assert!(playground.contains("data-settings-backdrop"));
        assert!(playground.contains("matchMedia(\"(max-width:900px)\")"));
        assert!(playground.contains(".playground-page>.settings-rail.collapsed{width:42px"));
    }

    #[tokio::test]
    async fn test_wallpaper_video_conversion_saves_first_twenty_seconds_as_gif() {
        let root =
            std::env::temp_dir().join(format!("exollmai-wallpaper-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let input_path = root.join("source.mp4");
        let fixture = std::process::Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=red:s=64x64:r=5:d=25",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-y",
            ])
            .arg(&input_path)
            .output();
        let Ok(fixture) = fixture else {
            std::fs::remove_dir_all(&root).unwrap();
            return;
        };
        assert!(
            fixture.status.success(),
            "Could not generate the FFmpeg test video: {}",
            String::from_utf8_lossy(&fixture.stderr)
        );
        let video = std::fs::read(&input_path).unwrap();

        let mut config = exollmapi_core::Config::default();
        config.database.path = root.join("app.sqlite");
        let db = exollmapi_db::Database::new_in_memory().await.unwrap();
        exollmapi_db::run_migrations(db.pool()).await.unwrap();
        let state = test_state_with_database(config, db);
        let app = create_app_with_state(state.clone()).unwrap();
        let boundary = "exollmai-wallpaper-test";
        let mut body = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"video\"; filename=\"source.mp4\"\r\nContent-Type: video/mp4\r\n\r\n"
        )
        .into_bytes();
        body.extend_from_slice(&video);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/wallpaper/convert")
                    .header(
                        "content-type",
                        format!("multipart/form-data; boundary={boundary}"),
                    )
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), axum::http::StatusCode::OK);
        assert_eq!(
            response
                .headers()
                .get("content-type")
                .unwrap()
                .to_str()
                .unwrap(),
            "image/gif"
        );
        let gif = to_bytes(response.into_body(), 26 * 1024 * 1024)
            .await
            .unwrap();
        assert!(gif.starts_with(b"GIF8"));
        assert_eq!(gif.last(), Some(&0x3b));

        let saved_gif = root.join("wallpapers/workspace-wallpaper.gif");
        assert_eq!(std::fs::read(&saved_gif).unwrap(), gif.as_ref());
        let duration = std::process::Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-show_entries",
                "format=duration",
                "-of",
                "default=noprint_wrappers=1:nokey=1",
            ])
            .arg(&saved_gif)
            .output()
            .unwrap();
        assert!(duration.status.success());
        let seconds = String::from_utf8_lossy(&duration.stdout)
            .trim()
            .parse::<f64>()
            .unwrap();
        assert!((19.8..=20.2).contains(&seconds), "GIF duration: {seconds}");

        let app = create_app_with_state(state.clone()).unwrap();
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/assets/wallpaper/custom.gif")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), axum::http::StatusCode::OK);
        assert_eq!(
            to_bytes(response.into_body(), 26 * 1024 * 1024)
                .await
                .unwrap(),
            gif
        );

        let app = create_app_with_state(state).unwrap();
        let response = app
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri("/api/wallpaper/custom")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), axum::http::StatusCode::NO_CONTENT);
        assert!(!saved_gif.exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn test_theme_form_updates_the_saved_theme() {
        let state = test_state().await;
        let app = create_app_with_state(state.clone()).unwrap();
        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/ui/settings/theme")
                    .header("content-type", "application/x-www-form-urlencoded")
                    .body(Body::from("theme=light&return_to=%2Fsettings"))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert!(response.status().is_redirection());
        assert_eq!(response.headers().get("location").unwrap(), "/settings");
        assert_eq!(
            state.db.get_setting("theme").await.unwrap().as_deref(),
            Some("light")
        );
    }

    #[tokio::test]
    async fn test_search_engines_and_missing_keys() {
        let app = create_app_with_state(test_state().await).unwrap();
        let server = TestServer::new(app).unwrap();

        let response = server.get("/v1/search/engines").await;
        assert_eq!(response.status_code(), 200);
        let body: serde_json::Value = response.json();
        assert_eq!(body["data"].as_array().unwrap().len(), 10);

        let response = server
            .post("/v1/search")
            .json(&serde_json::json!({ "query": "rust lang", "engine": "brave-search" }))
            .await;
        assert_eq!(response.status_code(), 502);
        let body: serde_json::Value = response.json();
        assert!(
            body["error"]["message"]
                .as_str()
                .unwrap()
                .contains("search error")
        );
    }

    #[tokio::test]
    async fn test_chat_without_key_fails_cleanly() {
        let app = create_app_with_state(test_state().await).unwrap();
        let server = TestServer::new(app).unwrap();

        let response = server
            .post("/v1/chat/completions")
            .json(&serde_json::json!({
                "model": "mistral/mistral-small-latest",
                "messages": [{ "role": "user", "content": "hi" }]
            }))
            .await;
        assert_ne!(response.status_code(), 200);
        let body: serde_json::Value = response.json();
        assert!(
            body["error"]["message"]
                .as_str()
                .unwrap()
                .contains("API key configured")
        );
    }

    #[tokio::test]
    async fn test_embedded_dashboard_and_health_routes_in_process() {
        let app = create_app_with_state(test_state().await).unwrap();

        let response = app
            .clone()
            .oneshot(Request::get("/").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        let html = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        assert!(std::str::from_utf8(&html).unwrap().contains("ExoLlmAI"));

        let response = app
            .clone()
            .oneshot(Request::get("/readyz").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), 200);

        let response = app
            .oneshot(Request::get("/v1/health").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let health: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(health["status"], "ok");
    }
}
