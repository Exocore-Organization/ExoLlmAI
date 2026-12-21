use dashmap::DashMap;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::task::JoinHandle;
use tracing::debug;

#[derive(Debug, Clone)]
pub struct PenaltyConfig {
    pub base_penalties: HashMap<PenaltyType, f64>,
    pub max_penalties: HashMap<PenaltyType, f64>,
    pub decay_half_life: Duration,
    pub auto_clear_threshold: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PenaltyType {
    RateLimit,
    Timeout,
    ProviderError,
    ContentFilter,
    QuotaExceeded,
}

impl Default for PenaltyConfig {
    fn default() -> Self {
        let mut base = HashMap::new();
        base.insert(PenaltyType::RateLimit, 10.0);
        base.insert(PenaltyType::Timeout, 15.0);
        base.insert(PenaltyType::ProviderError, 20.0);
        base.insert(PenaltyType::ContentFilter, 5.0);
        base.insert(PenaltyType::QuotaExceeded, 30.0);

        let mut max = HashMap::new();
        max.insert(PenaltyType::RateLimit, 50.0);
        max.insert(PenaltyType::Timeout, 60.0);
        max.insert(PenaltyType::ProviderError, 70.0);
        max.insert(PenaltyType::ContentFilter, 20.0);
        max.insert(PenaltyType::QuotaExceeded, 80.0);

        Self {
            base_penalties: base,
            max_penalties: max,
            decay_half_life: Duration::from_secs(300),
            auto_clear_threshold: 1.0,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ModelPenalty {
    pub model_id: String,
    pub total_penalty: f64,
    pub penalties: HashMap<PenaltyType, f64>,
    pub last_failure: Instant,
    pub failure_count: u32,
}

pub struct PenaltyInspector {
    config: PenaltyConfig,
    penalties: Arc<DashMap<String, ModelPenalty>>,
    decay_task: JoinHandle<()>,
}

impl PenaltyInspector {
    pub fn new(config: PenaltyConfig) -> Self {
        let penalties = Arc::new(DashMap::new());
        let decay_task = Self::start_decay_task(
            penalties.clone(),
            config.decay_half_life,
            config.auto_clear_threshold,
        );
        let inspector = Self {
            config,
            penalties,
            decay_task,
        };
        inspector
    }

    fn start_decay_task(
        penalties: Arc<DashMap<String, ModelPenalty>>,
        half_life: Duration,
        threshold: f64,
    ) -> JoinHandle<()> {
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(60));
            loop {
                interval.tick().await;
                let now = Instant::now();

                for mut penalty in penalties.iter_mut() {
                    let elapsed = now.duration_since(penalty.last_failure);
                    let decay_factor =
                        (0.5_f64).powf(elapsed.as_secs_f64() / half_life.as_secs_f64());
                    penalty.total_penalty *= decay_factor;

                    for p in penalty.penalties.values_mut() {
                        *p *= decay_factor;
                    }

                    if penalty.total_penalty < threshold {
                        drop(penalty);
                    }
                }
            }
        })
    }

    pub async fn record_failure(&self, model_id: &str, error_type: PenaltyType) {
        let base = self
            .config
            .base_penalties
            .get(&error_type)
            .copied()
            .unwrap_or(10.0);
        let max = self
            .config
            .max_penalties
            .get(&error_type)
            .copied()
            .unwrap_or(50.0);

        self.penalties
            .entry(model_id.to_string())
            .and_modify(|p| {
                p.failure_count += 1;
                p.last_failure = Instant::now();
                let current = p.penalties.get(&error_type).copied().unwrap_or(0.0);
                let new_value = (current + base).min(max);
                p.penalties.insert(error_type, new_value);
                p.total_penalty = p.penalties.values().sum();
            })
            .or_insert_with(|| {
                let mut penalties = HashMap::new();
                penalties.insert(error_type, base.min(max));
                ModelPenalty {
                    model_id: model_id.to_string(),
                    total_penalty: base.min(max),
                    penalties,
                    last_failure: Instant::now(),
                    failure_count: 1,
                }
            });

        debug!("Recorded failure for {}: penalty={}", model_id, base);
    }

    pub async fn record_success(&self, model_id: &str) {
        if let Some(mut penalty) = self.penalties.get_mut(model_id) {
            penalty.total_penalty *= 0.9;
            for p in penalty.penalties.values_mut() {
                *p *= 0.9;
            }
            if penalty.total_penalty < self.config.auto_clear_threshold {
                drop(penalty);
            }
        }
    }

    pub async fn get_penalty(&self, model_id: &str) -> f64 {
        self.penalties
            .get(model_id)
            .map(|p| p.total_penalty)
            .unwrap_or(0.0)
    }

    pub async fn clear_penalty(&self, model_id: &str) -> bool {
        self.penalties.remove(model_id).is_some()
    }

    pub async fn get_all_penalties(&self) -> Vec<ModelPenalty> {
        self.penalties.iter().map(|e| e.value().clone()).collect()
    }

    pub async fn should_fallback(&self, model_id: &str, error_type: PenaltyType) -> bool {
        let penalty = self.get_penalty(model_id).await;
        let threshold = self
            .config
            .max_penalties
            .get(&error_type)
            .copied()
            .unwrap_or(50.0)
            * 0.6;
        penalty >= threshold
    }
}

impl Drop for PenaltyInspector {
    fn drop(&mut self) {
        self.decay_task.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_penalty_recording() {
        let inspector = PenaltyInspector::new(PenaltyConfig::default());

        inspector
            .record_failure("model-1", PenaltyType::ProviderError)
            .await;
        let penalty = inspector.get_penalty("model-1").await;
        assert!(penalty > 0.0);

        inspector.record_success("model-1").await;
        let penalty_after = inspector.get_penalty("model-1").await;
        assert!(penalty_after < penalty);
    }

    #[tokio::test]
    async fn test_penalty_clear() {
        let inspector = PenaltyInspector::new(PenaltyConfig::default());

        inspector
            .record_failure("model-1", PenaltyType::RateLimit)
            .await;
        assert!(inspector.get_penalty("model-1").await > 0.0);

        inspector.clear_penalty("model-1").await;
        assert_eq!(inspector.get_penalty("model-1").await, 0.0);
    }
}
