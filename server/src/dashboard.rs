use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::Path as FsPath,
    time::Instant,
};

use crate::state::AppState;
use axum::{
    body::Body,
    extract::{Form, Multipart, Path, Query, State},
    http::{Request, StatusCode, header},
    response::{Html, IntoResponse, Json, Redirect, Response},
};
use serde_json::json;

/// Render the dashboard in Rust.
pub async fn dashboard(
    State(state): State<AppState>,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    (
        [(
            header::HeaderName::from_static("x-exollmai-dashboard"),
            "rust",
        )],
        Html(render_page("models/chat", true, &query, &state, None).await),
    )
}

pub async fn page(
    State(state): State<AppState>,
    Path(path): Path<String>,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    let path = path.trim_matches('/');
    if is_api_path(path) {
        return (StatusCode::NOT_FOUND, "Not found").into_response();
    }
    (
        [(
            header::HeaderName::from_static("x-exollmai-dashboard"),
            "rust",
        )],
        Html(render_page(path, false, &query, &state, None).await),
    )
        .into_response()
}

pub async fn rust_dashboard_fallback(
    State(state): State<AppState>,
    request: Request<Body>,
) -> Response {
    let path = request.uri().path();
    if !matches!(
        *request.method(),
        axum::http::Method::GET | axum::http::Method::HEAD
    ) || is_api_path(path.trim_start_matches('/'))
    {
        return StatusCode::NOT_FOUND.into_response();
    }

    let relative = path.trim_matches('/');
    if relative == "assets" || relative.starts_with("assets/") {
        return StatusCode::NOT_FOUND.into_response();
    }

    let query = url::form_urlencoded::parse(request.uri().query().unwrap_or_default().as_bytes())
        .into_owned()
        .collect::<HashMap<_, _>>();
    let html = render_page(relative, false, &query, &state, None).await;
    let response = Response::builder()
        .status(StatusCode::OK)
        .header("x-exollmai-dashboard", "rust")
        .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
        .header(header::REFERRER_POLICY, "no-referrer")
        .body(if *request.method() == axum::http::Method::HEAD {
            Body::empty()
        } else {
            Body::from(html)
        })
        .unwrap();
    response
}

pub async fn desktop_summary(State(state): State<AppState>) -> Response {
    let now = chrono::Utc::now();
    let day_start = now
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .expect("midnight is a valid time")
        .format("%Y-%m-%d %H:%M:%S")
        .to_string();
    let day_end = (now.date_naive() + chrono::Days::new(1))
        .and_hms_opt(0, 0, 0)
        .expect("midnight is a valid time")
        .format("%Y-%m-%d %H:%M:%S")
        .to_string();
    let hourly = match sqlx::query(
        "SELECT CAST(strftime('%H', created_at) AS INTEGER) AS hour,
                COUNT(*) AS requests,
                COALESCE(SUM(input_tokens + output_tokens), 0) AS tokens,
                COALESCE(SUM(CASE WHEN status = 'success' THEN 1 ELSE 0 END), 0) AS successes
         FROM requests
         WHERE created_at >= ? AND created_at < ?
         GROUP BY hour",
    )
    .bind(&day_start)
    .bind(&day_end)
    .fetch_all(state.db.pool())
    .await
    {
        Ok(rows) => rows,
        Err(error) => {
            tracing::error!(%error, "Could not load desktop usage summary");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error":{"message":"Could not load usage summary."}})),
            )
                .into_response();
        }
    };

    let mut requests_today = 0i64;
    let mut tokens_today = 0i64;
    let mut successes_today = 0i64;
    let mut hourly_requests = vec![0i64; 24];
    for row in hourly {
        use sqlx::Row;
        let hour = row.get::<i64, _>("hour");
        let requests = row.get::<i64, _>("requests");
        requests_today += requests;
        tokens_today += row.get::<i64, _>("tokens");
        successes_today += row.get::<i64, _>("successes");
        if let Some(bucket) = usize::try_from(hour)
            .ok()
            .and_then(|hour| hourly_requests.get_mut(hour))
        {
            *bucket = requests;
        }
    }

    let last_model = match sqlx::query_scalar::<_, String>(
        "SELECT model_id FROM requests ORDER BY id DESC LIMIT 1",
    )
    .fetch_optional(state.db.pool())
    .await
    {
        Ok(model) => model,
        Err(error) => {
            tracing::error!(%error, "Could not load the last desktop model");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error":{"message":"Could not load usage summary."}})),
            )
                .into_response();
        }
    };
    Json(json!({
        "requestsToday": requests_today,
        "tokensToday": tokens_today,
        "successRate": if requests_today == 0 { 0.0 } else {
            (successes_today as f64 / requests_today as f64 * 1000.0).round() / 10.0
        },
        "hourlyRequests": hourly_requests,
        "lastModel": last_model,
        "uptimeSeconds": state.uptime_secs(),
    }))
    .into_response()
}

async fn tray_page(state: &AppState) -> String {
    let saved_theme = state.db.get_setting("theme").await.ok().flatten();
    let theme = if saved_theme.as_deref() == Some("light") {
        "light"
    } else {
        "dark"
    };
    let mut html = String::with_capacity(STYLE.len() + GLASS_STYLE.len() + 12000);
    html.push_str("<!doctype html><html lang=\"en\" data-theme=\"");
    html.push_str(theme);
    html.push_str("\" data-design=\"console\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><meta name=\"color-scheme\" content=\"dark light\"><link rel=\"icon\" type=\"image/svg+xml\" href=\"/favicon.svg\"><link rel=\"preload\" as=\"image\" href=\"/assets/wallpaper/default.jpg?v=20261218\" fetchpriority=\"high\"><title>ExoLlmAI · Quick panel</title><style>");
    html.push_str(STYLE);
    html.push_str(EXTRA_STYLE);
    html.push_str(GLASS_STYLE);
    html.push_str(DESIGN_STYLE);
    html.push_str(APP_STYLE);
    html.push_str(WALLPAPER_STYLE);
    html.push_str(TRAY_STYLE);
    html.push_str("</style></head><body><div class=\"workspace-wallpaper-layer\" aria-hidden=\"true\"></div><main class=\"tray-panel\"><header class=\"tray-header\"><img src=\"/favicon.svg\" alt=\"\"><div class=\"tray-brand\"><strong>ExoLlmAI</strong><span>127.0.0.1:20087</span></div><div class=\"tray-status\"><i></i><span data-server-status>Running</span></div><button class=\"tray-close\" type=\"button\" data-dismiss-panel aria-label=\"Close quick panel\">×</button></header><section class=\"tray-metrics\"><article class=\"tray-metric\"><strong data-requests-today>—</strong><span>Requests today</span><small data-success-rate>Local gateway</small></article><article class=\"tray-metric\"><strong data-tokens-today>—</strong><span>Tokens today</span></article></section><section class=\"tray-activity\" aria-label=\"Requests in the last 24 hours\"><div class=\"tray-bars\" data-request-bars></div><div class=\"tray-bar-labels\"><span>24h ago</span><span>Today</span></div></section><div class=\"tray-last-model\"><span>Last model</span><strong data-last-model>—</strong></div><section class=\"tray-actions\"><button class=\"tray-button primary\" type=\"button\" data-open-dashboard>Open Dashboard</button><button class=\"tray-button\" type=\"button\" data-copy-key>Copy Key</button><button class=\"tray-button\" type=\"button\" data-copy-openai>Copy OpenAI URL</button><button class=\"tray-button\" type=\"button\" data-copy-claude>Copy Claude URL</button></section><footer class=\"tray-footer\"><button class=\"tray-autostart\" type=\"button\" role=\"switch\" aria-checked=\"false\" data-autostart><i></i><span>Start at login</span></button><span class=\"tray-version\">v0.1.0</span><button class=\"tray-quit\" type=\"button\" data-quit>Quit</button></footer><p class=\"tray-feedback\" data-tray-feedback role=\"status\" aria-live=\"polite\"></p></main>");
    html.push_str(APP_SCRIPT);
    html.push_str(TRAY_SCRIPT);
    html.push_str("</body></html>");
    html
}

fn is_api_path(path: &str) -> bool {
    ["api", "v1", "v1beta", "mcp", "livez", "readyz"]
        .iter()
        .any(|prefix| path == *prefix || path.starts_with(&format!("{prefix}/")))
}

async fn render_page(
    path: &str,
    landing: bool,
    query: &HashMap<String, String>,
    state: &AppState,
    turn: Option<(&str, &str, &str)>,
) -> String {
    if path.trim_matches('/') == "tray" {
        return tray_page(state).await;
    }
    let path = if landing || path.is_empty() || path == "models" || path == "fallback" {
        "models/chat"
    } else if path == "test" {
        "playground"
    } else if path == "health" {
        "keys"
    } else {
        path
    };
    let (title, description, section) = page_info(path);
    let saved_theme = state.db.get_setting("theme").await.ok().flatten();
    let theme = if saved_theme.as_deref() == Some("light") {
        "light"
    } else {
        "dark"
    };
    let nav = render_nav(section, path, theme);
    let body = match section {
        "models" => models_page(path, state, query, theme).await,
        "playground" => playground_page(turn, state, theme, query).await,
        "keys" => {
            keys_page(
                query.get("tab").map(String::as_str).unwrap_or("providers"),
                query,
                state,
                theme,
            )
            .await
        }
        "settings" => settings_page(theme),
        "agents" => agents_page(state).await,
        "analytics" => analytics_page(state, query, theme).await,
        "premium" => simple_page(
            "Premium",
            "Unlock higher limits and additional routing features.",
        ),
        "logs" => simple_page("Logs", "Inspect recent requests and server events."),
        _ => simple_page(title, description),
    };

    let mut html = String::with_capacity(STYLE.len() + body.len() + 12000);
    html.push_str("<!doctype html><html lang=\"en\" data-theme=\"");
    html.push_str(theme);
    html.push_str("\" data-design=\"console\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><meta name=\"color-scheme\" content=\"dark light\"><link rel=\"icon\" type=\"image/svg+xml\" href=\"/favicon.svg\"><link rel=\"alternate icon\" href=\"/favicon.ico\"><link rel=\"preload\" as=\"image\" href=\"/assets/wallpaper/default.jpg?v=20261218\" fetchpriority=\"high\"><title>");
    html.push_str(title);
    html.push_str(" · ExoLlmAI</title><style>");
    html.push_str(STYLE);
    html.push_str(EXTRA_STYLE);
    html.push_str(GLASS_STYLE);
    html.push_str(DESIGN_STYLE);
    html.push_str(APP_STYLE);
    html.push_str(ANALYTICS_STYLE);
    html.push_str(KEY_GROUP_STYLE);
    html.push_str(PLAYGROUND_STYLE);
    html.push_str(WALLPAPER_STYLE);
    html.push_str(MOBILE_LAYOUT_STYLE);
    html.push_str(".app-notice{position:fixed;z-index:9999;top:18px;right:18px;width:min(440px,calc(100vw - 36px));display:flex;align-items:flex-start;gap:12px;padding:15px 16px;background:var(--glass-bg);color:var(--glass-text);border:1px solid var(--glass-edge);box-shadow:4px 4px 0 rgba(0,0,0,.28);animation:notice-in .2s ease-out}.app-notice[hidden]{display:none}.app-notice.warning{border-left:4px solid #d29a45}.app-notice.success{border-left:4px solid #5ba783}.app-notice .notice-mark{font-weight:800;line-height:1.5}.app-notice p{flex:1;margin:0;font-size:14px;line-height:1.5}.app-notice button{border:0;background:transparent;color:inherit;font:inherit;font-size:20px;line-height:1;cursor:pointer;padding:0 2px}.app-notice button:focus-visible{outline:2px solid currentColor;outline-offset:3px}@keyframes notice-in{from{opacity:0;transform:translateY(-8px)}to{opacity:1;transform:translateY(0)}}@media(prefers-reduced-motion:reduce){.app-notice{animation:none}}.theme-choices form{margin:0}.theme-choice{width:100%;text-align:left;cursor:pointer;color:inherit;font:inherit}.theme-menu-choice{width:100%;display:flex;align-items:center;gap:9px;padding:9px 11px;border:0;background:transparent;color:var(--glass-text);font:inherit;text-align:left;cursor:pointer}.theme-menu-choice:hover,.theme-menu-choice.selected{background:var(--glass-raised)}.theme-menu .menu-pop form{margin:0}");
    html.push_str(
        "</style></head><body><div class=\"workspace-wallpaper-layer\" aria-hidden=\"true\"></div>",
    );
    if section == "playground" {
        html.push_str("<div class=\"app-shell playground-shell\">");
    } else {
        html.push_str("<div class=\"app-shell\">");
    }
    html.push_str(&nav);
    html.push_str("<div class=\"app-main\">");
    html.push_str(&body);
    html.push_str("</div>");
    html.push_str("</div>");
    html.push_str(APP_SCRIPT);
    html.push_str("</body></html>");
    html
}

fn page_info(path: &str) -> (&'static str, &'static str, &'static str) {
    if path.starts_with("models/") || path == "models" {
        return match path {
            "models/image" => (
                "Image models",
                "Explore image generation models in your local catalog.",
                "models",
            ),
            "models/video" => (
                "Video models",
                "Explore video generation models in your local catalog.",
                "models",
            ),
            "models/audio" => (
                "Audio models",
                "Explore audio models in your local catalog.",
                "models",
            ),
            "models/embeddings" => (
                "Embeddings",
                "Explore embedding models and settings.",
                "models",
            ),
            "models/decision" => (
                "Decision models",
                "Choose how requests are classified and routed.",
                "models",
            ),
            "models/search" => (
                "Search",
                "Configure search engines and readiness.",
                "models",
            ),
            "models/fusion" => ("Fusion", "Configure model fusion.", "models"),
            _ => (
                "Models",
                "Pick a routing strategy and explore the model catalog.",
                "models",
            ),
        };
    }
    match path.split('/').next().unwrap_or("") {
        "playground" => (
            "Playground",
            "Chat with models through your local gateway.",
            "playground",
        ),
        "keys" => (
            "Keys",
            "Provider credentials and the unified API key your apps connect with.",
            "keys",
        ),
        "agents" => (
            "Coding agents",
            "Connect coding tools to your ExoLlmAI gateway.",
            "agents",
        ),
        "analytics" => (
            "Analytics",
            "Request volume, latency, token usage, and failures.",
            "analytics",
        ),
        "logs" => ("Logs", "Inspect recent requests and server events.", "logs"),
        "premium" => ("Premium", "Premium features and account status.", "premium"),
        "settings" => (
            "Settings",
            "Choose how ExoLlmAI looks and behaves.",
            "settings",
        ),
        "" => (
            "Models",
            "Pick a routing strategy and explore the model catalog.",
            "models",
        ),
        _ => (
            "Page not found",
            "That dashboard page could not be found.",
            "not-found",
        ),
    }
}

fn settings_page(theme: &str) -> String {
    let selected = if theme == "light" { "light" } else { "dark" };
    format!(
        r#"<main class="page settings-page"><div class="page-heading"><div class="eyebrow">PREFERENCES</div><h1>Settings</h1><p>Make the workspace feel right for you.</p></div><section class="settings-theme"><div><span class="eyebrow">APPEARANCE</span><h2>Workspace theme</h2><p>Your choice is saved to the local database.</p></div><div class="theme-choices"><form method="post" action="/ui/settings/theme"><input type="hidden" name="theme" value="light"><input type="hidden" name="return_to" value="/settings"><button class="theme-choice {dawn}" type="submit"><span class="theme-swatch dawn-swatch" aria-hidden="true"></span><span><strong>Light</strong><small>Warm ivory · stone · charcoal</small></span><i>{dawn_mark}</i></button></form><form method="post" action="/ui/settings/theme"><input type="hidden" name="theme" value="dark"><input type="hidden" name="return_to" value="/settings"><button class="theme-choice {night}" type="submit"><span class="theme-swatch night-swatch" aria-hidden="true"></span><span><strong>Dark</strong><small>Midnight · charcoal · silver</small></span><i>{night_mark}</i></button></form></div></section><section class="wallpaper-settings"><div><span class="eyebrow">PERSONALIZE</span><h2>Workspace wallpaper</h2><p>Use the official landscape or choose an image or looping video from this device. Custom wallpaper stays in this browser.</p></div><div class="wallpaper-preview" role="img" aria-label="Preview of the current workspace wallpaper"></div><div class="wallpaper-controls" data-wallpaper-controls><label class="button" for="wallpaper-file">Choose media</label><input id="wallpaper-file" type="file" accept="image/jpeg,image/png,image/gif,image/webp,image/avif,image/bmp,video/mp4,video/webm" data-wallpaper-picker><button class="button" type="button" data-clear-wallpaper>Use default</button><small data-wallpaper-status>Official landscape wallpaper is active.</small></div></section></main>"#,
        dawn = if selected == "light" { "selected" } else { "" },
        night = if selected == "dark" { "selected" } else { "" },
        dawn_mark = if selected == "light" { "✓" } else { "" },
        night_mark = if selected == "dark" { "✓" } else { "" }
    )
}

fn render_nav(active: &str, _path: &str, theme: &str) -> String {
    let mut nav = String::from(
        "<aside class=\"sidebar\"><a class=\"brand\" href=\"/models/chat\"><img class=\"brand-mark\" src=\"/favicon.svg\" alt=\"\" aria-hidden=\"true\"><span class=\"brand-name\">ExoLlmAI</span></a><div class=\"sidebar-scroll\"><p class=\"sidebar-label\">WORKSPACE</p><div class=\"sidebar-group\">",
    );
    nav.push_str(&nav_item(
        "Models",
        "/models/chat",
        active == "models",
        false,
    ));
    nav.push_str("</div>");
    nav.push_str(&nav_item(
        "Playground",
        "/playground",
        active == "playground",
        false,
    ));
    nav.push_str(&nav_item("Keys", "/keys", active == "keys", false));
    nav.push_str(&nav_item("Agents", "/agents", active == "agents", false));
    nav.push_str("<p class=\"sidebar-label sidebar-label-spaced\">OBSERVABILITY</p>");
    nav.push_str(&nav_item(
        "Analytics",
        "/analytics",
        active == "analytics" || active == "logs",
        true,
    ));
    nav.push_str("<a class=\"sub-link\" href=\"/logs\">Request logs</a>");
    nav.push_str(&nav_item("Premium", "/premium", active == "premium", false));
    nav.push_str("<details class=\"mobile-more\"><summary aria-label=\"More navigation\"><span class=\"side-icon\">···</span><span>More</span></summary><div class=\"mobile-more-panel\"><a href=\"/logs\">Request logs</a><a href=\"/premium\">Premium</a><a href=\"/settings\">Settings</a></div></details>");
    nav.push_str("</div><div class=\"sidebar-footer\"><details class=\"theme-menu\"><summary aria-label=\"Choose color theme\"><span class=\"side-icon\">◐</span><span>Appearance</span><span class=\"side-chevron\">⌄</span></summary><div class=\"menu-pop\"><strong>Color theme</strong>");
    for (label, choice, icon) in [("Light", "light", "☼"), ("Dark", "dark", "☾")] {
        nav.push_str(&format!("<form method=\"post\" action=\"/ui/settings/theme\"><input type=\"hidden\" name=\"theme\" value=\"{choice}\"><input type=\"hidden\" name=\"return_to\" value=\"/settings\"><button class=\"theme-menu-choice{}\" type=\"submit\"><span>{icon}</span>{label}</button></form>", if theme == choice { " selected" } else { "" }));
    }
    nav.push_str(&format!("</div></details><a class=\"sidebar-settings{}\" href=\"/settings\" aria-label=\"Settings\" title=\"Settings\"><span class=\"side-icon\">⚙</span><span class=\"sidebar-settings-label\">Settings</span></a></div></aside>",if active=="settings"{" active"}else{""}));
    nav
}

fn html_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn provider_icon_slug(platform: &str) -> &str {
    match platform {
        "google" | "gemini" => "google",
        "zhipu" | "glm" => "zhipu",
        "huggingface" | "hf" => "huggingface",
        "opencode" => "opencode",
        "groq" => "groq",
        "cloudflare" => "cloudflare",
        "nvidia" | "nvidia_nim" => "nvidia",
        "mistral" => "mistral",
        "openrouter" => "openrouter",
        "cerebras" => "cerebras",
        "cohere" => "cohere",
        "waterfall" => "varosity",
        _ => platform,
    }
}

fn key_provider_icon_slug(platform: &str, key_id: i64) -> String {
    if platform == "custom" {
        format!("custom-{key_id}")
    } else {
        provider_icon_slug(platform).to_string()
    }
}

const PROVIDER_ICON_CACHE_VERSION: &str = "providers-20261213";

fn provider_icon_url(platform: &str) -> String {
    format!(
        "/assets/icons/providers/{}.png?v={PROVIDER_ICON_CACHE_VERSION}",
        provider_icon_slug(platform)
    )
}

fn key_provider_icon_url(platform: &str, key_id: i64) -> String {
    format!(
        "/assets/icons/providers/{}.png?v={PROVIDER_ICON_CACHE_VERSION}",
        key_provider_icon_slug(platform, key_id)
    )
}

fn custom_favicon_host(base_url: &str) -> Option<String> {
    let url = url::Url::parse(base_url).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let host = url.host_str()?.to_ascii_lowercase();
    if host.parse::<std::net::IpAddr>().is_ok()
        || !host.contains('.')
        || [
            ".localhost",
            ".local",
            ".internal",
            ".test",
            ".invalid",
            ".example",
            ".lan",
            ".home.arpa",
        ]
        .iter()
        .any(|suffix| host.ends_with(suffix))
        || [
            "localhost",
            "local",
            "internal",
            "test",
            "invalid",
            "example",
        ]
        .contains(&host.as_str())
    {
        return None;
    }
    Some(host)
}

fn favicon_domain_candidates(domain: &str) -> Vec<String> {
    let removable_prefixes = [
        "api",
        "api-inference",
        "gateway",
        "integrate",
        "models",
        "oai",
        "router",
        "search",
    ];
    let mut candidates = vec![domain.to_string()];
    let mut candidate = domain;
    while let Some((prefix, remainder)) = candidate.split_once('.') {
        if !removable_prefixes.contains(&prefix) || !remainder.contains('.') {
            break;
        }
        candidates.push(remainder.to_string());
        candidate = remainder;
    }
    candidates
}

struct ModelIconBrand {
    slug: &'static str,
    domain: &'static str,
    aliases: &'static [&'static str],
}

const MODEL_ICON_BRANDS: &[ModelIconBrand] = &[
    ModelIconBrand {
        slug: "anthropic",
        domain: "anthropic.com",
        aliases: &["anthropic", "claude"],
    },
    ModelIconBrand {
        slug: "openai",
        domain: "openai.com",
        aliases: &[
            "openai", "chatgpt", "gpt", "gpt4", "o1", "o3", "o4", "sora", "whisper", "tts-1",
        ],
    },
    ModelIconBrand {
        slug: "google",
        domain: "google.com",
        aliases: &[
            "google",
            "gemini",
            "gemma",
            "medgemma",
            "diffusiongemma",
            "veo",
            "imagen",
            "lyria",
            "lyria2",
        ],
    },
    ModelIconBrand {
        slug: "deepseek",
        domain: "deepseek.com",
        aliases: &["deepseek"],
    },
    ModelIconBrand {
        slug: "ornith",
        domain: "ornith.ai",
        aliases: &["ornith"],
    },
    ModelIconBrand {
        slug: "meta",
        domain: "meta.com",
        aliases: &["meta", "llama", "muse", "ember", "l3", "mythomax"],
    },
    ModelIconBrand {
        slug: "moonshot",
        domain: "moonshot.ai",
        aliases: &["moonshot", "kimi", "k2"],
    },
    ModelIconBrand {
        slug: "xai",
        domain: "x.ai",
        aliases: &["xai", "grok"],
    },
    ModelIconBrand {
        slug: "qwen",
        domain: "qwenlm.ai",
        aliases: &["qwen", "alibaba", "tongyi", "qwq", "qvq"],
    },
    ModelIconBrand {
        slug: "mistral",
        domain: "mistral.ai",
        aliases: &[
            "mistral",
            "mixtral",
            "codestral",
            "ministral",
            "devstral",
            "pixtral",
            "voxtral",
            "shieldstral",
        ],
    },
    ModelIconBrand {
        slug: "zhipu",
        domain: "z.ai",
        aliases: &["zhipu", "glm", "chatglm", "cogview"],
    },
    ModelIconBrand {
        slug: "cohere",
        domain: "cohere.com",
        aliases: &["cohere", "command", "north", "parse", "embed-v5"],
    },
    ModelIconBrand {
        slug: "microsoft",
        domain: "microsoft.com",
        aliases: &["microsoft", "phi", "mai", "aion"],
    },
    ModelIconBrand {
        slug: "baidu",
        domain: "baidu.com",
        aliases: &["baidu", "ernie"],
    },
    ModelIconBrand {
        slug: "minimax",
        domain: "minimax.io",
        aliases: &["minimax", "abab", "hailuo", "t2v", "speech"],
    },
    ModelIconBrand {
        slug: "tencent",
        domain: "tencent.com",
        aliases: &["tencent", "hunyuan", "hy4", "hy3"],
    },
    ModelIconBrand {
        slug: "bytedance",
        domain: "bytedance.com",
        aliases: &[
            "bytedance",
            "doubao",
            "seedream",
            "seedance",
            "seed",
            "bagel",
        ],
    },
    ModelIconBrand {
        slug: "ai21",
        domain: "ai21.com",
        aliases: &["ai21", "jamba"],
    },
    ModelIconBrand {
        slug: "nvidia",
        domain: "nvidia.com",
        aliases: &["nvidia", "nemotron"],
    },
    ModelIconBrand {
        slug: "amazon",
        domain: "amazon.com",
        aliases: &["amazon", "nova", "titan", "ergo"],
    },
    ModelIconBrand {
        slug: "ibm",
        domain: "ibm.com",
        aliases: &["ibm", "granite"],
    },
    ModelIconBrand {
        slug: "allenai",
        domain: "allenai.org",
        aliases: &["allenai", "olmo"],
    },
    ModelIconBrand {
        slug: "tii",
        domain: "tii.ae",
        aliases: &["tii", "falcon"],
    },
    ModelIconBrand {
        slug: "upstage",
        domain: "upstage.ai",
        aliases: &["upstage", "solar"],
    },
    ModelIconBrand {
        slug: "01ai",
        domain: "01.ai",
        aliases: &["01ai", "yi"],
    },
    ModelIconBrand {
        slug: "stepfun",
        domain: "stepfun.com",
        aliases: &["stepfun", "step"],
    },
    ModelIconBrand {
        slug: "baichuan",
        domain: "baichuan-ai.com",
        aliases: &["baichuan"],
    },
    ModelIconBrand {
        slug: "internlm",
        domain: "intern-ai.org",
        aliases: &["internlm"],
    },
    ModelIconBrand {
        slug: "openbmb",
        domain: "openbmb.cn",
        aliases: &["openbmb", "minicpm"],
    },
    ModelIconBrand {
        slug: "meituan",
        domain: "meituan.com",
        aliases: &["meituan", "longcat"],
    },
    ModelIconBrand {
        slug: "perplexity",
        domain: "perplexity.ai",
        aliases: &["perplexity", "sonar"],
    },
    ModelIconBrand {
        slug: "liquid",
        domain: "liquid.ai",
        aliases: &["liquid", "lfm", "lfm3"],
    },
    ModelIconBrand {
        slug: "writer",
        domain: "writer.com",
        aliases: &["writer", "palmyra"],
    },
    ModelIconBrand {
        slug: "sensenova",
        domain: "sensetime.com",
        aliases: &["sensenova", "sensetime"],
    },
    ModelIconBrand {
        slug: "huawei",
        domain: "huawei.com",
        aliases: &["huawei", "pangu"],
    },
    ModelIconBrand {
        slug: "xiaomi",
        domain: "xiaomi.com",
        aliases: &["xiaomi", "mimo"],
    },
    ModelIconBrand {
        slug: "lg",
        domain: "lg.ai",
        aliases: &["exaone"],
    },
    ModelIconBrand {
        slug: "sambanova",
        domain: "sambanova.ai",
        aliases: &["sambanova"],
    },
    ModelIconBrand {
        slug: "sarvam",
        domain: "sarvam.ai",
        aliases: &["sarvam"],
    },
    ModelIconBrand {
        slug: "sakana",
        domain: "sakana.ai",
        aliases: &["sakana"],
    },
    ModelIconBrand {
        slug: "reka",
        domain: "reka.ai",
        aliases: &["reka"],
    },
    ModelIconBrand {
        slug: "arcee",
        domain: "arcee.ai",
        aliases: &["arcee", "trinity", "arcana"],
    },
    ModelIconBrand {
        slug: "nous",
        domain: "nousresearch.com",
        aliases: &["nous", "hermes"],
    },
    ModelIconBrand {
        slug: "alibaba",
        domain: "alibabacloud.com",
        aliases: &[
            "alibaba",
            "happywan",
            "happyhorse",
            "wan",
            "wanx",
            "inclusionai",
            "ling",
            "zimage",
        ],
    },
    ModelIconBrand {
        slug: "blackforestlabs",
        domain: "bfl.ai",
        aliases: &["flux", "blackforest"],
    },
    ModelIconBrand {
        slug: "inception",
        domain: "inceptionlabs.ai",
        aliases: &["inception", "mercury"],
    },
    ModelIconBrand {
        slug: "thinkingmachines",
        domain: "thinkingmachines.ai",
        aliases: &["thinkingmachines", "inkling"],
    },
    ModelIconBrand {
        slug: "sandai",
        domain: "sand.ai",
        aliases: &["sandai", "magi"],
    },
    ModelIconBrand {
        slug: "recursive",
        domain: "recursive.ai",
        aliases: &["recursive", "flint"],
    },
    ModelIconBrand {
        slug: "radixark",
        domain: "radixark.com",
        aliases: &["radixark", "daisyrose"],
    },
    ModelIconBrand {
        slug: "kling",
        domain: "klingai.com",
        aliases: &["kling"],
    },
    ModelIconBrand {
        slug: "lightricks",
        domain: "lightricks.com",
        aliases: &["lightricks", "ltx", "riverflow"],
    },
    ModelIconBrand {
        slug: "particle",
        domain: "particle.ai",
        aliases: &["particle"],
    },
    ModelIconBrand {
        slug: "runway",
        domain: "runwayml.com",
        aliases: &["runway", "gen4", "gen-4"],
    },
    ModelIconBrand {
        slug: "pixverse",
        domain: "pixverse.ai",
        aliases: &["pixverse"],
    },
    ModelIconBrand {
        slug: "recraft",
        domain: "recraft.ai",
        aliases: &["recraft"],
    },
    ModelIconBrand {
        slug: "topaz",
        domain: "topazlabs.com",
        aliases: &["topaz"],
    },
    ModelIconBrand {
        slug: "bria",
        domain: "bria.ai",
        aliases: &["bria"],
    },
    ModelIconBrand {
        slug: "stability",
        domain: "stability.ai",
        aliases: &[
            "stability",
            "stable",
            "stable-diffusion",
            "stable-audio",
            "sdxl",
        ],
    },
    ModelIconBrand {
        slug: "genmo",
        domain: "genmo.ai",
        aliases: &["genmo", "genjutsu", "mochi"],
    },
    ModelIconBrand {
        slug: "higgsfield",
        domain: "higgsfield.ai",
        aliases: &["higgsfield"],
    },
    ModelIconBrand {
        slug: "elevenlabs",
        domain: "elevenlabs.io",
        aliases: &["elevenlabs", "eleven"],
    },
    ModelIconBrand {
        slug: "deepgram",
        domain: "deepgram.com",
        aliases: &["deepgram", "aura"],
    },
    ModelIconBrand {
        slug: "cartesia",
        domain: "cartesia.ai",
        aliases: &["cartesia", "sonic"],
    },
    ModelIconBrand {
        slug: "assemblyai",
        domain: "assemblyai.com",
        aliases: &["assemblyai", "universal-streaming", "best", "nano"],
    },
    ModelIconBrand {
        slug: "krea",
        domain: "krea.ai",
        aliases: &["krea"],
    },
    ModelIconBrand {
        slug: "luma",
        domain: "lumalabs.ai",
        aliases: &["luma", "ray", "photon"],
    },
    ModelIconBrand {
        slug: "adobe",
        domain: "adobe.com",
        aliases: &["adobe", "firefly"],
    },
    ModelIconBrand {
        slug: "cognition",
        domain: "cognition.ai",
        aliases: &["cognition", "swe"],
    },
    ModelIconBrand {
        slug: "clarity",
        domain: "clarity.ai",
        aliases: &["clarity"],
    },
    ModelIconBrand {
        slug: "sync",
        domain: "sync.so",
        aliases: &["sync"],
    },
    ModelIconBrand {
        slug: "reve",
        domain: "reve.com",
        aliases: &["reve"],
    },
    ModelIconBrand {
        slug: "inworld",
        domain: "inworld.ai",
        aliases: &["inworld"],
    },
    ModelIconBrand {
        slug: "playai",
        domain: "play.ai",
        aliases: &["playai", "play"],
    },
    ModelIconBrand {
        slug: "fishaudio",
        domain: "fishaudio.com",
        aliases: &["fishaudio", "drama"],
    },
    ModelIconBrand {
        slug: "reflection",
        domain: "reflection.ai",
        aliases: &["reflection", "beam"],
    },
    ModelIconBrand {
        slug: "typesafe",
        domain: "typesafe.ai",
        aliases: &["typesafe", "jev"],
    },
    ModelIconBrand {
        slug: "poolside",
        domain: "poolside.ai",
        aliases: &["poolside", "laguna"],
    },
    ModelIconBrand {
        slug: "unisound",
        domain: "unisound.com",
        aliases: &["unisound", "u2"],
    },
];

fn model_icon_brand(model_id: &str, display_name: &str) -> Option<&'static ModelIconBrand> {
    let normalized = format!("{model_id} {display_name}").to_ascii_lowercase();
    let tokens = normalized
        .split(|character: char| !character.is_ascii_alphanumeric())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let compact = normalized
        .chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .collect::<String>();
    MODEL_ICON_BRANDS.iter().find(|brand| {
        brand.aliases.iter().any(|alias| {
            tokens
                .iter()
                .any(|token| token == alias || (alias.len() >= 4 && token.starts_with(alias)))
                || (alias.len() >= 5 && compact.contains(&alias.replace('-', "").replace('_', "")))
        })
    })
}

fn model_icon_url(model_id: &str, display_name: &str, platform: &str) -> String {
    match model_icon_brand(model_id, display_name) {
        Some(brand) => format!(
            "/assets/icons/models/{}.{}",
            brand.slug,
            model_icon_extension(brand.slug)
        ),
        None => provider_icon_url(platform),
    }
}

fn model_icon_extension(slug: &str) -> &'static str {
    match slug {
        "playai" | "reve" => "svg",
        _ => "png",
    }
}

fn provider_fallback_icon(platform: &str) -> Response {
    let colors = [
        "#4f46e5", "#0f766e", "#c2410c", "#0369a1", "#7e22ce", "#be123c", "#4d7c0f",
    ];
    let color_index = platform.bytes().fold(0usize, |hash, byte| {
        hash.wrapping_mul(31).wrapping_add(byte as usize)
    }) % colors.len();
    let initials = platform
        .split(|character: char| !character.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
        .take(2)
        .filter_map(|part| part.chars().next())
        .collect::<String>()
        .to_ascii_uppercase();
    let initials = if initials.is_empty() {
        "AI".to_string()
    } else {
        initials
    };
    let svg = format!(
        "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 40 40'><rect width='40' height='40' rx='12' fill='{}'/><text x='20' y='21' dominant-baseline='central' text-anchor='middle' fill='white' font-family='system-ui,sans-serif' font-size='14' font-weight='700'>{}</text></svg>",
        colors[color_index], initials
    );
    icon_response(svg, "image/svg+xml")
}

pub async fn icon(
    State(state): State<AppState>,
    Path((category, name)): Path<(String, String)>,
) -> Response {
    let name = name
        .split_once('?')
        .map(|(name, _)| name)
        .unwrap_or(&name)
        .to_string();
    let static_icon: Option<&'static [u8]> = match (category.as_str(), name.as_str()) {
        ("providers", "google.png") => Some(include_bytes!("../../icons/providers/google.png")),
        ("providers", "zhipu.png") => Some(include_bytes!("../../icons/providers/zhipu.png")),
        ("providers", "huggingface.png") => Some(include_bytes!("../../icons/providers/huggingface.png")),
        ("providers", "opencode.png") => Some(include_bytes!("../../icons/providers/opencode.png")),
        ("providers", "groq.png") => Some(include_bytes!("../../icons/providers/groq.png")),
        ("providers", "cloudflare.png") => Some(include_bytes!("../../icons/providers/cloudflare.png")),
        ("providers", "nvidia.png") => Some(include_bytes!("../../icons/providers/nvidia.png")),
        ("providers", "mistral.png") => Some(include_bytes!("../../icons/providers/mistral.png")),
        ("providers", "openrouter.png") => Some(include_bytes!("../../icons/providers/openrouter.png")),
        ("providers", "cerebras.png") => Some(include_bytes!("../../icons/providers/cerebras.png")),
        ("providers", "cohere.png") => Some(include_bytes!("../../icons/providers/cohere.png")),
        ("providers", "provider.png") => Some(b"<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 40 40'><rect width='40' height='40' rx='12' fill='#596a88'/><path d='M12 20h16M20 12v16' stroke='white' stroke-width='2' stroke-linecap='round'/></svg>"),
        ("agents", "claude-code.png") => Some(include_bytes!("../../icons/agents/claude-code.png")),
        ("agents", "codex.png") => Some(include_bytes!("../../icons/agents/codex.png")),
        ("agents", "cline.png") => Some(include_bytes!("../../icons/agents/cline.png")),
        ("agents", "cursor.png") => Some(include_bytes!("../../icons/agents/cursor.png")),
        ("agents", "aider.png") => Some(include_bytes!("../../icons/agents/aider.png")),
        ("agents", "continue.png") => Some(include_bytes!("../../icons/agents/continue.png")),
        ("agents", "goose.png") => Some(include_bytes!("../../icons/agents/goose.png")),
        ("agents", "gemini-cli.png") => Some(include_bytes!("../../icons/agents/gemini-cli.png")),
        ("agents", "opencode.png") => Some(include_bytes!("../../icons/agents/opencode.png")),
        ("agents", "kilo-code.png") => Some(include_bytes!("../../icons/agents/kilo-code.png")),
        ("agents", "roo-code.png") => Some(include_bytes!("../../icons/agents/roo-code.png")),
        ("agents", "qwen-code.png") => Some(include_bytes!("../../icons/agents/qwen-code.png")),
        ("agents", "zcode.png") => Some(include_bytes!("../../icons/agents/zcode.png")),
        ("agents", "zed.png") => Some(include_bytes!("../../icons/agents/zed.png")),
        ("agents", "pi.png") => Some(include_bytes!("../../icons/agents/pi.png")),
        ("agents", "crush.png") => Some(include_bytes!("../../icons/agents/crush.png")),
        ("agents", "jetbrains.png") => Some(include_bytes!("../../icons/agents/jetbrains.png")),
        ("agents", "atomcode.png") => Some(include_bytes!("../../icons/agents/atomcode.png")),
        ("agents", "openclaw.png") => Some(include_bytes!("../../icons/agents/openclaw.png")),
        ("agents", "hermes-agent.png") => Some(include_bytes!("../../icons/agents/hermes-agent.png")),
        ("agents", "reasonix.png") => Some(include_bytes!("../../icons/agents/reasonix.png")),
        ("agents", "deepseek-harness.png") => Some(include_bytes!("../../icons/agents/deepseek-harness.png")),
        _ => None,
    };
    if let Some(bytes) = static_icon {
        return icon_response(
            bytes,
            if name == "provider.png" {
                "image/svg+xml"
            } else {
                "image/png"
            },
        );
    }

    if category == "models" {
        let Some((slug, extension)) = name.rsplit_once('.') else {
            return StatusCode::NOT_FOUND.into_response();
        };
        let Some(brand) = MODEL_ICON_BRANDS.iter().find(|brand| brand.slug == slug) else {
            return StatusCode::NOT_FOUND.into_response();
        };
        if extension != model_icon_extension(slug) {
            return StatusCode::NOT_FOUND.into_response();
        }
        let path = FsPath::new(env!("CARGO_MANIFEST_DIR"))
            .join("../icons/models")
            .join(&name);
        if extension == "svg" {
            if let Ok(bytes) = tokio::fs::read(&path).await {
                if bytes.len() <= 512 * 1024 && std::str::from_utf8(&bytes).is_ok() {
                    return icon_response(bytes, "image/svg+xml");
                }
            }
            return provider_fallback_icon(slug);
        }
        if let Ok(bytes) = tokio::fs::read(&path).await {
            if bytes.len() <= 512 * 1024 && image::load_from_memory(&bytes).is_ok() {
                return icon_response(bytes, "image/png");
            }
        }
        return match fetch_favicon_image(brand.domain, &path).await {
            Ok(bytes) => icon_response(bytes, "image/png"),
            Err(error) => {
                tracing::debug!(brand = slug, %error, "model publisher favicon unavailable");
                provider_fallback_icon(slug)
            }
        };
    }

    if category == "providers" {
        if let Some(key_id) = name
            .strip_prefix("custom-")
            .and_then(|name| name.strip_suffix(".png"))
            .and_then(|id| id.parse::<i64>().ok())
        {
            let keys = match state.db.list_keys().await {
                Ok(keys) => keys,
                Err(error) => {
                    tracing::warn!(%error, "could not load custom provider icon metadata");
                    return StatusCode::INTERNAL_SERVER_ERROR.into_response();
                }
            };
            let Some(key) = keys.into_iter().find(|key| {
                key.id == key_id && key.platform == exollmapi_core::platform::Platform::Custom
            }) else {
                return StatusCode::NOT_FOUND.into_response();
            };
            let Some(host) = key.base_url.as_deref().and_then(custom_favicon_host) else {
                return provider_fallback_icon("custom");
            };
            let cache_path = exollmapi_core::config::app_data_dir()
                .join("icons")
                .join("providers")
                .join(format!("custom-{host}.png"));
            if let Some(bytes) = read_provider_png(&cache_path).await {
                return icon_response(bytes, "image/png");
            }
            return match fetch_favicon_image(&host, &cache_path).await {
                Ok(bytes) => icon_response(bytes, "image/png"),
                Err(error) => {
                    tracing::debug!(key_id, %error, "custom provider favicon unavailable");
                    provider_fallback_icon("custom")
                }
            };
        }
    }

    let Some(platform) = name.strip_suffix(".png").filter(|p| {
        category == "providers" && exollmapi_core::platform::Platform::from_str(p).is_some()
    }) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let static_path = FsPath::new(env!("CARGO_MANIFEST_DIR"))
        .join("../icons/providers")
        .join(format!("{platform}.png"));
    if let Some(bytes) = read_provider_png(&static_path).await {
        return icon_response(bytes, "image/png");
    }
    let path = exollmapi_core::config::app_data_dir()
        .join("icons")
        .join("providers")
        .join(format!("{platform}.png"));
    if let Some(bytes) = read_provider_png(&path).await {
        return icon_response(bytes, "image/png");
    }

    let Some(domain) = state
        .providers
        .get(platform)
        .and_then(|provider| provider.base_url)
        .and_then(|base| url::Url::parse(base).ok())
        .and_then(|base| base.host_str().map(str::to_owned))
    else {
        return provider_fallback_icon(platform);
    };
    match fetch_favicon_image(&domain, &path).await {
        Ok(bytes) => icon_response(bytes, "image/png"),
        Err(error) => {
            tracing::debug!(provider = platform, %error, "provider favicon unavailable");
            provider_fallback_icon(platform)
        }
    }
}

async fn read_provider_png(path: &FsPath) -> Option<Vec<u8>> {
    let bytes = tokio::fs::read(path).await.ok()?;
    if bytes.len() <= 512 * 1024 && image::load_from_memory(&bytes).is_ok() {
        Some(bytes)
    } else {
        None
    }
}

async fn fetch_favicon_image(
    domain: &str,
    path: &FsPath,
) -> Result<Vec<u8>, Box<dyn std::error::Error + Send + Sync>> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let mut last_error = None;
    for candidate in favicon_domain_candidates(domain) {
        match fetch_favicon_from_google(&client, &candidate).await {
            Ok(bytes) => {
                tokio::fs::create_dir_all(path.parent().expect("icon path has a parent")).await?;
                tokio::fs::write(path, &bytes).await?;
                return Ok(bytes);
            }
            Err(error) => last_error = Some(error),
        }
    }
    Err(last_error.unwrap_or_else(|| std::io::Error::other("no favicon domain candidates").into()))
}

async fn fetch_favicon_from_google(
    client: &reqwest::Client,
    domain: &str,
) -> Result<Vec<u8>, Box<dyn std::error::Error + Send + Sync>> {
    let response = client
        .get("https://www.google.com/s2/favicons")
        .query(&[("domain", domain), ("sz", "64")])
        .send()
        .await?
        .error_for_status()?;
    if response
        .content_length()
        .is_some_and(|size| size > 512 * 1024)
    {
        return Err(std::io::Error::other("favicon exceeds size limit").into());
    }
    let bytes = response.bytes().await?;
    if bytes.len() > 512 * 1024 {
        return Err(std::io::Error::other("favicon exceeds size limit").into());
    }
    let image = image::load_from_memory(&bytes)?;
    let mut png = std::io::Cursor::new(Vec::new());
    image.write_to(&mut png, image::ImageFormat::Png)?;
    Ok(png.into_inner())
}

fn icon_response(bytes: impl Into<Body>, content_type: &'static str) -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CACHE_CONTROL, "public, max-age=86400")
        .body(bytes.into())
        .unwrap()
}

pub async fn favicon() -> Response {
    icon_response(
        include_bytes!("../../icons/exollmai.svg").as_slice(),
        "image/svg+xml",
    )
}

pub async fn favicon_ico() -> Response {
    icon_response(
        include_bytes!("../../icons/exollmai.ico").as_slice(),
        "image/x-icon",
    )
}

pub async fn default_wallpaper() -> Response {
    icon_response(
        include_bytes!("../../Backgrounds/exollmai-default-wallpaper.jpg").as_slice(),
        "image/jpeg",
    )
}

fn wallpaper_directory(state: &AppState) -> std::path::PathBuf {
    state
        .config
        .database
        .path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| FsPath::new("."))
        .join("wallpapers")
}

pub async fn saved_wallpaper(State(state): State<AppState>) -> Response {
    let path = wallpaper_directory(&state).join("workspace-wallpaper.gif");
    match tokio::fs::read(path).await {
        Ok(gif) => Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "image/gif")
            .header(header::CACHE_CONTROL, "no-store")
            .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
            .body(Body::from(gif))
            .unwrap(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            StatusCode::NOT_FOUND.into_response()
        }
        Err(error) => {
            tracing::error!(%error, "Could not read saved wallpaper GIF");
            wallpaper_conversion_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Could not load the saved wallpaper.",
            )
        }
    }
}

pub async fn clear_saved_wallpaper(State(state): State<AppState>) -> Response {
    let path = wallpaper_directory(&state).join("workspace-wallpaper.gif");
    match tokio::fs::remove_file(path).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            StatusCode::NO_CONTENT.into_response()
        }
        Err(error) => {
            tracing::error!(%error, "Could not remove saved wallpaper GIF");
            wallpaper_conversion_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Could not remove the saved wallpaper.",
            )
        }
    }
}

const MAX_WALLPAPER_UPLOAD_BYTES: usize = 50 * 1024 * 1024;
const MAX_WALLPAPER_GIF_BYTES: u64 = 25 * 1024 * 1024;
static WALLPAPER_CONVERSION_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub async fn convert_wallpaper_video(
    State(state): State<AppState>,
    mut multipart: Multipart,
) -> Response {
    let mut video_bytes = None;
    loop {
        let field = match multipart.next_field().await {
            Ok(Some(field)) => field,
            Ok(None) => break,
            Err(error) => {
                tracing::warn!(%error, "Invalid wallpaper conversion upload");
                return wallpaper_conversion_error(
                    StatusCode::BAD_REQUEST,
                    "Could not read the uploaded video.",
                );
            }
        };
        if field.name() != Some("video") || video_bytes.is_some() {
            return wallpaper_conversion_error(
                StatusCode::BAD_REQUEST,
                "Upload exactly one video file.",
            );
        }
        let content_type = field
            .content_type()
            .unwrap_or_default()
            .to_ascii_lowercase();
        if !matches!(content_type.as_str(), "video/mp4" | "video/webm") {
            return wallpaper_conversion_error(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "Choose an MP4 or WebM video.",
            );
        }
        let bytes = match field.bytes().await {
            Ok(bytes) => bytes,
            Err(error) => {
                tracing::warn!(%error, "Could not read wallpaper video bytes");
                return wallpaper_conversion_error(
                    StatusCode::BAD_REQUEST,
                    "Could not read the uploaded video.",
                );
            }
        };
        if bytes.is_empty() {
            return wallpaper_conversion_error(
                StatusCode::BAD_REQUEST,
                "The uploaded video is empty.",
            );
        }
        if bytes.len() > MAX_WALLPAPER_UPLOAD_BYTES {
            return wallpaper_conversion_error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "Videos must be between 1 byte and 50 MB.",
            );
        }
        video_bytes = Some(bytes);
    }

    let Some(video_bytes) = video_bytes else {
        return wallpaper_conversion_error(StatusCode::BAD_REQUEST, "Choose a video to convert.");
    };

    match convert_wallpaper_bytes(&state, &video_bytes).await {
        Ok(gif) => Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "image/gif")
            .header(header::CACHE_CONTROL, "no-store")
            .body(Body::from(gif))
            .unwrap(),
        Err((status, message)) => wallpaper_conversion_error(status, message),
    }
}

fn wallpaper_conversion_error(status: StatusCode, message: &'static str) -> Response {
    (
        status,
        Json(json!({"error":{"message":message,"type":"wallpaper_conversion_error"}})),
    )
        .into_response()
}

async fn convert_wallpaper_bytes(
    state: &AppState,
    video_bytes: &[u8],
) -> Result<Vec<u8>, (StatusCode, &'static str)> {
    let _conversion_guard = WALLPAPER_CONVERSION_LOCK.lock().await;
    let id = uuid::Uuid::new_v4();
    let input_path = std::env::temp_dir().join(format!("exollmai-wallpaper-{id}.input"));
    let wallpaper_dir = wallpaper_directory(state);
    let output_path = wallpaper_dir.join(format!(".workspace-wallpaper-{id}.gif"));
    let wallpaper_path = wallpaper_dir.join("workspace-wallpaper.gif");

    let result = async {
        tokio::fs::create_dir_all(&wallpaper_dir)
            .await
            .map_err(|error| {
                tracing::error!(%error, "Could not create wallpaper storage directory");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Could not create wallpaper storage.",
                )
            })?;
        tokio::fs::write(&input_path, video_bytes)
            .await
            .map_err(|error| {
                tracing::error!(%error, "Could not stage wallpaper video");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Could not save the uploaded video temporarily.",
                )
            })?;

        let mut command = tokio::process::Command::new("ffmpeg");
        command
            .args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y", "-i"])
            .arg(&input_path)
            .args([
                "-t",
                "20",
                "-an",
                "-filter_complex",
                "[0:v]fps=10,scale='min(480,iw)':-1:flags=lanczos,split[s0][s1];[s0]palettegen=stats_mode=diff[p];[s1][p]paletteuse=dither=bayer",
                "-loop",
                "0",
                "-fs",
            ])
            .arg(MAX_WALLPAPER_GIF_BYTES.to_string())
            .args(["-f", "gif"])
            .arg(&output_path)
            .kill_on_drop(true);

        let output = match tokio::time::timeout(
            std::time::Duration::from_secs(120),
            command.output(),
        )
        .await
        {
            Ok(Ok(output)) => output,
            Ok(Err(error)) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err((
                    StatusCode::SERVICE_UNAVAILABLE,
                    "FFmpeg is required to convert videos to GIF.",
                ));
            }
            Ok(Err(error)) => {
                tracing::error!(%error, "Could not run FFmpeg for wallpaper conversion");
                return Err((
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Could not start video conversion.",
                ));
            }
            Err(_) => {
                return Err((
                    StatusCode::GATEWAY_TIMEOUT,
                    "Video conversion took too long. Try a smaller video.",
                ));
            }
        };
        if !output.status.success() {
            tracing::warn!(
                stderr = %String::from_utf8_lossy(&output.stderr),
                "FFmpeg could not convert wallpaper video"
            );
            return Err((
                StatusCode::UNPROCESSABLE_ENTITY,
                "This video could not be converted. Choose a valid MP4 or WebM file.",
            ));
        }

        let gif = tokio::fs::read(&output_path).await.map_err(|error| {
            tracing::error!(%error, "FFmpeg did not produce a wallpaper GIF");
            (
                StatusCode::UNPROCESSABLE_ENTITY,
                "This video did not produce a valid GIF.",
            )
        })?;
        if gif.len() < 14
            || gif.len() as u64 > MAX_WALLPAPER_GIF_BYTES
            || !gif.starts_with(b"GIF8")
            || gif.last() != Some(&0x3b)
        {
            return Err((
                StatusCode::PAYLOAD_TOO_LARGE,
                "The converted GIF is invalid or exceeds the 25 MB limit.",
            ));
        }

        let wallpaper_exists = tokio::fs::try_exists(&wallpaper_path)
            .await
            .map_err(|error| {
                tracing::error!(%error, "Could not inspect saved wallpaper");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Could not update the saved wallpaper.",
                )
            })?;
        if wallpaper_exists {
            tokio::fs::remove_file(&wallpaper_path)
                .await
                .map_err(|error| {
                    tracing::error!(%error, "Could not replace the saved wallpaper GIF");
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Could not replace the saved wallpaper.",
                    )
                })?;
        }
        tokio::fs::rename(&output_path, &wallpaper_path)
            .await
            .map_err(|error| {
                tracing::error!(%error, "Could not save converted wallpaper GIF");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Could not save the converted GIF.",
                )
            })?;
        Ok(gif)
    }
    .await;

    for path in [&input_path, &output_path] {
        if let Err(error) = tokio::fs::remove_file(path).await
            && error.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(%error, path = %path.display(), "Could not remove temporary wallpaper file");
        }
    }

    result
}

fn themed_redirect(path: &str, _form: &HashMap<String, String>, notice: &str) -> Redirect {
    let separator = if path.contains('?') { "&" } else { "?" };
    Redirect::to(&format!("{path}{separator}notice={notice}"))
}

pub async fn ui_set_theme(
    State(state): State<AppState>,
    Form(form): Form<HashMap<String, String>>,
) -> Redirect {
    let theme = form.get("theme").map(String::as_str).unwrap_or("dark");
    if !["dark", "light"].contains(&theme) {
        return Redirect::to("/settings?notice=theme-failed");
    }
    if state.db.set_setting("theme", theme).await.is_err() {
        return Redirect::to("/settings?notice=theme-failed");
    }
    let return_to = form
        .get("return_to")
        .map(String::as_str)
        .unwrap_or("/settings");
    let safe_path = if return_to.starts_with('/')
        && !return_to.starts_with("//")
        && !return_to.contains("theme=")
    {
        return_to
    } else {
        "/settings"
    };
    Redirect::to(safe_path)
}

pub async fn ui_add_key(
    State(state): State<AppState>,
    Form(form): Form<HashMap<String, String>>,
) -> Redirect {
    let platform = form
        .get("platform")
        .map(String::as_str)
        .unwrap_or("")
        .trim();
    let secrets = form
        .get("key")
        .map(String::as_str)
        .unwrap_or("")
        .lines()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .collect::<Vec<_>>();
    let label = form.get("label").map(String::as_str).unwrap_or("").trim();
    let base = form
        .get("base_url")
        .map(String::as_str)
        .filter(|s| !s.trim().is_empty());
    let valid_platform =
        exollmapi_core::platform::Platform::from_str(platform).is_some() && platform != "custom";
    let valid_custom = platform == "custom"
        && base
            .map(|u| u.starts_with("http://") || u.starts_with("https://"))
            .unwrap_or(false);
    let mut saved = 0usize;
    let mut saved_keys = Vec::new();
    if !platform.is_empty() && !secrets.is_empty() && (valid_platform || valid_custom) {
        for (index, secret) in secrets.iter().enumerate() {
            let key_label = if label.is_empty() {
                String::new()
            } else if secrets.len() > 1 {
                format!("{} {}", label, index + 1)
            } else {
                label.to_string()
            };
            if let Ok(key_id) = state.db.add_key(platform, &key_label, secret, base).await {
                saved += 1;
                saved_keys.push(key_id);
            }
        }
    }
    for key_id in saved_keys {
        let _ = crate::key_lifecycle::check_and_discover_key(&state, key_id, platform, base).await;
    }
    themed_redirect(
        "/keys",
        &form,
        if saved > 0 { "added" } else { "add-failed" },
    )
}

pub async fn ui_toggle_key(
    State(state): State<AppState>,
    Form(form): Form<HashMap<String, String>>,
) -> Redirect {
    let id = form.get("id").and_then(|v| v.parse::<i64>().ok());
    let enabled = form.get("enabled").map(String::as_str) == Some("1");
    let updated = if let Some(id) = id {
        match sqlx::query("UPDATE api_keys SET enabled=? WHERE id=?")
            .bind(enabled as i64)
            .bind(id)
            .execute(state.db.pool())
            .await
        {
            Ok(result) => result.rows_affected() > 0,
            Err(error) => {
                tracing::warn!(%error, "could not update provider key state");
                false
            }
        }
    } else {
        false
    };
    themed_redirect(
        "/keys",
        &form,
        if updated { "updated" } else { "update-failed" },
    )
}

pub async fn ui_delete_key(
    State(state): State<AppState>,
    Form(form): Form<HashMap<String, String>>,
) -> Redirect {
    let removed = if let Some(id) = form.get("id") {
        match state.db.delete_key(id).await {
            Ok(removed) => removed,
            Err(error) => {
                tracing::warn!(%error, "could not remove provider key");
                false
            }
        }
    } else {
        false
    };
    themed_redirect(
        "/keys",
        &form,
        if removed { "removed" } else { "remove-failed" },
    )
}

pub async fn ui_clear_all_keys(
    State(state): State<AppState>,
    Form(form): Form<HashMap<String, String>>,
) -> Redirect {
    let keys = match state.db.list_keys().await {
        Ok(keys) if !keys.is_empty() => keys,
        Ok(_) => return themed_redirect("/keys", &form, "clear-empty"),
        Err(_) => return themed_redirect("/keys", &form, "clear-failed"),
    };
    let mut snapshot = Vec::with_capacity(keys.len());
    for key in &keys {
        let Ok(Some(row)) = exollmapi_db::repository::get_key_row(&state.db, key.id).await else {
            return themed_redirect("/keys", &form, "clear-failed");
        };
        snapshot.push(row);
    }
    let mut tx = match state.db.pool().begin().await {
        Ok(tx) => tx,
        Err(_) => return themed_redirect("/keys", &form, "clear-failed"),
    };
    if sqlx::query("DELETE FROM api_keys")
        .execute(&mut *tx)
        .await
        .is_err()
        || tx.commit().await.is_err()
    {
        return themed_redirect("/keys", &form, "clear-failed");
    }
    let mut undo = state.undo_key_clear.lock().await;
    if let Some(mut previous) = undo.take() {
        snapshot.append(&mut previous);
    }
    *undo = Some(snapshot);
    themed_redirect("/keys", &form, "cleared")
}

pub async fn ui_undo_clear_keys(
    State(state): State<AppState>,
    Form(form): Form<HashMap<String, String>>,
) -> Redirect {
    let Some(snapshot) = state.undo_key_clear.lock().await.take() else {
        return themed_redirect("/keys", &form, "undo-unavailable");
    };
    let mut tx = match state.db.pool().begin().await {
        Ok(tx) => tx,
        Err(_) => {
            *state.undo_key_clear.lock().await = Some(snapshot);
            return themed_redirect("/keys", &form, "undo-partial");
        }
    };
    for row in &snapshot {
        let inserted = sqlx::query("INSERT INTO api_keys (id,platform,label,encrypted_key,iv,auth_tag,status,enabled,created_at,last_checked_at,base_url,last_health_error,model_scope_json,proxy_encrypted,proxy_iv,proxy_auth_tag,monthly_request_cap,monthly_token_cap,group_label,last_healthy_at,verification_basis) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)")
            .bind(row.id).bind(&row.platform).bind(&row.label).bind(&row.encrypted_key).bind(&row.iv).bind(&row.auth_tag).bind(&row.status).bind(row.enabled).bind(&row.created_at).bind(&row.last_checked_at).bind(&row.base_url).bind(&row.last_health_error).bind(&row.model_scope_json).bind(&row.proxy_encrypted).bind(&row.proxy_iv).bind(&row.proxy_auth_tag).bind(row.monthly_request_cap).bind(row.monthly_token_cap).bind(&row.group_label).bind(&row.last_healthy_at).bind(&row.verification_basis)
            .execute(&mut *tx).await;
        if inserted.is_err() {
            drop(tx);
            *state.undo_key_clear.lock().await = Some(snapshot);
            return themed_redirect("/keys", &form, "undo-partial");
        }
    }
    if tx.commit().await.is_err() {
        *state.undo_key_clear.lock().await = Some(snapshot);
        return themed_redirect("/keys", &form, "undo-partial");
    }
    themed_redirect("/keys", &form, "undo-cleared")
}

pub async fn ui_check_all(
    State(state): State<AppState>,
    Form(form): Form<HashMap<String, String>>,
) -> Redirect {
    let keys = match state.db.list_keys().await {
        Ok(keys) => keys,
        Err(error) => {
            tracing::warn!(%error, "could not list provider keys for health checks");
            return themed_redirect("/keys", &form, "check-failed");
        }
    };
    let mut failed = false;
    for key in keys {
        let (healthy, _) = crate::key_lifecycle::check_and_discover_key(
            &state,
            key.id,
            key.platform.as_str(),
            key.base_url.as_deref(),
        )
        .await;
        failed |= !healthy;
    }
    themed_redirect(
        "/keys",
        &form,
        if failed { "check-failed" } else { "checked" },
    )
}

pub async fn ui_check_one(
    State(state): State<AppState>,
    Form(form): Form<HashMap<String, String>>,
) -> Redirect {
    let result = if let Some(id) = form.get("id").and_then(|v| v.parse::<i64>().ok()) {
        match state.db.list_keys().await {
            Ok(keys) => match keys.into_iter().find(|key| key.id == id) {
                Some(key) => {
                    crate::key_lifecycle::check_and_discover_key(
                        &state,
                        id,
                        key.platform.as_str(),
                        key.base_url.as_deref(),
                    )
                    .await
                    .0
                }
                None => false,
            },
            Err(error) => {
                tracing::warn!(%error, "could not list provider keys for health check");
                false
            }
        }
    } else {
        false
    };
    themed_redirect(
        "/keys",
        &form,
        if result { "checked" } else { "check-failed" },
    )
}

pub async fn ui_export_keys(
    State(state): State<AppState>,
    Query(query): Query<HashMap<String, String>>,
) -> Redirect {
    let format = match query.get("format").map(String::as_str) {
        Some("env") => "env",
        Some("csv") => "csv",
        _ => "json",
    };
    match state.db.list_keys().await {
        Ok(keys) if !keys.is_empty() => {
            let healthy = query.get("healthy").map(String::as_str) == Some("true");
            let healthy_query = if healthy { "&healthy=true" } else { "" };
            Redirect::to(&format!("/api/keys/export?format={format}{healthy_query}"))
        }
        Ok(_) => themed_redirect("/keys?tab=providers", &query, "export-empty"),
        Err(_) => themed_redirect("/keys?tab=providers", &query, "export-check-failed"),
    }
}

pub async fn ui_regenerate_key(
    State(state): State<AppState>,
    Form(form): Form<HashMap<String, String>>,
) -> Redirect {
    use rand::RngCore;
    let mut secret = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut secret);
    let key = format!("sk-exo-{}", hex::encode(secret));
    let old = state.db.get_setting("unified_api_key").await.ok().flatten();
    let notice = if old.is_some() {
        "rotated"
    } else {
        "generated"
    };
    if let Err(error) = state.db.set_setting("unified_api_key", &key).await {
        tracing::error!(%error, "could not regenerate unified API key");
        return themed_redirect("/keys?tab=unified", &form, "regenerate-failed");
    }
    themed_redirect("/keys?tab=unified", &form, notice)
}

pub async fn ui_clear_cooldowns(
    State(state): State<AppState>,
    Form(form): Form<HashMap<String, String>>,
) -> Redirect {
    if let Some(id) = form.get("id").and_then(|v| v.parse::<i64>().ok()) {
        let _ = sqlx::query("DELETE FROM rate_limit_cooldowns WHERE key_id=?")
            .bind(id)
            .execute(state.db.pool())
            .await;
    }
    themed_redirect("/keys?tab=quota", &form, "updated")
}

pub async fn ui_cooldown_settings(
    State(state): State<AppState>,
    Form(form): Form<HashMap<String, String>>,
) -> Redirect {
    let enabled = form.get("enabled").map(String::as_str) == Some("on");
    let minutes = form
        .get("minutes")
        .and_then(|v| v.parse::<i64>().ok())
        .filter(|v| [1, 5, 15, 60].contains(v))
        .unwrap_or(5);
    if let Err(error) = state
        .db
        .set_setting("routing_cooldowns_enabled", if enabled { "1" } else { "0" })
        .await
    {
        tracing::warn!(%error, "could not save routing cooldown state");
        return themed_redirect("/models/chat", &form, "update-failed");
    }
    if let Err(error) = state
        .db
        .set_setting(
            "routing_cooldown_ceiling_ms",
            &(minutes * 60_000).to_string(),
        )
        .await
    {
        tracing::warn!(%error, "could not save routing cooldown duration");
        return themed_redirect("/models/chat", &form, "update-failed");
    }
    themed_redirect("/models/chat", &form, "updated")
}

pub async fn ui_routing_strategy(
    State(state): State<AppState>,
    Form(form): Form<HashMap<String, String>>,
) -> Redirect {
    let strategy = form
        .get("strategy")
        .map(String::as_str)
        .unwrap_or("balanced");
    if ![
        "priority", "balanced", "smartest", "fastest", "reliable", "custom", "decision",
    ]
    .contains(&strategy)
    {
        return themed_redirect("/models/chat", &form, "invalid");
    }
    if let Err(error) = state.db.set_setting("routing_strategy", strategy).await {
        tracing::warn!(%error, "could not save routing strategy");
        return themed_redirect("/models/chat", &form, "strategy-failed");
    }
    let mut models = match state.db.list_models().await {
        Ok(models) => models,
        Err(error) => {
            tracing::warn!(%error, "could not list models while updating routing strategy");
            return themed_redirect("/models/chat", &form, "strategy-failed");
        }
    };
    match strategy {
        "smartest" => models.sort_by_key(|m| m.intelligence_rank),
        "fastest" => models.sort_by_key(|m| m.speed_rank),
        "reliable" => models.sort_by_key(|m| m.intelligence_rank),
        _ => {}
    }
    for (index, model) in models.iter().enumerate() {
        if let Err(error) = sqlx::query("INSERT INTO fallback_config(model_db_id,priority,enabled) VALUES(?,?,?) ON CONFLICT(model_db_id) DO UPDATE SET priority=excluded.priority, enabled=excluded.enabled")
            .bind(model.id)
            .bind(index as i64 + 1)
            .bind(model.enabled as i64)
            .execute(state.db.pool())
            .await
        {
            tracing::warn!(%error, model_id = model.id, "could not update model routing priority");
            return themed_redirect("/models/chat", &form, "strategy-failed");
        }
    }
    themed_redirect("/models/chat", &form, "strategy-saved")
}

pub async fn ui_toggle_model(
    State(state): State<AppState>,
    Form(form): Form<HashMap<String, String>>,
) -> Redirect {
    let Some(id) = form.get("id").and_then(|v| v.parse::<i64>().ok()) else {
        return themed_redirect("/models/chat", &form, "update-failed");
    };
    let enabled = form.get("enabled").map(String::as_str) == Some("1");
    let mode = form.get("mode").map(String::as_str).unwrap_or("chat");
    let path = match mode {
        "chat" => "/models/chat",
        "image" => "/models/image",
        "video" => "/models/video",
        "audio" => "/models/audio",
        "embeddings" => "/models/embeddings",
        "decision" => "/models/decision",
        "search" => "/models/search",
        "fusion" => "/models/fusion",
        _ => return themed_redirect("/models/chat", &form, "invalid"),
    };
    let result = match mode {
        "chat" => {
            sqlx::query("UPDATE models SET enabled=? WHERE id=?")
                .bind(enabled as i64)
                .bind(id)
                .execute(state.db.pool())
                .await
        }
        "embeddings" => {
            sqlx::query("UPDATE embedding_models SET enabled=? WHERE id=?")
                .bind(enabled as i64)
                .bind(id)
                .execute(state.db.pool())
                .await
        }
        _ => {
            sqlx::query("UPDATE media_models SET enabled=? WHERE id=? AND modality=?")
                .bind(enabled as i64)
                .bind(id)
                .bind(mode)
                .execute(state.db.pool())
                .await
        }
    };
    match result {
        Ok(result) if result.rows_affected() > 0 => themed_redirect(path, &form, "updated"),
        Ok(_) => themed_redirect(path, &form, "update-failed"),
        Err(error) => {
            tracing::warn!(%error, model_id = id, "could not update model state");
            themed_redirect(path, &form, "update-failed")
        }
    }
}

pub async fn ui_bulk_toggle_models(
    State(state): State<AppState>,
    Form(form): Form<HashMap<String, String>>,
) -> Redirect {
    let enabled = form.get("enabled").map(String::as_str) == Some("1");
    let mode = form.get("mode").map(String::as_str).unwrap_or("chat");
    let platform = form
        .get("platform")
        .map(String::as_str)
        .filter(|p| !p.is_empty());
    if platform.is_some_and(|p| exollmapi_core::platform::Platform::from_str(p).is_none())
        || ![
            "chat",
            "embeddings",
            "image",
            "video",
            "audio",
            "decision",
            "search",
            "fusion",
        ]
        .contains(&mode)
    {
        return themed_redirect("/models/chat", &form, "invalid");
    }
    let result = match (mode, platform) {
        ("chat", Some(platform)) => {
            sqlx::query("UPDATE models SET enabled=? WHERE platform=?")
                .bind(enabled as i64)
                .bind(platform)
                .execute(state.db.pool())
                .await
        }
        ("chat", None) => {
            sqlx::query("UPDATE models SET enabled=?")
                .bind(enabled as i64)
                .execute(state.db.pool())
                .await
        }
        ("embeddings", Some(platform)) => {
            sqlx::query("UPDATE embedding_models SET enabled=? WHERE platform=?")
                .bind(enabled as i64)
                .bind(platform)
                .execute(state.db.pool())
                .await
        }
        ("embeddings", None) => {
            sqlx::query("UPDATE embedding_models SET enabled=?")
                .bind(enabled as i64)
                .execute(state.db.pool())
                .await
        }
        (modality, Some(platform)) => {
            sqlx::query("UPDATE media_models SET enabled=? WHERE modality=? AND platform=?")
                .bind(enabled as i64)
                .bind(modality)
                .bind(platform)
                .execute(state.db.pool())
                .await
        }
        (modality, None) => {
            sqlx::query("UPDATE media_models SET enabled=? WHERE modality=?")
                .bind(enabled as i64)
                .bind(modality)
                .execute(state.db.pool())
                .await
        }
    };
    if let Err(error) = result {
        tracing::warn!(%error, "could not update model enablement");
        return themed_redirect(&format!("/models/{mode}"), &form, "update-failed");
    }
    themed_redirect(&format!("/models/{mode}"), &form, "updated")
}

pub async fn ui_add_model(
    State(state): State<AppState>,
    Form(form): Form<HashMap<String, String>>,
) -> Redirect {
    let mode = form.get("mode").map(String::as_str).unwrap_or("");
    let model_id = form
        .get("model_id")
        .map(String::as_str)
        .unwrap_or("")
        .trim();
    let display = form
        .get("display_name")
        .map(String::as_str)
        .unwrap_or("")
        .trim();
    let key_id = form.get("key_id").and_then(|v| v.parse::<i64>().ok());
    let keys = state.db.list_keys().await.unwrap_or_default();
    let key = key_id.and_then(|id| keys.into_iter().find(|k| k.id == id && k.enabled));
    let mut saved = false;
    if let (Some(key), false) = (&key, model_id.is_empty()) {
        let name = if display.is_empty() {
            model_id
        } else {
            display
        };
        if ["image", "video", "audio"].contains(&mode) {
            saved = exollmapi_db::repository::insert_media_model(
                state.db.pool(),
                key.platform.as_str(),
                model_id,
                name,
                mode,
                true,
                "",
                Some(key.id),
                None,
                "user",
            )
            .await
            .is_ok();
        } else if mode == "embeddings" {
            let dimensions = form
                .get("dimensions")
                .and_then(|v| v.parse::<i64>().ok())
                .filter(|n| *n > 0 && *n <= 65536);
            if let Some(dimensions) = dimensions {
                let family = form
                    .get("family")
                    .map(String::as_str)
                    .filter(|v| !v.trim().is_empty())
                    .unwrap_or(model_id);
                saved = exollmapi_db::repository::insert_embedding_model(
                    state.db.pool(),
                    family,
                    key.platform.as_str(),
                    model_id,
                    name,
                    dimensions,
                    None,
                    true,
                    "",
                    Some(key.id),
                    None,
                    None,
                    None,
                    None,
                    None,
                    "user",
                )
                .await
                .is_ok();
            }
        }
    }
    let path = match mode {
        "image" => "/models/image",
        "video" => "/models/video",
        "audio" => "/models/audio",
        "embeddings" => "/models/embeddings",
        _ => "/models/chat",
    };
    themed_redirect(
        path,
        &form,
        if saved {
            "model-added"
        } else {
            "model-add-failed"
        },
    )
}

fn playground_sampling_params(
    form: &HashMap<String, String>,
) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    let mut params = serde_json::Map::new();
    for (enabled_field, value_field, request_field, min, max) in [
        (
            "temperature_enabled",
            "temperature",
            "temperature",
            0.0,
            2.0,
        ),
        ("top_p_enabled", "top_p", "top_p", 0.0, 1.0),
    ] {
        if form.get(enabled_field).is_some_and(|value| value == "true") {
            let value = form
                .get(value_field)
                .and_then(|value| value.parse::<f64>().ok())
                .filter(|value| value.is_finite() && *value >= min && *value <= max)
                .ok_or_else(|| format!("{request_field} must be between {min} and {max}"))?;
            params.insert(request_field.into(), json!(value));
        }
    }
    if form
        .get("max_tokens_enabled")
        .is_some_and(|value| value == "true")
    {
        let value = form
            .get("max_tokens")
            .and_then(|value| value.parse::<i64>().ok())
            .filter(|value| (1..=1_000_000).contains(value))
            .ok_or_else(|| "max_tokens must be between 1 and 1000000".to_string())?;
        params.insert("max_tokens".into(), json!(value));
    }
    Ok(params)
}

const MAX_PLAYGROUND_HISTORY_BYTES: usize = 96 * 1024;
const MAX_PLAYGROUND_HISTORY_MESSAGES: usize = 40;

fn bound_playground_history(history: &mut Vec<serde_json::Value>) {
    history.retain(|message| {
        matches!(
            message.get("role").and_then(serde_json::Value::as_str),
            Some("user" | "assistant")
        ) && message
            .get("content")
            .and_then(serde_json::Value::as_str)
            .is_some()
    });

    if history.len() > MAX_PLAYGROUND_HISTORY_MESSAGES {
        history.drain(..history.len() - MAX_PLAYGROUND_HISTORY_MESSAGES);
    }

    let mut total_bytes = history
        .iter()
        .filter_map(|message| message.get("content").and_then(serde_json::Value::as_str))
        .map(str::len)
        .sum::<usize>();
    while total_bytes > MAX_PLAYGROUND_HISTORY_BYTES && history.len() > 2 {
        if let Some(oldest) = history.first() {
            total_bytes = total_bytes.saturating_sub(
                oldest
                    .get("content")
                    .and_then(serde_json::Value::as_str)
                    .map_or(0, str::len),
            );
        }
        history.remove(0);
    }

    if total_bytes > MAX_PLAYGROUND_HISTORY_BYTES && history.len() == 2 {
        let user_bytes = history[0]
            .get("content")
            .and_then(serde_json::Value::as_str)
            .map_or(0, str::len);
        if user_bytes >= MAX_PLAYGROUND_HISTORY_BYTES {
            if let Some(content) = history[0]
                .get("content")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
            {
                let start = content.len().saturating_sub(MAX_PLAYGROUND_HISTORY_BYTES);
                let start = (start..=content.len())
                    .find(|index| content.is_char_boundary(*index))
                    .unwrap_or(content.len());
                history[0]["content"] = json!(content[start..]);
            }
            history[1]["content"] = json!("");
        } else if let Some(content) = history[1]
            .get("content")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
        {
            let max_bytes = MAX_PLAYGROUND_HISTORY_BYTES - user_bytes;
            let end = (0..=max_bytes.min(content.len()))
                .rev()
                .find(|index| content.is_char_boundary(*index))
                .unwrap_or(0);
            history[1]["content"] = json!(&content[..end]);
        }
    }
}

fn render_playground_transcript(history: &str) -> String {
    let Ok(items) = serde_json::from_str::<Vec<serde_json::Value>>(history) else {
        return String::new();
    };
    let mut transcript = String::new();
    for item in items {
        let role = item
            .get("role")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        let Some(content) = item.get("content").and_then(serde_json::Value::as_str) else {
            continue;
        };
        if role == "user" {
            transcript.push_str(&format!(
                "<article class=\"message user\"><p>{}</p></article>",
                html_escape(content)
            ));
            continue;
        }
        if role != "assistant" {
            continue;
        }

        let mut trace = String::new();
        if let Some(results) = item
            .pointer("/playground_search/results")
            .and_then(serde_json::Value::as_array)
        {
            for result in results {
                let title = result
                    .get("title")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("Source");
                let url = result
                    .get("url")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("");
                if url.starts_with("https://") || url.starts_with("http://") {
                    trace.push_str(&format!(
                        "<a class=\"trace-source\" href=\"{}\" target=\"_blank\" rel=\"noopener noreferrer\">{}</a>",
                        html_escape(url),
                        html_escape(title)
                    ));
                }
            }
        }
        let trace = if trace.is_empty() {
            String::new()
        } else {
            format!(
                "<details class=\"message-trace\"><summary>Show sources</summary><div>{trace}</div></details>"
            )
        };
        let meta = item.get("playground_meta");
        let icon = meta
            .and_then(|value| value.get("icon"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        let model = meta
            .and_then(|value| value.get("model"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or("ExoLlmAI");
        let provider = meta
            .and_then(|value| value.get("provider"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        let failed =
            content.starts_with("Request failed:") || content.starts_with("Request timed out");
        let latency = meta
            .and_then(|value| value.get("latency_ms"))
            .and_then(serde_json::Value::as_u64);
        let fallbacks = meta
            .and_then(|value| value.get("fallbacks"))
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        let icon = if icon.is_empty() {
            String::new()
        } else {
            format!(
                "<img src=\"{}\" alt=\"\" loading=\"lazy\">",
                html_escape(icon)
            )
        };
        let mut details = vec![html_escape(model)];
        if !provider.is_empty() {
            details.push(html_escape(provider));
        }
        if let Some(latency) = latency {
            details.push(format!("{latency} ms"));
        }
        if fallbacks > 0 {
            details.push(format!(
                "{fallbacks} {}",
                if fallbacks == 1 {
                    "fallback"
                } else {
                    "fallbacks"
                }
            ));
        }
        transcript.push_str(&format!(
            "<article class=\"message assistant{}\"{}>{trace}<div class=\"assistant-answer\">{}</div><div class=\"message-meta\">{icon}<span>{}</span></div></article>",
            if failed { " error" } else { "" },
            if failed { " role=\"alert\"" } else { "" },
            html_escape(content),
            details.join(" · ")
        ));
    }
    transcript
}

fn playground_search_context(search: &serde_json::Value) -> String {
    let Some(results) = search.get("results").and_then(serde_json::Value::as_array) else {
        return "No search results were returned.".into();
    };
    if results.is_empty() {
        return "No search results were found.".into();
    }
    let mut context = String::from(
        "Use these current web search results to answer the user's question. Cite relevant source URLs.\n",
    );
    for result in results.iter().take(5) {
        let title = result
            .get("title")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("Source");
        let url = result
            .get("url")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        let content = result
            .get("content")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        let snippet = content.chars().take(600).collect::<String>();
        context.push_str(&format!("\n- {title}\n  {url}\n  {snippet}\n"));
    }
    context
}

pub async fn ui_playground_chat(
    State(state): State<AppState>,
    Form(mut form): Form<HashMap<String, String>>,
) -> impl IntoResponse {
    let user = form
        .get("message")
        .cloned()
        .unwrap_or_default()
        .trim()
        .to_string();
    if user.is_empty() {
        return Html(render_page("playground", false, &form, &state, None).await).into_response();
    }
    let mut history = form
        .get("history")
        .and_then(|s| serde_json::from_str::<Vec<serde_json::Value>>(s).ok())
        .unwrap_or_default();
    bound_playground_history(&mut history);
    let requested_model = form.get("model").cloned().unwrap_or_else(|| "auto".into());
    let mut model = requested_model.clone();
    let sampling_params = playground_sampling_params(&form);
    let mut discovery_error = sampling_params.as_ref().err().cloned();
    if discovery_error.is_none()
        && let Some(platform) = requested_model.strip_suffix("/__detect__")
    {
        match tokio::time::timeout(
            std::time::Duration::from_secs(35),
            crate::key_lifecycle::discover_missing_models(&state, Some(platform)),
        )
        .await
        {
            Err(_) => {
                discovery_error = Some(format!(
                    "Model discovery timed out for {platform}. Check the provider key or endpoint, then try again."
                ));
            }
            Ok(_) => match state
                .db
                .list_models()
                .await
                .unwrap_or_default()
                .into_iter()
                .find(|m| m.enabled && m.platform.as_str() == platform)
            {
                Some(found) => model = format!("{}/{}", platform, found.model_id),
                None => {
                    discovery_error = Some(format!(
                        "No models were discovered for {platform}. Check the key in /keys, then try again."
                    ))
                }
            },
        }
    } else if discovery_error.is_none()
        && requested_model == "auto"
        && state.db.list_models().await.unwrap_or_default().is_empty()
    {
        discovery_error = Some(
            "No models are available yet. Select a provider's “Detect models” option to load its models, then send again."
                .into(),
        );
    }
    form.insert("model".into(), model.clone());

    let web_search = form.get("web_search").is_some_and(|value| value == "true");
    let mut search_result = None;
    let mut search_error = None;
    if discovery_error.is_none() && web_search {
        match crate::routes::search::search_for_playground(&state, &user).await {
            Ok(result) => search_result = Some(result),
            Err(error) => search_error = Some(error),
        }
    }

    let mut messages = Vec::new();
    if let Some(system) = form
        .get("system_prompt")
        .map(String::as_str)
        .filter(|system| !system.trim().is_empty())
    {
        messages.push(json!({"role":"system","content":system}));
    }
    if let Some(search) = search_result.as_ref() {
        messages.push(json!({
            "role": "system",
            "content": playground_search_context(search)
        }));
    }
    messages.extend(history.iter().filter_map(|message| {
        Some(json!({
            "role": message.get("role")?.as_str()?,
            "content": message.get("content")?.as_str()?,
        }))
    }));
    messages.push(json!({"role":"user","content":&user}));

    let mut playground_meta = serde_json::Value::Null;
    let answer = if let Some(error) = discovery_error.or(search_error) {
        format!("Request failed: {error}")
    } else {
        let mut payload = json!({"model": model, "messages": messages});
        if let (Some(object), Ok(params)) = (payload.as_object_mut(), &sampling_params) {
            object.extend(params.clone());
        }
        let started = Instant::now();
        match tokio::time::timeout(
            std::time::Duration::from_secs(120),
            crate::routes::handlers::handle_chat_with_metadata(&state, &payload),
        )
        .await
        {
            Ok(Ok((response, routing))) => {
                let catalog = state.db.list_models().await.unwrap_or_default();
                let platform = routing.platform.as_str();
                let model_id = routing.model_id.as_str();
                let model_row = catalog.iter().find(|row| {
                    row.model_id == model_id
                        && row.platform.as_str() == platform
                });
                let model_label = model_row
                    .map(|row| row.display_name.as_str())
                    .unwrap_or(model_id);
                let icon = model_icon_url(model_id, model_label, platform);
                playground_meta = json!({
                    "model": model_label,
                    "provider": platform,
                    "icon": icon,
                    "latency_ms": started.elapsed().as_millis() as u64,
                    "fallbacks": routing.fallbacks,
                });
                response
                    .pointer("/choices/0/message/content")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("The model returned no text response.")
                    .to_string()
            }
            Ok(Err(error)) => format!("Request failed: {error}"),
            Err(_) => {
                "Request timed out after 120 seconds. Check the provider status or choose a specific model, then try again."
                    .into()
            }
        }
    };
    let search_sources = search_result.as_ref().map(|result| {
        let sources = result
            .get("results")
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
            .take(5)
            .map(|source| {
                json!({
                    "title": source.get("title").and_then(serde_json::Value::as_str).unwrap_or("Source"),
                    "url": source.get("url").and_then(serde_json::Value::as_str).unwrap_or(""),
                })
            })
            .collect::<Vec<_>>();
        json!({"results": sources})
    });
    history.push(json!({"role":"user","content":&user}));
    history.push(json!({
        "role":"assistant",
        "content":answer,
        "playground_meta":playground_meta,
        "playground_search":search_sources,
    }));
    bound_playground_history(&mut history);
    let saved = serde_json::to_string(&history).unwrap_or_else(|_| "[]".into());
    Html(
        render_page(
            "playground",
            false,
            &form,
            &state,
            Some((&user, &answer, &saved)),
        )
        .await,
    )
    .into_response()
}

fn nav_item(label: &str, href: &str, active: bool, dropdown: bool) -> String {
    let mut item = String::new();
    let icon = match label {
        "Models" => "◈",
        "Playground" => "◫",
        "Keys" => "⌘",
        "Agents" => "⌗",
        "Analytics" => "▥",
        "Premium" => "✦",
        _ => "◦",
    };
    item.push_str("<a class=\"side-link");
    if active {
        item.push_str(" active");
    }
    item.push_str("\" href=\"");
    item.push_str(href);
    item.push_str("\"><span class=\"side-icon\">");
    item.push_str(icon);
    item.push_str("</span>");
    item.push_str(label);
    if dropdown {
        item.push_str("<span class=\"side-chevron\">⌄</span>");
    }
    item.push_str("</a>");
    item
}

async fn models_page(
    path: &str,
    state: &AppState,
    query: &HashMap<String, String>,
    theme: &str,
) -> String {
    let (heading, selected_href) = match path {
        "models/image" => ("Image", "/models/image"),
        "models/video" => ("Video", "/models/video"),
        "models/audio" => ("Audio", "/models/audio"),
        "models/embeddings" => ("Embeddings", "/models/embeddings"),
        "models/decision" => ("Decision", "/models/decision"),
        "models/search" => ("Search", "/models/search"),
        "models/fusion" => ("Fusion", "/models/fusion"),
        _ => ("Chat models", "/models/chat"),
    };
    let mode = path.strip_prefix("models/").unwrap_or("chat");
    let current = state
        .db
        .get_setting("routing_strategy")
        .await
        .ok()
        .flatten()
        .unwrap_or_else(|| "balanced".into());
    let strategy = if [
        "priority", "balanced", "smartest", "fastest", "reliable", "custom", "decision",
    ]
    .contains(&current.as_str())
    {
        current.as_str()
    } else {
        "balanced"
    };
    let cooldown_enabled = state
        .db
        .get_setting("routing_cooldowns_enabled")
        .await
        .ok()
        .flatten()
        .as_deref()
        != Some("0");
    let cooldown_ms = state
        .db
        .get_setting("routing_cooldown_ceiling_ms")
        .await
        .ok()
        .flatten()
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(300_000);
    let cooldown_minutes = (cooldown_ms / 60_000).clamp(1, 1440);
    let active_cooldowns = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM rate_limit_cooldowns WHERE expires_at_ms > ?",
    )
    .bind(chrono::Utc::now().timestamp_millis())
    .fetch_one(state.db.pool())
    .await
    .unwrap_or(0);

    let mut models = if mode == "chat" {
        state.db.list_models().await.unwrap_or_default()
    } else if mode == "embeddings" {
        sqlx::query_as::<_, exollmapi_db::schema::EmbeddingModelRow>(
            "SELECT * FROM embedding_models ORDER BY priority ASC, display_name COLLATE NOCASE ASC",
        )
        .fetch_all(state.db.pool())
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|m| exollmapi_core::wire::Model {
            id: m.id,
            platform: exollmapi_core::platform::Platform::from_str(&m.platform)
                .unwrap_or(exollmapi_core::platform::Platform::Custom),
            model_id: m.model_id,
            display_name: m.display_name,
            intelligence_rank: 50,
            speed_rank: 50,
            size_label: format!("{} dimensions", m.dimensions),
            rpm_limit: m.rpm_limit,
            rpd_limit: m.rpd_limit,
            tpm_limit: m.tpm_limit,
            tpd_limit: m.tpd_limit,
            monthly_token_budget: String::new(),
            context_window: m.max_input_tokens,
            enabled: m.enabled != 0,
            supports_vision: false,
            supports_tools: false,
            source: Some(m.source),
            key_id: m.key_id,
            endpoint_scope: None,
        })
        .collect::<Vec<_>>()
    } else {
        let modality = match mode {
            "audio" => "audio",
            _ => mode,
        };
        sqlx::query_as::<_, exollmapi_db::schema::MediaModelRow>("SELECT * FROM media_models WHERE modality = ? ORDER BY priority ASC, display_name COLLATE NOCASE ASC")
            .bind(modality).fetch_all(state.db.pool()).await.unwrap_or_default().into_iter().map(|m| exollmapi_core::wire::Model {
                id:m.id, platform:exollmapi_core::platform::Platform::from_str(&m.platform).unwrap_or(exollmapi_core::platform::Platform::Custom), model_id:m.model_id, display_name:m.display_name,
                intelligence_rank:50, speed_rank:50, size_label:String::new(), rpm_limit:None, rpd_limit:None, tpm_limit:None, tpd_limit:None, monthly_token_budget:String::new(), context_window:None,
                enabled:m.enabled != 0, supports_vision:false, supports_tools:false, source:Some(m.source), key_id:m.key_id, endpoint_scope:Some(m.endpoint_scope)
            }).collect()
    };
    use sqlx::Row;
    let outcomes=sqlx::query("SELECT model_db_id, SUM(CASE WHEN status='success' THEN 1 ELSE 0 END) successes, COUNT(*) total FROM requests WHERE model_db_id IS NOT NULL GROUP BY model_db_id").fetch_all(state.db.pool()).await.unwrap_or_default();
    let mut reliability = HashMap::<i64, (i64, i64)>::new();
    for row in outcomes {
        if let (Ok(id), Ok(successes), Ok(total)) = (
            row.try_get::<i64, _>("model_db_id"),
            row.try_get::<i64, _>("successes"),
            row.try_get::<i64, _>("total"),
        ) {
            reliability.insert(id, (successes, total));
        }
    }
    match strategy {
        "smartest" => models.sort_by_key(|m| m.intelligence_rank),
        "fastest" => models.sort_by_key(|m| m.speed_rank),
        "reliable" => models.sort_by(|a, b| {
            let rate = |id: i64| {
                reliability
                    .get(&id)
                    .map(|(ok, total)| {
                        if *total == 0 {
                            0.0
                        } else {
                            *ok as f64 / *total as f64
                        }
                    })
                    .unwrap_or(-1.0)
            };
            rate(b.id).total_cmp(&rate(a.id))
        }),
        _ => {}
    }
    let total = models.len();
    let mut model_groups =
        BTreeMap::<String, Vec<(&exollmapi_core::wire::Model, Option<i64>)>>::new();
    for model in &models {
        let rel = reliability.get(&model.id).map(|(ok, total)| {
            if *total == 0 {
                0
            } else {
                ((*ok * 100) / *total) as i64
            }
        });
        model_groups
            .entry(model.platform.as_str().to_string())
            .or_default()
            .push((model, rel));
    }
    let provider_groups = model_groups
        .iter()
        .map(|(platform, group)| {
            let enabled = group.iter().filter(|(model, _)| model.enabled).count();
            let icon = provider_icon_url(platform);
            let name = state
                .providers
                .get(platform)
                .map(|provider| provider.name)
                .unwrap_or(platform);
            let rows = group
                .iter()
                .enumerate()
                .map(|(index, (model, reliability))| {
                    model_table_row(index + 1, model, theme, mode, *reliability)
                })
                .collect::<String>();
            format!(
                "<details class=\"provider-model-group\" data-provider-group=\"{platform}\"><summary><img src=\"{icon}\" alt=\"\" loading=\"lazy\"><span><strong>{name}</strong><small>{enabled} enabled · {} models</small></span><i class=\"group-chevron\" aria-hidden=\"true\">⌄</i></summary><div class=\"provider-model-controls\"><span>Provider models</span><form method=\"post\" action=\"/ui/models/bulk-toggle\"><input type=\"hidden\" name=\"mode\" value=\"{mode}\"><input type=\"hidden\" name=\"platform\" value=\"{platform}\"><input type=\"hidden\" name=\"enabled\" value=\"{}\"><input type=\"hidden\" name=\"theme\" value=\"{theme}\"><button class=\"switch {}\" type=\"submit\" aria-label=\"Toggle all {name} models\"></button></form><small>Toggle every {name} model</small></div><div class=\"table-wrap\"><table class=\"models-table\"><thead><tr><th class=\"rank\">#</th><th>Model</th><th>Reliability</th><th>Speed rank</th><th>Intelligence rank</th><th>Capabilities</th><th>Enabled</th></tr></thead><tbody>{rows}</tbody></table></div></details>",
                group.len(),
                if enabled == group.len() { "0" } else { "1" },
                if enabled > 0 { "on" } else { "" },
            )
        })
        .collect::<String>();
    let no_models = if total == 0 {
        if mode == "chat" {
            "<div class=\"empty-state glass-card\"><span class=\"empty-state-icon\">◈</span><h2>No chat models in this catalog yet</h2><p>Connect a provider. ExoLlmAI will try to discover the chat models it exposes.</p><a class=\"button primary\" href=\"/keys?tab=providers\">Configure a provider</a></div>"
        } else if mode == "embeddings" {
            "<div class=\"empty-state glass-card\"><span class=\"empty-state-icon\">◈</span><h2>No embedding models registered</h2><p>After connecting a provider key, add the model ID, family, and vector dimensions below.</p></div>"
        } else {
            "<div class=\"empty-state glass-card\"><span class=\"empty-state-icon\">◈</span><h2>No models registered for this modality</h2><p>After connecting a provider key, add the provider's model ID below to make it available to this route.</p></div>"
        }
    } else {
        ""
    };
    let table = if provider_groups.is_empty() {
        String::new()
    } else {
        format!(
            "<section class=\"provider-model-groups\" data-model-groups>{provider_groups}</section>"
        )
    };
    let mut register_form = String::new();
    if ["image", "video", "audio", "embeddings"].contains(&mode) {
        let keys = state
            .db
            .list_keys()
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|k| k.enabled)
            .collect::<Vec<_>>();
        if !keys.is_empty() {
            let key_options = keys
                .iter()
                .map(|k| {
                    format!(
                        "<option value=\"{}\">{} · {}</option>",
                        k.id,
                        html_escape(if k.label.is_empty() {
                            k.platform.as_str()
                        } else {
                            &k.label
                        }),
                        html_escape(k.platform.as_str())
                    )
                })
                .collect::<String>();
            let dims = if mode == "embeddings" {
                "<label>Dimensions<input name=\"dimensions\" type=\"number\" min=\"1\" max=\"65536\" placeholder=\"e.g. 1536\" required></label><label>Family<input name=\"family\" placeholder=\"e.g. text-embedding-3\"></label>"
            } else {
                ""
            };
            register_form = format!(
                "<details class=\"model-register glass-card\"><summary class=\"button\">＋ Register {heading_lower} model</summary><form method=\"post\" action=\"/ui/models/add\" class=\"model-register-form\"><input type=\"hidden\" name=\"theme\" value=\"{theme}\"><input type=\"hidden\" name=\"mode\" value=\"{mode}\"><label>Connected provider key<select name=\"key_id\" required>{key_options}</select></label><label>Model ID<input name=\"model_id\" placeholder=\"Provider model ID\" required></label><label>Display name<input name=\"display_name\" placeholder=\"Optional\"></label>{dims}<button class=\"button primary\" type=\"submit\">Add to catalog</button></form></details>",
                heading_lower = heading.to_lowercase(),
                theme = theme,
                mode = mode,
                key_options = key_options,
                dims = dims
            );
        } else {
            register_form="<p class=\"model-register-hint\">Connect a provider key before registering media or embedding models. <a href=\"/keys\">Open Keys →</a></p>".into();
        }
    }
    let model_notice = match query.get("notice").map(String::as_str) {
        Some("model-added") => "Model added to this local catalog.",
        Some("model-add-failed") => {
            "Model could not be added. Check the provider key and required fields."
        }
        Some("strategy-saved") => "Routing strategy saved for new automatic requests.",
        Some("strategy-failed") => "Could not save the routing strategy. Please retry.",
        Some("updated") => "Settings updated.",
        Some("update-failed") => "Could not update model availability. Please retry.",
        _ => "",
    };
    let model_notice = if model_notice.is_empty() {
        String::new()
    } else if ["model-add-failed", "strategy-failed", "update-failed"]
        .contains(&query.get("notice").map(String::as_str).unwrap_or(""))
    {
        format!("<p class=\"error-notice\">{model_notice}</p>")
    } else {
        format!("<p class=\"success-notice\">{model_notice}</p>")
    };
    let strategies = [
        ("priority", "Manual"),
        ("balanced", "Balanced"),
        ("smartest", "Smartest"),
        ("fastest", "Fastest"),
        ("reliable", "Most reliable"),
        ("custom", "Custom"),
        ("decision", "Decision"),
    ]
    .iter()
    .map(|(value, label)| {
        format!(
            "<button name=\"strategy\" value=\"{value}\" class=\"{}\">{label}</button>",
            if strategy == *value { "selected" } else { "" }
        )
    })
    .collect::<String>();
    let modalities = [
        ("chat", "Chat models"),
        ("image", "Image"),
        ("video", "Video"),
        ("audio", "Audio"),
        ("embeddings", "Embeddings"),
        ("decision", "Decision"),
        ("search", "Search"),
        ("fusion", "Fusion"),
    ]
    .iter()
    .map(|(slug, label)| {
        format!(
            "<a class=\"{}\" href=\"/models/{slug}\">{label}</a>",
            if selected_href == format!("/models/{slug}") {
                "selected"
            } else {
                ""
            }
        )
    })
    .collect::<String>();
    let weight_label = match strategy {
        "smartest" => "Intelligence first",
        "fastest" => "Speed first",
        "reliable" => "Reliability first",
        "priority" => "Manual order",
        "decision" => "Decision routing",
        "custom" => "Custom weights",
        _ => "Balanced routing",
    };
    format!(
        r#"<main class="page models-page"><div class="page-heading models-heading"><div><div class="eyebrow">MODEL ROUTER</div><h1>{heading}</h1><p>Browse the local catalog and choose how ExoLlmAI selects a model.</p></div><div class="model-total"><strong>{total}</strong><span>models</span></div></div><nav class="segmented modality" aria-label="Model type">{modalities}</nav>
<section class="strategy panel"><div class="strategy-top"><div><strong>Routing strategy</strong><p class="muted">Current mode: {weight_label}</p></div><span class="hint">Applies to new automatic requests</span></div><form class="strategy-row" method="post" action="/ui/routing/strategy"><input type="hidden" name="theme" value="{theme}"><div class="segmented strategies" role="group" aria-label="Routing strategy">{strategies}</div></form></section>
<section class="cooldown-panel glass-card"><div class="cooldown-copy"><span class="cooldown-icon">◷</span><div><strong>Rate-limit recovery</strong><p>When a provider returns a rate limit, pause that key/model and route to the next available model. {active_cooldowns} active pause(s).</p></div></div><form method="post" action="/ui/routing/cooldown" class="cooldown-form"><input type="hidden" name="theme" value="{theme}"><label class="cooldown-toggle"><input type="checkbox" name="enabled" value="on" {checked}><span>Automatic cooldown</span></label><label class="cooldown-duration">Pause ceiling<select name="minutes"><option value="1" {m1}>1 minute</option><option value="5" {m5}>5 minutes</option><option value="15" {m15}>15 minutes</option><option value="60" {m60}>1 hour</option></select></label><button class="button" type="submit">Save</button></form></section>
{model_notice}<section class="model-browser-toolbar"><label class="search-field"><span class="search-icon"></span><input class="model-search-input" type="search" value="{q}" placeholder="Search by model or provider…" aria-label="Search models" autocomplete="off"></label><div class="model-bulk-actions"><span>{total} models</span><form method="post" action="/ui/models/bulk-toggle"><input type="hidden" name="mode" value="{mode}"><input type="hidden" name="enabled" value="1"><input type="hidden" name="theme" value="{theme}"><button class="button" type="submit">Enable all</button></form><form method="post" action="/ui/models/bulk-toggle"><input type="hidden" name="mode" value="{mode}"><input type="hidden" name="enabled" value="0"><input type="hidden" name="theme" value="{theme}"><button class="button" type="submit">Disable all</button></form></div></section>{register_form}<p class="result-count" data-model-result-count>Showing {total} {heading_lower} across {provider_count} providers</p>{no_models}{table}</main>"#,
        total = total,
        provider_count = model_groups.len(),
        heading_lower = heading.to_lowercase(),
        q = html_escape(query.get("q").map(String::as_str).unwrap_or("")),
        checked = if cooldown_enabled { "checked" } else { "" },
        m1 = if cooldown_minutes == 1 {
            "selected"
        } else {
            ""
        },
        m5 = if cooldown_minutes == 5 {
            "selected"
        } else {
            ""
        },
        m15 = if cooldown_minutes == 15 {
            "selected"
        } else {
            ""
        },
        m60 = if cooldown_minutes == 60 {
            "selected"
        } else {
            ""
        }
    )
}

fn model_table_row(
    rank: usize,
    model: &exollmapi_core::wire::Model,
    theme: &str,
    mode: &str,
    reliability: Option<i64>,
) -> String {
    let platform = model.platform.as_str();
    let icon_url = model_icon_url(&model.model_id, &model.display_name, platform);
    let reliability = reliability
        .map(|value| format!("{value}%"))
        .unwrap_or_else(|| "No data".into());
    format!(
        "<tr class=\"model-row\" data-model-row data-search=\"{} {} {}\"><td class=\"rank\">{rank}</td><td data-label=\"Model\"><div class=\"model-identity\"><img src=\"{icon_url}\" alt=\"\"><span><b>{}</b><small>{} · {}</small></span></div>{}</td><td data-label=\"Reliability\"><span class=\"score\">{reliability}</span></td><td data-label=\"Speed\"><span class=\"score\">{}</span></td><td data-label=\"Intelligence\"><span class=\"score\">{}</span></td><td data-label=\"Capabilities\">{}{}</td><td data-label=\"Enabled\"><form method=\"post\" action=\"/ui/models/toggle\"><input type=\"hidden\" name=\"id\" value=\"{}\"><input type=\"hidden\" name=\"mode\" value=\"{}\"><input type=\"hidden\" name=\"enabled\" value=\"{}\"><input type=\"hidden\" name=\"theme\" value=\"{}\"><button class=\"switch {}\" type=\"submit\" aria-label=\"Toggle {} model\" aria-pressed=\"{}\"></button></form></td></tr>",
        html_escape(platform),
        html_escape(&model.model_id),
        html_escape(&model.display_name),
        html_escape(&model.display_name),
        html_escape(platform),
        html_escape(&model.model_id),
        model
            .rpm_limit
            .map(|n| format!("<span class=\"tag\">{n} RPM</span>"))
            .unwrap_or_default(),
        model.speed_rank,
        model.intelligence_rank,
        if model.supports_vision {
            "<span class=\"tag cyan\">Vision</span>"
        } else {
            ""
        },
        if model.supports_tools {
            "<span class=\"tag violet\">Tools</span>"
        } else {
            ""
        },
        model.id,
        mode,
        if model.enabled { "0" } else { "1" },
        theme,
        if model.enabled { "on" } else { "" },
        html_escape(&model.display_name),
        model.enabled
    )
}

async fn keys_page(
    active_tab: &str,
    query: &HashMap<String, String>,
    state: &AppState,
    theme: &str,
) -> String {
    let tab = match active_tab {
        "quota" | "unified" => active_tab,
        _ => "providers",
    };
    let keys = state.db.list_keys().await.unwrap_or_default();
    let providers = state.providers.list().iter().collect::<Vec<_>>();
    let healthy = keys
        .iter()
        .filter(|k| format!("{:?}", k.status).eq_ignore_ascii_case("healthy") && k.enabled)
        .count();
    let issue = keys.len().saturating_sub(healthy);
    let provider_options = providers
        .iter()
        .map(|p| {
            format!(
                "<option value=\"{}\">{}</option>",
                html_escape(p.platform),
                html_escape(p.name)
            )
        })
        .collect::<String>();
    let add_form = format!(
        r#"<button class="button primary" type="button" data-open-key-dialog>＋ Add key</button><dialog id="key-dialog" aria-labelledby="key-dialog-title"><div class="key-dialog-head"><div><span class="eyebrow">PROVIDER CREDENTIALS</span><h2 id="key-dialog-title">Add key</h2><p>Connect an existing provider or a compatible custom endpoint.</p></div><button class="dialog-close" type="button" data-close-key-dialog aria-label="Close dialog">×</button></div><div class="key-dialog-tabs" role="tablist" aria-label="Key type"><button type="button" class="selected" role="tab" aria-selected="true" data-key-tab="provider">Provider key</button><button type="button" role="tab" aria-selected="false" data-key-tab="custom">Custom endpoint</button></div><section class="key-dialog-panel" data-key-panel="provider"><form method="post" action="/ui/keys/add" class="add-key-form"><input type="hidden" name="theme" value="{theme}"><label>Provider<input class="provider-filter-input" type="search" placeholder="Find provider…" autocomplete="off"><select name="platform" required><option value="">Choose a provider</option>{provider_options}</select></label><label>API key <span class="field-hint">Paste one or several keys, one per line</span><textarea name="key" rows="2" autocomplete="off" placeholder="Paste your API key" required></textarea></label><label>Label <span class="muted">Optional</span><input name="label" placeholder="Work, personal, backup…"></label><button class="button primary" type="submit">Add provider keys</button></form></section><section class="key-dialog-panel" data-key-panel="custom" hidden><form method="post" action="/ui/keys/add" class="add-key-form"><input type="hidden" name="theme" value="{theme}"><input type="hidden" name="platform" value="custom"><label class="wide-field">Custom base URL <span class="field-hint">The provider favicon is fetched automatically from this domain.</span><input name="base_url" type="url" placeholder="https://api.example.com/v1" required></label><label class="wide-field">API keys <span class="field-hint">One per line · all use this endpoint</span><textarea name="key" rows="2" autocomplete="off" placeholder="Paste one or more API keys" required></textarea></label><label>Label <span class="muted">Optional</span><input name="label" placeholder="My endpoint"></label><button class="button primary" type="submit">Add custom keys</button></form></section></dialog>"#
    );
    let clear_form = if keys.is_empty() {
        String::new()
    } else {
        String::from(
            "<details class=\"clear-keys-fold\"><summary class=\"button danger-button\">Clear all keys</summary><p>This removes all saved provider keys. You can undo until ExoLlmAI restarts.</p><form method=\"post\" action=\"/ui/keys/clear-all\"><button class=\"button danger-button\" type=\"submit\">Confirm clear all keys</button></form></details>",
        )
    };
    let mut key_groups = BTreeMap::new();
    for key in &keys {
        key_groups
            .entry(key.platform.as_str().to_string())
            .or_insert_with(Vec::new)
            .push(key);
    }
    let mut provider_rows = String::new();
    for (platform, group_keys) in key_groups {
        let key_count = group_keys.len();
        let icon = key_provider_icon_url(&platform, group_keys[0].id);
        let name = if platform == "custom" {
            "Custom endpoints"
        } else {
            platform.as_str()
        };
        let key_word = if key_count == 1 { "key" } else { "keys" };
        let group_healthy = group_keys
            .iter()
            .filter(|key| {
                key.enabled && format!("{:?}", key.status).eq_ignore_ascii_case("healthy")
            })
            .count();
        let mut rows = String::new();
        for key in group_keys {
            let status = format!("{:?}", key.status);
            rows.push_str(&format!(
                r#"<article class="key-row provider-key-row"><div class="key-provider"><strong>{label}</strong><small>{provider} · {masked}</small></div><span class="key-status {status_class}"><i class="dot {dot}"></i>{status}</span><div class="key-row-actions"><form method="post" action="/ui/keys/toggle"><input type="hidden" name="id" value="{id}"><input type="hidden" name="enabled" value="{next}"><input type="hidden" name="theme" value="{theme}"><button class="switch {enabled}" aria-label="Toggle key"></button></form><form method="post" action="/ui/keys/check-one"><input type="hidden" name="id" value="{id}"><input type="hidden" name="theme" value="{theme}"><button class="button small-button">Check</button></form><form method="post" action="/ui/keys/delete"><input type="hidden" name="id" value="{id}"><input type="hidden" name="theme" value="{theme}"><button class="button small-button danger-button">Remove</button></form></div></article>"#,
                label = html_escape(if key.label.is_empty() {
                    key.platform.as_str()
                } else {
                    &key.label
                }),
                provider = html_escape(key.platform.as_str()),
                masked = html_escape(&key.masked_key),
                status = html_escape(&status),
                status_class = if key.enabled { "enabled" } else { "disabled" },
                dot = if key.enabled && status.eq_ignore_ascii_case("healthy") {
                    "green"
                } else {
                    "yellow"
                },
                id = key.id,
                next = if key.enabled { "0" } else { "1" },
                theme = theme,
                enabled = if key.enabled { "on" } else { "" },
            ));
        }
        provider_rows.push_str(&format!(
            r#"<details class="key-provider-group" data-key-provider="{platform}"><summary><img class="provider-icon" src="{icon}" alt=""><span><strong>{name}</strong><small>{key_count} {key_word} · {group_healthy} healthy</small></span><i class="group-chevron" aria-hidden="true">⌄</i></summary><div class="key-provider-rows">{rows}</div></details>"#,
            name = html_escape(name),
            key_count = key_count,
            key_word = key_word,
        ));
    }
    if provider_rows.is_empty() {
        provider_rows.push_str("<div class=\"empty-state glass-card\"><span class=\"empty-state-icon\">⌘</span><h2>No provider keys yet</h2><p>Add an API key to connect ExoLlmAI to a model provider.</p></div>");
    }
    let active_count = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM rate_limit_cooldowns WHERE expires_at_ms > ?",
    )
    .bind(chrono::Utc::now().timestamp_millis())
    .fetch_one(state.db.pool())
    .await
    .unwrap_or(0);
    let enabled = state
        .db
        .get_setting("routing_cooldowns_enabled")
        .await
        .ok()
        .flatten()
        .as_deref()
        != Some("0");
    let minutes = state
        .db
        .get_setting("routing_cooldown_ceiling_ms")
        .await
        .ok()
        .flatten()
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(300_000)
        / 60_000;
    let cooldowns = sqlx::query("SELECT platform, model_id, key_id, expires_at_ms, source FROM rate_limit_cooldowns WHERE expires_at_ms > ? ORDER BY expires_at_ms ASC")
        .bind(chrono::Utc::now().timestamp_millis()).fetch_all(state.db.pool()).await.unwrap_or_default();
    use sqlx::Row;
    let quota_rows = cooldowns.iter().map(|row| {
        let platform:String=row.try_get("platform").unwrap_or_default(); let model:String=row.try_get("model_id").unwrap_or_default();
        let id:i64=row.try_get("key_id").unwrap_or_default(); let expires:i64=row.try_get("expires_at_ms").unwrap_or_default();
        let source:String=row.try_get("source").unwrap_or_default();
        format!("<div class=\"quota-row glass-card\"><img class=\"provider-icon\" src=\"{}\" alt=\"\"><div><strong>{}</strong><small>{} · key #{}</small></div><span>Resumes {}</span><form method=\"post\" action=\"/ui/cooldowns/clear\"><input type=\"hidden\" name=\"id\" value=\"{}\"><input type=\"hidden\" name=\"theme\" value=\"{}\"><button class=\"button small-button\">Resume now</button></form></div>",provider_icon_url(&platform),html_escape(&model),html_escape(&source),id,chrono::DateTime::from_timestamp_millis(expires).map(|d|d.format("%H:%M:%S UTC").to_string()).unwrap_or_else(||"soon".into()),id,theme)
    }).collect::<String>();
    let quota_content = if active_count == 0 {
        "<div class=\"empty-state glass-card\"><span class=\"empty-state-icon\">◷</span><h2>No active cooldowns</h2><p>When a provider reports a rate limit, the affected key/model will appear here until it is ready again.</p></div>".to_string()
    } else {
        quota_rows
    };
    let mut unified = state
        .db
        .get_setting("unified_api_key")
        .await
        .ok()
        .flatten()
        .unwrap_or_default();
    if unified.is_empty() {
        use rand::RngCore;
        let mut secret = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut secret);
        unified = format!("sk-exo-{}", hex::encode(secret));
        let _ = state.db.set_setting("unified_api_key", &unified).await;
    }
    let unified_content = {
        format!(
            "<section class=\"unified-panel glass-card\"><div><div class=\"eyebrow\">OPENAI-COMPATIBLE API</div><h2>Your unified API key</h2><p>Keep this key private. Send it as a bearer token to the local API.</p></div><code class=\"unified-value\">{}</code><div class=\"endpoint-list\"><div><span>Base URL</span><code>http://127.0.0.1:{}/v1</code></div><div><span>Chat completions</span><code>POST /v1/chat/completions</code></div><div><span>Models</span><code>GET /v1/models</code></div><div><span>Embeddings</span><code>POST /v1/embeddings</code></div></div><form method=\"post\" action=\"/ui/keys/regenerate\"><input type=\"hidden\" name=\"theme\" value=\"{}\"><button class=\"button danger-button\">Regenerate API key</button></form></section>",
            html_escape(&unified),
            state.config.server.port,
            theme
        )
    };
    let notice_code = query.get("notice").map(String::as_str).unwrap_or("");
    let undo_available = state.undo_key_clear.lock().await.is_some();
    let status_notice = match notice_code {
        "added" => "Keys saved; health checks and model discovery finished.",
        "add-failed" => "Could not save key. Check the provider and required fields.",
        "removed" => "Provider key removed.",
        "remove-failed" => "Could not remove the provider key. Please retry.",
        "checked" => "Provider health checks finished.",
        "check-failed" => "One or more provider keys could not be checked.",
        "generated" => "Unified key generated.",
        "rotated" => "Unified key rotated.",
        "regenerate-failed" => "Could not regenerate the unified API key. Please retry.",
        "updated" => "Key settings saved.",
        "export-empty" => "No provider keys to export. Add a key first.",
        "export-check-failed" => "Couldn't check provider keys before exporting.",
        "cleared" => "All provider keys were cleared.",
        "undo-cleared" => "Provider keys restored and checked.",
        "undo-partial" => "Some keys could not be restored. Undo remains available.",
        "undo-unavailable" => "There are no cleared keys available to undo.",
        "clear-empty" => "There are no provider keys to clear.",
        "clear-failed" => "Could not clear provider keys.",
        _ if undo_available => {
            "All provider keys were cleared. Undo is available until ExoLlmAI restarts."
        }
        _ => "",
    };
    let warning = [
        "add-failed",
        "remove-failed",
        "check-failed",
        "regenerate-failed",
        "export-empty",
        "export-check-failed",
        "undo-partial",
        "clear-failed",
    ]
    .contains(&notice_code);
    let undo_action = if undo_available {
        "<form method=\"post\" action=\"/ui/keys/undo-clear\"><button class=\"button small-button\" type=\"submit\">Undo</button></form>"
    } else {
        ""
    };
    let persistent = if undo_available {
        " data-persistent"
    } else {
        ""
    };
    let dismiss_button = if undo_available {
        ""
    } else {
        "<button type=\"button\" data-dismiss-notice aria-label=\"Dismiss notification\">×</button>"
    };
    let notice = if status_notice.is_empty() {
        String::new()
    } else {
        format!(
            "<aside class=\"app-notice {}\"{} data-ui-notice role=\"{}\" aria-live=\"{}\"><span class=\"notice-mark\" aria-hidden=\"true\">{}</span><p>{}</p>{}{}</aside>",
            if warning { "warning" } else { "success" },
            persistent,
            if warning { "alert" } else { "status" },
            if warning { "assertive" } else { "polite" },
            if warning { "!" } else { "✓" },
            status_notice,
            undo_action,
            dismiss_button
        )
    };
    let providers_view = format!(
        "<section class=\"key-view\"><div class=\"key-summary glass-card\"><div><span>CONFIGURED KEYS</span><strong>{}</strong></div><div><span>HEALTHY</span><strong>{}</strong></div><div><span>NEEDS ATTENTION</span><strong>{}</strong></div><div class=\"provider-count\"><span>AVAILABLE PROVIDERS</span><strong>{}</strong></div></div><div class=\"keys-toolbar\"><div><h2>Provider keys</h2><p>Credentials stay encrypted in your local database.</p></div><div class=\"keys-actions\"><form method=\"post\" action=\"/ui/keys/check-all\"><input type=\"hidden\" name=\"theme\" value=\"{}\"><button class=\"button\">Check all</button></form><details class=\"export-menu\"><summary class=\"button\">Export</summary><div class=\"menu-pop\"><a href=\"/ui/keys/export?format=json\">JSON</a><a href=\"/ui/keys/export?format=env\">.env</a><a href=\"/ui/keys/export?format=csv\">CSV</a></div></details>{}{}</div></div><div class=\"provider-list\">{}</div></section>",
        keys.len(),
        healthy,
        issue,
        providers.len(),
        theme,
        clear_form,
        add_form,
        provider_rows
    );
    let cooldown_panel = format!(
        "<section class=\"cooldown-settings glass-card\"><div><div class=\"eyebrow\">AUTOMATIC RATE-LIMIT HANDLING</div><h2>Pause keys when providers limit requests</h2><p>ExoLlmAI detects HTTP 429 responses, skips the limited key/model, then retries the next route.</p></div><form method=\"post\" action=\"/ui/routing/cooldown\"><input type=\"hidden\" name=\"theme\" value=\"{}\"><label class=\"cooldown-toggle\"><input type=\"checkbox\" name=\"enabled\" value=\"on\" {}><span>Enable automatic cooldown</span></label><label>Pause duration<select name=\"minutes\"><option value=\"1\" {}>1 minute</option><option value=\"5\" {}>5 minutes</option><option value=\"15\" {}>15 minutes</option><option value=\"60\" {}>1 hour</option></select></label><button class=\"button primary\">Save settings</button></form></section>",
        theme,
        if enabled { "checked" } else { "" },
        if minutes == 1 { "selected" } else { "" },
        if minutes == 5 { "selected" } else { "" },
        if minutes == 15 { "selected" } else { "" },
        if minutes == 60 { "selected" } else { "" }
    );
    format!(
        r#"<main class="page keys-page"><div class="page-heading keys-heading"><div><div class="eyebrow">CREDENTIALS & ACCESS</div><h1>Keys</h1><p>Connect providers, monitor rate limits, and manage your ExoLlmAI API key.</p></div><nav class="segmented key-tabs" aria-label="Key settings"><a class="{}" href="/keys?tab=providers">Providers</a><a class="{}" href="/keys?tab=quota">Quota signals <span>{active_count}</span></a><a class="{}" href="/keys?tab=unified">Unified API key</a></nav></div>{notice}{}<div class="key-view" style="{}">{}</div><div class="key-view" style="{}"><div class="keys-toolbar"><div><div class="eyebrow">RATE-LIMIT STATUS</div><h2>Quota signals</h2><p>Live rate-limit cooldowns observed by the router.</p></div><span class="count-pill">{active_count} active</span></div>{quota_content}{cooldown_panel}</div><div class="key-view" style="{}">{}</div></main>"#,
        if tab == "providers" { "selected" } else { "" },
        if tab == "quota" { "selected" } else { "" },
        if tab == "unified" { "selected" } else { "" },
        notice,
        if tab == "providers" {
            ""
        } else {
            "display:none"
        },
        providers_view,
        if tab == "quota" { "" } else { "display:none" },
        if tab == "unified" { "" } else { "display:none" },
        unified_content
    )
}

async fn playground_page(
    turn: Option<(&str, &str, &str)>,
    state: &AppState,
    theme: &str,
    query: &HashMap<String, String>,
) -> String {
    let models = state.db.list_models().await.unwrap_or_default();
    let selected_model = query.get("model").map(String::as_str).unwrap_or("auto");
    let mut picker_groups = BTreeMap::<String, Vec<(String, String, String)>>::new();
    for model in models.iter().filter(|model| model.enabled) {
        let platform = model.platform.as_str();
        picker_groups
            .entry(platform.to_string())
            .or_default()
            .push((
                format!("{platform}/{}", model.model_id),
                model.display_name.clone(),
                model.model_id.clone(),
            ));
    }

    // Auto-detection: surface keyed providers that have no catalog rows yet.
    // Submitting one of these options runs discovery for that platform before
    // routing, so an imported key or newly registered provider works with no
    // manual registration step.
    let keys = state.db.list_keys().await.unwrap_or_default();
    let covered = models
        .iter()
        .filter(|m| m.enabled)
        .map(|m| m.platform.as_str().to_string())
        .collect::<HashSet<_>>();
    let mut detect_seen = HashSet::new();
    for key in keys.iter().filter(|k| k.enabled) {
        let platform = key.platform.as_str();
        if covered.contains(platform) || !detect_seen.insert(platform.to_string()) {
            continue;
        }
        let Some(def) = state.providers.get(platform) else {
            continue;
        };
        if !def.supports_chat {
            continue;
        }
        picker_groups
            .entry(platform.to_string())
            .or_default()
            .push((
                format!("{platform}/__detect__"),
                "Detect models".into(),
                String::new(),
            ));
    }
    let selected_label = if selected_model == "auto" {
        "Auto · Router".to_string()
    } else {
        picker_groups
            .values()
            .flatten()
            .find(|(value, _, _)| value == selected_model)
            .map(|(_, label, _)| label.clone())
            .unwrap_or_else(|| selected_model.to_string())
    };
    let selected_platform = selected_model.split_once('/').map(|(platform, _)| platform);
    let selected_icon = if selected_model == "auto" {
        "/assets/icons/providers/provider.png".to_string()
    } else {
        let platform = selected_platform.unwrap_or("provider");
        let model_id = selected_model
            .split_once('/')
            .map(|(_, model_id)| model_id)
            .unwrap_or(selected_model);
        model_icon_url(model_id, &selected_label, platform)
    };
    let picker_providers = picker_groups
        .keys()
        .map(|platform| {
            let icon = provider_icon_url(platform);
            let provider_name = state
                .providers
                .get(platform)
                .map(|provider| provider.name)
                .unwrap_or(platform);
            format!(
                "<button type=\"button\" class=\"picker-provider{}\" data-picker-provider=\"{}\" data-picker-provider-search=\"{}\"><img src=\"{icon}\" alt=\"\" loading=\"lazy\"><span>{}</span><small>{}</small></button>",
                if selected_platform == Some(platform.as_str()) { " selected" } else { "" },
                html_escape(platform),
                html_escape(provider_name),
                html_escape(provider_name),
                picker_groups[platform].len()
            )
        })
        .collect::<String>();
    let picker_catalog = picker_groups
        .iter()
        .map(|(platform, entries)| {
            let provider_name = state
                .providers
                .get(platform)
                .map(|provider| provider.name)
                .unwrap_or(platform);
            entries
                .iter()
                .map(|(value, label, model_id)| {
                    json!({
                        "value": value,
                        "label": label,
                        "platform": platform,
                        "provider": provider_name,
                        "icon": model_icon_url(model_id, label, platform),
                        "search": format!("{value} {label} {platform} {provider_name}").to_lowercase(),
                    })
                })
                .collect::<Vec<_>>()
        })
        .flatten()
        .collect::<Vec<_>>();
    let picker_catalog = serde_json::Value::Array(picker_catalog)
        .to_string()
        .replace('<', "\\u003c");
    let picker = format!(
        "<div class=\"model-picker\"><button class=\"model-picker-trigger\" type=\"button\" data-model-picker-toggle aria-expanded=\"false\"><img src=\"{}\" alt=\"\"><span data-playground-model-label>{}</span><i>⌄</i></button><input form=\"playground-form\" type=\"hidden\" name=\"model\" value=\"{}\" data-playground-model><div class=\"model-picker-popover\" data-model-picker-popover hidden><label class=\"picker-search\"><span class=\"search-icon\"></span><input type=\"search\" placeholder=\"Search models or providers…\" data-picker-search-input autocomplete=\"off\"></label><div class=\"picker-body\"><nav class=\"picker-provider-list\" aria-label=\"Providers\"><button type=\"button\" class=\"picker-provider auto-provider{}\" data-picker-provider=\"auto\"><span class=\"auto-mark\">✳</span><span>Automatic</span><small>Router</small></button>{}</nav><div class=\"picker-model-list\"><button type=\"button\" class=\"picker-model auto-model{}\" data-picker-model=\"auto\" data-picker-search=\"auto router\"><span class=\"auto-mark\">✳</span><span>Auto · Router</span></button><div data-picker-model-list></div><small class=\"picker-result-count\" data-picker-result-count></small></div></div><script type=\"application/json\" data-picker-catalog>{}</script></div></div>",
        selected_icon,
        html_escape(&selected_label),
        html_escape(selected_model),
        if selected_model == "auto" {
            " selected"
        } else {
            ""
        },
        picker_providers,
        if selected_model == "auto" {
            " selected"
        } else {
            ""
        },
        picker_catalog,
    );
    let saved_history = turn
        .map(|(_, _, history)| history)
        .or_else(|| query.get("history").map(String::as_str))
        .unwrap_or("[]");
    let conversation_id = query
        .get("conversation_id")
        .and_then(|id| id.parse::<i64>().ok())
        .map(|id| id.to_string())
        .unwrap_or_default();
    let transcript = render_playground_transcript(saved_history);
    let transcript = if !transcript.is_empty() {
        transcript
    } else if models.is_empty() && keys.is_empty() {
        "<div class=\"empty-chat glass-card\"><span class=\"empty-state-icon\">✳</span><h1>Your local AI workspace</h1><p>Add a provider key and its models will appear in the selector.</p><a class=\"button primary\" href=\"/keys?tab=providers\">Connect a provider</a></div>".to_string()
    } else if models.is_empty() {
        "<div class=\"empty-chat glass-card\"><span class=\"empty-state-icon\">✳</span><h1>Keys are ready</h1><p>Pick one of your providers in the model selector and send a message to detect its models automatically.</p></div>".to_string()
    } else {
        "<div class=\"empty-chat glass-card\"><span class=\"empty-state-icon\">✳</span><h1>What are we working on?</h1><p>Auto routes across enabled models. Choose a specific model to pin your request.</p></div>".to_string()
    };
    let system_prompt = html_escape(query.get("system_prompt").map(String::as_str).unwrap_or(""));
    let saved_history = html_escape(saved_history);
    let sampling_value = |field: &str, default: f64, min: f64, max: f64| {
        query
            .get(field)
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|value| value.is_finite() && *value >= min && *value <= max)
            .unwrap_or(default)
    };
    let temperature_enabled = query
        .get("temperature_enabled")
        .is_some_and(|value| value == "true");
    let top_p_enabled = query
        .get("top_p_enabled")
        .is_some_and(|value| value == "true");
    let max_tokens_enabled = query
        .get("max_tokens_enabled")
        .is_some_and(|value| value == "true");
    let temperature = sampling_value("temperature", 1.0, 0.0, 2.0);
    let top_p = sampling_value("top_p", 1.0, 0.0, 1.0);
    let max_tokens = query
        .get("max_tokens")
        .and_then(|value| value.parse::<i64>().ok())
        .filter(|value| (1..=1_000_000).contains(value))
        .unwrap_or(1024);
    let web_search = query.get("web_search").is_some_and(|value| value == "true");
    format!(
        r#"
<main class="playground-page">
  <section class="chat-column">
    <header class="conversation-toolbar">
      <button class="button" type="button" data-new-conversation>New chat</button>
      <button class="button mobile-settings-trigger" type="button" data-settings-toggle data-mobile-settings-trigger aria-controls="playground-settings-rail" aria-expanded="false"><span aria-hidden="true">⚙</span><span data-settings-label>Settings</span></button>
      <label class="conversation-picker"><span>Saved chats</span><select data-conversation-select aria-label="Saved conversations"><option value="">Select a conversation</option></select></label>
      <button class="button primary" type="button" data-save-conversation>Save conversation</button>
      <button class="button danger-button" type="button" data-delete-conversation hidden>Delete</button>
      <span class="conversation-status" data-conversation-status role="status" aria-live="polite"></span>
    </header>
    <div class="messages">{transcript}</div>
    <form id="playground-form" class="composer glass-card" method="post" action="/ui/playground/chat">
      <input type="hidden" name="theme" value="{theme}">
      <input type="hidden" name="history" value="{saved_history}">
      <input type="hidden" name="conversation_id" value="{conversation_id}">
      <textarea id="chat-message" name="message" placeholder="Message…" rows="2" required></textarea>
      <div class="composer-bottom">
        <span class="composer-hint" data-submit-status aria-live="polite">Uses your enabled provider keys</span>
        <button class="send-button" type="submit" aria-label="Send message">↑</button>
      </div>
    </form>
  </section>
  <button class="mobile-settings-backdrop" type="button" data-settings-backdrop aria-label="Close playground settings" tabindex="-1"></button>
  <aside class="settings-rail" id="playground-settings-rail" data-settings-rail>
    <div class="settings-title"><span>Chat settings</span><button class="settings-toggle" type="button" data-settings-toggle aria-controls="playground-settings-rail" aria-label="Hide settings" aria-expanded="true">»</button></div>
    <div class="settings-content">
      <div class="rail-field"><label>Model</label>{picker}</div>
      <div class="rail-field dictation-field"><label>Dictation model</label><p>Add providers for audio models to be able to use dictation.</p></div>
      <div class="rail-field">
        <label for="playground-system-prompt">System prompt</label>
        <textarea id="playground-system-prompt" form="playground-form" name="system_prompt" rows="4" placeholder="Optional. Sent as a system message before your chat.">{system_prompt}</textarea>
      </div>
      <section class="sampling-section">
        <div class="settings-section-heading"><strong>Sampling</strong><p>Switched off, the provider’s own default applies.<br>Only the controls you switch on are sent.</p></div>
        <div class="sampling-row">
          <div class="sampling-head"><label for="temperature">Temperature</label><output>{temperature_value}</output><label class="sampling-switch"><input id="temperature_enabled" form="playground-form" name="temperature_enabled" type="checkbox" value="true" data-sampling-toggle{temperature_checked}><span></span></label></div>
          <input id="temperature" form="playground-form" name="temperature" type="range" min="0" max="2" step="0.1" value="{temperature}" data-sampling-control{temperature_disabled}>
        </div>
        <div class="sampling-row">
          <div class="sampling-head"><label for="top_p">Top P</label><output>{top_p_value}</output><label class="sampling-switch"><input id="top_p_enabled" form="playground-form" name="top_p_enabled" type="checkbox" value="true" data-sampling-toggle{top_p_checked}><span></span></label></div>
          <input id="top_p" form="playground-form" name="top_p" type="range" min="0" max="1" step="0.05" value="{top_p}" data-sampling-control{top_p_disabled}>
        </div>
        <div class="sampling-row">
          <div class="sampling-head"><label for="max_tokens">Max tokens</label><output>{max_tokens_value}</output><label class="sampling-switch"><input id="max_tokens_enabled" form="playground-form" name="max_tokens_enabled" type="checkbox" value="true" data-sampling-toggle{max_tokens_checked}><span></span></label></div>
          <input id="max_tokens" form="playground-form" name="max_tokens" type="number" min="1" max="1000000" step="1" value="{max_tokens}" data-sampling-control{max_tokens_disabled}>
        </div>
      </section>
      <section class="reasoning-section"><strong>Reasoning</strong><p>Only for supported models. The provider default applies.</p></section>
      <section class="web-search-section">
        <strong>Web search</strong><p>Looks things up with your search keys before answering, and lists sources.</p>
        <label class="web-search-toggle"><span>Search the web</span><span class="sampling-switch"><input form="playground-form" name="web_search" type="checkbox" value="true"{web_search_checked}><span></span></span></label>
        <small>Enabled search engines run in priority order.</small>
      </section>
      <section class="wallpaper-section">
        <div class="settings-section-heading"><strong>Workspace wallpaper</strong><p>JPG, PNG, GIF, WebP, MP4, or WebM. Video and GIF loop; wallpaper stays on this device.</p></div>
        <div class="wallpaper-controls" data-wallpaper-controls>
          <label class="button" for="playground-wallpaper-file">Choose image</label>
          <input id="playground-wallpaper-file" type="file" accept="image/jpeg,image/png,image/gif,image/webp,image/avif,image/bmp,video/mp4,video/webm" data-wallpaper-picker>
          <button class="button" type="button" data-clear-wallpaper>Use default</button>
          <small data-wallpaper-status>Official landscape wallpaper is active.</small>
        </div>
      </section>
    </div>
  </aside>
</main>"#,
        temperature = format!("{temperature:.1}"),
        temperature_value = if temperature_enabled {
            format!("{temperature:.1}")
        } else {
            "Default".into()
        },
        temperature_checked = if temperature_enabled { " checked" } else { "" },
        temperature_disabled = if temperature_enabled { "" } else { " disabled" },
        top_p = format!("{top_p:.2}"),
        top_p_value = if top_p_enabled {
            format!("{top_p:.2}")
        } else {
            "Default".into()
        },
        top_p_checked = if top_p_enabled { " checked" } else { "" },
        top_p_disabled = if top_p_enabled { "" } else { " disabled" },
        max_tokens_value = if max_tokens_enabled {
            max_tokens.to_string()
        } else {
            "Default".into()
        },
        max_tokens_checked = if max_tokens_enabled { " checked" } else { "" },
        max_tokens_disabled = if max_tokens_enabled { "" } else { " disabled" },
        web_search_checked = if web_search { " checked" } else { "" },
        conversation_id = html_escape(&conversation_id),
    )
}

async fn agents_page(state: &AppState) -> String {
    let base = if state.config.server.host == "0.0.0.0" || state.config.server.host == "::" {
        "http://127.0.0.1".to_string()
    } else {
        format!("http://{}", state.config.server.host)
    };
    let endpoint = format!("{}:{}/v1", base, state.config.server.port);
    let agents = [
        (
            "claude-code",
            "Claude Code",
            "Anthropic",
            "Terminal coding agent for planning, editing, and command execution.",
        ),
        (
            "codex",
            "Codex CLI",
            "OpenAI",
            "OpenAI coding agent for working through tasks in your repository.",
        ),
        (
            "cline",
            "Cline",
            "VS Code",
            "Editor agent that asks before applying changes and running commands.",
        ),
        (
            "cursor",
            "Cursor",
            "Editor",
            "AI code editor with OpenAI-compatible model settings.",
        ),
        (
            "aider",
            "Aider",
            "Terminal",
            "Pair-programming assistant for Git repositories.",
        ),
        (
            "continue",
            "Continue",
            "IDE",
            "Open-source coding assistant for VS Code and JetBrains.",
        ),
        (
            "goose",
            "Goose",
            "Desktop",
            "Extensible local agent for coding and automation.",
        ),
        (
            "gemini-cli",
            "Gemini CLI",
            "Terminal",
            "Google's terminal coding agent.",
        ),
        (
            "opencode",
            "OpenCode",
            "Terminal",
            "Open-source terminal interface for coding models.",
        ),
        (
            "kilo-code",
            "Kilo Code",
            "VS Code",
            "Agentic development extension for VS Code.",
        ),
        (
            "roo-code",
            "Roo Code",
            "VS Code",
            "Role-based coding assistant extension.",
        ),
        (
            "qwen-code",
            "Qwen Code",
            "Terminal",
            "Terminal coding agent using Qwen models.",
        ),
        (
            "zcode",
            "Zed",
            "Editor",
            "Connect the Zed editor to your local model gateway.",
        ),
        (
            "zed",
            "Zed Assistant",
            "Editor",
            "Use your provider-backed models from Zed.",
        ),
        ("pi", "Pi", "Terminal", "Minimal terminal coding agent."),
        (
            "crush",
            "Crush",
            "Terminal",
            "Terminal coding agent with configurable providers.",
        ),
        (
            "jetbrains",
            "JetBrains AI",
            "IDE",
            "Configure an OpenAI-compatible endpoint in JetBrains IDEs.",
        ),
        (
            "atomcode",
            "AtomCode",
            "IDE",
            "Connect coding workflows to your local gateway.",
        ),
        (
            "openclaw",
            "OpenClaw",
            "Agent",
            "Agent runtime with model-provider configuration.",
        ),
        (
            "hermes-agent",
            "Hermes Agent",
            "Agent",
            "Agent framework that supports OpenAI-compatible APIs.",
        ),
        (
            "reasonix",
            "Reasonix",
            "Agent",
            "Reasoning-focused agent integration.",
        ),
        (
            "deepseek-harness",
            "DeepSeek Harness",
            "Agent",
            "Coding harness configured with a compatible endpoint.",
        ),
    ];
    let cards=agents.iter().map(|(slug,name,kind,description)|format!("<article class=\"agent-card glass-card\"><div class=\"agent-card-head\"><img src=\"/assets/icons/agents/{slug}.png\" alt=\"\" loading=\"lazy\"><span class=\"agent-kind\">{kind}</span></div><h2>{name}</h2><p>{description}</p><div class=\"agent-connection\"><span>OpenAI-compatible base URL</span><code>{}</code></div><a class=\"agent-config-link\" href=\"/keys?tab=unified\">View unified API key <span>↗</span></a></article>",html_escape(&endpoint))).collect::<String>();
    format!(
        "<main class=\"page agents-page\"><div class=\"page-heading agents-heading\"><div><div class=\"eyebrow\">CONNECT YOUR TOOLS</div><h1>Coding agents</h1><p>Use your configured provider models with coding tools through ExoLlmAI.</p></div><a class=\"button primary\" href=\"/keys?tab=unified\">Get API key</a></div><section class=\"agent-quick-start glass-card\"><div><span class=\"eyebrow\">GATEWAY ENDPOINT</span><h2>One endpoint for your agents</h2><p>Use the OpenAI-compatible base URL and your unified ExoLlmAI key in each tool's provider settings.</p></div><code>{}</code><a class=\"button\" href=\"/keys?tab=providers\">Configure providers</a></section><div class=\"agent-grid\">{}</div></main>",
        html_escape(&endpoint),
        cards
    )
}

async fn analytics_page(state: &AppState, query: &HashMap<String, String>, _theme: &str) -> String {
    use sqlx::Row;
    let period = query
        .get("period")
        .map(String::as_str)
        .filter(|p| ["24h", "7d", "30d", "90d", "all"].contains(p))
        .unwrap_or("7d");
    let modifier = match period {
        "24h" => "-1 day",
        "30d" => "-30 days",
        "90d" => "-90 days",
        "all" => "-100 years",
        _ => "-7 days",
    };
    let summary=sqlx::query("SELECT COUNT(*) requests,COALESCE(SUM(input_tokens),0) input_tokens,COALESCE(SUM(output_tokens),0) output_tokens,COALESCE(SUM(CASE WHEN status='success' THEN 1 ELSE 0 END),0) successes,COALESCE(AVG(latency_ms),0.0) avg_latency,COALESCE(MAX(latency_ms),0) max_latency FROM requests WHERE created_at >= datetime('now', ?)")
        .bind(modifier).fetch_one(state.db.pool()).await;
    let (requests, input, output, success, avg, max) = match summary {
        Ok(row) => (
            row.get::<i64, _>("requests"),
            row.get::<i64, _>("input_tokens"),
            row.get::<i64, _>("output_tokens"),
            row.get::<i64, _>("successes"),
            row.get::<f64, _>("avg_latency"),
            row.get::<i64, _>("max_latency"),
        ),
        Err(error) => {
            tracing::error!(%error, "could not load analytics summary");
            return analytics_error_page();
        }
    };
    let rate = if requests == 0 {
        0.0
    } else {
        success as f64 * 100.0 / requests as f64
    };
    let groups = match sqlx::query("SELECT platform,COUNT(*) requests,COALESCE(SUM(input_tokens+output_tokens),0) tokens FROM requests WHERE created_at >= datetime('now', ?) GROUP BY platform ORDER BY requests DESC")
        .bind(modifier)
        .fetch_all(state.db.pool())
        .await
    {
        Ok(groups) => groups,
        Err(error) => {
            tracing::error!(%error, "could not load provider analytics");
            return analytics_error_page();
        }
    };
    let time_bucket = if period == "24h" {
        "strftime('%Y-%m-%d %H:00',created_at)"
    } else {
        "strftime('%Y-%m-%d',created_at)"
    };
    let bars = match sqlx::query(&format!(
        "SELECT {time_bucket} day,COUNT(*) requests FROM requests WHERE created_at >= datetime('now', ?) GROUP BY day ORDER BY day ASC"
    ))
    .bind(modifier)
    .fetch_all(state.db.pool())
    .await
    {
        Ok(bars) => bars,
        Err(error) => {
            tracing::error!(%error, "could not load request history analytics");
            return analytics_error_page();
        }
    };
    let models = match sqlx::query("SELECT platform,COALESCE(NULLIF(requested_model,''),model_id) model,COUNT(*) requests,COALESCE(SUM(input_tokens+output_tokens),0) tokens FROM requests WHERE created_at >= datetime('now', ?) GROUP BY platform,model ORDER BY requests DESC LIMIT 6")
        .bind(modifier)
        .fetch_all(state.db.pool())
        .await
    {
        Ok(models) => models,
        Err(error) => {
            tracing::error!(%error, "could not load model analytics");
            return analytics_error_page();
        }
    };
    let max_requests = bars
        .iter()
        .map(|r| r.try_get::<i64, _>("requests").unwrap_or(0))
        .max()
        .unwrap_or(1)
        .max(1);
    let chart = bars
        .iter()
        .map(|row| {
            let date: String = row.try_get("day").unwrap_or_default();
            let count: i64 = row.try_get("requests").unwrap_or(0);
            let height = (count * 100 / max_requests).max(4);
            let label = if period == "24h" {
                date.get(11..).unwrap_or(&date)
            } else {
                date.get(5..).unwrap_or(&date)
            };
            format!(
                "<div class=\"chart-bar-wrap\"><span>{}</span><i style=\"height:{}%\" title=\"{} requests\"></i></div>",
                html_escape(label),
                height,
                count
            )
        })
        .collect::<String>();
    let provider_colors = [
        "#82b5ff", "#b39aff", "#65d6b0", "#ffc56e", "#ff8e9b", "#69d5e8", "#c5d67a", "#f39bdb",
    ];
    let provider_total = groups
        .iter()
        .map(|row| row.try_get::<i64, _>("requests").unwrap_or(0))
        .sum::<i64>();
    let mut provider_offset = 0.0;
    let mut provider_segments = Vec::new();
    let mut platform_rows = String::new();
    for (index, row) in groups.iter().enumerate() {
        let platform: String = row.try_get("platform").unwrap_or_default();
        let count: i64 = row.try_get("requests").unwrap_or(0);
        let tokens: i64 = row.try_get("tokens").unwrap_or(0);
        let color = provider_colors[index % provider_colors.len()];
        let next_offset = if index + 1 == groups.len() {
            100.0
        } else if provider_total > 0 {
            provider_offset + count as f64 * 100.0 / provider_total as f64
        } else {
            provider_offset
        };
        provider_segments.push(format!("{color} {provider_offset:.2}% {next_offset:.2}%"));
        platform_rows.push_str(&format!(
            "<div class=\"analytics-row\"><i class=\"provider-swatch\" style=\"background:{color}\"></i><img src=\"{}\" alt=\"\"><strong>{}</strong><span>{count} requests</span><span>{tokens} tokens</span></div>",
            provider_icon_url(&platform),
            html_escape(&platform)
        ));
        provider_offset = next_offset;
    }
    let links = [
        ("24h", "24 hours"),
        ("7d", "7 days"),
        ("30d", "30 days"),
        ("90d", "90 days"),
        ("all", "All time"),
    ]
    .iter()
    .map(|(v, l)| {
        format!(
            "<a class=\"{}\" href=\"/analytics?period={v}\">{l}</a>",
            if period == *v { "selected" } else { "" }
        )
    })
    .collect::<String>();
    let chart_content = if chart.is_empty() {
        "<div class=\"chart-empty\">Request activity will appear here after models are used.</div>"
            .to_string()
    } else {
        chart
    };
    let platform_content = if platform_rows.is_empty() {
        "<div class=\"chart-empty\">No provider usage in this period.</div>".to_string()
    } else {
        format!(
            "<div class=\"provider-distribution\"><div class=\"provider-donut\" style=\"background:conic-gradient({})\" role=\"img\" aria-label=\"Provider usage distribution\"></div><div class=\"analytics-breakdown\">{platform_rows}</div></div>",
            provider_segments.join(",")
        )
    };
    let model_max = models
        .iter()
        .map(|r| r.try_get::<i64, _>("requests").unwrap_or(0))
        .max()
        .unwrap_or(1)
        .max(1);
    let model_rows = models.iter().map(|r| {
        let platform: String = r.try_get("platform").unwrap_or_default();
        let model: String = r.try_get("model").unwrap_or_default();
        let count: i64 = r.try_get("requests").unwrap_or(0);
        let width = count * 100 / model_max;
        format!(
            "<div class=\"analytics-model\"><div><strong>{}</strong><small>{}</small><span>{count} requests</span></div><i><b style=\"width:{width}%\"></b></i></div>",
            html_escape(&model),
            html_escape(&platform)
        )
    }).collect::<String>();
    let model_content = if model_rows.is_empty() {
        "<div class=\"chart-empty\">No model usage in this period.</div>".to_string()
    } else {
        model_rows
    };
    let success_percent = if requests == 0 {
        0
    } else {
        (success * 100 / requests).clamp(0, 100)
    };
    let failed = requests.saturating_sub(success);
    let outcome_content = if requests == 0 {
        "<div class=\"chart-empty\">No request outcomes in this period.</div>".to_string()
    } else {
        format!(
            "<div class=\"outcome-chart\"><div class=\"outcome-donut\" style=\"--success:{success_percent}%\"><strong>{rate:.1}%</strong><span>successful</span></div><div class=\"outcome-legend\"><div><i class=\"success-swatch\"></i><span>Successful</span><strong>{success}</strong></div><div><i class=\"failed-swatch\"></i><span>Failed</span><strong>{failed}</strong></div></div></div>"
        )
    };
    format!(
        r#"<main class="page analytics-page"><div class="page-heading analytics-heading"><div><div class="eyebrow">USAGE OVERVIEW</div><h1>Analytics</h1><p>Live request, token, and latency data from your local database.</p></div><nav class="segmented period" aria-label="Analytics period">{links}</nav></div><section class="analytics-metrics"><article class="metric glass-card"><span>REQUESTS</span><strong>{requests}</strong><small>{period_label} window</small></article><article class="metric glass-card"><span>SUCCESS RATE</span><strong>{rate:.1}%</strong><small>{success} successful requests</small></article><article class="metric glass-card"><span>TOKENS</span><strong>{tokens}</strong><small>{input} input · {output} output</small></article><article class="metric glass-card"><span>AVERAGE LATENCY</span><strong>{avg:.0} <small>ms</small></strong><small>Highest observed: {max} ms</small></article></section><section class="analytics-grid"><article class="chart glass-card"><div class="chart-head"><div><span class="eyebrow">TRAFFIC</span><h2>Requests over time</h2></div><span class="chart-total">{requests} total</span></div><div class="chart-bars">{chart_content}</div></article><article class="chart glass-card"><div class="chart-head"><div><span class="eyebrow">DISTRIBUTION</span><h2>Provider usage</h2></div></div><div class="analytics-breakdown">{platform_content}</div></article><article class="chart glass-card"><div class="chart-head"><div><span class="eyebrow">OUTCOMES</span><h2>Request success</h2></div></div>{outcome_content}</article><article class="chart glass-card"><div class="chart-head"><div><span class="eyebrow">POPULAR MODELS</span><h2>Model usage</h2></div></div><div class="analytics-models">{model_content}</div></article></section></main>"#,
        period_label = match period {
            "24h" => "Last 24 hours",
            "30d" => "Last 30 days",
            "90d" => "Last 90 days",
            "all" => "All recorded time",
            _ => "Last 7 days",
        },
        tokens = input + output
    )
}

fn analytics_error_page() -> String {
    "<main class=\"page analytics-page\"><div class=\"page-heading\"><div class=\"eyebrow\">USAGE OVERVIEW</div><h1>Analytics</h1></div><p class=\"error-notice\" role=\"alert\">Analytics data could not be loaded from the local database. Please retry.</p></main>".into()
}

fn simple_page(title: &str, description: &str) -> String {
    let mut body = String::from("<main class=\"page\"><div class=\"page-heading\"><h1>");
    body.push_str(title);
    body.push_str("</h1><p>");
    body.push_str(description);
    body.push_str(
        "</p></div><section class=\"panel empty-panel\"><span class=\"empty-mark\">◌</span><h2>",
    );
    body.push_str(title);
    body.push_str(" is ready to configure</h2><p class=\"muted\">Use the navigation to open models, chat, keys, agents, or analytics.</p></section></main>");
    body
}

const STYLE: &str = r#"
:root{color-scheme:dark;--bg:#080808;--surface:#101010;--raised:#171717;--border:#282828;--text:#f3f3f3;--muted:#999;--quiet:#717171;--white:#f5f5f5;--green:#22c55e;--blue:#3b82f6;--purple:#a855f7;--cyan:#38bdf8;--radius:17px;font-family:ui-sans-serif,system-ui,-apple-system,BlinkMacSystemFont,"Segoe UI",sans-serif}*{box-sizing:border-box}body{margin:0;background:var(--bg);color:var(--text);font-size:15px;line-height:1.45;min-height:100vh}button,input,select,textarea{font:inherit;color:inherit}button,a,summary{ -webkit-tap-highlight-color:transparent}a{color:inherit;text-decoration:none}button{cursor:pointer}.topbar{height:64px;position:sticky;top:0;z-index:10;background:#080808;border-bottom:1px solid #1d1d1d}.nav-inner{max-width:1380px;height:100%;margin:auto;display:flex;align-items:center;gap:48px}.brand{font-size:16px;font-weight:650;white-space:nowrap;display:flex;align-items:center;gap:10px}.brand-dot{width:10px;height:10px;border-radius:50%;background:#f2f2f2}.nav-links{height:100%;display:flex;align-items:stretch;gap:4px;flex:1}.nav-item{position:relative;height:100%;display:flex;align-items:center;gap:8px;padding:0 17px;color:#9a9a9a}.nav-item>a{height:100%;display:flex;align-items:center}.nav-item.active{color:#f3f3f3}.nav-item.active:after{content:"";position:absolute;height:2px;background:#f3f3f3;left:12px;right:12px;bottom:0}.chevron{font-size:17px;color:#888;margin-top:-5px}.nav-dropdown,.menu-pop{display:none;position:absolute;top:54px;left:0;min-width:180px;background:#151515;border:1px solid var(--border);border-radius:12px;padding:6px;box-shadow:0 16px 40px #000b}.nav-item:hover .nav-dropdown,.nav-item:focus-within .nav-dropdown,.overflow-menu[open] .menu-pop{display:block}.nav-dropdown a,.menu-pop a{display:block;padding:9px 11px;border-radius:8px;color:#bbb}.nav-dropdown a:hover,.menu-pop a:hover{background:#242424;color:#fff}.nav-actions{display:flex;align-items:center;gap:18px}.icon-button,.overflow-menu summary{border:0;background:none;color:#ddd;display:flex;align-items:center;gap:8px}.icon-button kbd{font:12px ui-monospace,monospace;color:#aaa}.search-icon{display:inline-block;width:14px;height:14px;border:1.6px solid currentColor;border-radius:50%;position:relative}.search-icon:after{content:"";position:absolute;width:6px;height:1.6px;background:currentColor;right:-4px;bottom:-2px;transform:rotate(48deg)}.overflow-menu{position:relative}.overflow-menu summary{font-size:23px;line-height:1;list-style:none;cursor:pointer}.overflow-menu summary::-webkit-details-marker{display:none}.menu-pop{left:auto;right:0}.page{max-width:1380px;margin:0 auto;padding:42px 0 80px}.page-heading{margin:0 0 28px}.heading-with-control{display:flex;align-items:flex-end;justify-content:space-between;gap:28px}.page-heading h1{font-size:29px;line-height:1.2;letter-spacing:-.04em;margin:0 0 7px;font-weight:650}.page-heading p{margin:0;color:#9a9a9a;font-size:16px}.segmented{display:flex;align-items:center;border:1px solid #292929;border-radius:15px;padding:5px;gap:1px;background:#090909;white-space:nowrap}.segmented button,.segmented a{background:transparent;border:0;color:#9b9b9b;padding:8px 14px;border-radius:10px;font-size:14px}.segmented button:hover,.segmented a:hover{color:white}.segmented .selected{background:#f4f4f4;color:#111;font-weight:600}.modality{max-width:760px;overflow:auto}.modality a{padding:8px 13px}.panel{background:#101010;border:1px solid #292929;border-radius:var(--radius)}.strategy{padding:23px 25px;margin:30px 0}.strategy-top,.strategy-row{display:flex;align-items:center;justify-content:space-between}.strategy-top strong{font-size:16px}.muted,.hint{color:#969696}.strategy-row{margin-top:15px}.strategies button{padding:10px 16px}.text-button{background:transparent;border:0;color:#999}.text-button span{font-size:20px;margin-left:8px}.hint{font-size:14px;margin:9px 0 0}.disclosure{border:1px solid #292929;border-radius:10px;background:#101010;margin:0 0 29px;overflow:hidden}.disclosure summary{list-style:none;min-height:76px;display:flex;align-items:center;gap:12px;padding:14px 20px;cursor:pointer}.disclosure summary::-webkit-details-marker{display:none}.disclosure summary>span:nth-child(2){display:grid;gap:1px}.disclosure small{font-size:14px;color:#999}.disclosure-icon,.warning-icon{font-size:21px;color:#999}.warning-icon{color:#eab308}.count-pill,.tag{border-radius:999px;background:#202020;padding:4px 10px;font-size:12px;color:#aaa;white-space:nowrap}.count-pill{margin-left:auto}.right-chevron{font-size:22px;color:#888}.disclosure-body{padding:0 20px 18px;color:#999}.filter-row{display:flex;align-items:center;justify-content:space-between;gap:24px;margin-top:27px}.search-field{height:43px;display:flex;align-items:center;gap:12px;border:1px solid #303030;background:#121212;border-radius:13px;padding:0 15px;color:#888;min-width:400px}.search-field input{border:0;outline:0;background:transparent;width:100%;min-width:0}.search-field input::placeholder{color:#888}.filter-controls{display:flex;gap:10px}.filter-controls .segmented button{padding:8px 12px}.filter-controls button:disabled{opacity:.4}.result-count{color:#999;margin:27px 0 28px}.table-wrap{border:1px solid #292929;border-radius:13px;overflow:auto}.models-table{border-collapse:collapse;width:100%;min-width:1000px;text-align:left}.models-table th{height:48px;color:#999;font-weight:500;border-bottom:1px solid #292929;padding:0 12px;white-space:nowrap}.models-table td{height:54px;border-bottom:1px solid #1e1e1e;padding:8px 12px;white-space:nowrap}.models-table tr:last-child td{border-bottom:0}.models-table th:nth-child(2),.models-table td:nth-child(2){min-width:380px}.rank{width:46px;text-align:right}.model-row>td:first-child{color:#999;text-align:right}.provider{color:#7b9bb8;font-size:13px;margin-left:12px}.tag{margin-left:6px;font-size:11px;padding:3px 8px}.violet{color:#c7a5fa;background:#251e34}.cyan{color:#46c7f2;border:1px solid #12445b;background:#07151b}.dot{display:inline-block;width:10px;height:10px;border-radius:50%;margin-right:5px}.green{background:#23c56e}.blue{background:#3684fa}.purple{background:#a855f7}.meter{display:inline-block;width:60px;height:8px;border-radius:8px;background:#252525;vertical-align:middle;overflow:hidden;margin-right:9px}.meter i{display:block;height:100%;border-radius:8px}.green-meter i{background:#20bd67}.blue-meter i{background:#3483f7}.purple-meter i{background:#a855f7}.models-table td small{color:#aaa}.score{font-weight:650;text-align:right}.switch{border:0;width:39px;height:23px;border-radius:999px;background:#555;position:relative;padding:0;vertical-align:middle}.switch:after{content:"";position:absolute;left:3px;top:3px;width:17px;height:17px;border-radius:50%;background:#f5f5f5;transition:transform .15s}.switch.on{background:#f1f1f1}.switch.on:after{background:#171717;transform:translateX(16px)}.keys-actions{display:flex;align-items:center;gap:8px}.button{background:#151515;border:1px solid #303030;padding:8px 13px;border-radius:10px;font-weight:550;white-space:nowrap}.button:hover{background:#222}.button.primary{background:#f3f3f3;color:#111;border-color:#f3f3f3}.button.light{background:#eee;color:#111;border:0}.key-tabs{margin-left:4px}.key-tabs button{padding:9px 14px}.separator{border-top:1px solid #292929;margin:22px 0 30px}.notice{height:82px;border-radius:20px;background:#2b2106;color:#f2f0e9;display:flex;align-items:center;gap:15px;padding:16px 25px}.notice-clock{display:grid;place-items:center;width:40px;height:40px;border-radius:13px;background:#443500;color:#eab308;font-size:23px}.notice .light{margin-left:auto}.provider-summary{margin:36px 0 26px;color:#aaa}.provider-summary span{margin-left:10px}.keys-filter{margin:0 0 27px;justify-content:flex-start}.keys-filter .search-field{min-width:320px}.keys-filter>.muted{margin-left:14px}.provider-groups h3{font-size:13px;font-weight:500;color:#a0a0a0;margin:30px 0 2px}.group-description{margin:0 0 4px;color:#999;font-size:14px}.provider-row{min-height:50px;display:flex;align-items:center;gap:12px;border-bottom:1px solid #101010}.provider-row strong{font-size:15px}.provider-row .switch{width:40px;height:23px}.provider-row .health{font-size:14px;color:#9b9b9b}.provider-row .health .dot{width:7px;height:7px}.more-button{margin-left:auto;background:none;border:0;font-size:22px;color:#aaa}.provider-row>span:last-child{color:#888;font-size:22px;margin:0 6px}.keys-filter .segmented{margin-left:0}.keys-filter .segmented button{padding:8px 14px}dialog{border:1px solid #333;border-radius:17px;background:#141414;color:#f5f5f5;width:min(520px,calc(100vw - 30px));padding:24px;box-shadow:0 30px 100px #000c}dialog::backdrop{background:#000b;backdrop-filter:blur(5px)}.dialog-head{display:flex;justify-content:space-between}.dialog-head h2{margin:0}.dialog-head p{color:#999;margin:5px 0 20px}.close-button{border:0;background:none;color:#aaa;font-size:27px;align-self:flex-start}.dialog-tabs{display:flex;gap:6px;border-bottom:1px solid #303030;padding-bottom:13px}.dialog-tabs button{background:none;border:0;color:#aaa;padding:8px}.dialog-tabs .selected{color:#fff;border-bottom:2px solid white}.key-form{display:grid;gap:16px;padding-top:20px}.key-form label,.settings-rail label{display:grid;gap:7px;font-weight:550}.key-form input,.key-form select,.settings-rail select,.settings-rail textarea,.settings-rail input[type=number]{width:100%;background:#090909;border:1px solid #303030;border-radius:10px;padding:11px 13px;outline:none}.dialog-actions{display:flex;justify-content:flex-end;gap:9px;margin-top:8px}.form-status{margin:0;color:#aaa}.playground{height:calc(100vh - 64px);display:grid;grid-template-columns:300px minmax(440px,1fr) 360px;overflow:hidden}.conversation-rail{border-right:1px solid #292929;padding:49px 10px}.new-chat{height:38px;width:100%;border:1px solid #303030;background:#171717;border-radius:11px}.rail-empty{color:#777;font-size:13px;padding:15px 8px}.chat-column{position:relative;display:flex;flex-direction:column;min-width:0}.messages{flex:1;overflow:auto;padding:40px max(40px,calc((100% - 920px)/2)) 110px}.empty-chat{position:absolute;top:43%;left:50%;transform:translate(-50%,-50%);text-align:center;color:#ddd;width:90%}.empty-chat h1{font-size:28px}.empty-chat p{color:#999}.message{max-width:800px;margin:0 auto 34px;line-height:1.65;white-space:pre-wrap}.message.user{text-align:right}.message.user span{display:inline-block;background:#eee;color:#111;padding:12px 20px;border-radius:20px}.message.assistant{padding:4px 0}.message-meta{font:12px ui-monospace,monospace;color:#999;margin-top:12px}.composer{position:absolute;bottom:12px;left:50%;transform:translateX(-50%);width:min(840px,calc(100% - 60px));min-height:54px;border-radius:28px;background:#191919;border:1px solid #292929;display:flex;align-items:center;gap:12px;padding:7px 13px}.composer textarea{resize:none;flex:1;background:transparent;border:0;outline:none;max-height:150px}.composer-plus,.send-button{border:0;background:transparent;color:#aaa;font-size:22px}.send-button{background:#eee;color:#111;border-radius:50%;width:34px;height:34px;font-size:20px}.settings-rail{border-left:1px solid #292929;padding:13px 19px 26px;overflow:auto}.settings-title{font-weight:550;color:#aaa;padding:0 0 24px}.settings-rail>label{margin-bottom:23px}.settings-rail select{height:40px;color:#ddd}.settings-rail textarea{height:120px;resize:vertical}.inspector-section{display:grid;gap:16px}.inspector-section .hint{margin:-10px 0 0;font-size:13px}.inspector-section label{font-size:14px;color:#aaa}.inspector-section label .muted{margin-left:auto}.inspector-section input[type=range]{padding:0;accent-color:#eee}.page-heading .button{align-self:center}.quick-start{padding:24px;margin:30px 0}.quick-start h2,.chart h2{font-size:16px;margin:0}.quick-start>p{color:#999;margin:4px 0 15px}.code-row,.code-box{height:54px;border-radius:12px;background:#171717;display:flex;align-items:center;justify-content:space-between;padding:0 15px;margin:10px 0 12px;overflow:hidden}.code-row code,.code-box code{font:13px ui-monospace,SFMono-Regular,monospace;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}.copy-button{flex:none;border:1px solid #333;border-radius:8px;width:36px;height:36px;background:#111;color:#aaa}.quick-start>p:last-child{margin:8px 0 0}.agent-grid{display:grid;grid-template-columns:repeat(3,1fr);gap:18px}.agent-card{position:relative;border:1px solid #292929;background:#101010;border-radius:28px;padding:18px 16px 24px;min-height:420px}.agent-icon{width:44px;height:44px;display:grid;place-items:center;background:#1c1c1c;border-radius:15px;font-size:24px}.agent-icon.orange{color:#ed7a48}.agent-card h2{font-size:18px;margin:10px 0 3px}.agent-card p{color:#999;margin:4px 0 14px}.agent-card h3{font-size:14px;margin:19px 0 0}.agent-card .tag{display:inline-block;margin:0 0 4px}.agent-card .code-row{height:52px}.agent-card .seen{position:absolute;right:15px;top:20px;border:1px solid #087a5e;color:#00d49a;border-radius:999px;padding:3px 9px;font-size:12px}.code-box{height:auto;min-height:64px;padding:12px}.metric-grid{display:grid;grid-template-columns:repeat(4,1fr);gap:14px;margin:28px 0}.metric{height:108px;background:#101010;border:1px solid #292929;border-radius:28px;padding:20px}.metric span{display:block;color:#999;font-size:13px;letter-spacing:.04em}.metric b{display:block;margin-top:9px;font-size:27px;letter-spacing:-.03em}.chart{overflow:hidden}.chart h2{padding:17px 20px;border-bottom:1px solid #292929}.chart-area{height:280px;position:relative;padding:26px 25px 36px 78px}.chart-area svg{width:100%;height:100%;border-bottom:1px solid #333;background:repeating-linear-gradient(to bottom,transparent 0,transparent 55px,#242424 56px)}.y-labels{position:absolute;inset:20px auto 35px 25px;display:flex;flex-direction:column;justify-content:space-between;color:#888;font-size:13px}.x-labels{display:flex;justify-content:space-between;color:#888;font-size:13px;margin-top:4px}.legend{display:flex;justify-content:center;gap:18px;padding:7px 0 17px;color:#aaa;font-size:13px}.empty-panel{text-align:center;padding:90px 20px;margin-top:30px}.empty-panel h2{font-size:19px}.empty-mark{font-size:36px;color:#888}.wide-only{display:initial}@media(max-width:1450px){.nav-inner,.page{margin-left:32px;margin-right:32px}}@media(max-width:1050px){.nav-inner{gap:12px;margin:0 16px}.nav-item{padding:0 9px}.nav-links{gap:0}.page{margin:0 22px}.heading-with-control{align-items:flex-start;flex-direction:column}.modality{max-width:100%;align-self:stretch}.filter-row{align-items:flex-start;flex-direction:column}.filter-controls{max-width:100%;overflow:auto}.keys-actions{flex-wrap:wrap}.key-tabs{margin-left:0}.playground{grid-template-columns:230px minmax(350px,1fr)}.settings-rail{display:none}.agent-grid{grid-template-columns:repeat(2,1fr)}}@media(max-width:700px){.topbar{height:auto;min-height:60px}.nav-inner{min-height:60px;flex-wrap:wrap;gap:0}.brand{height:60px}.nav-links{order:3;width:100%;height:48px;overflow:auto;flex:none}.nav-item{height:48px;padding:0 10px;font-size:13px}.nav-item.active:after{left:5px;right:5px}.nav-actions{margin-left:auto}.nav-actions kbd{display:none}.page{padding-top:27px;margin:0 14px}.page-heading h1{font-size:26px}.page-heading p{font-size:14px}.wide-only{display:none}.modality{overflow:auto}.strategy{padding:17px;margin:20px 0}.strategy-top{align-items:flex-start;gap:10px}.strategy-top .muted{font-size:12px;text-align:right}.strategies{max-width:100%;overflow:auto}.strategy-row{align-items:flex-start;gap:10px;flex-direction:column}.filter-controls{flex-wrap:wrap}.search-field,.keys-filter .search-field{min-width:0;width:100%}.keys-actions{width:100%}.key-tabs{width:100%;overflow:auto}.notice{height:auto;min-height:76px;padding:12px}.notice strong{font-size:13px}.notice .light{font-size:12px;padding:8px}.keys-filter{width:100%}.keys-filter .segmented{max-width:100%;overflow:auto}.keys-filter>.muted{margin:0}.provider-row{gap:8px}.provider-row strong{font-size:13px}.health{display:none}.playground{height:calc(100vh - 108px);grid-template-columns:1fr}.conversation-rail{display:none}.messages{padding:30px 18px 100px}.composer{width:calc(100% - 24px)}.agent-grid{grid-template-columns:1fr}.metric-grid{grid-template-columns:repeat(2,1fr);gap:8px}.metric{height:94px;padding:14px;border-radius:20px}.metric b{font-size:22px}.period{max-width:100%;overflow:auto}.chart-area{padding-left:55px}.page-heading .button{align-self:flex-start}}
html { scrollbar-color: var(--muted) var(--canvas); }
.field-hint { color: var(--muted); font-size: 11px; }
.settings-theme {
    display: grid;
    grid-template-columns: minmax(220px, .8fr) minmax(300px, 1.2fr);
    gap: 30px;
    max-width: 900px;
    padding: 24px;
}
.settings-theme h2 { margin: 0 0 5px; }
.settings-theme p { margin: 0; color: var(--muted); font-size: 13px; }
.theme-choices { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 12px; }
.theme-choices form { margin: 0; }
.theme-choice {
    position: relative;
    display: flex;
    align-items: center;
    gap: 12px;
    min-height: 76px;
    padding: 12px;
}
.theme-choice > span:nth-child(2) { display: grid; gap: 3px; }
.theme-choice small { color: var(--muted); font-size: 11px; }
.theme-choice i { margin-left: auto; color: var(--accent); font-style: normal; }
.theme-swatch { flex: none; width: 34px; height: 34px; border: 1px solid var(--line); border-radius: 8px; }
.dawn-swatch { background: #f3f5f0; }
.night-swatch { background: #101512; }
@media (max-width: 760px) {
    .settings-theme { grid-template-columns: minmax(0, 1fr); gap: 18px; padding: 17px; }
    .theme-choices { grid-template-columns: minmax(0, 1fr); }
}
"#;

const EXTRA_STYLE: &str = r#"code,kbd{font-family:ui-monospace,SFMono-Regular,monospace}[hidden]{display:none!important}.metric-grid{margin-top:64px}.keys-page .separator{margin-top:30px}.keys-page .provider-summary{margin-bottom:40px}.keys-actions>.button{padding-left:15px;padding-right:15px}.key-tabs button{padding-left:18px;padding-right:18px}.quick-start{margin-top:35px}.command-dialog{padding:14px;width:min(560px,calc(100vw - 28px))}.command-dialog input{width:100%;height:48px;border:1px solid #333;border-radius:11px;background:#0b0b0b;padding:0 14px;outline:none}.command-links{display:grid;gap:4px;margin-top:9px}.command-links a{padding:10px;border-radius:8px;color:#bbb}.command-links a:hover{background:#222;color:#fff}.unified-panel{padding:24px;border-radius:30px;margin:0 0 40px}.unified-title{display:flex;justify-content:space-between;align-items:flex-start}.unified-title h2{font-size:17px;margin:0}.unified-title p{color:#999;margin:2px 0 14px}.unified-key{display:flex;align-items:center;gap:9px}.unified-key code{flex:1;background:#1a1a1a;padding:11px 15px;border-radius:10px;color:#eee;overflow:hidden}.endpoint-list{display:grid;gap:7px;margin:18px 0 20px}.endpoint-list>div{display:grid;grid-template-columns:140px 1fr;gap:3px}.endpoint-list>div span{color:#aaa}.endpoint-list code{font-size:14px}.endpoint-list em{font-style:normal;color:#777}.quick-start-fold{margin:0;border-radius:14px}.quick-start-fold summary{min-height:50px}.client-profiles{padding:0 20px;border-radius:28px;margin-bottom:40px}.client-profiles summary{min-height:98px}.proxy-card{padding:20px 24px;border-radius:28px}.proxy-card>div{display:flex;align-items:center;justify-content:space-between}.proxy-card p{margin:2px 0 20px}.proxy-card label{display:grid;gap:8px;max-width:450px}.proxy-card select{background:#080808;border:1px solid #333;border-radius:9px;padding:10px}.import-intro{display:flex;align-items:center;justify-content:space-between;color:#999;margin:25px 0}.file-label{display:grid;gap:8px}.file-label input{width:100%;padding:9px;border:1px solid #333;border-radius:10px;background:#191919}.export-dialog{width:min(562px,calc(100vw - 28px));padding:27px 32px}.export-dialog>p{margin:10px 0 8px}.export-formats{display:inline-flex;margin-bottom:18px}.healthy-only{display:flex;align-items:center;justify-content:space-between;border:1px solid #303030;padding:15px;border-radius:12px}.healthy-only span{display:grid}.healthy-only small{color:#999;margin-top:2px}.export-count{display:flex;justify-content:space-between;background:#171717;border-radius:10px;padding:12px 15px;margin:23px 0}.export-count span{color:#999}.download-button{width:100%;height:42px}dialog#key-dialog{width:min(960px,calc(100vw - 40px));padding:32px}#key-form{grid-template-columns:275px 1fr;align-items:end}#key-form label:nth-child(1){grid-column:1}#key-form label:nth-child(2){grid-column:2;grid-row:1}#key-form label:nth-child(3){grid-column:1;grid-row:2}#key-form>button[type=submit]{grid-column:2;grid-row:2;justify-self:start}#key-form .form-status{grid-column:1/-1}"#;

const KEY_GROUP_STYLE: &str = r#"
.key-provider-group{overflow:hidden;border:1px solid var(--glass-edge);border-radius:16px;background:var(--glass-bg)}
.key-provider-group>summary{display:flex;align-items:center;gap:12px;padding:13px 15px;cursor:pointer;list-style:none}
.key-provider-group>summary::-webkit-details-marker{display:none}
.key-provider-group>summary .provider-icon{width:38px;height:38px;object-fit:contain}
.key-provider-group>summary>span{display:grid;min-width:0;flex:1;gap:3px}
.key-provider-group>summary small{color:var(--glass-muted);font-size:12px}
.key-provider-group>summary .group-chevron{margin-left:auto;color:var(--glass-muted);font-style:normal;transition:transform .15s}
.key-provider-group[open]>summary{border-bottom:1px solid var(--glass-edge)}
.key-provider-group[open] .group-chevron{transform:rotate(180deg)}
.key-provider-rows{display:grid;gap:7px;padding:9px}
.key-provider-rows .provider-key-row{padding:11px 12px;border-color:transparent;border-radius:11px;background:var(--glass-raised)}
"#;

const PLAYGROUND_STYLE: &str = r#"
.playground-shell{display:block;min-height:100dvh}
.playground-shell .sidebar{display:none}
.playground-shell .app-main{width:100%;height:100dvh;min-height:0}
.playground-page{display:grid;grid-template-columns:minmax(0,1fr) auto;gap:0;width:100%;height:100dvh;min-height:0;margin:0;padding:0;background:var(--bg)}
.playground-page>.chat-column{height:100dvh;min-height:0;padding:16px 20px 0}
.playground-page>.settings-rail{display:flex;width:360px;min-width:0;height:100dvh;gap:0;padding:10px 13px 0;border:0;border-left:1px solid var(--glass-edge);border-radius:0;background:var(--surface);box-shadow:none;overflow:hidden;transition:width .18s ease}
.settings-rail.collapsed{width:42px;padding:10px 5px 0}
.settings-title{display:flex;flex:none;align-items:center;gap:8px;min-height:34px;padding:0 2px 9px;border:0;color:var(--glass-text);font-size:13px;font-weight:550}
.settings-title>span{flex:1}
.settings-toggle{display:grid;place-items:center;flex:none;width:28px;height:28px;padding:0;border:0;border-radius:7px;background:transparent;color:var(--glass-text);font-size:18px}
.settings-toggle:hover{background:var(--glass-raised)}
.settings-content{min-height:0;flex:1;overflow-y:auto;overscroll-behavior:contain;padding:7px 1px 18px;scrollbar-width:thin}
.settings-rail.collapsed .settings-title{justify-content:center;padding:0}
.settings-rail.collapsed .settings-title>span,.settings-rail.collapsed .settings-content{display:none}
.settings-rail.collapsed .settings-toggle{width:30px}
.rail-field{display:grid;gap:8px;margin:6px 0 23px}
.rail-field>label,.settings-section-heading strong,.reasoning-section strong,.web-search-section strong{font-size:13px;font-weight:600;color:var(--glass-text)}
.rail-field textarea{width:100%;min-height:88px;padding:11px 13px;border:1px solid var(--line);border-radius:11px;background:var(--input);color:var(--text);font-size:14px;line-height:1.55;resize:vertical}
.rail-field textarea::placeholder{color:var(--muted)}
.dictation-field{gap:7px}
.dictation-field p,.settings-section-heading p,.reasoning-section p,.web-search-section p{margin:0;color:var(--muted);font-size:12px;line-height:1.45}
.playground-page .settings-rail .model-picker{width:100%;max-width:none}
.model-picker-trigger{display:flex;width:100%;min-height:40px;align-items:center;gap:9px;padding:6px 10px;border:1px solid var(--line);border-radius:10px;background:var(--input);color:var(--text);text-align:left}
.model-picker-trigger img{width:22px;height:22px;flex:none;object-fit:contain;border-radius:5px}
.model-picker-trigger span{min-width:0;flex:1;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.model-picker-trigger i{font-style:normal;color:var(--muted)}
.settings-rail .model-picker-popover{top:calc(100% + 8px);right:0;bottom:auto;left:0;width:100%;padding:8px}
.settings-rail .picker-body{display:flex;min-height:180px;height:min(54vh,370px);flex-direction:column;gap:7px}
.settings-rail .picker-provider-list{display:flex;flex:none;gap:5px;overflow-x:auto;padding:0 0 7px;scrollbar-width:thin}
.settings-rail .picker-provider{display:flex;flex:none;align-items:center;width:max-content;max-width:155px;min-height:34px;grid-template-columns:none;gap:6px;padding:4px 8px;border:1px solid var(--glass-edge);border-radius:999px;background:var(--glass-raised)}
.settings-rail .picker-provider img,.settings-rail .auto-mark{width:20px;height:20px;flex:none;border-radius:50%}
.settings-rail .picker-provider span{max-width:110px;font-size:11px}
.settings-rail .picker-provider small{display:none}
.settings-rail .picker-model-list{min-height:0;flex:1;overflow-x:hidden;overflow-y:auto;overscroll-behavior:contain}
.settings-rail .picker-model{min-height:44px;border-bottom:1px solid var(--line)}
.settings-rail .picker-model span{font-size:12px;line-height:1.35;white-space:normal;overflow-wrap:anywhere}
.settings-rail .picker-model small{flex:none;max-width:96px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;font-size:10px}
.picker-result-count{display:block;padding:7px 8px;color:var(--muted);font-size:10px}
.sampling-section,.reasoning-section,.web-search-section{display:grid;gap:14px;margin:0 0 24px}
.settings-section-heading{display:grid;gap:4px}
.settings-section-heading p{font-size:11px}
.sampling-row{display:grid;gap:7px}
.sampling-head{display:flex;align-items:center;gap:9px}
.sampling-head>label:first-child,.web-search-toggle>span:first-child{flex:1;font-size:13px;color:var(--text)}
.sampling-head output{color:var(--muted);font-size:12px;font-variant-numeric:tabular-nums}
.sampling-row input[type=range]{width:100%;height:18px;margin:0;accent-color:var(--accent);cursor:pointer}
.sampling-row input[type=range]:disabled{opacity:.55;cursor:default}
.sampling-row input[type=number]{width:100%;height:38px;padding:0 11px;border:1px solid var(--line);border-radius:10px;background:var(--input);color:var(--text);font-family:ui-monospace,SFMono-Regular,monospace}
.sampling-switch{position:relative;display:inline-flex;flex:none;width:32px;height:18px;align-items:center;border-radius:999px;background:#4b4b4b;cursor:pointer}
.sampling-switch input{position:absolute;width:100%;height:100%;margin:0;opacity:0;cursor:pointer}
.sampling-switch>span{position:absolute;left:2px;width:14px;height:14px;border-radius:50%;background:#f4f4f4;transition:transform .15s ease}
.sampling-switch input:checked+span{transform:translateX(14px);background:#fff}
.sampling-switch:has(input:checked){background:var(--accent)}
.sampling-switch input:focus-visible+span{outline:2px solid var(--text);outline-offset:2px}
.web-search-toggle{display:flex;align-items:center;gap:10px}
.web-search-section small{color:var(--muted);font-size:11px}
.messages{justify-content:flex-start;gap:25px;padding:24px max(20px,calc((100% - 820px)/2)) 20px}
.conversation-toolbar{display:flex;flex:none;align-items:center;gap:8px;min-height:48px;padding:0 10px 10px}
.conversation-picker{display:flex;min-width:0;align-items:center;gap:8px;color:var(--muted);font-size:12px}
.conversation-picker select{width:min(230px,24vw);min-width:140px;height:36px;padding:0 10px;border:1px solid var(--line);border-radius:10px;background:var(--surface);color:var(--text);text-overflow:ellipsis}
.conversation-status{min-width:0;margin-left:auto;color:var(--muted);font-size:11px;text-align:right}
.conversation-status.error{color:#ef7777}
.message{width:100%;max-width:820px;padding:0;border:0;border-radius:0;background:transparent}
.message.user{align-self:flex-end;text-align:right;background:transparent}
.message.user p{display:inline-block;max-width:78%;margin:0;padding:12px 18px;border:1px solid var(--line);border-radius:20px;background:var(--raised);color:var(--text);white-space:pre-wrap;overflow-wrap:anywhere}
.playground-page .message.user{margin-left:auto;margin-right:0}
.playground-page .message.assistant{margin-left:0;margin-right:auto}
.message.assistant{display:grid;grid-template-columns:28px minmax(0,1fr);column-gap:12px;align-self:flex-start;background:transparent}
.playground-page .message.assistant:before{grid-column:1;grid-row:1/4}
.message.assistant .assistant-answer{grid-column:2;min-width:0}
.message.assistant .assistant-answer{color:var(--text);white-space:pre-wrap;overflow-wrap:anywhere;line-height:1.65}
.message.assistant .message-trace{grid-column:2;min-width:0}
.message.assistant .message-meta{grid-column:2;min-width:0;flex-wrap:wrap}
.message.assistant .message-meta span{min-width:0;overflow-wrap:anywhere}
.message-trace{margin:0 0 8px;color:var(--muted);font-size:12px}
.message-trace summary{display:flex;width:max-content;align-items:center;gap:6px;cursor:pointer;list-style:none}
.message-trace summary::-webkit-details-marker{display:none}
.message-trace summary:before{content:"›";font-size:18px;line-height:12px;transition:transform .15s ease}
.message-trace[open] summary:before{transform:rotate(90deg)}
.message-trace>div{display:grid;gap:6px;margin:6px 0 0 3px;padding:1px 0 1px 12px;border-left:1px solid var(--line);white-space:pre-wrap;overflow-wrap:anywhere}
.trace-source{font-size:11px;color:var(--accent);overflow-wrap:anywhere}
.message-meta{display:flex;align-items:center;gap:7px;margin-top:12px;color:var(--muted);font-size:12px}
.message-meta img{width:16px;height:16px;flex:none;object-fit:contain;border-radius:50%}
.message-pending{min-height:32px}
.assistant-typing{display:flex;align-items:center;gap:5px;height:28px}
.assistant-typing span{width:7px;height:7px;border-radius:50%;background:var(--muted);animation:assistant-typing 1.1s ease-in-out infinite}
.assistant-typing span:nth-child(2){animation-delay:.15s}
.assistant-typing span:nth-child(3){animation-delay:.3s}
@keyframes assistant-typing{0%,60%,100%{opacity:.35;transform:translateY(0)}30%{opacity:1;transform:translateY(-4px)}}
.composer[aria-busy="true"] .send-button{opacity:.65}
@media(prefers-reduced-motion:reduce){.assistant-typing span{animation:none;opacity:.65}}
.playground-page .composer{position:relative;left:auto;right:auto;top:auto;bottom:auto;transform:none;display:grid;gap:6px;flex:none;width:min(760px,calc(100% - 20px));min-height:0;margin:0 auto 16px;padding:12px 14px;border:1px solid var(--line);border-radius:20px;background:var(--surface);box-shadow:0 6px 24px rgb(0 0 0 / 8%)}
.playground-page .composer textarea{width:100%;min-height:72px;padding:8px 4px;border:0!important;resize:vertical;background:transparent!important;color:var(--text);font-size:15px;line-height:1.6}
.playground-page .composer-bottom{gap:10px;padding:2px 3px 0}
.playground-page .composer-hint{font-size:11px}
.playground-page .send-button{flex:none;width:36px;height:36px;border-radius:50%;font-weight:700}
@media(max-width:900px){.playground-page>.settings-rail{width:320px}.playground-page>.settings-rail.collapsed{width:42px}.messages{padding-right:20px;padding-left:20px}}
@media(max-width:640px){.playground-page{display:block;position:relative}.playground-page>.chat-column{width:100%;height:100dvh;padding:8px 8px 0}.playground-page>.settings-rail{position:absolute;z-index:30;top:0;right:0;bottom:0;width:min(360px,calc(100vw - 44px));height:100dvh;box-shadow:-16px 0 35px rgb(0 0 0 / 18%)}.playground-page>.settings-rail.collapsed{width:42px;box-shadow:none}.conversation-toolbar{flex-wrap:wrap;gap:6px;padding:0 4px 8px}.conversation-toolbar>.button{min-height:34px;padding:0 9px;font-size:11px}.conversation-picker{flex:1;min-width:0}.conversation-picker select{width:100%;min-width:0}.conversation-status{flex-basis:100%;text-align:left}.messages{padding:18px 10px 14px}.message.user p{max-width:88%}.playground-page .composer{width:calc(100% - 8px);margin-bottom:8px;padding:10px}.playground-page .composer textarea{min-height:62px}}
"#;

const GLASS_STYLE: &str = r#"
:root{--glass-bg:rgba(18,27,43,.72);--glass-raised:rgba(30,42,62,.62);--glass-edge:rgba(222,235,255,.14);--glass-rim:rgba(255,255,255,.26);--glass-text:#f4f7ff;--glass-muted:#a9b3c5;--glass-input:rgba(5,11,22,.42)}
html[data-theme="light"]{color-scheme:light;--bg:#e9eef7;--text:#182235;--muted:#5c687b;--quiet:#778399;--white:#17243a;--glass-bg:rgba(255,255,255,.66);--glass-raised:rgba(255,255,255,.48);--glass-edge:rgba(75,96,132,.17);--glass-rim:rgba(255,255,255,.88);--glass-text:#182235;--glass-muted:#5c687b;--glass-input:rgba(255,255,255,.56)}
@media(prefers-color-scheme:light){html[data-theme="system"]{color-scheme:light;--bg:#e9eef7;--text:#182235;--muted:#5c687b;--quiet:#778399;--white:#17243a;--glass-bg:rgba(255,255,255,.66);--glass-raised:rgba(255,255,255,.48);--glass-edge:rgba(75,96,132,.17);--glass-rim:rgba(255,255,255,.88);--glass-text:#182235;--glass-muted:#5c687b;--glass-input:rgba(255,255,255,.56)}}
html[data-theme="dark"]{color-scheme:dark}
body{color:var(--glass-text);background:radial-gradient(ellipse at 12% 2%,rgba(48,91,150,.22),transparent 36%),radial-gradient(ellipse at 88% 8%,rgba(126,82,194,.16),transparent 32%),linear-gradient(145deg,#080d17 0%,#101827 48%,#090d16 100%);background-attachment:fixed}
html[data-theme="light"] body{background:radial-gradient(ellipse at 12% 2%,rgba(103,153,232,.24),transparent 38%),radial-gradient(ellipse at 87% 7%,rgba(175,133,235,.18),transparent 34%),linear-gradient(145deg,#f5f8fd 0%,#e8eef8 55%,#f2f5fb 100%)}
@media(prefers-color-scheme:light){html[data-theme="system"] body{background:radial-gradient(ellipse at 12% 2%,rgba(103,153,232,.24),transparent 38%),radial-gradient(ellipse at 87% 7%,rgba(175,133,235,.18),transparent 34%),linear-gradient(145deg,#f5f8fd 0%,#e8eef8 55%,#f2f5fb 100%)}}
.topbar,.panel,.strategy,.disclosure,.agent-card,.metric,.chart,.provider-row,.quick-start,.unified-panel,.proxy-card,.conversation-rail,.settings-rail,.composer,.export-dialog,#key-dialog,.command-dialog,.filter-row{background:var(--glass-bg);border-color:var(--glass-edge);box-shadow:inset 0 1px 0 var(--glass-rim),0 18px 52px rgba(4,12,26,.12);backdrop-filter:blur(24px) saturate(145%);-webkit-backdrop-filter:blur(24px) saturate(145%)}
.topbar{background:rgba(15,23,38,.58);border-bottom:1px solid var(--glass-edge)}html[data-theme="light"] .topbar{background:rgba(247,250,255,.62)}
@media(prefers-color-scheme:light){html[data-theme="system"] .topbar{background:rgba(247,250,255,.62)}}
.panel,.strategy,.disclosure,.agent-card,.metric,.chart,.unified-panel,.proxy-card{border-radius:22px}.agent-card{border-radius:26px}.metric{border-radius:20px}
.nav-item.active:after{background:linear-gradient(90deg,#8fc8ff,#c2a5ff);box-shadow:0 0 18px rgba(116,164,255,.65)}.brand-dot{background:linear-gradient(135deg,#8bd6ff,#ac9aff);box-shadow:0 0 20px rgba(123,175,255,.62)}
.button.primary,.send-button{background:linear-gradient(135deg,#dcecff,#cbbaff);color:#172136;border:1px solid rgba(255,255,255,.6);box-shadow:0 6px 24px rgba(121,151,220,.24)}
.segmented,.filter-controls .segmented,.overflow-menu .menu-pop,.theme-menu .menu-pop{background:var(--glass-input);border-color:var(--glass-edge);backdrop-filter:blur(18px)}
.theme-menu{position:relative;align-self:center}.theme-menu>summary{list-style:none;display:flex;align-items:center;gap:7px;padding:8px 11px;border:1px solid var(--glass-edge);border-radius:12px;background:var(--glass-raised);color:var(--glass-muted);cursor:pointer}.theme-menu>summary::-webkit-details-marker{display:none}.theme-menu .menu-pop{left:auto;right:0;min-width:160px}.theme-menu .menu-pop strong{display:block;padding:8px 10px;color:var(--glass-muted);font-size:12px}.theme-menu .menu-pop a{display:flex;align-items:center;gap:9px}.theme-menu .menu-pop a.selected{color:var(--glass-text);background:rgba(133,172,255,.16)}
.nav-actions{gap:9px}.search-field,.composer,.code-row,.code-box,.unified-key code,.export-count,.proxy-card select,.command-dialog input{background:var(--glass-input);border-color:var(--glass-edge);color:var(--glass-text)}
.model-row,.provider-row,.notice,.healthy-only{border-color:var(--glass-edge)}.models-table th{color:var(--glass-muted)}.models-table td,.provider-row strong,.page-heading h1,.page-heading h2,.agent-card h2,.metric b{color:var(--glass-text)}
p,.muted,.provider,.hint,.metric span,.agent-card p,.empty-chat p,.rail-empty,.settings-title,.settings-rail label,.endpoint-list>div span,.unified-title p,.quick-start>p{color:var(--glass-muted)}
.tag,.count-pill,.health{background:rgba(132,169,228,.12);border-color:var(--glass-edge)}
a{transition:color .16s ease,background-color .16s ease,border-color .16s ease}button,summary{transition:filter .16s ease,transform .16s ease}button:hover,summary:hover{filter:brightness(1.08)}
dialog{color:var(--glass-text);background:var(--glass-bg);border:1px solid var(--glass-edge);border-radius:24px;box-shadow:inset 0 1px 0 var(--glass-rim),0 28px 90px rgba(0,0,0,.3);backdrop-filter:blur(28px)}dialog::backdrop{background:rgba(9,14,25,.35);backdrop-filter:blur(12px)}
@media(max-width:700px){.theme-menu>summary span{display:none}.theme-menu>summary{padding:8px 10px}}
.app-shell{display:flex;min-height:100vh;width:100%;min-width:0}.sidebar{position:sticky;top:0;display:flex;flex:0 0 250px;flex-direction:column;height:100vh;padding:22px 15px 15px;border-right:1px solid var(--glass-edge);background:rgba(13,21,35,.68);backdrop-filter:blur(28px) saturate(155%);-webkit-backdrop-filter:blur(28px) saturate(155%);z-index:20}.app-main{flex:1;min-width:0;width:calc(100% - 250px)}.brand{display:flex;align-items:center;gap:11px;padding:3px 10px 25px;font-size:17px;letter-spacing:-.025em}.brand-mark{display:block;flex:none;width:32px;height:32px;border-radius:9px;object-fit:cover}.sidebar-scroll{flex:1;overflow:auto}.sidebar-label{padding:11px 12px 6px;margin:0;color:var(--glass-muted);font-size:10px;font-weight:700;letter-spacing:.12em}.sidebar-label-spaced{margin-top:24px}.side-link,.sidebar-settings{position:relative;display:flex;align-items:center;gap:12px;min-height:42px;padding:0 12px;margin:3px 0;border:1px solid transparent;border-radius:13px;color:var(--glass-muted);font-size:14px}.side-link:hover,.sidebar-settings:hover,.sub-link:hover{background:rgba(166,196,255,.09);color:var(--glass-text)}.side-link.active{border-color:rgba(151,188,255,.2);background:linear-gradient(100deg,rgba(115,161,255,.2),rgba(166,137,255,.09));color:var(--glass-text);box-shadow:inset 0 1px 0 rgba(255,255,255,.13),0 5px 20px rgba(65,99,165,.12)}.side-link.active:before{content:"";position:absolute;left:-1px;top:8px;bottom:8px;width:2px;border-radius:3px;background:linear-gradient(#8be1ff,#b79cff);box-shadow:0 0 12px #84b9ff}.side-icon{display:inline-grid;place-items:center;width:20px;color:#aabce0;font-size:17px}.side-chevron{margin-left:auto;color:var(--glass-muted)}.sub-link{display:block;margin:1px 0 1px 30px;padding:7px 12px;border-radius:10px;color:var(--glass-muted);font-size:12px}.sub-link.selected{background:rgba(142,174,235,.11);color:var(--glass-text)}.sidebar-footer{padding-top:12px;border-top:1px solid var(--glass-edge)}.theme-menu{margin:2px 0}.theme-menu>summary{width:100%;min-height:42px;padding:0 12px;border:1px solid transparent;background:transparent}.theme-menu>summary .side-icon{flex:none}.theme-menu>summary .side-chevron{margin-left:auto}.theme-menu .menu-pop{position:absolute;top:auto;bottom:50px;left:5px;right:auto;width:calc(100% - 10px);z-index:30;border-radius:16px}.sidebar-settings{margin:5px 0 0}.page{width:min(calc(100% - 88px),1480px);max-width:1480px;min-width:0;margin:0 auto;padding:46px 0 80px}.page-heading{min-width:0}.heading-with-control{flex-wrap:wrap}.agent-grid{grid-template-columns:repeat(3,minmax(0,1fr));align-items:stretch}.agent-card{min-width:0;overflow:hidden}.agent-card .code-row,.agent-card .code-box{min-width:0;max-width:100%}.agent-card code{min-width:0;max-width:100%;overflow:hidden;text-overflow:ellipsis}.models-table{min-width:1050px}.playground{height:calc(100vh - 0px);min-height:620px}.theme-menu .menu-pop a{min-height:38px}
html[data-theme="light"] .sidebar{background:rgba(246,249,255,.72)}
@media(prefers-color-scheme:light){html[data-theme="system"] .sidebar{background:rgba(246,249,255,.72)}}
@media(max-width:1150px){.sidebar{flex-basis:220px;padding-left:12px;padding-right:12px}.app-main{width:calc(100% - 220px)}.page{width:calc(100% - 56px)}.agent-grid{grid-template-columns:repeat(2,minmax(0,1fr))}}
@media(max-width:760px){.app-shell{display:block}.sidebar{position:sticky;top:0;z-index:40;width:100%;height:auto;min-height:0;padding:8px 12px;border-right:0;border-bottom:1px solid var(--glass-edge)}.brand{padding:2px 4px 8px}.sidebar-scroll{display:flex;align-items:center;overflow:auto;gap:3px}.sidebar-label,.sub-link,.sidebar-label-spaced{display:none}.sidebar-group{display:contents}.side-link{flex:none;min-height:38px;padding:0 10px;font-size:12px}.side-link.active:before{left:8px;right:8px;top:auto;bottom:0;width:auto;height:2px}.side-icon{display:none}.side-chevron{display:none}.sidebar-footer{position:absolute;right:12px;top:8px;padding:0;border:0}.sidebar-settings{display:none}.theme-menu{margin:0}.theme-menu>summary{width:auto;min-height:38px;padding:0 9px;border-color:var(--glass-edge);background:var(--glass-raised);font-size:12px}.theme-menu>summary span:not(.side-icon):not(.side-chevron){display:inline}.theme-menu .side-chevron{display:none}.theme-menu .menu-pop{top:44px;bottom:auto;left:auto;right:0;width:170px}.app-main{width:100%}.page{width:calc(100% - 32px);padding:30px 0 64px}.agent-grid{grid-template-columns:minmax(0,1fr)}.playground{height:calc(100vh - 112px);min-height:500px}}

.models-heading,.keys-heading,.analytics-heading,.agents-heading{display:flex;align-items:flex-end;justify-content:space-between;gap:24px}.eyebrow{display:block;margin-bottom:7px;color:var(--glass-muted);font-size:10px;font-weight:750;letter-spacing:.14em}.model-total{display:grid;justify-items:end;color:var(--glass-muted)}.model-total strong{font-size:26px;color:var(--glass-text);line-height:1}.modality{margin:22px 0 24px;max-width:100%;width:max-content;overflow:auto}.strategy{margin:18px 0;padding:20px 22px}.strategy-top{margin:0}.strategy-top p{margin:4px 0 0}.strategy-row{margin-top:16px}.strategy-row .strategies{flex-wrap:wrap}.strategies button{border:0}.strategies .selected{background:linear-gradient(135deg,#dcecff,#cbbaff);color:#172136}.cooldown-panel,.cooldown-settings{display:flex;align-items:center;justify-content:space-between;gap:24px;padding:19px 22px;margin:16px 0 24px;border-radius:19px}.cooldown-copy{display:flex;align-items:flex-start;gap:13px}.cooldown-copy p,.cooldown-settings p{max-width:590px;margin:4px 0 0;color:var(--glass-muted);font-size:13px}.cooldown-icon{display:grid;place-items:center;flex:none;width:38px;height:38px;border-radius:13px;background:rgba(128,166,240,.14);color:#aec8ff;font-size:20px}.cooldown-form,.cooldown-settings form{display:flex;align-items:center;gap:12px;flex-wrap:wrap}.cooldown-toggle{display:flex;align-items:center;gap:8px;white-space:nowrap}.cooldown-toggle input{accent-color:#86b2ff;width:17px;height:17px}.cooldown-duration,.cooldown-settings form>label:not(.cooldown-toggle){display:grid;gap:4px;color:var(--glass-muted);font-size:11px}.cooldown-duration select,.cooldown-settings select{height:36px;min-width:120px;padding:0 9px;border:1px solid var(--glass-edge);border-radius:10px;background:var(--glass-input)}.model-search-form{display:flex;align-items:center;gap:10px;margin:25px 0 8px}.model-search-form .search-field{flex:1;min-width:120px}.result-count{margin:15px 0;color:var(--glass-muted);font-size:13px}.models-table{min-width:950px}.models-table th:nth-child(2),.models-table td:nth-child(2){min-width:310px}.models-table td form{display:inline-flex}.model-identity{display:flex;align-items:center;gap:10px}.model-identity img{width:30px;height:30px;border-radius:9px;object-fit:cover;background:var(--glass-raised)}.model-identity span{display:grid;gap:2px}.model-identity small{color:var(--glass-muted);font-size:11px}.empty-state{display:grid;justify-items:center;gap:9px;padding:38px 24px;margin:18px 0;text-align:center;border:1px solid var(--glass-edge);border-radius:20px}.empty-state h2{margin:0;font-size:18px}.empty-state p{margin:0 0 8px;color:var(--glass-muted)}.empty-state-icon{font-size:28px;color:#adc8ff}.button{display:inline-flex;justify-content:center;align-items:center;min-height:38px;padding:0 13px;border:1px solid var(--glass-edge);border-radius:11px;background:var(--glass-raised);color:var(--glass-text);font-size:13px;white-space:nowrap}.button.primary{font-weight:650}.danger-button{color:#ff9ca7}.success-notice{padding:12px 15px;margin:0 0 18px;border:1px solid rgba(66,199,139,.28);border-radius:12px;background:rgba(53,181,129,.11);color:#48d39b}.keys-heading{align-items:flex-start}.keys-heading .key-tabs{margin-top:13px}.key-tabs{max-width:100%;overflow:auto}.key-tabs a{display:inline-flex;align-items:center;gap:6px}.key-tabs a.selected{background:linear-gradient(135deg,#dcecff,#cbbaff);color:#172136;font-weight:650}.key-tabs a span{display:grid;place-items:center;min-width:19px;height:19px;padding:0 4px;border-radius:999px;background:rgba(128,166,240,.2);font-size:10px}.key-summary{display:grid;grid-template-columns:repeat(4,minmax(0,1fr));gap:12px;margin:18px 0 27px;padding:17px 20px;border-radius:18px}.key-summary>div{display:grid;gap:4px}.key-summary span{color:var(--glass-muted);font-size:10px;letter-spacing:.09em}.key-summary strong{font-size:21px}.keys-toolbar{display:flex;align-items:center;justify-content:space-between;gap:20px;margin:18px 0 14px}.keys-toolbar h2{margin:0;font-size:20px}.keys-toolbar p{margin:4px 0 0;color:var(--glass-muted);font-size:13px}.keys-actions{display:flex;align-items:center;gap:9px;flex-wrap:wrap}.keys-actions form{margin:0}.export-menu{position:relative}.export-menu>summary{list-style:none}.export-menu>summary::-webkit-details-marker{display:none}.export-menu .menu-pop{display:none;position:absolute;top:43px;right:0;z-index:4;min-width:130px;border:1px solid var(--glass-edge);border-radius:13px;padding:5px;background:var(--glass-bg);backdrop-filter:blur(24px)}.export-menu[open] .menu-pop{display:block}.provider-list{display:grid;gap:9px}.key-row,.quota-row{display:flex;align-items:center;gap:13px;padding:13px 15px;border:1px solid var(--glass-edge);border-radius:16px}.provider-icon{width:36px;height:36px;flex:none;object-fit:cover;border-radius:11px;background:var(--glass-raised)}.key-provider{display:grid;min-width:0;gap:4px;flex:1}.key-provider strong{overflow:hidden;text-overflow:ellipsis}.key-provider small,.quota-row small{color:var(--glass-muted);font-size:12px}.key-status{display:inline-flex;align-items:center;gap:6px;color:var(--glass-muted);font-size:12px;text-transform:capitalize}.key-status .dot{width:8px;height:8px;margin:0}.dot.yellow{background:#f2b84b}.key-row-actions{display:flex;align-items:center;gap:8px}.key-row-actions form{margin:0}.small-button{min-height:31px;padding:0 9px;font-size:11px}.add-key-panel{margin:15px 0 5px}.add-key-panel>summary{list-style:none}.add-key-panel>summary::-webkit-details-marker{display:none}.add-key-panel[open]>summary{display:none}.add-key-form{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:12px;padding:17px;border:1px solid var(--glass-edge);border-radius:17px;background:var(--glass-bg)}.add-key-form label{display:grid;gap:6px;color:var(--glass-muted);font-size:12px}.add-key-form input,.add-key-form select,.settings-rail select,.composer select,.composer textarea{width:100%;border:1px solid var(--glass-edge);border-radius:11px;background:var(--glass-input);color:var(--glass-text);padding:10px 12px}.add-key-form button{align-self:end}.key-view{min-width:0}.quota-row{margin:9px 0}.quota-row>div{display:grid;flex:1;gap:3px}.quota-row>span{color:var(--glass-muted);font-size:12px}.quota-row form{margin:0}.cooldown-settings{margin-top:22px;align-items:flex-start}.cooldown-settings h2{margin:0;font-size:17px}.cooldown-settings form{max-width:300px;justify-content:flex-end}.unified-panel{display:grid;gap:18px;padding:28px;border-radius:22px}.unified-panel h2{margin:0;font-size:22px}.unified-panel p{max-width:650px;margin:6px 0;color:var(--glass-muted)}.unified-panel form{margin:0}.unified-value{display:block;overflow-wrap:anywhere;padding:17px;border:1px solid var(--glass-edge);border-radius:14px;background:var(--glass-input);font-size:15px;color:var(--glass-text)}.endpoint-list{display:grid;gap:9px}.endpoint-list>div{display:grid;grid-template-columns:175px minmax(0,1fr);gap:8px}.endpoint-list code{overflow-wrap:anywhere}
.agents-heading p{max-width:720px}.agent-quick-start{display:flex;align-items:center;justify-content:space-between;gap:20px;padding:21px 24px;margin:23px 0;border-radius:20px}.agent-quick-start h2{margin:0;font-size:18px}.agent-quick-start p{margin:4px 0 0;color:var(--glass-muted);font-size:13px}.agent-quick-start>code,.agent-connection code{padding:10px 12px;border:1px solid var(--glass-edge);border-radius:11px;background:var(--glass-input);overflow-wrap:anywhere}.agent-grid{gap:14px}.agent-card{min-height:220px;padding:18px;border-radius:19px}.agent-card-head{display:flex;align-items:center;justify-content:space-between}.agent-card-head img{width:42px;height:42px;border-radius:13px;object-fit:cover}.agent-kind{padding:4px 8px;border:1px solid var(--glass-edge);border-radius:999px;color:var(--glass-muted);font-size:10px}.agent-card h2{margin:13px 0 4px}.agent-card>p{min-height:40px;font-size:13px}.agent-connection{display:grid;gap:6px;margin-top:14px}.agent-connection span{color:var(--glass-muted);font-size:10px}.agent-connection code{display:block;font-size:11px}.agent-config-link,.settings-link{display:flex;justify-content:space-between;align-items:center;margin-top:11px;color:#aac7ff;font-size:12px}.analytics-heading .period{flex-wrap:wrap}.analytics-metrics{display:grid;grid-template-columns:repeat(4,minmax(0,1fr));gap:13px;margin:22px 0}.analytics-metrics .metric{display:grid;align-content:start;gap:8px;min-width:0;height:auto;min-height:128px;padding:18px;border-radius:18px}.analytics-metrics .metric>span{color:var(--glass-muted);font-size:10px;letter-spacing:.11em}.analytics-metrics .metric>strong{font-size:25px}.analytics-metrics .metric>small{color:var(--glass-muted);font-size:11px}.analytics-grid{display:grid;grid-template-columns:minmax(0,1.5fr) minmax(280px,1fr);gap:14px}.chart{min-width:0;padding:19px;border-radius:20px}.chart-head{display:flex;align-items:center;justify-content:space-between}.chart-head h2{margin:0;font-size:17px}.chart-total{color:var(--glass-muted);font-size:12px}.chart-bars{display:flex;align-items:flex-end;gap:10px;min-height:225px;padding:20px 4px 0;overflow:auto;border-bottom:1px solid var(--glass-edge)}.chart-bar-wrap{display:flex;flex:1;min-width:24px;height:185px;flex-direction:column;align-items:center;justify-content:flex-end;gap:7px}.chart-bar-wrap span{color:var(--glass-muted);font-size:9px;white-space:nowrap}.chart-bar-wrap i{width:min(100%,32px);min-height:4px;border-radius:8px 8px 3px 3px;background:linear-gradient(180deg,#bba5ff,#7fbfff);box-shadow:0 0 18px rgba(127,173,255,.2)}.chart-empty{display:grid;place-items:center;min-height:200px;color:var(--glass-muted);font-size:13px;text-align:center}.analytics-breakdown{display:grid;gap:7px;margin-top:15px}.analytics-row{display:grid;grid-template-columns:30px minmax(0,1fr) auto;align-items:center;gap:9px;padding:9px;border:1px solid var(--glass-edge);border-radius:12px}.analytics-row img{width:28px;height:28px;border-radius:8px;object-fit:cover}.analytics-row strong{font-size:12px}.analytics-row span{color:var(--glass-muted);font-size:10px}.analytics-row span:last-child{grid-column:2/-1}
.playground-page{display:grid;grid-template-columns:220px minmax(350px,1fr) 250px;gap:14px;width:min(calc(100% - 52px),1540px);height:calc(100vh - 40px);min-height:640px;margin:20px auto;padding-bottom:20px}.conversation-rail,.settings-rail{position:relative;display:flex;min-width:0;flex-direction:column;padding:17px;border:1px solid var(--glass-edge);border-radius:20px}.rail-heading{display:flex;align-items:center;justify-content:space-between}.rail-heading h2{margin:0;font-size:16px}.new-chat{display:grid;place-items:center;width:34px;height:34px;border:1px solid var(--glass-edge);border-radius:11px;background:var(--glass-raised);font-size:20px}.rail-section-label{margin:27px 0 9px;color:var(--glass-muted);font-size:9px;letter-spacing:.13em}.rail-empty{display:grid;justify-items:start;gap:8px;padding:13px 4px;color:var(--glass-muted)}.rail-empty strong{color:var(--glass-text);font-size:12px}.rail-empty small{font-size:11px}.rail-footer{display:flex;align-items:center;gap:8px;margin-top:auto;padding-top:12px;border-top:1px solid var(--glass-edge);color:var(--glass-muted);font-size:11px}.status-pulse{width:8px;height:8px;border-radius:50%;background:#3dd598;box-shadow:0 0 12px rgba(61,213,152,.6)}.chat-column{display:flex;min-width:0;flex-direction:column;overflow:hidden}.messages{display:flex;flex:1;flex-direction:column;justify-content:center;gap:15px;min-height:0;overflow:auto;padding:28px 20px}.empty-chat{position:static;transform:none;align-self:center;width:min(100%,650px);padding:34px;border:1px solid var(--glass-edge);border-radius:22px;text-align:center;color:var(--glass-text)}.empty-chat h1{margin:10px 0 6px;font-size:26px}.empty-chat p{color:var(--glass-muted)}.message{width:min(100%,760px);padding:17px;border:1px solid var(--glass-edge);border-radius:16px;background:var(--glass-bg)}.message.user{align-self:flex-end;text-align:left;background:rgba(121,163,242,.13)}.message.assistant{align-self:flex-start}.message p{margin:6px 0 0;white-space:pre-wrap;overflow-wrap:anywhere;color:var(--glass-text)}.message-label,.composer-model-label{color:var(--glass-muted);font-size:9px;font-weight:750;letter-spacing:.13em}.composer{position:static;transform:none;width:100%;display:grid;gap:10px;flex:none;padding:15px;border:1px solid var(--glass-edge);border-radius:19px;background:var(--glass-bg)}.composer select{max-width:270px;height:37px;padding:7px 10px}.composer textarea{min-height:76px;resize:vertical}.composer textarea::placeholder{color:var(--glass-muted)}.composer-bottom{display:flex;align-items:center;gap:12px}.composer-settings{position:relative;color:var(--glass-muted);font-size:11px}.composer-settings>summary{cursor:pointer}.composer-settings[open]{position:absolute;bottom:76px;padding:14px;border:1px solid var(--glass-edge);border-radius:13px;background:var(--glass-bg);backdrop-filter:blur(22px)}.composer-settings textarea{display:block;width:260px;margin-top:8px}.composer-hint{margin-left:auto;color:var(--glass-muted);font-size:10px}.send-button{flex:none;border-radius:12px;width:38px;height:38px}.settings-title{display:flex;align-items:center;gap:8px;padding-bottom:13px;border-bottom:1px solid var(--glass-edge);color:var(--glass-text)}.settings-rail>p{color:var(--glass-muted);font-size:12px}.settings-card{display:grid;gap:6px;margin:8px 0;padding:11px;border:1px solid var(--glass-edge);border-radius:12px;background:var(--glass-raised)}.settings-card span{color:var(--glass-muted);font-size:10px}.settings-card code,.settings-card strong{font-size:11px;overflow-wrap:anywhere}.success-notice,.error-notice{max-width:1480px;margin:0 auto 14px}
.model-register{margin:14px 0;padding:14px 17px;border-radius:17px}.model-register>summary{display:inline-flex;align-items:center;cursor:pointer;list-style:none}.model-register>summary::-webkit-details-marker{display:none}.model-register-form{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));align-items:end;gap:10px;margin-top:14px}.model-register-form label{display:grid;gap:6px;color:var(--glass-muted);font-size:11px}.model-register-form input,.model-register-form select{min-width:0;height:38px;padding:8px 10px;border:1px solid var(--glass-edge);border-radius:10px;background:var(--glass-input);color:var(--glass-text)}.model-register-form button{height:38px}.model-register-hint{margin:15px 0;color:var(--glass-muted);font-size:12px}.model-register-hint a{color:#aac7ff}
@media(max-width:1150px){.playground-page{grid-template-columns:190px minmax(320px,1fr)}.playground-page>.settings-rail{display:none}.analytics-grid{grid-template-columns:1fr}.cooldown-panel,.cooldown-settings{align-items:flex-start;flex-direction:column}.cooldown-form{width:100%}}
@media(max-width:900px){.playground-page{grid-template-columns:minmax(0,1fr);width:calc(100% - 24px);margin:12px auto}.playground-page>.conversation-rail{display:none}.playground-page>.chat-column{min-width:0}}
@media(max-width:760px){.models-heading,.keys-heading,.analytics-heading,.agents-heading{align-items:flex-start;flex-direction:column}.key-summary{grid-template-columns:repeat(2,minmax(0,1fr))}.keys-toolbar{align-items:flex-start;flex-direction:column}.key-row{flex-wrap:wrap}.key-row-actions{width:100%;justify-content:flex-end}.add-key-form,.model-register-form{grid-template-columns:1fr}.agent-quick-start{align-items:flex-start;flex-direction:column}.analytics-metrics{grid-template-columns:repeat(2,minmax(0,1fr))}.playground-page{display:flex;width:calc(100% - 24px);height:calc(100vh - 126px);min-height:500px;margin:12px auto}.conversation-rail{display:none}.messages{padding:15px 2px}.composer{padding:12px}.empty-chat{padding:22px 14px}.composer-hint{display:none}}
@media(prefers-reduced-motion:reduce){*,*::before,*::after{scroll-behavior:auto!important;transition:none!important}}
"#;

const DESIGN_STYLE: &str = r#"
:root {
    color-scheme: dark;
    --canvas: #101512;
    --surface: #171e1a;
    --raised: #1d2721;
    --input: #111713;
    --line: #2b3930;
    --text: #e8eee8;
    --muted: #9aa79d;
    --accent: #c4ed7a;
    --accent-ink: #1b2612;
    --danger: #f08e88;
    --success: #8ed4a6;
    --glass-bg: var(--surface);
    --glass-raised: var(--raised);
    --glass-input: var(--input);
    --glass-edge: var(--line);
    --glass-rim: transparent;
    --glass-text: var(--text);
    --glass-muted: var(--muted);
}
html[data-theme="light"] {
    color-scheme: light;
    --canvas: #f3f5f0;
    --surface: #ffffff;
    --raised: #edf1eb;
    --input: #ffffff;
    --line: #d9e1d7;
    --text: #1a241d;
    --muted: #667369;
    --accent: #426d27;
    --accent-ink: #ffffff;
    --danger: #a63e39;
    --success: #28774a;
}
* { box-sizing: border-box; }
html, body { min-height: 100%; background: var(--canvas); color: var(--text); }
body {
    margin: 0;
    font-family: Inter, ui-sans-serif, system-ui, -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif;
    font-size: 14px;
    line-height: 1.5;
    -webkit-font-smoothing: antialiased;
}
code, kbd, pre { font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; }
a { color: inherit; text-decoration: none; }
button, input, select, textarea { font: inherit; }
button, summary, a { -webkit-tap-highlight-color: transparent; }
::selection { color: var(--accent-ink); background: var(--accent); }
.app-shell { min-height: 100vh; background: var(--canvas); }
.sidebar {
    background: var(--surface);
    border-color: var(--line);
    box-shadow: none;
    backdrop-filter: none;
    -webkit-backdrop-filter: none;
}
.brand { gap: 10px; padding-bottom: 25px; color: var(--text); font-weight: 680; letter-spacing: -.025em; }
.brand-mark {
    display: block;
    flex: none;
    width: 30px;
    height: 30px;
    border-radius: 8px;
    object-fit: cover;
}
.sidebar-label { color: var(--muted); font-size: 10px; letter-spacing: .12em; }
.sidebar-footer { border-color: var(--line); }
.side-link, .sidebar-settings, .sub-link { color: var(--muted); transition: background-color .15s ease, color .15s ease; }
.side-link:hover, .sidebar-settings:hover, .sub-link:hover { background: var(--raised); color: var(--text); }
.side-link.active {
    border-color: transparent;
    background: color-mix(in srgb, var(--accent) 12%, var(--surface));
    color: var(--text);
    box-shadow: inset 3px 0 var(--accent);
}
.side-link.active::before { display: none; }
.side-icon, .side-chevron { color: var(--muted); }
.theme-menu > summary { color: var(--muted); }
.theme-menu .menu-pop, .export-menu .menu-pop, .menu-pop {
    border-color: var(--line);
    border-radius: 12px;
    background: var(--surface);
    color: var(--text);
    box-shadow: 0 16px 40px rgb(0 0 0 / 18%);
    backdrop-filter: none;
}
.page-heading h1, .page-heading h2, .page-heading p { color: var(--text); }
.page-heading h1 { letter-spacing: -.035em; }
.page-heading p, .muted, .hint, .eyebrow, .result-count, .model-total { color: var(--muted); }
.glass-card, .panel, .strategy, .disclosure, .agent-card, .metric, .chart,
.unified-panel, .proxy-card, .conversation-rail, .settings-rail, .composer,
.export-dialog, #key-dialog, .command-dialog, .filter-row, .quick-start,
.notice, .settings-theme, .settings-card, .key-summary, .key-tabs,
.cooldown-panel, .cooldown-settings, .empty-state, .key-row, .quota-row,
.agent-quick-start, .model-register, .empty-chat, .message {
    border: 1px solid var(--line);
    border-radius: 12px;
    background: var(--surface);
    color: var(--text);
    box-shadow: none;
    backdrop-filter: none;
    -webkit-backdrop-filter: none;
}
.metric, .chart, .agent-card, .settings-card, .key-row, .quota-row,
.cooldown-panel, .cooldown-settings, .agent-quick-start, .model-register,
.settings-theme, .key-summary { background: var(--surface); }
.button, .new-chat, .small-button, .copy-button, .send-button,
.theme-menu > summary, .theme-menu-choice {
    border: 1px solid var(--line);
    border-radius: 9px;
    background: var(--raised);
    color: var(--text);
    box-shadow: none;
    transition: background-color .15s ease, border-color .15s ease, transform .15s ease;
}
.button:hover, .new-chat:hover, .small-button:hover, .copy-button:hover,
.send-button:hover { border-color: var(--muted); background: var(--raised); box-shadow: none; transform: translateY(-1px); }
.button.primary, .send-button, .strategy .selected, .strategies .selected,
.segmented .selected, .key-tabs a.selected, .key-tabs button.selected {
    border-color: var(--accent);
    background: var(--accent);
    color: var(--accent-ink);
}
.button.primary:hover, .send-button:hover { background: var(--accent); filter: brightness(.96); }
.danger-button, .danger { color: var(--danger); }
.success-notice { border-color: color-mix(in srgb, var(--success) 35%, transparent); background: color-mix(in srgb, var(--success) 10%, var(--surface)); color: var(--success); }
.error-notice, .warning-notice { border-color: color-mix(in srgb, var(--danger) 35%, transparent); background: color-mix(in srgb, var(--danger) 9%, var(--surface)); color: var(--danger); }
.segmented, .key-tabs { gap: 3px; border: 1px solid var(--line); border-radius: 10px; background: var(--raised); }
.segmented button, .segmented a, .key-tabs a, .key-tabs button { border: 1px solid transparent; border-radius: 7px; color: var(--muted); }
.segmented button:hover, .segmented a:hover, .key-tabs a:hover, .key-tabs button:hover { color: var(--text); }
.search-field, .key-form input, .key-form select, .add-key-form input,
.add-key-form select, .add-key-form textarea, .settings-rail select,
.composer select, .composer textarea, .command-dialog input,
.model-register-form input, .model-register-form select, input:not([type="checkbox"]):not([type="radio"]),
select, textarea {
    border: 1px solid var(--line);
    border-radius: 9px;
    background: var(--input);
    color: var(--text);
}
input::placeholder, textarea::placeholder { color: var(--muted); opacity: .8; }
input[type="checkbox"], input[type="radio"] { accent-color: var(--accent); }
:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
.models-table { color: var(--text); }
.models-table th { color: var(--muted); border-color: var(--line); }
.models-table td { border-color: var(--line); }
.provider-row, .key-row, .quota-row, .healthy-only { border-color: var(--line); border-radius: 10px; }
.provider-icon, .agent-card-head img, .analytics-row img { border-radius: 9px; }
.key-status, .key-provider small, .quota-row small, .chart-total { color: var(--muted); }
.switch { border: 1px solid var(--line); background: var(--raised); }
.switch::after { background: var(--muted); }
.switch.on { border-color: var(--accent); background: var(--accent); }
.switch.on::after { background: var(--accent-ink); }
.tag, .count-pill, .health { border: 1px solid var(--line); background: var(--raised); color: var(--muted); }
.dot.green, .status-pulse { background: var(--success); box-shadow: none; }
.dot.red { background: var(--danger); }
.chart-bar-wrap i { border-radius: 5px 5px 2px 2px; background: var(--accent); box-shadow: none; }
.message { background: var(--raised); }
.message.user { background: color-mix(in srgb, var(--accent) 12%, var(--surface)); }
.message p { color: var(--text); }
.empty-chat { color: var(--text); }
.composer, .conversation-rail, .settings-rail { border-radius: 12px; }
.theme-choice { border-color: var(--line); background: var(--surface); color: var(--text); }
.theme-choice.selected { border-color: var(--accent); box-shadow: inset 3px 0 var(--accent); }
.theme-swatch { filter: none; }
dialog { border-color: var(--line); border-radius: 14px; background: var(--surface); color: var(--text); box-shadow: 0 24px 70px rgb(0 0 0 / 24%); backdrop-filter: none; }
dialog::backdrop { background: rgb(5 10 7 / 55%); backdrop-filter: blur(3px); }
.app-notice { border-color: var(--line); border-radius: 12px; background: var(--surface); color: var(--text); box-shadow: 0 14px 36px rgb(0 0 0 / 20%); }
@media (max-width: 760px) {
    .sidebar { box-shadow: none; }
    .sidebar-scroll { display: flex !important; }
    .page { padding-top: 26px; }
    .models-heading, .keys-heading, .analytics-heading, .agents-heading { align-items: flex-start; flex-direction: column; }
    .key-summary { grid-template-columns: repeat(2, minmax(0, 1fr)); }
    .keys-toolbar { align-items: flex-start; flex-direction: column; }
}
@media (prefers-reduced-motion: reduce) {
    *, *::before, *::after { scroll-behavior: auto !important; transition: none !important; }
}
"#;

const APP_STYLE: &str = r#"
body{isolation:isolate}body:before{content:"";position:fixed;inset:0;z-index:-1;pointer-events:none;background-image:linear-gradient(135deg,rgba(8,13,22,.58),rgba(8,13,22,.84)),var(--workspace-wallpaper,none);background-size:cover;background-position:center;opacity:.62}
.app-shell{position:relative}.models-heading .model-total{display:none}.model-browser-toolbar{display:flex;align-items:center;gap:14px;margin:26px 0 12px}.model-browser-toolbar>.search-field{flex:1;min-width:160px}.model-bulk-actions{display:flex;align-items:center;gap:8px}.model-bulk-actions>span{color:var(--glass-muted);font-size:12px;margin-right:3px}.provider-model-groups{display:grid;gap:9px}.provider-model-group{overflow:hidden;border:1px solid var(--glass-edge);border-radius:14px;background:var(--glass-bg)}.provider-model-group>summary{display:flex;align-items:center;gap:12px;padding:13px 15px;cursor:pointer;list-style:none}.provider-model-group>summary::-webkit-details-marker{display:none}.provider-model-group>summary img{width:34px;height:34px;border-radius:10px;object-fit:cover}.provider-model-group>summary span{display:grid;gap:2px}.provider-model-group>summary small{color:var(--glass-muted);font-size:11px}.provider-model-group .group-chevron{margin-left:auto;color:var(--glass-muted);font-style:normal;transition:transform .15s}.provider-model-group[open] .group-chevron{transform:rotate(180deg)}.provider-model-controls{display:flex;align-items:center;gap:9px;padding:10px 15px;border-top:1px solid var(--glass-edge);border-bottom:1px solid var(--glass-edge)}.provider-model-controls>span{font-size:12px}.provider-model-controls form{margin:0}.provider-model-controls small{color:var(--glass-muted);font-size:11px}.provider-model-group .table-wrap{border:0;border-radius:0}.provider-model-group .models-table{min-width:800px}.provider-model-group .models-table td,.provider-model-group .models-table th{height:45px}.model-search-input{min-width:0}.provider-model-group[hidden]{display:none}
.key-dialog-head{display:flex;justify-content:space-between;gap:12px}.key-dialog-head h2{margin:0;font-size:21px}.key-dialog-head p{margin:4px 0 16px;color:var(--glass-muted);font-size:13px}.dialog-close{width:34px;height:34px;border:1px solid var(--glass-edge);border-radius:10px;background:var(--glass-raised);color:var(--glass-muted);font-size:22px;line-height:1}.key-dialog-tabs{display:flex;gap:5px;width:max-content;max-width:100%;margin-bottom:17px;padding:4px;border:1px solid var(--glass-edge);border-radius:10px;background:var(--glass-input)}.key-dialog-tabs button{border:0;border-radius:7px;padding:8px 11px;background:transparent;color:var(--glass-muted);font-size:12px;cursor:pointer}.key-dialog-tabs button.selected{background:var(--surface);color:var(--glass-text);box-shadow:0 1px 5px #0002}.key-dialog-panel[hidden]{display:none}.key-dialog-panel .add-key-form{grid-template-columns:minmax(0,1fr) minmax(0,1.6fr);align-items:end;padding:0;border:0;background:transparent}.key-dialog-panel .add-key-form label:nth-child(2){grid-column:2;grid-row:1}.key-dialog-panel .add-key-form label:nth-child(3){grid-column:1;grid-row:2}.key-dialog-panel .add-key-form button{grid-column:2;grid-row:2;justify-self:start}.key-dialog-panel .provider-filter-input{margin-bottom:2px}.key-dialog-panel textarea{min-height:44px;resize:vertical;line-height:1.45}.key-dialog-panel .wide-field{grid-column:1/-1}.key-dialog-panel[data-key-panel=custom] .add-key-form label:nth-child(2){grid-column:1/-1;grid-row:auto}.key-dialog-panel[data-key-panel=custom] .add-key-form label:nth-child(3){grid-column:1;grid-row:auto}.key-dialog-panel[data-key-panel=custom] .add-key-form button{grid-column:2;grid-row:3}
.wallpaper-settings{display:flex;align-items:center;justify-content:space-between;gap:22px;margin-top:18px;padding:22px;border:1px solid var(--glass-edge);border-radius:14px;background:var(--glass-bg)}.wallpaper-settings h2{margin:0 0 4px;font-size:18px}.wallpaper-settings p,.wallpaper-controls small{margin:0;color:var(--glass-muted);font-size:12px}.wallpaper-controls{display:flex;align-items:center;flex-wrap:wrap;gap:8px}.wallpaper-controls input{position:absolute;width:1px;height:1px;opacity:0;pointer-events:none}
.model-picker{position:relative;min-width:0}.model-picker-trigger{display:flex;align-items:center;gap:9px;width:100%;min-height:43px;padding:6px 10px;border:1px solid var(--glass-edge);border-radius:12px;background:var(--glass-input);color:var(--glass-text);text-align:left;cursor:pointer}.model-picker-trigger img{width:26px;height:26px;border-radius:8px;object-fit:cover}.model-picker-trigger span{flex:1;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}.model-picker-trigger i{font-style:normal;color:var(--glass-muted)}.model-picker-popover{position:absolute;z-index:60;bottom:calc(100% + 10px);left:0;width:min(620px,calc(100vw - 32px));padding:12px;border:1px solid var(--glass-edge);border-radius:16px;background:var(--surface);box-shadow:0 18px 55px #0005}.model-picker-popover[hidden]{display:none}.picker-search{display:flex;align-items:center;gap:10px;height:40px;padding:0 12px;border:1px solid var(--glass-edge);border-radius:10px;background:var(--glass-input)}.picker-search input{width:100%;border:0;outline:0;background:transparent;color:var(--glass-text)}.picker-body{display:grid;grid-template-columns:190px minmax(0,1fr);height:300px;gap:10px;margin-top:10px}.picker-provider-list,.picker-model-list{min-width:0;overflow:auto}.picker-provider{display:grid;grid-template-columns:30px minmax(0,1fr) auto;align-items:center;gap:8px;width:100%;min-height:42px;padding:5px 8px;border:0;border-radius:9px;background:transparent;color:var(--glass-text);text-align:left;cursor:pointer}.picker-provider img{width:27px;height:27px;object-fit:cover;border-radius:8px}.picker-provider span{overflow:hidden;text-overflow:ellipsis;white-space:nowrap;font-size:11px}.picker-provider small{color:var(--glass-muted);font-size:10px}.picker-provider.selected,.picker-provider:hover,.picker-model:hover,.picker-model.selected{background:var(--glass-raised)}.auto-mark{display:grid;place-items:center;width:27px;height:27px;border-radius:8px;background:var(--accent);color:var(--accent-ink)}.picker-model-group{display:none}.picker-model-group.selected{display:block}.picker-model-group header{display:flex;align-items:center;gap:8px;padding:5px 7px 9px;color:var(--glass-muted);font-size:11px}.picker-model-group header img,.picker-model img{width:27px;height:27px;border-radius:8px;object-fit:cover}.picker-model{display:flex;align-items:center;gap:9px;width:100%;min-height:40px;padding:5px 8px;border:0;border-radius:9px;background:transparent;color:var(--glass-text);text-align:left;cursor:pointer}.picker-model span{flex:1;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;font-size:11px}.picker-model small{color:var(--glass-muted);font-size:10px}.picker-model[hidden],.picker-provider[hidden],.picker-model-group[hidden]{display:none!important}.picker-model-group.searching{display:block}
.analytics-grid{grid-template-columns:repeat(2,minmax(0,1fr))}.outcome-chart{display:flex;align-items:center;justify-content:center;gap:32px;min-height:225px}.outcome-donut{display:grid;place-content:center;justify-items:center;width:158px;aspect-ratio:1;border-radius:50%;background:conic-gradient(#63d6a1 var(--success),#f08b8b 0);position:relative}.outcome-donut:before{content:"";position:absolute;inset:13px;border-radius:50%;background:var(--glass-bg)}.outcome-donut strong,.outcome-donut span{position:relative}.outcome-donut strong{font-size:23px}.outcome-donut span{color:var(--glass-muted);font-size:11px}.outcome-legend{display:grid;gap:13px}.outcome-legend>div{display:grid;grid-template-columns:10px minmax(70px,1fr) auto;align-items:center;gap:8px;font-size:12px}.outcome-legend i{width:9px;height:9px;border-radius:50%}.success-swatch{background:#63d6a1}.failed-swatch{background:#f08b8b}.outcome-legend span{color:var(--glass-muted)}.analytics-models{display:grid;gap:13px;margin-top:16px}.analytics-model>div{display:grid;grid-template-columns:minmax(0,1fr) auto;gap:3px 8px}.analytics-model strong{overflow:hidden;text-overflow:ellipsis;white-space:nowrap;font-size:12px}.analytics-model small{grid-column:1;color:var(--glass-muted);font-size:10px}.analytics-model span{grid-column:2;grid-row:1/3;align-self:center;color:var(--glass-muted);font-size:10px}.analytics-model>i{height:5px;margin-top:6px;overflow:hidden;border-radius:5px;background:var(--glass-raised)}.analytics-model>i>b{display:block;height:100%;border-radius:5px;background:linear-gradient(90deg,#85b9ff,#b9a2ff)}
@media(max-width:760px){.model-browser-toolbar,.wallpaper-settings{align-items:stretch;flex-direction:column}.model-bulk-actions{justify-content:space-between}.key-dialog-panel .add-key-form{grid-template-columns:1fr}.key-dialog-panel .add-key-form label:nth-child(n),.key-dialog-panel .add-key-form button{grid-column:1;grid-row:auto}.wallpaper-controls{align-items:flex-start}.model-picker-popover{width:min(560px,calc(100vw - 28px))}.picker-body{grid-template-columns:130px minmax(0,1fr);height:260px}}
:root{--bg:#0b0b0c;--surface:#111213;--raised:#1b1c1e;--line:#2b2c2f;--text:#f4f4f5;--muted:#a1a1aa;--accent:#f4f4f5;--accent-ink:#111213;--input:#111213;--success:#32d583;--danger:#f97066;--glass-bg:var(--surface);--glass-raised:var(--raised);--glass-edge:var(--line);--glass-rim:transparent;--glass-text:var(--text);--glass-muted:var(--muted);--glass-input:var(--input);--canvas:var(--bg)}
html[data-theme="light"]{color-scheme:light;--bg:#fff;--surface:#fff;--raised:#f5f5f5;--line:#e4e4e7;--text:#18181b;--muted:#71717a;--accent:#18181b;--accent-ink:#fff;--input:#fff;--success:#16834f;--danger:#cf3f4c;--glass-bg:var(--surface);--glass-raised:var(--raised);--glass-edge:var(--line);--glass-rim:transparent;--glass-text:var(--text);--glass-muted:var(--muted);--glass-input:var(--input);--canvas:var(--bg)}
body{background:var(--bg)!important;color:var(--text)}body:before{background-image:var(--workspace-wallpaper,none);opacity:.12}
.topbar,.panel,.strategy,.disclosure,.agent-card,.metric,.chart,.provider-row,.quick-start,.unified-panel,.proxy-card,.conversation-rail,.settings-rail,.composer,.export-dialog,#key-dialog,.command-dialog,.filter-row,.sidebar,.provider-model-group,.wallpaper-settings,.key-row,.quota-row{background:var(--surface);border-color:var(--line);box-shadow:none;backdrop-filter:none;-webkit-backdrop-filter:none}
.topbar,.sidebar{background:var(--surface)}.segmented,.filter-controls .segmented,.overflow-menu .menu-pop,.theme-menu .menu-pop,.nav-dropdown,.menu-pop{background:var(--surface);border-color:var(--line);backdrop-filter:none}.theme-menu>summary{background:transparent}
.button,.button.primary,.send-button{border:1px solid var(--line);border-radius:9px;background:var(--raised);color:var(--text);box-shadow:none}.button.primary,.send-button,.segmented .selected{background:var(--accent);border-color:var(--accent);color:var(--accent-ink)}.button:hover,.model-picker-trigger:hover{filter:none;background:color-mix(in srgb,var(--raised) 78%,var(--text) 8%)}.button.primary:hover,.send-button:hover,.segmented .selected:hover{background:color-mix(in srgb,var(--accent) 88%,var(--muted))}.button:disabled{opacity:.55;cursor:wait}
.search-field,.composer,.code-row,.code-box,.unified-key code,.export-count,.proxy-card select,.command-dialog input,.add-key-form input,.add-key-form select,.add-key-form textarea,.settings-rail select,.settings-rail textarea{background:var(--input);border-color:var(--line);color:var(--text)}
input,select,textarea{accent-color:var(--accent)}input:focus-visible,select:focus-visible,textarea:focus-visible,button:focus-visible,a:focus-visible{outline:2px solid color-mix(in srgb,var(--accent) 72%,#60a5fa);outline-offset:2px}
.models-table th,.muted,.page-heading p,.provider,.hint,.metric span,.agent-card p,.settings-title,.rail-empty,.key-provider small{color:var(--muted)}.models-table td,.provider-row strong,.page-heading h1,.page-heading h2,.agent-card h2,.metric b{color:var(--text)}.provider-icon,.model-identity img,.picker-provider img,.picker-model img{background:var(--raised);object-fit:contain}
.button,.segmented a,.segmented button,.theme-choice,.picker-provider,.picker-model{transition:background-color .15s ease,border-color .15s ease,color .15s ease}.brand-mark{background:var(--text);color:var(--bg);box-shadow:none}.side-link.active{border-color:var(--line);background:var(--raised);box-shadow:inset 3px 0 var(--text)}.side-link.active:before{display:none}.nav-item.active:after{background:var(--text);box-shadow:none}
.night-swatch{background:#0b0b0c}.dawn-swatch{background:#fff}
.playground-page{display:block;width:100%;height:100vh;min-height:600px;margin:0;padding:0;background:var(--bg)}
.playground-page>.conversation-rail,.playground-page>.settings-rail{display:none}
.playground-page>.chat-column{width:min(100%,860px);height:100%;margin:0 auto;overflow:hidden}
.playground-page .messages{justify-content:flex-end;gap:6px;padding:48px 34px 22px}
.playground-page .messages:has(.empty-chat){justify-content:center}
.playground-page .empty-chat{width:min(100%,650px);padding:20px;border:0;border-radius:0;background:transparent}
.playground-page .empty-chat h1{font-size:30px;font-weight:600;letter-spacing:-.04em}
.playground-page .message{width:min(100%,760px);max-width:760px;margin:0 auto;padding:18px 0;border:0;border-radius:0;background:transparent}
.playground-page .message.user{align-self:flex-end;width:auto;max-width:86%;padding:0;text-align:left;background:transparent}
.playground-page .message.user .message-label,.playground-page .message.assistant .message-label{display:none}
.playground-page .message.user p{width:fit-content;max-width:100%;margin:0 0 0 auto;padding:12px 17px;border-radius:20px;background:var(--raised);color:var(--text)}
.playground-page .message.assistant{display:grid;grid-template-columns:28px minmax(0,1fr);column-gap:12px;align-self:flex-start}
.playground-page .message.assistant:before{content:"✳";display:grid;place-items:center;grid-row:1/3;width:27px;height:27px;border:1px solid var(--line);border-radius:50%;color:var(--muted);font-size:13px}
.playground-page .message.assistant p{grid-column:2;margin:0;color:var(--text);line-height:1.75}
.playground-page .message.assistant.error{padding:14px 16px;border:1px solid rgba(239,68,68,.32);border-radius:14px;background:rgba(239,68,68,.06)}
.playground-page .message.assistant.error:before{content:"!";border-color:rgba(239,68,68,.4);color:#ef7777}
.playground-page .composer{position:relative;display:grid;gap:7px;flex:none;width:min(calc(100% - 40px),760px);margin:0 auto 22px;padding:12px 14px;border:1px solid var(--line);border-radius:25px;background:var(--raised);box-shadow:0 8px 30px rgb(0 0 0 / 8%)}
.playground-page .composer-model-label{display:none}
.playground-page .model-picker{width:max-content;max-width:100%}
.playground-page .model-picker-trigger{min-height:34px;padding:4px 8px;border-color:transparent;border-radius:9px;background:transparent;font-size:12px}
.playground-page .model-picker-trigger img{width:22px;height:22px}
.playground-page .composer textarea{width:100%;min-height:88px;padding:10px 5px;border:0!important;resize:vertical;background:transparent!important;font-size:15px;line-height:1.6}
.playground-page .composer-bottom{gap:10px;padding:2px 3px 0}
.playground-page .composer-settings>summary{padding:7px 9px;border:1px solid var(--line);border-radius:9px}
.playground-page .composer-hint{font-size:11px}
.playground-page .send-button{width:36px;height:36px;border-radius:50%;font-weight:700}
@media(max-width:760px){.playground-page{height:calc(100dvh - 112px);min-height:480px}.playground-page>.chat-column{width:100%}.playground-page .messages{padding:28px 17px 18px}.playground-page .composer{width:calc(100% - 20px);margin-bottom:10px;padding:10px;border-radius:20px}.playground-page .composer textarea{min-height:72px}.playground-page .empty-chat h1{font-size:25px}}
"#;

const ANALYTICS_STYLE: &str = r#"
.provider-distribution{display:grid;grid-template-columns:minmax(110px,.75fr) minmax(0,1.25fr);align-items:center;gap:14px}
.provider-donut{position:relative;width:min(100%,156px);aspect-ratio:1;margin:auto;border:1px solid var(--glass-edge);border-radius:50%}
.provider-donut:after{content:"";position:absolute;inset:23%;border-radius:50%;background:var(--glass-bg)}
.analytics-breakdown{max-height:340px;overflow:auto}
.analytics-row{grid-template-columns:9px 28px minmax(0,1fr) auto}
.analytics-row .provider-swatch{grid-column:1;grid-row:1/3;width:9px;height:9px;border-radius:50%}
.analytics-row img{grid-column:2;grid-row:1/3}
.analytics-row strong{grid-column:3}
.analytics-row span:nth-of-type(1){grid-column:4;grid-row:1}
.analytics-row span:nth-of-type(2){grid-column:3/-1;grid-row:2}
@media(max-width:760px){.provider-distribution{grid-template-columns:1fr}.provider-donut{width:128px}}
"#;

const WALLPAPER_STYLE: &str = r#"
html{min-height:100%;background:#111927}
body{position:relative;isolation:isolate;min-height:100vh;background:transparent!important}
body:before{display:none}
.workspace-wallpaper-layer{position:fixed;inset:0;z-index:0;overflow:hidden;pointer-events:none;background-color:#111927;background-image:url("/assets/wallpaper/default.jpg?v=20261218");background-position:center;background-size:cover}
.workspace-wallpaper-layer:after{content:"";position:absolute;inset:0;background:linear-gradient(180deg,rgba(8,13,22,.2),rgba(8,13,22,.38))}
.app-shell{position:relative;z-index:1;background:transparent}
.wallpaper-preview{position:relative;isolation:isolate;overflow:hidden;width:min(27vw,320px);min-width:210px;height:145px;flex:none;border:1px solid var(--glass-edge);border-radius:13px;background-image:linear-gradient(180deg,rgba(8,13,22,.08),rgba(8,13,22,.28)),url("/assets/wallpaper/default.jpg?v=20261218");background-position:center;background-size:cover;box-shadow:0 8px 28px rgba(0,0,0,.16)}
.wallpaper-section{display:grid;gap:12px;margin:0 0 24px}
.wallpaper-section .wallpaper-controls{display:grid;grid-template-columns:1fr 1fr;gap:8px}
.wallpaper-section .wallpaper-controls .button{width:100%;padding:0 7px;font-size:11px}
.wallpaper-section .wallpaper-controls small{grid-column:1/-1;line-height:1.45}
.playground-page{background:transparent}
.playground-page>.settings-rail,.playground-page .composer{background:rgba(12,18,29,.68);backdrop-filter:blur(24px) saturate(150%);-webkit-backdrop-filter:blur(24px) saturate(150%)}
html[data-theme="light"] .workspace-wallpaper-layer:after{background:linear-gradient(180deg,rgba(255,255,255,.12),rgba(245,248,255,.28))}
html[data-theme="light"] .playground-page>.settings-rail,html[data-theme="light"] .playground-page .composer{background:rgba(255,255,255,.7)}
@media(max-width:900px){.wallpaper-settings{align-items:stretch;flex-direction:column}.wallpaper-preview{width:100%;min-width:0;height:160px}}

:root{--glass-bg:rgba(24,36,54,.43);--glass-raised:rgba(50,66,90,.32);--glass-edge:rgba(226,237,255,.22);--glass-rim:rgba(255,255,255,.18);--glass-text:#f4f7ff;--glass-muted:#c0cada;--glass-input:rgba(12,22,38,.3)}
html[data-theme="light"]{--glass-bg:rgba(250,252,255,.55);--glass-raised:rgba(255,255,255,.42);--glass-edge:rgba(47,64,88,.2);--glass-rim:rgba(255,255,255,.72);--glass-text:#182235;--glass-muted:#46566c;--glass-input:rgba(255,255,255,.38)}
.sidebar,.topbar,.panel,.strategy,.disclosure,.agent-card,.metric,.chart,.provider-row,.quick-start,.unified-panel,.proxy-card,.conversation-rail,.settings-rail,.composer,.export-dialog,#key-dialog,.command-dialog,.filter-row,.provider-model-group,.key-provider-group,.wallpaper-settings,.settings-theme,.key-row,.quota-row,.unified-panel,.quick-start,.cooldown-panel,.cooldown-settings,.agent-quick-start,.chart,.analytics-row,.analytics-model,.key-summary,.empty-state,.notice,.provider-row,.table-wrap,.add-key-form,.key-dialog-panel,.search-field,.segmented,.code-row,.code-box,.unified-value,.export-count,.proxy-card select,.command-dialog input,.theme-choice,.model-picker-trigger,.model-picker-popover,.picker-search,.nav-dropdown,.menu-pop,.theme-menu .menu-pop,.dialog-tabs,.key-dialog-tabs,.sampling-row,.reasoning-section,.web-search-section,.wallpaper-section,.conversation-toolbar,.conversation-picker select{border-color:var(--glass-edge);background-color:var(--glass-bg);box-shadow:inset 0 1px 0 var(--glass-rim),0 12px 36px rgba(3,10,22,.14);backdrop-filter:blur(20px) saturate(145%);-webkit-backdrop-filter:blur(20px) saturate(145%)}
.sidebar,.topbar,.settings-rail,.conversation-rail,.composer,.wallpaper-settings,.settings-theme,.panel,.strategy,.disclosure,.agent-card,.metric,.chart,.provider-model-group,.key-provider-group,.provider-row,.key-row,.quota-row,.unified-panel,.proxy-card,.quick-start,.agent-quick-start,.cooldown-panel,.cooldown-settings,.table-wrap,.dialog-tabs,.key-dialog-tabs,.model-picker-popover,.nav-dropdown,.menu-pop,.theme-menu .menu-pop{border:1px solid var(--glass-edge);border-radius:18px}
.sidebar,.topbar{background-color:rgba(12,19,32,.42)}
html[data-theme="light"] .sidebar,html[data-theme="light"] .topbar{background-color:rgba(248,250,255,.48)}
.sidebar{backdrop-filter:blur(26px) saturate(160%);-webkit-backdrop-filter:blur(26px) saturate(160%)}
.topbar{backdrop-filter:blur(24px) saturate(155%);-webkit-backdrop-filter:blur(24px) saturate(155%)}
.settings-rail,.composer,.conversation-rail,.panel,.strategy,.disclosure,.agent-card,.metric,.chart,.provider-model-group,.key-provider-group,.wallpaper-settings,.settings-theme,.unified-panel,.proxy-card,.quick-start,.agent-quick-start,.cooldown-panel,.cooldown-settings,.table-wrap,.model-picker-popover,.nav-dropdown,.menu-pop,.theme-menu .menu-pop{background-color:var(--glass-bg)}
.models-table th,.models-table td,.provider-row{border-color:var(--glass-edge)}
.models-table tbody tr{background:rgba(255,255,255,.025)}
html[data-theme="light"] .models-table tbody tr{background:rgba(255,255,255,.24)}
.models-table tbody tr:hover{background:rgba(152,190,255,.09)}
.button,.theme-choice,.switch,.segmented,.segmented button,.segmented a,.picker-provider,.picker-model,.model-picker-trigger,.send-button,.copy-button,.new-chat,.key-tabs button,.dialog-tabs button,.theme-menu-choice,.sampling-switch{backdrop-filter:blur(12px) saturate(140%);-webkit-backdrop-filter:blur(12px) saturate(140%)}
.button,.theme-choice,.new-chat,.copy-button,.model-picker-trigger,.search-field,.settings-rail select,.settings-rail textarea,.key-form input,.key-form select,.add-key-form input,.add-key-form select,.add-key-form textarea,.composer textarea,.proxy-card select,.command-dialog input,.conversation-picker select{border-color:var(--glass-edge);background-color:var(--glass-input)}
.button:hover,.theme-choice:hover,.picker-provider:hover,.picker-model:hover{background-color:var(--glass-raised)}
.button.primary,.send-button,.segmented .selected,.theme-choice.selected{background:linear-gradient(135deg,rgba(255,255,255,.92),rgba(213,226,255,.78));color:#172136;border-color:rgba(255,255,255,.65);box-shadow:inset 0 1px 0 rgba(255,255,255,.76),0 6px 20px rgba(8,18,36,.18)}
html[data-theme="light"] .button.primary,html[data-theme="light"] .send-button,html[data-theme="light"] .segmented .selected,html[data-theme="light"] .theme-choice.selected{background:linear-gradient(135deg,#fff,#eaf0fb);color:#182235}
dialog{background:rgba(18,27,42,.62);border:1px solid var(--glass-edge);backdrop-filter:blur(28px) saturate(155%);-webkit-backdrop-filter:blur(28px) saturate(155%)}
html[data-theme="light"] dialog{background:rgba(255,255,255,.72)}
@media(prefers-color-scheme:light){html[data-theme="system"]{--glass-bg:rgba(250,252,255,.55);--glass-raised:rgba(255,255,255,.42);--glass-edge:rgba(47,64,88,.2);--glass-rim:rgba(255,255,255,.72);--glass-text:#182235;--glass-muted:#46566c;--glass-input:rgba(255,255,255,.38)}html[data-theme="system"] .workspace-wallpaper-layer:after{background:linear-gradient(180deg,rgba(255,255,255,.12),rgba(245,248,255,.28))}}
:root :is(.sidebar,.topbar,.panel,.strategy,.disclosure,.agent-card,.metric,.chart,.provider-row,.quick-start,.unified-panel,.proxy-card,.conversation-rail,.settings-rail,.composer,.export-dialog,.command-dialog,.filter-row,.provider-model-group,.key-provider-group,.wallpaper-settings,.settings-theme,.settings-card,.key-summary,.cooldown-panel,.cooldown-settings,.empty-state,.key-row,.quota-row,.agent-quick-start,.table-wrap,.add-key-form,.analytics-row,.analytics-model,.wallpaper-section,.conversation-toolbar,.provider-model-controls,.model-picker-popover,.nav-dropdown,.menu-pop,.theme-menu .menu-pop,.key-dialog-tabs,.picker-search,.code-row,.code-box,.unified-value,.export-count,.app-notice){background-color:var(--glass-bg);border-color:var(--glass-edge);box-shadow:inset 0 1px 0 var(--glass-rim),0 16px 42px rgba(3,10,22,.16);backdrop-filter:blur(26px) saturate(155%);-webkit-backdrop-filter:blur(26px) saturate(155%)}
:root :is(.sidebar,.topbar){background-color:var(--glass-bg);backdrop-filter:blur(30px) saturate(165%);-webkit-backdrop-filter:blur(30px) saturate(165%)}
:root :is(.segmented,.key-tabs,.button,.theme-choice,.switch,.picker-provider,.picker-model,.model-picker-trigger,.send-button,.copy-button,.new-chat,.key-tabs button,.dialog-tabs button,.theme-menu-choice,.sampling-switch,.search-field,.settings-rail select,.settings-rail textarea,.key-form input,.key-form select,.add-key-form input,.add-key-form select,.add-key-form textarea,.composer textarea,.proxy-card select,.command-dialog input,.conversation-picker select,.picker-search input){background-color:var(--glass-input);border-color:var(--glass-edge);backdrop-filter:blur(18px) saturate(145%);-webkit-backdrop-filter:blur(18px) saturate(145%)}
:root :is(dialog,#key-dialog){background-color:var(--glass-bg);border-color:var(--glass-edge);box-shadow:inset 0 1px 0 var(--glass-rim),0 28px 90px rgba(0,0,0,.3);backdrop-filter:blur(30px) saturate(160%);-webkit-backdrop-filter:blur(30px) saturate(160%)}
:root .side-link.active{background:linear-gradient(105deg,rgba(130,177,255,.22),rgba(181,150,255,.12));border-color:rgba(210,228,255,.2);box-shadow:inset 0 1px 0 rgba(255,255,255,.16),0 8px 24px rgba(30,52,90,.12);backdrop-filter:blur(16px);-webkit-backdrop-filter:blur(16px)}
:root .playground-page .message.user p{background:rgba(112,151,220,.24);border:1px solid var(--glass-edge);box-shadow:inset 0 1px 0 var(--glass-rim);backdrop-filter:blur(18px) saturate(150%);-webkit-backdrop-filter:blur(18px) saturate(150%)}
:root .models-table tbody tr{background:rgba(255,255,255,.035)}
html[data-theme="light"] .models-table tbody tr{background:rgba(255,255,255,.22)}
:root :is(.button.primary,.send-button,.segmented .selected,.key-tabs .selected,.theme-choice.selected,.strategies .selected){border-color:rgba(224,236,255,.32);background:linear-gradient(135deg,rgba(169,203,255,.34),rgba(194,170,255,.26));color:var(--glass-text);box-shadow:inset 0 1px 0 rgba(255,255,255,.3),0 6px 20px rgba(8,18,36,.16)}
@media(min-width:761px) and (max-width:900px){.app-shell:not(.playground-shell)>.sidebar{flex-basis:190px;padding:14px 9px}.app-shell:not(.playground-shell)>.sidebar .side-link{gap:9px;padding:0 9px;font-size:12px}.app-shell:not(.playground-shell)>.sidebar .brand{gap:8px;padding-right:6px;padding-bottom:20px;font-size:15px}.app-shell:not(.playground-shell)>.app-main{width:calc(100% - 190px)}.app-main .page{width:calc(100% - 32px);padding:32px 0 56px}.app-main .settings-theme{grid-template-columns:minmax(0,1fr);gap:18px}.app-main .metric-grid,.app-main .analytics-metrics{grid-template-columns:repeat(2,minmax(0,1fr))}.app-main .analytics-grid{grid-template-columns:minmax(0,1fr)}.app-main .agent-grid{grid-template-columns:repeat(2,minmax(0,1fr))}}
@media(max-width:900px){.button,.side-link,.theme-menu>summary,.model-picker-trigger,.picker-provider{min-height:42px}.segmented button,.segmented a,.key-tabs a,.key-tabs button{min-height:42px}}
@media(max-width:760px){.wallpaper-settings,.settings-theme,.cooldown-panel,.cooldown-settings{padding:16px}.page-heading h1{font-size:clamp(24px,6vw,28px)}.wallpaper-section .wallpaper-controls .button{min-height:42px;font-size:12px}.playground-page>.settings-rail.collapsed{width:48px;padding-right:4px;padding-left:4px}.playground-page>.settings-rail.collapsed .settings-toggle{width:40px;height:40px}.playground-page .settings-toggle{width:40px;height:40px}.playground-page .send-button{width:42px;height:42px}.sampling-switch{width:42px;height:24px}.sampling-switch>span{width:20px;height:20px}.sampling-switch input:checked+span{transform:translateX(18px)}}
@media(max-width:420px){.page{width:calc(100% - 24px)}.conversation-toolbar>.button{min-height:40px;padding:0 8px;font-size:10px}.conversation-status{font-size:10px}.playground-page .composer{width:100%;margin-bottom:8px}.playground-page .composer textarea{min-height:58px}.playground-page .composer-bottom{flex-wrap:wrap}}
@supports not ((backdrop-filter:blur(1px)) or (-webkit-backdrop-filter:blur(1px))){.sidebar,.topbar,.settings-rail,.composer,.panel,.strategy,.disclosure,.agent-card,.metric,.chart,.provider-model-group,.key-provider-group,.wallpaper-settings,.settings-theme,.unified-panel,.proxy-card,.quick-start,.agent-quick-start,.cooldown-panel,.cooldown-settings,.table-wrap,.model-picker-popover,.nav-dropdown,.menu-pop,.theme-menu .menu-pop{background-color:#111a29}}
"#;

const MOBILE_LAYOUT_STYLE: &str = r#"
.mobile-more{display:none}
.mobile-settings-trigger,.mobile-settings-backdrop{display:none}
@media(max-width:900px){
  body{min-height:100dvh}
  .app-shell:not(.playground-shell)>.sidebar,.app-shell.playground-shell>.sidebar{position:fixed;inset:0 0 auto;z-index:60;display:block;width:100%;height:56px;min-height:56px;padding:8px 14px;border:0;border-bottom:1px solid var(--glass-edge);border-radius:0 0 16px 16px;background:var(--glass-bg);box-shadow:0 8px 24px rgba(3,10,22,.12);backdrop-filter:none!important;-webkit-backdrop-filter:none!important}
  .brand{height:40px;padding:2px 56px 2px 3px;font-size:15px}
  .sidebar-footer{position:absolute;top:8px;right:10px;padding:0;border:0}
  .theme-menu{display:none}
  .sidebar-scroll{position:fixed;inset:auto 0 0;z-index:61;display:flex;align-items:stretch;justify-content:space-around;gap:0;height:calc(66px + env(safe-area-inset-bottom));padding:5px 6px calc(5px + env(safe-area-inset-bottom));overflow-x:auto;overflow-y:hidden;border-top:1px solid var(--glass-edge);background:var(--glass-bg);box-shadow:0 -8px 24px rgba(3,10,22,.12);backdrop-filter:none;-webkit-backdrop-filter:none;scrollbar-width:none}
  .sidebar-scroll::-webkit-scrollbar{display:none}
  .sidebar-label,.sidebar-label-spaced,.sub-link{display:none}
  .sidebar-settings{display:grid;place-items:center;width:40px;height:40px;margin:0;padding:0;border:1px solid var(--glass-edge);border-radius:12px;background:var(--glass-raised);color:var(--glass-text)}
  .sidebar-settings.active{border-color:rgba(151,188,255,.38);background:rgba(128,166,240,.2)}
  .sidebar-settings .side-icon{display:block;width:auto;font-size:18px}
  .sidebar-settings-label{display:none}
  .sidebar-group{display:contents}
  .side-link{display:flex;flex:1 1 0;min-width:0;max-width:none;min-height:48px;flex-direction:column;justify-content:center;gap:1px;margin:0;padding:3px 2px;border-radius:12px;font-size:9px;line-height:1.15;text-align:center;white-space:nowrap}
  .side-icon{display:block;width:auto;font-size:17px;line-height:1.1}
  .side-link.active:before{left:15px;right:15px;top:auto;bottom:0;width:auto;height:2px}
  .side-link[href="/premium"]{display:none}
  .mobile-more{position:relative;display:flex;flex:1 1 0;min-width:0;align-items:stretch;justify-content:center}
  .mobile-more>summary{display:flex;min-width:0;min-height:48px;flex-direction:column;align-items:center;justify-content:center;gap:1px;padding:3px 2px;border-radius:12px;color:var(--glass-muted);font-size:9px;line-height:1.15;list-style:none;cursor:pointer}
  .mobile-more>summary::-webkit-details-marker{display:none}
  .mobile-more>summary .side-icon{font-size:17px;letter-spacing:1px}
  .mobile-more-panel{position:fixed;right:10px;bottom:calc(72px + env(safe-area-inset-bottom));z-index:70;display:none;width:min(240px,calc(100vw - 20px));padding:7px;border:1px solid var(--glass-edge);border-radius:16px;background:var(--glass-bg);box-shadow:0 18px 48px rgba(3,10,22,.24);backdrop-filter:blur(26px) saturate(155%);-webkit-backdrop-filter:blur(26px) saturate(155%)}
  .mobile-more[open] .mobile-more-panel{display:grid}
  .mobile-more-panel a{min-height:44px;display:flex;align-items:center;padding:0 12px;border-radius:10px;color:var(--glass-text);font-size:14px}
  .mobile-more-panel a:hover{background:var(--glass-raised)}
  .app-shell:not(.playground-shell)>.app-main{width:100%;min-height:100dvh;padding:56px 0 calc(66px + env(safe-area-inset-bottom))}
  .page{width:min(calc(100% - 28px),680px);padding:24px 0 34px}
  .page-heading{margin-bottom:20px}
  .page-heading h1{font-size:clamp(23px,6vw,28px)}
  .models-heading,.keys-heading,.analytics-heading,.agents-heading{align-items:flex-start;flex-direction:column;gap:14px}
  .model-total{display:flex;align-items:baseline;gap:8px}
  .models-page .modality{display:flex;width:100%;max-width:100%;overflow-x:auto;overscroll-behavior-x:contain;scrollbar-width:none}
  .models-page .modality::-webkit-scrollbar{display:none}
  .models-page .modality a{flex:none;min-height:44px}
  .models-page .strategy{padding:15px;margin:14px 0}
  .models-page .strategy-top{align-items:flex-start;gap:8px}
  .models-page .strategy-top>.hint{max-width:120px;text-align:right;font-size:10px}
  .models-page .strategy-row{margin-top:12px}
  .models-page .strategies{display:grid;width:100%;grid-template-columns:repeat(2,minmax(0,1fr));gap:6px;padding:4px}
  .models-page .strategies button{min-width:0;min-height:44px;padding:6px;font-size:11px;white-space:normal;line-height:1.2}
  .models-page .cooldown-panel{padding:14px;margin:12px 0}
  .models-page .cooldown-form{display:grid;grid-template-columns:minmax(0,1fr) minmax(0,1fr);gap:10px}
  .models-page .cooldown-form .cooldown-toggle{grid-column:1/-1;min-height:44px}
  .models-page .cooldown-form .button{width:100%;min-height:44px}
  .model-browser-toolbar{display:grid;grid-template-columns:minmax(0,1fr);gap:10px}
  .model-browser-toolbar>.search-field{width:100%;min-width:0;min-height:44px}
  .model-bulk-actions{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:7px;align-items:center}
  .model-bulk-actions>span{grid-column:1/-1}
  .model-bulk-actions form,.model-bulk-actions form .button{width:100%;min-width:0}
  .provider-model-group>summary{min-height:62px;padding:12px}
  .provider-model-controls{display:flex;flex-wrap:wrap;gap:10px;padding:10px 12px}
  .provider-model-controls small{flex:1 0 100%}
  .provider-model-group .table-wrap{overflow:visible;border:0;background:transparent;box-shadow:none}
  .provider-model-group .models-table{display:block;width:100%;min-width:0}
  .provider-model-group .models-table thead{display:none}
  .provider-model-group .models-table tbody{display:grid;gap:8px}
  .provider-model-group .models-table tbody tr.model-row{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:9px 8px;padding:12px;border:1px solid var(--glass-edge);border-radius:15px;background:var(--glass-bg)}
  .provider-model-group .models-table td{display:grid;min-width:0;height:auto;gap:3px;padding:0;border:0;white-space:normal;overflow-wrap:anywhere;font-size:11px}
  .provider-model-group .models-table td::before{content:attr(data-label);color:var(--glass-muted);font-size:9px;font-weight:650;letter-spacing:.04em;text-transform:uppercase}
  .provider-model-group .models-table td.rank{display:none}
  .provider-model-group .models-table td:nth-child(2){grid-column:1/-1;min-width:0;padding:0 0 9px;border-bottom:1px solid var(--glass-edge)}
  .provider-model-group .models-table td:nth-child(2)::before{margin-bottom:4px}
  .provider-model-group .models-table td:nth-child(3),.provider-model-group .models-table td:nth-child(4),.provider-model-group .models-table td:nth-child(5){align-content:start}
  .provider-model-group .models-table td:nth-child(6){grid-column:1/3;align-content:start}
  .provider-model-group .models-table td:nth-child(7){grid-column:3;justify-items:end;align-content:start}
  .provider-model-group .models-table .model-identity{min-width:0;align-items:flex-start;gap:8px}
  .provider-model-group .models-table .model-identity img{width:26px;height:26px;flex:none}
  .provider-model-group .models-table .model-identity span{min-width:0;overflow-wrap:anywhere}
  .provider-model-group .models-table .model-identity b{font-size:12px}
  .provider-model-group .models-table .model-identity small{white-space:normal;overflow-wrap:anywhere}
  .provider-model-group .models-table .tag{display:inline-block;margin:2px 3px 0 0}
  .key-summary{grid-template-columns:repeat(2,minmax(0,1fr));gap:10px;padding:14px}
  .keys-page .key-tabs{display:grid;width:100%;grid-template-columns:repeat(2,minmax(0,1fr));overflow:visible;padding:4px}
  .keys-page .key-tabs a{min-width:0;justify-content:center;min-height:44px;padding:6px;text-align:center;white-space:normal;font-size:11px}
  .keys-page .key-tabs a:last-child{grid-column:1/-1}
  .keys-toolbar{align-items:stretch;flex-direction:column;gap:12px}
  .keys-actions{display:grid;width:100%;grid-template-columns:repeat(2,minmax(0,1fr));gap:7px}
  .keys-actions>form,.keys-actions>form .button,.keys-actions>.export-menu,.keys-actions>.export-menu>summary{width:100%;min-width:0}
  .keys-actions>details>.menu-pop{right:0;left:auto}
  .key-row{flex-wrap:wrap;align-items:flex-start}
  .key-row-actions{width:100%;justify-content:flex-start;flex-wrap:wrap;margin-left:0}
  .key-row-actions>form{flex:1 1 74px}
  .key-row-actions>form button:not(.switch){width:100%;min-height:44px}
  .key-row-actions>form:first-child{flex:0 0 44px}
  .key-provider-group>summary{min-height:62px;padding:12px}
  .key-provider-rows{display:grid;gap:8px;padding:8px}
  .provider-key-row{display:grid;grid-template-columns:minmax(0,1fr) auto;gap:8px;padding:12px}
  .provider-key-row .key-provider{grid-column:1}
  .provider-key-row .key-status{grid-column:2;align-self:start}
  .provider-key-row .key-row-actions{grid-column:1/-1}
  .add-key-form{grid-template-columns:minmax(0,1fr)}
  .cooldown-panel,.cooldown-settings{align-items:stretch;flex-direction:column}
  .cooldown-form,.cooldown-settings form{justify-content:flex-start}
  .metric-grid,.analytics-metrics{grid-template-columns:repeat(2,minmax(0,1fr));gap:8px}
  .analytics-page .period{display:grid;width:100%;max-width:none;grid-template-columns:repeat(3,minmax(0,1fr));gap:4px;overflow:visible;padding:4px}
  .analytics-page .period a{min-width:0;min-height:44px;justify-content:center;padding:5px 3px;text-align:center;font-size:10px}
  .analytics-page .analytics-metrics .metric{height:auto;min-height:108px;padding:13px;border-radius:16px}
  .analytics-page .analytics-metrics .metric>strong{font-size:22px;line-height:1.2;overflow-wrap:anywhere}
  .analytics-page .analytics-metrics .metric>small{font-size:10px;line-height:1.35}
  .analytics-grid{grid-template-columns:minmax(0,1fr)}
  .analytics-page .chart{min-width:0;padding:14px;border-radius:17px}
  .analytics-page .chart-head{align-items:flex-start;gap:8px}
  .analytics-page .chart-head h2{font-size:15px}
  .analytics-page .chart-bars{max-width:100%;overflow-x:auto;overscroll-behavior-x:contain}
  .analytics-page .provider-distribution{grid-template-columns:minmax(0,1fr)}
  .analytics-page .provider-donut{width:112px}
  .analytics-page .analytics-breakdown{max-height:none;overflow:visible}
  .agent-grid{grid-template-columns:minmax(0,1fr)}
  .agent-card{min-height:0}
  .unified-panel{padding:18px}
  .endpoint-list>div{grid-template-columns:minmax(0,1fr);gap:3px}
  .page .button,.page .theme-choice,.page .key-tabs a,.page .key-tabs button,.page .keys-actions button{min-height:44px}
  dialog{width:calc(100vw - 24px);max-width:520px;max-height:calc(100dvh - 32px);overflow:auto;padding:18px}
  .playground-shell .app-main{width:100%;height:100dvh;min-height:0;padding:56px 0 calc(66px + env(safe-area-inset-bottom));box-sizing:border-box}
  .playground-page{height:100%;min-height:0}
  .playground-page>.chat-column{width:100%;height:100%;padding:8px 8px 0}
  .playground-page .conversation-toolbar{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));grid-template-areas:"new settings" "picker picker" "save delete" "status status";align-items:stretch;gap:7px;padding:0 0 8px}
  .playground-page .conversation-toolbar>[data-new-conversation]{grid-area:new}
  .playground-page .mobile-settings-trigger{display:inline-flex;grid-area:settings;width:100%;min-height:44px;align-items:center;justify-content:center;gap:7px;padding:0 8px;font-size:12px}
  .playground-page .mobile-settings-trigger [aria-hidden=true]{font-size:16px}
  .playground-page .conversation-toolbar>[data-save-conversation]{grid-area:save}
  .playground-page .conversation-toolbar>[data-delete-conversation]{grid-area:delete}
  .playground-page .conversation-toolbar>[data-delete-conversation][hidden]{display:none}
  .playground-page .conversation-toolbar .conversation-picker{grid-area:picker;display:grid;min-width:0;width:100%;gap:4px}
  .playground-page .conversation-picker>span{font-size:10px}
  .playground-page .conversation-picker select{width:100%;min-width:0;min-height:44px}
  .playground-page .conversation-toolbar>[data-new-conversation],.playground-page .conversation-toolbar>[data-save-conversation],.playground-page .conversation-toolbar>[data-delete-conversation]{width:100%;min-height:44px;padding:0 8px;font-size:12px}
  .playground-page .conversation-status{grid-area:status;min-height:0;font-size:11px;text-align:left}
  .playground-page .mobile-settings-backdrop{position:fixed;inset:56px 0 calc(66px + env(safe-area-inset-bottom));z-index:28;border:0;background:rgba(3,8,18,.48)}
  .playground-page.settings-open .mobile-settings-backdrop{display:block}
  .playground-page>.settings-rail{position:fixed;inset:auto 12px calc(74px + env(safe-area-inset-bottom)) 12px;z-index:30;display:flex;width:auto;height:min(78dvh,680px);max-height:calc(100dvh - 144px);min-height:0;flex-direction:column;padding:12px 14px;border:1px solid var(--glass-edge);border-radius:20px;background:var(--glass-bg);box-shadow:0 20px 60px rgba(0,0,0,.32);overflow:hidden;transform:translateY(12px);opacity:0;visibility:hidden;pointer-events:none;transition:transform .18s ease,opacity .18s ease,visibility .18s ease}
  .playground-page>.settings-rail:not(.collapsed){transform:none;opacity:1;visibility:visible;pointer-events:auto}
  .playground-page>.settings-rail.collapsed{width:auto;height:min(78dvh,680px);padding:12px 14px;transform:translateY(12px);opacity:0;visibility:hidden;pointer-events:none}
  .playground-page .settings-title{min-height:46px;align-items:center;padding:0 0 8px;border-bottom:1px solid var(--glass-edge);font-size:16px}
  .playground-page .settings-title>span{display:block}
  .playground-page .settings-content{padding:10px 2px 18px}
  .playground-page .settings-toggle{width:44px;height:44px;border:1px solid var(--glass-edge);border-radius:12px;background:var(--glass-raised);font-size:24px}
}
@media(max-width:420px){
  .app-shell:not(.playground-shell)>.sidebar,.app-shell.playground-shell>.sidebar{padding-right:10px;padding-left:10px}
  .brand{padding-right:56px}
  .sidebar-scroll{padding-right:4px;padding-left:4px}
  .side-link,.mobile-more>summary{font-size:8.5px}
  .side-icon,.mobile-more>summary .side-icon{font-size:16px}
  .page{width:calc(100% - 24px)}
  .page-heading h1{font-size:24px}
  .key-summary{gap:8px;padding:12px}
  .playground-page .composer{width:calc(100% - 8px);margin-bottom:8px}
  .playground-page .composer textarea{min-height:62px;font-size:16px}
}
"#;

const TRAY_STYLE: &str = r#"
html,body{width:100%;height:100%;min-width:0;min-height:0;overflow:hidden;background:transparent}
body{padding:10px!important;box-sizing:border-box;font-family:Inter,system-ui,-apple-system,sans-serif}
.workspace-wallpaper-layer{border-radius:18px}
.workspace-wallpaper-layer:after{background:rgba(7,12,21,.58);backdrop-filter:blur(12px);-webkit-backdrop-filter:blur(12px)}
html[data-theme="light"] .workspace-wallpaper-layer:after{background:rgba(241,246,255,.55)}
.tray-panel{position:relative;display:grid;grid-template-rows:auto auto 1fr auto auto auto;gap:12px;width:100%;height:100%;padding:14px;overflow:hidden;border:1px solid var(--glass-edge);border-radius:18px;background:var(--glass-bg);color:var(--glass-text);box-shadow:inset 0 1px 0 var(--glass-rim),0 14px 38px rgba(3,10,22,.24);backdrop-filter:blur(26px) saturate(155%);-webkit-backdrop-filter:blur(26px) saturate(155%)}
.tray-header{display:flex;align-items:center;gap:10px;min-width:0}.tray-header>img{width:28px;height:28px;border-radius:8px}.tray-brand{display:grid;flex:1;min-width:0;gap:1px}.tray-brand strong{font-size:15px}.tray-brand span{color:var(--glass-muted);font-size:11px}.tray-status{display:flex;align-items:center;gap:6px;color:var(--glass-muted);font-size:11px}.tray-status i{width:8px;height:8px;border-radius:50%;background:#32d583;box-shadow:0 0 10px #32d58388}.tray-status.offline i{background:#f97066;box-shadow:0 0 10px #f9706688}.tray-close{display:grid;place-items:center;width:27px;height:27px;border:1px solid var(--glass-edge);border-radius:9px;background:var(--glass-raised);color:var(--glass-text);font-size:19px;cursor:pointer}
.tray-metrics{display:grid;grid-template-columns:1fr 1fr;gap:9px}.tray-metric{display:grid;align-content:center;gap:2px;min-width:0;min-height:72px;padding:10px 12px;border:1px solid var(--glass-edge);border-radius:14px;background:var(--glass-raised)}.tray-metric strong{overflow:hidden;text-overflow:ellipsis;font-size:23px;line-height:1.1}.tray-metric span{color:var(--glass-muted);font-size:11px;text-transform:uppercase}.tray-metric small{color:#48d39b;font-size:10px}
.tray-activity{display:grid;grid-template-rows:1fr auto;min-height:80px;padding:6px 2px 0}.tray-bars{display:grid;grid-template-columns:repeat(24,minmax(0,1fr));align-items:end;gap:4px;height:100%;min-height:54px;border-bottom:1px dashed var(--glass-edge)}.tray-bars i{display:block;min-height:2px;border-radius:4px 4px 1px 1px;background:linear-gradient(180deg,#42d17c,#18854b);opacity:.88}.tray-bar-labels{display:flex;justify-content:space-between;padding-top:4px;color:var(--glass-muted);font-size:9px}.tray-last-model{display:flex;align-items:center;gap:8px;min-width:0;padding-top:8px;border-top:1px solid var(--glass-edge);font-size:11px}.tray-last-model span{flex:none;color:var(--glass-muted)}.tray-last-model strong{overflow:hidden;text-overflow:ellipsis;white-space:nowrap;font-weight:550}
.tray-actions{display:grid;grid-template-columns:1.2fr 1fr;gap:7px}.tray-button{min-width:0;min-height:37px;padding:0 8px;border:1px solid var(--glass-edge);border-radius:11px;background:var(--glass-raised);color:var(--glass-text);font:inherit;font-size:11px;font-weight:600;line-height:1.2;cursor:pointer}.tray-button.primary{background:linear-gradient(135deg,#82b9ff,#4e83e9);border-color:#a4caff66;color:#fff;box-shadow:0 5px 16px #3774dd44}.tray-button:hover,.tray-close:hover{filter:brightness(1.12)}
.tray-footer{display:flex;align-items:center;gap:10px;min-height:25px}.tray-autostart{display:flex;align-items:center;gap:8px;margin-right:auto;padding:0;border:0;background:transparent;color:var(--glass-muted);font:inherit;font-size:11px;cursor:pointer}.tray-autostart i{position:relative;width:32px;height:18px;border-radius:10px;background:var(--glass-raised);border:1px solid var(--glass-edge)}.tray-autostart i:after{position:absolute;top:2px;left:2px;width:12px;height:12px;border-radius:50%;background:#fff;content:"";transition:transform .15s}.tray-autostart[aria-checked="true"] i{background:#3984ed}.tray-autostart[aria-checked="true"] i:after{transform:translateX(14px)}.tray-version,.tray-quit{color:var(--glass-muted);font-size:10px}.tray-quit{padding:4px 2px;border:0;background:transparent;cursor:pointer}.tray-feedback{position:absolute;right:14px;bottom:40px;left:14px;margin:0;padding:7px 9px;border:1px solid var(--glass-edge);border-radius:9px;background:var(--glass-bg);color:var(--glass-text);font-size:10px;opacity:0;pointer-events:none;transition:opacity .15s}.tray-feedback:not(:empty){opacity:1}.tray-panel button:focus-visible{outline:2px solid #82b9ff;outline-offset:2px}
"#;

const TRAY_SCRIPT: &str = r#"<script>
(()=>{"use strict";const feedback=document.querySelector("[data-tray-feedback]");let feedbackTimer;function message(text){feedback.textContent=text;clearTimeout(feedbackTimer);feedbackTimer=setTimeout(()=>feedback.textContent="",2600)}function send(command){if(!window.ipc?.postMessage){message("Desktop controls are unavailable.");return}window.ipc.postMessage(command)}
const formatNumber=value=>new Intl.NumberFormat().format(Number(value)||0);
async function refresh(){try{const response=await fetch("/api/desktop/summary",{cache:"no-store"});if(!response.ok)throw new Error(`Usage summary unavailable (${response.status}).`);const summary=await response.json();document.querySelector("[data-server-status]").textContent="Running";document.querySelector(".tray-status").classList.remove("offline");document.querySelector("[data-requests-today]").textContent=formatNumber(summary.requestsToday);document.querySelector("[data-tokens-today]").textContent=formatNumber(summary.tokensToday);document.querySelector("[data-success-rate]").textContent=`${Number(summary.successRate)||0}% success`;document.querySelector("[data-last-model]").textContent=summary.lastModel||"No requests yet";const values=Array.isArray(summary.hourlyRequests)?summary.hourlyRequests:[];const max=Math.max(1,...values);document.querySelector("[data-request-bars]").innerHTML=values.map((value,index)=>`<i title="${String(index).padStart(2,"0")}:00 · ${formatNumber(value)} requests" style="height:${Math.max(3,Number(value)/max*100)}%"></i>`).join("")}catch(error){console.error("Could not refresh the ExoLlmAI tray summary",error);document.querySelector("[data-server-status]").textContent="Unavailable";document.querySelector(".tray-status").classList.add("offline");message(error instanceof Error?error.message:"Could not load gateway status.")}}
async function copy(text){try{await navigator.clipboard.writeText(text);message("Copied to clipboard.")}catch(error){console.error("Could not copy to clipboard",error);message("Clipboard access failed. Check this app's clipboard permission.")}}
document.querySelector("[data-open-dashboard]").addEventListener("click",()=>send("open-dashboard"));
document.querySelector("[data-dismiss-panel]").addEventListener("click",()=>send("hide-panel"));
document.querySelector("[data-quit]").addEventListener("click",()=>send("quit"));
document.querySelector("[data-copy-openai]").addEventListener("click",()=>copy("http://127.0.0.1:20087/v1"));
document.querySelector("[data-copy-claude]").addEventListener("click",()=>copy("http://127.0.0.1:20087/v1"));
document.querySelector("[data-copy-key]").addEventListener("click",async()=>{try{const response=await fetch("/api/settings/api-key",{cache:"no-store"});if(!response.ok)throw new Error(`Could not load the API key (${response.status}).`);const result=await response.json();if(!result.apiKey)throw new Error("No unified API key is configured.");await copy(result.apiKey)}catch(error){console.error("Could not copy ExoLlmAI API key",error);message(error instanceof Error?error.message:"Could not copy API key.")}});
const autostart=document.querySelector("[data-autostart]");autostart.addEventListener("click",()=>send(`autostart:${autostart.getAttribute("aria-checked")!=="true"}`));
window.__exollmaiSetAutostart=enabled=>autostart.setAttribute("aria-checked",String(!!enabled));
window.__exollmaiAutostartResult=(enabled,error)=>{if(error){message(error);return}window.__exollmaiSetAutostart(enabled);message(enabled?"Start at login enabled.":"Start at login disabled.")};
refresh();setInterval(refresh,30000);send("autostart-status")
})();</script>"#;

const APP_SCRIPT: &str = r##"<script>
(()=>{"use strict";let navigating=false;const appMain=()=>document.querySelector(".app-main");function showError(message){const main=appMain();if(!main)return;let notice=main.querySelector("[data-async-error]");if(!notice){notice=document.createElement("p");notice.className="error-notice";notice.dataset.asyncError="";main.prepend(notice)}notice.textContent=message}
let wallpaperDbPromise=null,wallpaperObjectUrl=null,wallpaperGeneration=0,wallpaperSource="/assets/wallpaper/default.jpg?v=20261218";
function openWallpaperDb(){if(!window.indexedDB)return Promise.reject(new Error("This browser does not support local wallpaper storage."));if(wallpaperDbPromise)return wallpaperDbPromise;wallpaperDbPromise=new Promise((resolve,reject)=>{const request=indexedDB.open("exollmai-appearance",1);request.onupgradeneeded=()=>request.result.createObjectStore("wallpapers");request.onsuccess=()=>resolve(request.result);request.onerror=()=>{wallpaperDbPromise=null;reject(request.error||new Error("Could not open wallpaper storage."))}});return wallpaperDbPromise}
async function getSavedWallpaper(){const db=await openWallpaperDb();return await new Promise((resolve,reject)=>{const request=db.transaction("wallpapers","readonly").objectStore("wallpapers").get("current");request.onsuccess=()=>resolve(request.result||null);request.onerror=()=>reject(request.error||new Error("Could not read the saved wallpaper."))})}
async function saveWallpaper(file){const db=await openWallpaperDb();return await new Promise((resolve,reject)=>{const transaction=db.transaction("wallpapers","readwrite");transaction.objectStore("wallpapers").put({blob:file,type:file.type,name:file.name||"workspace-wallpaper.gif"},"current");transaction.oncomplete=()=>resolve();transaction.onerror=()=>reject(transaction.error||new Error("Could not save the wallpaper."));transaction.onabort=()=>reject(transaction.error||new Error("Wallpaper storage was interrupted."))})}
async function clearSavedWallpaper(){const response=await fetch("/api/wallpaper/custom",{method:"DELETE"});if(!response.ok){const result=await response.json().catch(()=>null);throw new Error(result?.error?.message||`Could not remove the saved GIF (${response.status}).`)}const db=await openWallpaperDb();return await new Promise((resolve,reject)=>{const transaction=db.transaction("wallpapers","readwrite");transaction.objectStore("wallpapers").delete("current");transaction.oncomplete=()=>resolve();transaction.onerror=()=>reject(transaction.error||new Error("Could not clear the saved wallpaper."));transaction.onabort=()=>reject(transaction.error||new Error("Clearing the saved wallpaper was interrupted."))})}
function setWallpaperStatus(message,error=false){document.querySelectorAll("[data-wallpaper-status]").forEach(status=>{status.textContent=message;status.classList.toggle("error",error)})}
async function loadAppWallpaper(){const response=await fetch("/assets/wallpaper/custom.gif");if(response.status===404)return null;if(!response.ok)throw new Error(`Could not load the saved GIF (${response.status}).`);const blob=await response.blob();if(blob.type!=="image/gif"||blob.size===0)throw new Error("The saved wallpaper GIF is invalid.");const file=new File([blob],"workspace-wallpaper.gif",{type:"image/gif"});try{await saveWallpaper(file)}catch(error){console.warn("Could not cache the app wallpaper in this browser",error)}return{blob:file,type:file.type,name:file.name}}
function updateWallpaperHelp(){const message="Choose an image or MP4/WebM video. Videos convert to looping GIFs using the first 20 seconds at normal speed; GIFs are saved in the app folder and this browser.";document.querySelectorAll(".wallpaper-settings>div p,.wallpaper-section .settings-section-heading p").forEach(text=>{text.textContent=message});document.querySelectorAll('label[for="wallpaper-file"],label[for="playground-wallpaper-file"]').forEach(label=>{label.textContent="Choose image or video"})}
function updateWallpaperPreviews(){document.querySelectorAll(".wallpaper-preview").forEach(preview=>{preview.style.backgroundImage=`url("${wallpaperSource}")`;preview.querySelector("video")?.remove()})}
async function applyWallpaper(){const generation=++wallpaperGeneration;let layer=document.querySelector(".workspace-wallpaper-layer");if(!layer){layer=document.createElement("div");layer.className="workspace-wallpaper-layer";layer.setAttribute("aria-hidden","true");document.body.prepend(layer)}let saved=null,legacy=null;try{saved=await getSavedWallpaper()}catch(error){console.error("Could not read saved wallpaper",error);setWallpaperStatus("Could not load the saved wallpaper.",true)}try{legacy=localStorage.getItem("exollmai-wallpaper")}catch(error){console.error("Could not read legacy wallpaper",error)}if(!saved&&!legacy){try{saved=await loadAppWallpaper()}catch(error){console.error("Could not restore the app wallpaper",error);setWallpaperStatus("Could not load the saved app wallpaper.",true)}}if(generation!==wallpaperGeneration)return;updateWallpaperHelp();const blob=saved?.blob instanceof Blob?saved.blob:null;const oldVideo=!!blob&&blob.type.startsWith("video/");const source=blob&&!oldVideo?URL.createObjectURL(blob):legacy||"/assets/wallpaper/default.jpg?v=20261218";if(wallpaperObjectUrl)URL.revokeObjectURL(wallpaperObjectUrl);wallpaperObjectUrl=blob&&!oldVideo?source:null;wallpaperSource=source;layer.style.backgroundImage=`url("${source}")`;layer.querySelector("video")?.remove();updateWallpaperPreviews();if(oldVideo)setWallpaperStatus("Re-select your saved video to convert it to a GIF.",true);else if(!saved&&!legacy)setWallpaperStatus("Official landscape wallpaper is active.");else setWallpaperStatus("Custom wallpaper is active.") }
async function uploadWallpaper(file){const imageTypes=["image/jpeg","image/png","image/gif","image/webp","image/avif","image/bmp"];const videoType=file.type==="video/mp4"||file.type==="video/webm";if(!imageTypes.includes(file.type)&&!videoType)throw new Error("Choose a JPG, PNG, GIF, WebP, AVIF, BMP, MP4, or WebM file.");if(file.size>50*1024*1024)throw new Error("Files must be 50 MB or smaller.");const previewUrl=URL.createObjectURL(file);try{if(videoType){setWallpaperStatus("Converting the first 20 seconds to a GIF at normal speed…");const form=new FormData();form.append("video",file,file.name);const response=await fetch("/api/wallpaper/convert",{method:"POST",body:form});if(!response.ok){const result=await response.json().catch(()=>null);throw new Error(result?.error?.message||`Video conversion failed (${response.status}).`)}const gif=await response.blob();if(gif.type!=="image/gif"||gif.size===0)throw new Error("The converter returned an invalid GIF.");await saveWallpaper(new File([gif],"workspace-wallpaper.gif",{type:"image/gif"}))}else{await new Promise((resolve,reject)=>{const image=new Image();image.onload=()=>image.naturalWidth&&image.naturalHeight?resolve():reject(new Error("Image has invalid dimensions."));image.onerror=()=>reject(new Error("The browser could not decode this image."));image.src=previewUrl});await saveWallpaper(file)}localStorage.removeItem("exollmai-wallpaper");await applyWallpaper();setWallpaperStatus(videoType?"Video converted to a looping GIF and saved in this browser and app folder.":"Wallpaper saved in this browser.")}finally{URL.revokeObjectURL(previewUrl)}}
document.addEventListener("change",async event=>{const picker=event.target;if(!(picker instanceof HTMLInputElement)||!picker.matches("[data-wallpaper-picker]"))return;event.stopImmediatePropagation();const file=picker.files?.[0];if(!file)return;picker.disabled=true;try{await uploadWallpaper(file)}catch(error){const message=error instanceof Error?error.message:"Could not save this wallpaper.";console.error("Custom wallpaper could not be applied",error);setWallpaperStatus(message,true);showError(message)}finally{picker.disabled=false;picker.value=""}},true);
document.addEventListener("click",async event=>{const button=event.target.closest("[data-clear-wallpaper]");if(!button)return;event.stopImmediatePropagation();try{await clearSavedWallpaper();localStorage.removeItem("exollmai-wallpaper");await applyWallpaper();setWallpaperStatus("Official landscape wallpaper restored.")}catch(error){console.error("Could not restore the default wallpaper",error);setWallpaperStatus("Could not restore the official wallpaper.",true);showError("Could not restore the official wallpaper in this browser.")}},true);
function filterModels(){const input=document.querySelector(".model-search-input");if(!input)return;const query=input.value.trim().toLocaleLowerCase();let shown=0;document.querySelectorAll("[data-provider-group]").forEach(group=>{let groupShown=0;group.querySelectorAll("[data-model-row]").forEach(row=>{const match=!query||row.dataset.search.toLocaleLowerCase().includes(query);row.hidden=!match;if(match){shown++;groupShown++}});group.hidden=groupShown===0;if(query&&groupShown)group.open=true;if(!query)group.open=false});const count=document.querySelector("[data-model-result-count]");if(count)count.textContent=`Showing ${shown} ${document.querySelector(".models-page h1")?.textContent?.toLocaleLowerCase()||"models"} across ${[...document.querySelectorAll("[data-provider-group]")].filter(group=>!group.hidden).length} providers`}
let pickerCatalogNode=null,pickerCatalog=[],pickerFilterTimer=0;
function filterPicker(){const input=document.querySelector("[data-picker-search-input]");const pop=document.querySelector("[data-model-picker-popover]");if(!input||!pop)return;const node=pop.querySelector("[data-picker-catalog]");if(node!==pickerCatalogNode){pickerCatalogNode=node;pickerCatalog=JSON.parse(node?.textContent||"[]")}const query=input.value.trim().toLocaleLowerCase();const selected=document.querySelector(".picker-provider.selected")?.dataset.pickerProvider||"auto";const searching=!!query;const matches=pickerCatalog.filter(item=>(!query||item.search.includes(query))&&(searching||selected==="auto"||item.platform===selected));const matchingPlatforms=new Set(matches.map(item=>item.platform));const list=pop.querySelector("[data-picker-model-list]");const fragment=document.createDocumentFragment();for(const item of matches.slice(0,100)){const button=document.createElement("button");button.type="button";button.className="picker-model";button.dataset.pickerModel=item.value;button.dataset.pickerSearch=item.search;const icon=document.createElement("img");icon.src=item.icon;icon.alt="";icon.loading="lazy";const label=document.createElement("span");label.textContent=item.label;const provider=document.createElement("small");provider.textContent=item.provider;button.append(icon,label,provider);fragment.append(button)}list.replaceChildren(fragment);const count=pop.querySelector("[data-picker-result-count]");if(count)count.textContent=matches.length>100?`Showing 100 of ${matches.length}. Search to narrow the list.`:`${matches.length} models`;document.querySelectorAll("[data-picker-provider]").forEach(button=>{const platform=button.dataset.pickerProvider;const match=!searching||platform==="auto"||button.dataset.pickerProviderSearch.toLocaleLowerCase().includes(query)||matchingPlatforms.has(platform);button.hidden=!match;button.classList.toggle("selected",platform===selected)});const auto=pop.querySelector(".auto-model");if(auto)auto.hidden=!!query&&!auto.dataset.pickerSearch.includes(query)}
function schedulePickerFilter(){clearTimeout(pickerFilterTimer);pickerFilterTimer=setTimeout(filterPicker,80)}
async function updateFromResponse(response,html,push,preserveModelState=false){const parsed=new DOMParser().parseFromString(html,"text/html");const newMain=parsed.querySelector(".app-main");const oldMain=appMain();if(!response.ok||!newMain||!oldMain)throw new Error(`Unexpected dashboard response (${response.status})`);const scrollY=window.scrollY;const currentUrl=new URL(location.href);const oldSearch=document.querySelector(".model-search-input");const searchQuery=oldSearch?.value||"";const openGroups=new Set([...document.querySelectorAll("[data-provider-group][open]")].map(group=>group.dataset.providerGroup));const side=parsed.querySelector(".sidebar");const currentSide=document.querySelector(".sidebar");if(side&&currentSide)currentSide.replaceWith(side);oldMain.replaceWith(newMain);document.title=parsed.title;document.documentElement.dataset.theme=parsed.documentElement.dataset.theme||"dark";const responseUrl=new URL(response.url||location.href,location.href);const nextUrl=responseUrl.pathname==="/ui/playground/chat"?currentUrl:responseUrl;const sameModelPage=preserveModelState&&currentUrl.pathname===nextUrl.pathname&&currentUrl.pathname.startsWith("/models/")&&!!newMain.querySelector(".model-search-input");if(sameModelPage){if(searchQuery)nextUrl.searchParams.set("q",searchQuery);else nextUrl.searchParams.delete("q");newMain.querySelector(".model-search-input").value=searchQuery}if(push)history.pushState({dashboard:true},"",nextUrl);updateWallpaperPreviews();filterModels();filterPicker();applySettingsRail();if(newMain.querySelector("[data-conversation-select]")){const historyText=newMain.querySelector('#playground-form [name="history"]')?.value||"[]";const hasMessages=JSON.parse(historyText).length>0;if(push&&hasMessages)await saveConversation(true);else await loadConversations();syncConversationControls()}if(sameModelPage&&!searchQuery)document.querySelectorAll("[data-provider-group]").forEach(group=>group.open=openGroups.has(group.dataset.providerGroup));window.scrollTo(0,scrollY)}
async function navigate(url,push=true){if(navigating)return;navigating=true;try{const response=await fetch(url,{headers:{"X-Requested-With":"ExoLlmAI"}});const html=await response.text();await updateFromResponse(response,html,push)}catch(error){console.error("Dashboard navigation failed",error);location.assign(url)}finally{navigating=false}}
document.addEventListener("click",event=>{const anchor=event.target.closest("a");if(anchor&&!event.defaultPrevented&&!event.ctrlKey&&!event.metaKey&&!event.shiftKey&&!event.altKey&&!anchor.target&&!anchor.hasAttribute("download")){const url=new URL(anchor.href,location.href);if(url.origin===location.origin&&!url.pathname.startsWith("/api/")&&!url.pathname.startsWith("/v1/")&&!url.pathname.startsWith("/assets/")&&!url.pathname.startsWith("/legacy")&&(url.pathname!==location.pathname||url.search!==location.search)){event.preventDefault();navigate(url.href);return}}const open=event.target.closest("[data-open-key-dialog]");if(open){document.querySelector("#key-dialog")?.showModal();return}if(event.target.closest("[data-close-key-dialog]")){document.querySelector("#key-dialog")?.close();return}const pickerToggle=event.target.closest("[data-model-picker-toggle]");if(pickerToggle){const pop=document.querySelector("[data-model-picker-popover]");pop.hidden=!pop.hidden;pickerToggle.setAttribute("aria-expanded",String(!pop.hidden));if(!pop.hidden){const search=pop.querySelector("[data-picker-search-input]");search.value="";filterPicker();search.focus()}return}const provider=event.target.closest("[data-picker-provider]");if(provider){document.querySelectorAll("[data-picker-provider]").forEach(item=>item.classList.toggle("selected",item===provider));filterPicker();if(provider.dataset.pickerProvider==="auto")chooseModel("auto","Auto · Router","/assets/icons/providers/provider.png");return}const choice=event.target.closest("[data-picker-model]");if(choice){chooseModel(choice.dataset.pickerModel,choice.querySelector("span")?.textContent||choice.textContent.trim(),choice.querySelector("img")?.src||choice.closest("[data-picker-model-group]")?.querySelector("header img")?.src||"/assets/icons/providers/provider.png");return}const tab=event.target.closest("[data-key-tab]");if(tab){document.querySelectorAll("[data-key-tab]").forEach(item=>{const active=item===tab;item.classList.toggle("selected",active);item.setAttribute("aria-selected",String(active))});document.querySelectorAll("[data-key-panel]").forEach(panel=>panel.hidden=panel.dataset.keyPanel!==tab.dataset.keyTab);return}if(!event.target.closest(".model-picker")){const pop=document.querySelector("[data-model-picker-popover]");if(pop)pop.hidden=true}});
document.addEventListener("click",event=>{if(!event.target.closest(".model-picker"))document.querySelector("[data-model-picker-toggle]")?.setAttribute("aria-expanded","false")});
function chooseModel(value,label,icon){const hidden=document.querySelector("[data-playground-model]");if(!hidden)return;hidden.value=value;document.querySelector("[data-playground-model-label]").textContent=label;document.querySelector(".model-picker-trigger img").src=icon;const platform=value==="auto"?"auto":value.split("/",1)[0];document.querySelectorAll("[data-picker-provider]").forEach(item=>item.classList.toggle("selected",item.dataset.pickerProvider===platform));filterPicker();document.querySelector("[data-model-picker-popover]").hidden=true;document.querySelector("[data-model-picker-toggle]").setAttribute("aria-expanded","false")}
function updateSettingsRail(rail,collapsed){rail.classList.toggle("collapsed",collapsed);rail.closest(".playground-page")?.classList.toggle("settings-open",!collapsed);const mobile=window.matchMedia("(max-width:900px)").matches;document.querySelectorAll("[data-settings-toggle]").forEach(toggle=>{toggle.setAttribute("aria-expanded",String(!collapsed));toggle.setAttribute("aria-label",collapsed?"Open settings":"Close settings");const label=toggle.querySelector("[data-settings-label]");if(label)label.textContent=collapsed?"Settings":"Close settings";else toggle.textContent=collapsed?"«":mobile?"×":"»"})}
function applySettingsRail(){const rail=document.querySelector("[data-settings-rail]");if(!rail)return;const mobile=window.matchMedia("(max-width:900px)").matches;let collapsed=mobile;if(!mobile){try{const preference=localStorage.getItem("playground.settingsOpen");if(preference!==null)collapsed=preference==="false"}catch(error){console.warn("Could not read Playground settings state",error)}}updateSettingsRail(rail,collapsed)}
document.addEventListener("click",event=>{const rail=document.querySelector("[data-settings-rail]");if(!rail)return;if(event.target.closest("[data-settings-backdrop]")){updateSettingsRail(rail,true);return}const toggle=event.target.closest("[data-settings-toggle]");if(!toggle)return;const collapsed=!rail.classList.contains("collapsed");updateSettingsRail(rail,collapsed);if(!window.matchMedia("(max-width:900px)").matches){try{localStorage.setItem("playground.settingsOpen",String(!collapsed))}catch(error){console.warn("Could not save Playground settings state",error)}}});
function conversationStatus(message,error=false){const status=document.querySelector("[data-conversation-status]");if(!status)return;status.textContent=message;status.classList.toggle("error",error)}
function syncConversationControls(){const form=document.querySelector("#playground-form");if(!form)return;const id=form.querySelector('[name="conversation_id"]')?.value||"";const history=form.querySelector('[name="history"]')?.value||"[]";const save=document.querySelector("[data-save-conversation]");const remove=document.querySelector("[data-delete-conversation]");if(save){save.textContent=id?"Save changes":"Save conversation";save.disabled=!JSON.parse(history).length}if(remove)remove.hidden=!id}
async function loadConversations(){const select=document.querySelector("[data-conversation-select]");if(!select)return;const selected=document.querySelector('#playground-form [name="conversation_id"]')?.value||"";try{const response=await fetch("/api/conversations");const items=await response.json();if(!response.ok||!Array.isArray(items))throw new Error(items?.error?.message||`Could not load saved conversations (${response.status})`);const placeholder=document.createElement("option");placeholder.value="";placeholder.textContent="Select a conversation";const options=items.map(item=>{const option=document.createElement("option");option.value=String(item.id);option.textContent=`${item.title||"Untitled conversation"} · ${item.messageCount} messages`;return option});select.replaceChildren(placeholder,...options);select.value=selected;syncConversationControls()}catch(error){console.error("Could not load saved conversations",error);conversationStatus("Saved conversations could not be loaded.",true)}}
function conversationPayload(){const form=document.querySelector("#playground-form");if(!form)throw new Error("Chat form is not available");const history=JSON.parse(form.querySelector('[name="history"]')?.value||"[]");const firstUser=history.find(message=>message.role==="user")?.content||"New conversation";const title=Array.from(firstUser).slice(0,72).join("");return{form,history,payload:{title,messages:history,model:form.querySelector("[data-playground-model]")?.value||"auto",systemPrompt:document.querySelector('[name="system_prompt"]')?.value||""}}}
async function saveConversation(quiet=false){try{const{form,history,payload}=conversationPayload();if(!history.length){conversationStatus("Send a message before saving.");return}const id=form.querySelector('[name="conversation_id"]')?.value||"";const response=await fetch(id?`/api/conversations/${encodeURIComponent(id)}`:"/api/conversations",{method:id?"PUT":"POST",headers:{"Content-Type":"application/json"},body:JSON.stringify(payload)});const result=await response.json();if(!response.ok)throw new Error(result?.error?.message||`Save failed (${response.status})`);form.querySelector('[name="conversation_id"]').value=String(result.id);await loadConversations();conversationStatus(quiet?"Saved automatically":"Conversation saved");syncConversationControls()}catch(error){console.error("Conversation save failed",error);conversationStatus("Could not save conversation. Please try again.",true)}}
async function loadSavedConversation(id){try{const currentId=document.querySelector('#playground-form [name="conversation_id"]')?.value||"";const currentHistory=JSON.parse(document.querySelector('#playground-form [name="history"]')?.value||"[]");if(currentHistory.length&&!currentId&&!window.confirm("Discard this unsaved conversation and open a saved one?")){document.querySelector("[data-conversation-select]").value="";return}const response=await fetch(`/api/conversations/${encodeURIComponent(id)}`);const conversation=await response.json();if(!response.ok)throw new Error(conversation?.error?.message||`Could not open conversation (${response.status})`);const form=document.querySelector("#playground-form");const params=new URLSearchParams();for(const[key,value]of new FormData(form)){if(typeof value==="string")params.append(key,value)}params.set("message","");params.set("history",JSON.stringify(conversation.messages||[]));params.set("conversation_id",String(conversation.id));params.set("model",conversation.model||"auto");params.set("system_prompt",conversation.systemPrompt||"");const page=await fetch(form.action,{method:"POST",headers:{"Content-Type":"application/x-www-form-urlencoded;charset=UTF-8","X-Requested-With":"ExoLlmAI"},body:params.toString()});const html=await page.text();await updateFromResponse(page,html,false,true);conversationStatus(`Opened “${conversation.title||"Untitled conversation"}”`)}catch(error){console.error("Could not open conversation",error);conversationStatus("Could not open that conversation.",true);loadConversations()}}
function startNewConversation(){const form=document.querySelector("#playground-form");if(!form)return;const id=form.querySelector('[name="conversation_id"]')?.value||"";const history=JSON.parse(form.querySelector('[name="history"]')?.value||"[]");const draft=form.querySelector('[name="message"]')?.value||"";if(!id&&(history.length||draft.trim())&&!window.confirm("Discard this unsaved conversation?"))return;form.querySelector('[name="history"]').value="[]";form.querySelector('[name="conversation_id"]').value="";form.querySelector('[name="message"]').value="";const messages=document.querySelector(".messages");if(messages){const empty=document.createElement("div");empty.className="empty-chat";const title=document.createElement("h1");title.textContent="New conversation";const hint=document.createElement("p");hint.textContent="Your chat is ready. Send a message to begin.";empty.append(title,hint);messages.replaceChildren(empty)}const select=document.querySelector("[data-conversation-select]");if(select)select.value="";conversationStatus("New conversation");syncConversationControls()}
async function deleteConversation(){const form=document.querySelector("#playground-form");const id=form?.querySelector('[name="conversation_id"]')?.value||"";if(!id||!window.confirm("Delete this saved conversation? This cannot be undone."))return;try{const response=await fetch(`/api/conversations/${encodeURIComponent(id)}`,{method:"DELETE"});const result=await response.json();if(!response.ok)throw new Error(result?.error?.message||`Delete failed (${response.status})`);startNewConversation();await loadConversations();conversationStatus("Conversation deleted")}catch(error){console.error("Conversation deletion failed",error);conversationStatus("Could not delete conversation. Please try again.",true)}}
document.addEventListener("click",event=>{if(event.target.closest("[data-save-conversation]"))saveConversation();else if(event.target.closest("[data-new-conversation]"))startNewConversation();else if(event.target.closest("[data-delete-conversation]"))deleteConversation()});
document.addEventListener("change",event=>{if(event.target.matches("[data-conversation-select]")&&event.target.value)loadSavedConversation(event.target.value)});
function updateSamplingRow(control){const row=control.closest(".sampling-row");if(!row)return;const toggle=row.querySelector("[data-sampling-toggle]");const output=row.querySelector("output");if(!toggle||!output)return;control.disabled=!toggle.checked;output.textContent=toggle.checked?(control.name==="temperature"?Number(control.value).toFixed(1):control.name==="top_p"?Number(control.value).toFixed(2):control.value):"Default"}
document.addEventListener("change",event=>{if(event.target.matches("[data-sampling-toggle]")){const row=event.target.closest(".sampling-row");const control=row?.querySelector("[data-sampling-control]");if(control)updateSamplingRow(control)}else if(event.target.matches("[data-sampling-control]"))updateSamplingRow(event.target)});
document.addEventListener("input",event=>{if(event.target.matches("[data-sampling-control]")){const control=event.target;const row=control.closest(".sampling-row");const output=row?.querySelector("output");const toggle=row?.querySelector("[data-sampling-toggle]");if(output&&toggle)output.textContent=toggle.checked?(control.name==="temperature"?Number(control.value).toFixed(1):control.name==="top_p"?Number(control.value).toFixed(2):control.value):"Default"}});
document.addEventListener("formdata",event=>{if(event.target instanceof HTMLFormElement&&event.target.id==="playground-form"){document.querySelectorAll('[form="playground-form"][data-sampling-control]').forEach(control=>event.formData.set(control.name,control.value))}});
document.addEventListener("input",event=>{if(event.target.matches(".model-search-input"))filterModels();if(event.target.matches("[data-picker-search-input]"))schedulePickerFilter();if(event.target.matches(".provider-filter-input")){const select=event.target.parentElement.querySelector("select");const query=event.target.value.toLocaleLowerCase();[...select.options].forEach((option,index)=>{option.hidden=index>0&&!option.textContent.toLocaleLowerCase().includes(query)})}});
function appendPendingTurn(message){const messages=document.querySelector(".messages");if(!messages)return null;messages.querySelector(".empty-chat")?.remove();const user=document.createElement("article");user.className="message user message-pending";const text=document.createElement("p");text.textContent=message;user.append(text);messages.append(user);const assistant=document.createElement("article");assistant.className="message assistant message-pending";const typing=document.createElement("div");typing.className="assistant-typing";typing.setAttribute("role","status");typing.setAttribute("aria-label","Waiting for a model response");for(let i=0;i<3;i++)typing.append(document.createElement("span"));assistant.append(typing);const meta=document.createElement("div");meta.className="message-meta";const label=document.createElement("span");label.textContent=document.querySelector("[data-playground-model]")?.value==="auto"?"Finding an available model…":"Waiting for the provider…";meta.append(label);assistant.append(meta);messages.append(assistant);messages.scrollTop=messages.scrollHeight;return assistant}
document.addEventListener("submit",async event=>{const form=event.target;if(!(form instanceof HTMLFormElement)||form.id!=="playground-form"||form.method.toUpperCase()!=="POST")return;event.preventDefault();const submitter=event.submitter;const params=new URLSearchParams();for(const [key,value]of new FormData(form,submitter)){if(typeof value==="string")params.append(key,value)}const message=params.get("message")?.trim()||"";if(!message)return;const pending=appendPendingTurn(message);const messageInput=form.querySelector('[name="message"]');if(messageInput)messageInput.value="";const buttons=[...form.querySelectorAll("button")];const status=form.querySelector("[data-submit-status]");const originalStatus=status?.textContent;buttons.forEach(button=>button.disabled=true);form.setAttribute("aria-busy","true");if(status)status.textContent="";try{const response=await fetch(form.action,{method:"POST",headers:{"Content-Type":"application/x-www-form-urlencoded;charset=UTF-8","X-Requested-With":"ExoLlmAI"},body:params.toString()});const html=await response.text();await updateFromResponse(response,html,true,true)}catch(error){console.error("Dashboard action failed",error);pending?.remove();if(messageInput&&!messageInput.value)messageInput.value=message;showError("That action could not be completed. Check your connection and try again.");buttons.forEach(button=>button.disabled=false);form.removeAttribute("aria-busy");if(status)status.textContent=originalStatus||""}});
document.addEventListener("keydown",event=>{const input=event.target;if(input instanceof HTMLTextAreaElement&&input.id==="chat-message"&&event.key==="Enter"&&!event.shiftKey&&!event.isComposing){event.preventDefault();input.form?.requestSubmit();return}if(event.key==="Escape"){const dialog=document.querySelector("#key-dialog");if(dialog?.open)dialog.close();const pop=document.querySelector("[data-model-picker-popover]");if(pop&&!pop.hidden){pop.hidden=true;document.querySelector("[data-model-picker-toggle]")?.setAttribute("aria-expanded","false");document.querySelector("[data-model-picker-toggle]")?.focus()}}});
window.addEventListener("popstate",()=>navigate(location.href,false));applyWallpaper();filterModels();filterPicker();applySettingsRail();loadConversations();syncConversationControls()})();
</script>"##;

pub fn rss_kb() -> u64 {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_to_string("/proc/self/status")
            .ok()
            .and_then(|status| {
                status.lines().find_map(|line| {
                    line.strip_prefix("VmRSS:")
                        .and_then(|value| value.split_whitespace().next())
                        .and_then(|value| value.parse().ok())
                })
            })
            .unwrap_or(0)
    }
    #[cfg(not(target_os = "linux"))]
    {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::{
        MAX_PLAYGROUND_HISTORY_BYTES, bound_playground_history, custom_favicon_host,
        favicon_domain_candidates, key_provider_icon_slug, key_provider_icon_url, model_icon_brand,
        model_icon_url, playground_sampling_params, provider_icon_slug, provider_icon_url,
        render_playground_transcript,
    };
    use serde_json::json;
    use std::collections::HashMap;

    #[test]
    fn playground_history_is_bounded_without_dropping_the_latest_turn() {
        let mut history = vec![
            json!({"role":"assistant","content":"old".repeat(30_000)}),
            json!({"role":"user","content":"question".repeat(5_000)}),
            json!({"role":"assistant","content":"answer".repeat(5_000)}),
        ];
        bound_playground_history(&mut history);

        assert_eq!(history.len(), 2);
        assert_eq!(history[0]["role"], "user");
        assert_eq!(history[1]["role"], "assistant");
        let content_bytes = history
            .iter()
            .map(|message| message["content"].as_str().unwrap().len())
            .sum::<usize>();
        assert!(content_bytes <= MAX_PLAYGROUND_HISTORY_BYTES);
    }

    #[test]
    fn oversized_playground_prompts_keep_a_utf8_safe_tail() {
        let mut history = vec![
            json!({"role":"user","content":format!("{}{}", "x".repeat(100_000), "最後")}),
            json!({"role":"assistant","content":"response"}),
        ];
        bound_playground_history(&mut history);

        assert!(history[0]["content"].as_str().unwrap().ends_with("最後"));
        assert!(history[1]["content"].as_str().unwrap().is_empty());
        assert!(
            history
                .iter()
                .map(|message| message["content"].as_str().unwrap().len())
                .sum::<usize>()
                <= MAX_PLAYGROUND_HISTORY_BYTES
        );
    }

    #[test]
    fn playground_sampling_sends_only_enabled_controls_and_accepts_zero() {
        let form = HashMap::from([
            ("temperature_enabled".into(), "true".into()),
            ("temperature".into(), "0".into()),
            ("top_p".into(), "0.7".into()),
            ("max_tokens".into(), "2048".into()),
        ]);
        let params = playground_sampling_params(&form).unwrap();
        assert_eq!(
            params,
            serde_json::json!({"temperature": 0.0})
                .as_object()
                .unwrap()
                .clone()
        );
    }

    #[test]
    fn playground_sampling_rejects_out_of_range_enabled_values() {
        let form = HashMap::from([
            ("top_p_enabled".into(), "true".into()),
            ("top_p".into(), "1.1".into()),
        ]);
        assert!(playground_sampling_params(&form).is_err());
    }

    #[test]
    fn playground_failures_are_exposed_as_alerts() {
        let history = json!([{"role":"assistant","content":"Request failed: no usable model"}]);
        let transcript = render_playground_transcript(&history.to_string());

        assert!(transcript.contains("class=\"message assistant error\""));
        assert!(transcript.contains("role=\"alert\""));
        assert!(transcript.contains("Request failed: no usable model"));
    }

    #[test]
    fn playground_hides_model_reasoning_and_places_sources_before_the_answer() {
        let history = json!([{
            "role": "assistant",
            "content": "The answer",
            "reasoning_content": "private model reasoning",
            "playground_search": {
                "results": [{"title": "Reference", "url": "https://example.com"}]
            }
        }]);
        let transcript = render_playground_transcript(&history.to_string());

        assert!(!transcript.contains("private model reasoning"));
        assert!(transcript.contains("<summary>Show sources</summary>"));
        assert!(
            transcript.find("message-trace").unwrap()
                < transcript.find("assistant-answer").unwrap()
        );
    }

    #[test]
    fn custom_provider_icons_use_per_key_favicons_and_reject_local_hosts() {
        assert_eq!(key_provider_icon_slug("custom", 42), "custom-42");
        assert_eq!(key_provider_icon_slug("cheapllm", 42), "cheapllm");
        assert_eq!(provider_icon_slug("waterfall"), "varosity");
        assert_eq!(
            provider_icon_url("cheapllm"),
            "/assets/icons/providers/cheapllm.png?v=providers-20261213"
        );
        assert_eq!(
            key_provider_icon_url("custom", 42),
            "/assets/icons/providers/custom-42.png?v=providers-20261213"
        );
        assert_eq!(
            custom_favicon_host("https://api.example.org/v1"),
            Some("api.example.org".into())
        );
        assert_eq!(custom_favicon_host("http://127.0.0.1:8080/v1"), None);
        assert_eq!(custom_favicon_host("http://localhost:8080/v1"), None);
        assert_eq!(custom_favicon_host("file:///etc/passwd"), None);
        assert_eq!(
            favicon_domain_candidates("api.gateway.example.org"),
            [
                "api.gateway.example.org",
                "gateway.example.org",
                "example.org"
            ]
        );
    }

    #[test]
    fn model_family_icons_match_namespaced_and_versioned_ids() {
        assert_eq!(
            model_icon_brand("deepseek-flash-v1024", "DeepSeek Flash").map(|brand| brand.slug),
            Some("deepseek")
        );
        assert_eq!(
            model_icon_brand("deepseek/deepseek-r1", "DeepSeek R1").map(|brand| brand.slug),
            Some("deepseek")
        );
        assert_eq!(
            model_icon_brand("ornith/ornith-v1", "Ornith V1").map(|brand| brand.slug),
            Some("ornith")
        );
        assert_eq!(
            model_icon_url("ornith-v1", "Ornith V1", "openrouter"),
            "/assets/icons/models/ornith.png"
        );
        assert_eq!(
            model_icon_brand("happywan", "HappyWan").map(|brand| brand.slug),
            Some("alibaba")
        );
        assert_eq!(
            model_icon_brand("muse-ember-1.1", "Muse Ember 1.1").map(|brand| brand.slug),
            Some("meta")
        );
        assert_eq!(
            model_icon_url("playai-tts", "PlayAI TTS", "groq"),
            "/assets/icons/models/playai.svg"
        );
        assert_eq!(
            model_icon_url("reve", "Reve", "openrouter"),
            "/assets/icons/models/reve.svg"
        );
        assert_eq!(
            model_icon_brand("openai/gpt-4o", "GPT-4o").map(|brand| brand.slug),
            Some("openai")
        );
        assert_eq!(
            model_icon_brand("tts-1", "TTS-1").map(|brand| brand.slug),
            Some("openai")
        );
        assert_eq!(
            model_icon_brand("playai-tts", "PlayAI TTS").map(|brand| brand.slug),
            Some("playai")
        );
        assert_eq!(
            model_icon_brand("universal-streaming", "Universal Streaming").map(|brand| brand.slug),
            Some("assemblyai")
        );
        assert_eq!(
            model_icon_brand("gen-4-aleph", "Gen-4 Aleph").map(|brand| brand.slug),
            Some("runway")
        );
        assert_eq!(
            model_icon_brand("embed-v5.0-fast", "Embed 5 Fast").map(|brand| brand.slug),
            Some("cohere")
        );
    }

    #[test]
    fn unknown_model_families_use_the_provider_icon() {
        assert_eq!(
            model_icon_url("custom-model-x", "Custom Model X", "groq"),
            "/assets/icons/providers/groq.png?v=providers-20261213"
        );
    }
}
