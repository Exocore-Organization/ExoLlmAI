use crate::state::AppState;
use exollmapi_core::Error;

/// In-process reservation held while a request is being sent upstream. The
/// completed request is counted by the database trigger when it is logged.
pub struct BudgetReservation {
    key_id: i64,
    state: AppState,
    estimated_tokens: u64,
}

impl Drop for BudgetReservation {
    fn drop(&mut self) {
        let mut reservations = self.state.budget_reservations.lock();
        if let Some((requests, tokens)) = reservations.get_mut(&self.key_id) {
            *requests = requests.saturating_sub(1);
            *tokens = tokens.saturating_sub(self.estimated_tokens);
            if *requests == 0 && *tokens == 0 {
                reservations.remove(&self.key_id);
            }
        }
    }
}

pub async fn reserve(
    state: &AppState,
    key_id: i64,
    estimated_tokens: u64,
) -> Result<BudgetReservation, Error> {
    let row = exollmapi_db::repository::get_key_row(&state.db, key_id)
        .await
        .map_err(|e| Error::Internal(e.to_string()))?
        .ok_or_else(|| Error::NotFound(format!("API key {key_id}")))?;
    let usage = exollmapi_db::repository::key_monthly_usage(state.db.pool(), key_id)
        .await
        .map_err(|e| Error::Internal(e.to_string()))?
        .unwrap_or(exollmapi_db::schema::KeyMonthlyUsageRow {
            key_id,
            month: chrono::Utc::now().format("%Y-%m").to_string(),
            requests: 0,
            tokens: 0,
        });

    let mut reservations = state.budget_reservations.lock();
    let (reserved_requests, reserved_tokens) = reservations.entry(key_id).or_default();
    if row.monthly_request_cap > 0
        && usage.requests.saturating_add(*reserved_requests as i64) >= row.monthly_request_cap
    {
        return Err(Error::Quota(
            "monthly request cap reached for API key".into(),
        ));
    }
    if row.monthly_token_cap > 0
        && usage
            .tokens
            .saturating_add(*reserved_tokens as i64)
            .saturating_add(estimated_tokens.min(i64::MAX as u64) as i64)
            > row.monthly_token_cap
    {
        return Err(Error::Quota("monthly token cap reached for API key".into()));
    }
    *reserved_requests = reserved_requests.saturating_add(1);
    *reserved_tokens = reserved_tokens.saturating_add(estimated_tokens);
    drop(reservations);

    Ok(BudgetReservation {
        key_id,
        state: state.clone(),
        estimated_tokens,
    })
}
