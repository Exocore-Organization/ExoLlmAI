use crate::middleware;
use crate::routes;
use crate::state::AppState;
use axum::{Router, routing::get};
use tracing::info;

pub async fn create_app() -> Result<Router, exollmapi_core::Error> {
    let state = AppState::new().await?;
    create_app_with_state(state)
}

pub async fn create_app_with_config(
    config: exollmapi_core::Config,
) -> Result<Router, exollmapi_core::Error> {
    let state = AppState::new_with_config(config).await?;
    create_app_with_state(state)
}

pub fn create_app_with_state(state: AppState) -> Result<Router, exollmapi_core::Error> {
    let body_limit = state.config.server.body_limit_mb * 1024 * 1024;

    let app = Router::new()
        .route("/livez", get(livez))
        .route("/readyz", get(readyz))
        .merge(routes::router())
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            middleware::dashboard_session_auth,
        ))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            middleware::unified_api_auth,
        ))
        .layer(axum::middleware::from_fn(middleware::collapse_doubled_v1))
        .layer(axum::middleware::from_fn(middleware::allowed_hosts))
        .layer(axum::middleware::from_fn(middleware::per_ip_rate_limit))
        .layer(middleware::middleware_stack())
        .layer(middleware::cors_layer())
        .layer(middleware::body_limit_layer(body_limit))
        .layer(axum::middleware::from_fn(
            middleware::normalize_payload_too_large,
        ))
        .layer(axum::middleware::from_fn(
            middleware::normalize_server_errors,
        ))
        .layer(middleware::compression_layer())
        .layer(middleware::sensitive_headers_layer())
        .with_state(state);

    info!("Application created successfully");
    Ok(app)
}

pub async fn start_server(config: exollmapi_core::Config) -> Result<(), exollmapi_core::Error> {
    let app = create_app_with_config(config.clone()).await?;

    let addr = format!("{}:{}", config.server.host, config.server.port);
    let listener = tokio::net::TcpListener::bind(&addr).await?;

    info!("Server listening on {}", addr);
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .await?;
    Ok(())
}

async fn livez() -> &'static str {
    "ok"
}

async fn readyz() -> &'static str {
    "ok"
}
