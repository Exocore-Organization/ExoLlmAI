use crate::types::{FallbackChain, FallbackConditionType, RoutingDecision};
use crate::{Error, Result};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;
use tracing::{debug, warn};

#[derive(Debug, Clone)]
pub struct FallbackState {
    chains: Arc<RwLock<HashMap<String, FallbackChain>>>,
    penalties: Arc<RwLock<HashMap<String, ModelPenalty>>>,
}

#[derive(Debug, Clone)]
pub struct ModelPenalty {
    pub model_id: String,
    pub penalty_score: f64,
    pub last_failure: std::time::Instant,
    pub failure_count: u32,
    pub error_types: Vec<FallbackConditionType>,
}

impl Default for FallbackState {
    fn default() -> Self {
        Self {
            chains: Arc::new(RwLock::new(HashMap::new())),
            penalties: Arc::new(RwLock::new(HashMap::new())),
        }
    }
}

impl FallbackState {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn add_chain(&self, chain: FallbackChain) {
        let mut chains = self.chains.write().await;
        chains.insert(chain.id.clone(), chain);
    }

    pub async fn get_chain(&self, id: &str) -> Option<FallbackChain> {
        let chains = self.chains.read().await;
        chains.get(id).cloned()
    }

    pub async fn list_chains(&self) -> Vec<FallbackChain> {
        let chains = self.chains.read().await;
        chains.values().cloned().collect()
    }

    pub async fn remove_chain(&self, id: &str) -> bool {
        let mut chains = self.chains.write().await;
        chains.remove(id).is_some()
    }

    pub async fn record_failure(&self, model_id: &str, error_type: FallbackConditionType) {
        let mut penalties = self.penalties.write().await;
        let penalty = penalties
            .entry(model_id.to_string())
            .or_insert(ModelPenalty {
                model_id: model_id.to_string(),
                penalty_score: 0.0,
                last_failure: std::time::Instant::now(),
                failure_count: 0,
                error_types: vec![],
            });

        penalty.failure_count += 1;
        penalty.last_failure = std::time::Instant::now();
        penalty.error_types.push(error_type.clone());

        let base_penalty = match error_type {
            FallbackConditionType::RateLimit => 10.0,
            FallbackConditionType::Timeout => 15.0,
            FallbackConditionType::Error => 20.0,
            FallbackConditionType::ContentFilter => 5.0,
        };

        penalty.penalty_score = (penalty.penalty_score + base_penalty).min(100.0);
        debug!(
            "Applied penalty {:.1} to model {}",
            penalty.penalty_score, model_id
        );
    }

    pub async fn record_success(&self, model_id: &str) {
        let mut penalties = self.penalties.write().await;
        if let Some(penalty) = penalties.get_mut(model_id) {
            let decay = 0.1;
            penalty.penalty_score = (penalty.penalty_score * (1.0 - decay)).max(0.0);
            if penalty.penalty_score < 1.0 {
                penalties.remove(model_id);
            }
        }
    }

    pub async fn get_penalty(&self, model_id: &str) -> f64 {
        let penalties = self.penalties.read().await;
        penalties
            .get(model_id)
            .map(|p| p.penalty_score)
            .unwrap_or(0.0)
    }

    pub async fn should_fallback(
        &self,
        model_id: &str,
        error_type: &FallbackConditionType,
    ) -> bool {
        let penalty = self.get_penalty(model_id).await;
        let threshold = match error_type {
            FallbackConditionType::RateLimit => 30.0,
            FallbackConditionType::Timeout => 40.0,
            FallbackConditionType::Error => 50.0,
            FallbackConditionType::ContentFilter => 80.0,
        };
        penalty >= threshold
    }

    pub async fn apply_fallback(
        &self,
        decision: &mut RoutingDecision,
        error_type: &FallbackConditionType,
    ) -> Option<String> {
        if let Some(fallback_models) = &decision.fallback_chain {
            for fallback_model in fallback_models {
                if fallback_model != &decision.model_id {
                    let penalty = self.get_penalty(fallback_model).await;
                    if penalty < 50.0 {
                        warn!(
                            "Falling back from {} to {} due to {:?}",
                            decision.model_id, fallback_model, error_type
                        );
                        decision.model_id = fallback_model.clone();
                        return Some(fallback_model.clone());
                    }
                }
            }
        }
        None
    }
}

#[derive(Debug, Clone)]
pub struct FallbackLoop {
    pub max_attempts: u32,
    pub budget_tokens: u64,
    pub state: FallbackState,
}

impl FallbackLoop {
    pub fn new(max_attempts: u32, budget_tokens: u64) -> Self {
        Self {
            max_attempts,
            budget_tokens,
            state: FallbackState::new(),
        }
    }

    pub async fn execute<F, Fut, T>(&self, mut operation: F) -> Result<T>
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = Result<T>>,
    {
        let mut last_error = None;
        let mut tokens_used = 0u64;

        for attempt in 1..=self.max_attempts {
            match operation().await {
                Ok(result) => {
                    return Ok(result);
                }
                Err(e) => {
                    last_error = Some(e);
                    tokens_used += 1000;

                    if tokens_used > self.budget_tokens {
                        return Err(Error::Quota("Fallback budget exceeded".into()));
                    }

                    if attempt < self.max_attempts {
                        let delay = std::time::Duration::from_millis(100 * attempt as u64);
                        tokio::time::sleep(delay).await;
                    }
                }
            }
        }

        Err(last_error.unwrap_or_else(|| Error::Internal("Fallback loop exhausted".into())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::*;

    #[tokio::test]
    async fn test_fallback_state() {
        let state = FallbackState::new();
        let chain = FallbackChain {
            id: "test-chain".into(),
            name: "Test Chain".into(),
            models: vec!["model-a".into(), "model-b".into(), "model-c".into()],
            strategy: FallbackStrategy::Sequential,
            conditions: vec![],
        };
        state.add_chain(chain).await;
        let retrieved = state.get_chain("test-chain").await.unwrap();
        assert_eq!(retrieved.models.len(), 3);
    }

    #[tokio::test]
    async fn test_penalty_decay() {
        let state = FallbackState::new();
        state
            .record_failure("model-1", FallbackConditionType::Error)
            .await;
        let penalty = state.get_penalty("model-1").await;
        assert!(penalty > 0.0);

        state.record_success("model-1").await;
        let penalty_after = state.get_penalty("model-1").await;
        assert!(penalty_after < penalty);
    }
}
