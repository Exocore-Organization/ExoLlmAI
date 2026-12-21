use crate::state::AppState;
use exollmapi_core::wire::{KeyStatus, Model};
use exollmapi_db::repository;
use exollmapi_providers::ProviderError;

/// Discover models for enabled keys whose platform has no usable catalog rows
/// yet. This is the safety net behind the Playground's auto-detection: a key
/// can be imported while model discovery is slow or temporarily failing, and a
/// provider can be added to the registry after the key was saved. Calling this
/// before a chat attempt re-runs discovery for exactly those gaps.
///
/// When `platform_filter` is set, only that platform is considered (used when
/// the Playground submits a "detect" option for a keyed provider).
pub async fn discover_missing_models(state: &AppState, platform_filter: Option<&str>) -> usize {
    let keys = state.db.list_keys().await.unwrap_or_default();
    let models = state.db.list_models().await.unwrap_or_default();
    let mut covered = models
        .iter()
        .filter(|m| m.enabled)
        .map(|m| m.platform.as_str().to_string())
        .collect::<std::collections::HashSet<_>>();
    let mut attempted = std::collections::HashSet::new();
    let mut saved = 0usize;

    for key in keys {
        if !key.enabled {
            continue;
        }
        let platform = key.platform.as_str().to_string();
        if let Some(filter) = platform_filter {
            if platform != filter {
                continue;
            }
        } else if covered.contains(&platform) {
            continue;
        }
        // One discovery attempt per platform per pass; multiple keys for the
        // same platform share the resulting catalog rows.
        if !attempted.insert(platform.clone()) {
            continue;
        }
        let (_, discovered) =
            check_and_discover_key(state, key.id, &platform, key.base_url.as_deref()).await;
        saved += discovered;
        if discovered > 0 {
            covered.insert(platform);
        }
    }
    saved
}

/// Validate a newly saved key and add its discovered text models to the local
/// catalog so they are available in the Playground immediately.
pub async fn check_and_discover_key(
    state: &AppState,
    key_id: i64,
    platform_name: &str,
    base_url: Option<&str>,
) -> (bool, usize) {
    let Some(provider) = state.providers.get(platform_name) else {
        return (false, 0);
    };
    let Ok(Some(secret)) = state.db.reveal_key(key_id).await else {
        return (false, 0);
    };

    let (valid, status, error, discovered) = match state
        .providers
        .list_models(provider, Some(&secret), base_url)
        .await
    {
        Ok(models) => (true, KeyStatus::Healthy, None, models),
        Err(error) => {
            let invalid = matches!(
                &error,
                ProviderError::Api {
                    status: 401 | 403,
                    ..
                }
            );
            (
                false,
                if invalid {
                    KeyStatus::Invalid
                } else {
                    KeyStatus::Unknown
                },
                Some(error.to_string()),
                Vec::new(),
            )
        }
    };
    let _ = repository::update_key_status(&state.db, key_id, status, error.as_deref()).await;

    let Some(platform) = exollmapi_core::platform::Platform::from_str(platform_name) else {
        return (valid, 0);
    };
    let mut saved = 0usize;
    for (index, model_id) in discovered.into_iter().take(300).enumerate() {
        let model = Model {
            id: 0,
            platform,
            display_name: model_id.clone(),
            model_id: model_id.clone(),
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
            supports_tools: false,
            source: Some("discovered".into()),
            key_id: Some(key_id),
            endpoint_scope: None,
        };
        if state.db.upsert_model(&model).await.is_ok() {
            saved += 1;
            if let Ok(Some(row)) = state.db.get_model(&model_id).await {
                let _ = sqlx::query(
                    "INSERT OR IGNORE INTO fallback_config(model_db_id,priority,enabled) VALUES(?,?,1)",
                )
                .bind(row.id)
                .bind(index as i64 + 1)
                .execute(state.db.pool())
                .await;
            }
        }
    }
    (valid, saved)
}
