use dashmap::DashMap;
use exollmapi_core::types::*;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tracing::trace;

#[derive(Debug, Clone)]
pub struct ScoringConfig {
    pub latency_weight: f64,
    pub cost_weight: f64,
    pub quality_weight: f64,
    pub reliability_weight: f64,
    pub throughput_weight: f64,
    pub freshness_weight: f64,
    pub sticky_bonus: f64,
    pub sticky_ttl: Duration,
    pub min_score: f64,
    pub max_score: f64,
}

impl Default for ScoringConfig {
    fn default() -> Self {
        Self {
            latency_weight: 0.25,
            cost_weight: 0.20,
            quality_weight: 0.20,
            reliability_weight: 0.15,
            throughput_weight: 0.10,
            freshness_weight: 0.10,
            sticky_bonus: 15.0,
            sticky_ttl: Duration::from_secs(300),
            min_score: 0.0,
            max_score: 100.0,
        }
    }
}

impl ScoringConfig {
    pub fn for_priority(&self, priority: Option<RoutingPriority>) -> Self {
        let mut config = self.clone();
        match priority {
            Some(RoutingPriority::Speed) => {
                config.latency_weight = 0.35;
                config.cost_weight = 0.15;
                config.quality_weight = 0.15;
            }
            Some(RoutingPriority::Quality) => {
                config.quality_weight = 0.35;
                config.cost_weight = 0.15;
                config.latency_weight = 0.15;
            }
            Some(RoutingPriority::Cost) => {
                config.cost_weight = 0.35;
                config.latency_weight = 0.15;
                config.quality_weight = 0.15;
            }
            _ => {}
        }
        config
    }
}

#[derive(Debug, Clone, Default)]
pub struct ScoreFactors {
    pub latency: f64,
    pub cost: f64,
    pub quality: f64,
    pub reliability: f64,
    pub throughput: f64,
    pub freshness: f64,
}

#[derive(Debug, Clone)]
pub struct ModelMetrics {
    pub model_id: String,
    pub avg_latency_ms: f64,
    pub p50_latency_ms: f64,
    pub p99_latency_ms: f64,
    pub success_rate: f64,
    pub error_rate: f64,
    pub successes: u64,
    pub failures: u64,
    pub tokens_per_second: f64,
    pub last_probe: Option<Instant>,
    pub probe_count: u32,
}

impl Default for ModelMetrics {
    fn default() -> Self {
        Self {
            model_id: String::new(),
            avg_latency_ms: 1000.0,
            p50_latency_ms: 800.0,
            p99_latency_ms: 3000.0,
            success_rate: 0.95,
            error_rate: 0.05,
            successes: 0,
            failures: 0,
            tokens_per_second: 100.0,
            last_probe: None,
            probe_count: 0,
        }
    }
}

pub struct ModelScorer {
    config: ScoringConfig,
    metrics: Arc<DashMap<String, ModelMetrics>>,
    penalties: Arc<DashMap<String, f64>>,
    sticky_sessions: Arc<DashMap<String, (String, Instant)>>,
    quality_scores: Arc<DashMap<String, f64>>,
}

impl ModelScorer {
    pub fn new(config: ScoringConfig) -> Self {
        Self {
            config,
            metrics: Arc::new(DashMap::new()),
            penalties: Arc::new(DashMap::new()),
            sticky_sessions: Arc::new(DashMap::new()),
            quality_scores: Arc::new(DashMap::new()),
        }
    }

    pub async fn score_model(&self, model: &CatalogModel, context: &RoutingContext) -> f64 {
        let metrics = self.get_or_default_metrics(&model.id);
        let penalty = self.get_penalty(&model.id);
        let quality = self.get_quality_score(&model.id);

        self.score_with_factors(
            model,
            context,
            &self.calculate_factors(model, &metrics, quality),
            penalty,
        )
    }

    pub async fn score_models(
        &self,
        models: &[CatalogModel],
        context: &RoutingContext,
    ) -> Vec<ModelScore> {
        let config = self.config.for_priority(context.priority.clone());
        let scorer = Self {
            config,
            metrics: self.metrics.clone(),
            penalties: self.penalties.clone(),
            sticky_sessions: self.sticky_sessions.clone(),
            quality_scores: self.quality_scores.clone(),
        };

        let mut scores = Vec::with_capacity(models.len());

        for model in models {
            if model.retired.unwrap_or(false) {
                continue;
            }

            if let Some(caps) = &context.required_capabilities {
                if !Self::model_has_capabilities(model, caps) {
                    continue;
                }
            }

            let metrics = scorer.get_or_default_metrics(&model.id);
            let penalty = scorer.get_penalty(&model.id);
            let quality = scorer.get_quality_score(&model.id);
            let factors = scorer.calculate_factors(&model, &metrics, quality);
            let score = scorer.score_with_factors(model, context, &factors, penalty);

            scores.push(ModelScore {
                model_id: model.id.clone(),
                score,
                factors: exollmapi_core::types::ScoreFactors {
                    latency: factors.latency,
                    cost: factors.cost,
                    quality: factors.quality,
                    reliability: factors.reliability,
                    throughput: factors.throughput,
                    freshness: factors.freshness,
                },
                penalty,
                effective_score: score,
            });
        }

        scores.sort_by(|a, b| b.effective_score.partial_cmp(&a.effective_score).unwrap());
        scores
    }

    pub fn model_has_capabilities(model: &CatalogModel, required: &[CapabilityType]) -> bool {
        for req in required {
            let has = model.capabilities.iter().any(|cap| match (cap, req) {
                (Capability::Chat { .. }, CapabilityType::Chat) => true,
                (Capability::Embeddings { .. }, CapabilityType::Embeddings) => true,
                (Capability::Image { .. }, CapabilityType::Image) => true,
                (Capability::Audio { .. }, CapabilityType::Audio) => true,
                (Capability::Video { .. }, CapabilityType::Video) => true,
                (Capability::Search { .. }, CapabilityType::Search) => true,
                (Capability::Decision { .. }, CapabilityType::Decision) => true,
                (Capability::Moderation { .. }, CapabilityType::Moderation) => true,
                _ => false,
            });
            if !has {
                return false;
            }
        }
        true
    }

    fn get_or_default_metrics(&self, model_id: &str) -> ModelMetrics {
        self.metrics
            .entry(model_id.to_string())
            .or_insert_with(|| {
                let mut m = ModelMetrics::default();
                m.model_id = model_id.to_string();
                m
            })
            .clone()
    }

    fn get_penalty(&self, model_id: &str) -> f64 {
        self.penalties.get(model_id).map(|p| *p).unwrap_or(0.0)
    }

    fn get_quality_score(&self, model_id: &str) -> f64 {
        self.quality_scores
            .get(model_id)
            .map(|q| *q)
            .unwrap_or(70.0)
    }

    fn calculate_factors(
        &self,
        model: &CatalogModel,
        metrics: &ModelMetrics,
        quality: f64,
    ) -> ScoreFactors {
        let latency_score = self.normalize_latency(metrics.avg_latency_ms);
        let cost_score = self.normalize_cost(model.pricing.input, model.pricing.output);
        let quality_score = quality.clamp(0.0, 100.0);
        // Thompson sampling keeps new and under-observed models in the running,
        // while the Beta posterior increasingly reflects their measured outcomes.
        let reliability_score = sample_beta(metrics.successes + 1, metrics.failures + 1) * 100.0;
        let throughput_score = self.normalize_throughput(metrics.tokens_per_second);
        let freshness_score = self.normalize_freshness(metrics.last_probe);

        ScoreFactors {
            latency: latency_score,
            cost: cost_score,
            quality: quality_score,
            reliability: reliability_score,
            throughput: throughput_score,
            freshness: freshness_score,
        }
    }

    fn score_with_factors(
        &self,
        model: &CatalogModel,
        context: &RoutingContext,
        factors: &ScoreFactors,
        penalty: f64,
    ) -> f64 {
        let mut score = self.compute_weighted_score(factors) - penalty;
        if let Some(session_id) = &context.session_id {
            if let Some(entry) = self.sticky_sessions.get(session_id) {
                let (sticky_model, timestamp) = entry.value();
                if sticky_model == &model.id && timestamp.elapsed() < self.config.sticky_ttl {
                    score += self.config.sticky_bonus;
                    trace!(
                        "Sticky bonus applied to {} for session {}",
                        model.id, session_id
                    );
                }
            }
        }
        score.clamp(self.config.min_score, self.config.max_score)
    }

    fn compute_weighted_score(&self, factors: &ScoreFactors) -> f64 {
        factors.latency * self.config.latency_weight
            + factors.cost * self.config.cost_weight
            + factors.quality * self.config.quality_weight
            + factors.reliability * self.config.reliability_weight
            + factors.throughput * self.config.throughput_weight
            + factors.freshness * self.config.freshness_weight
    }

    fn normalize_latency(&self, latency_ms: f64) -> f64 {
        (1000.0 / (latency_ms + 100.0)).min(1.0) * 100.0
    }

    fn normalize_cost(&self, input_cost: f64, output_cost: f64) -> f64 {
        let avg_cost = (input_cost + output_cost) / 2.0;
        (10.0 / (avg_cost + 1.0)).min(1.0) * 100.0
    }

    fn normalize_throughput(&self, tps: f64) -> f64 {
        (tps / 500.0).min(1.0) * 100.0
    }

    fn normalize_freshness(&self, last_probe: Option<Instant>) -> f64 {
        match last_probe {
            Some(t) => {
                let age_hours = t.elapsed().as_secs_f64() / 3600.0;
                (1.0 / (1.0 + age_hours / 24.0)) * 100.0
            }
            None => 50.0,
        }
    }

    pub fn record_request(&self, model_id: &str, latency_ms: u64, success: bool, tokens: u32) {
        let mut metrics = self.metrics.entry(model_id.to_string()).or_insert_with(|| {
            let mut m = ModelMetrics::default();
            m.model_id = model_id.to_string();
            m
        });

        let alpha = 0.1;
        metrics.avg_latency_ms = metrics.avg_latency_ms * (1.0 - alpha) + latency_ms as f64 * alpha;

        if success {
            metrics.successes += 1;
            metrics.success_rate = metrics.success_rate * 0.99 + 0.01;
            metrics.error_rate = metrics.error_rate * 0.99;
        } else {
            metrics.failures += 1;
            metrics.success_rate = metrics.success_rate * 0.99;
            metrics.error_rate = metrics.error_rate * 0.99 + 0.01;
        }

        if tokens > 0 && latency_ms > 0 {
            let tps = tokens as f64 / (latency_ms as f64 / 1000.0);
            metrics.tokens_per_second = metrics.tokens_per_second * (1.0 - alpha) + tps * alpha;
        }

        metrics.probe_count += 1;
        metrics.last_probe = Some(Instant::now());
    }

    pub fn set_sticky(&self, session_id: &str, model_id: &str) {
        self.sticky_sessions.insert(
            session_id.to_string(),
            (model_id.to_string(), Instant::now()),
        );
    }

    pub fn clear_sticky(&self, session_id: &str) {
        self.sticky_sessions.remove(session_id);
    }

    pub fn set_quality_score(&self, model_id: &str, score: f64) {
        self.quality_scores
            .insert(model_id.to_string(), score.clamp(0.0, 100.0));
    }

    pub fn apply_penalty(&self, model_id: &str, penalty: f64) {
        self.penalties
            .entry(model_id.to_string())
            .and_modify(|p| *p = (*p + penalty).min(100.0))
            .or_insert(penalty.min(100.0));
    }

    pub fn decay_penalties(&self) {
        for mut penalty in self.penalties.iter_mut() {
            *penalty *= 0.95;
            if *penalty < 0.1 {
                drop(penalty);
            }
        }
    }
}

/// Draw a sample from Beta(alpha, beta) using independent Gamma draws.
/// Shapes are positive because the caller applies a uniform Beta(1, 1) prior.
fn sample_beta(alpha: u64, beta: u64) -> f64 {
    let left = sample_gamma(alpha.max(1) as f64);
    let right = sample_gamma(beta.max(1) as f64);
    let total = left + right;
    if total.is_finite() && total > 0.0 {
        (left / total).clamp(0.0, 1.0)
    } else {
        0.5
    }
}

// Marsaglia-Tsang Gamma sampler (unit scale), with the shape<1 transform.
fn sample_gamma(shape: f64) -> f64 {
    if shape < 1.0 {
        let u = rand::random::<f64>().clamp(f64::MIN_POSITIVE, 1.0 - f64::EPSILON);
        return sample_gamma(shape + 1.0) * u.powf(1.0 / shape);
    }

    let d = shape - 1.0 / 3.0;
    let c = (9.0 * d).sqrt().recip();
    loop {
        let u1 = rand::random::<f64>().clamp(f64::MIN_POSITIVE, 1.0 - f64::EPSILON);
        let u2 = rand::random::<f64>();
        let normal = (-2.0 * u1.ln()).sqrt() * (std::f64::consts::TAU * u2).cos();
        let base = 1.0 + c * normal;
        if base <= 0.0 {
            continue;
        }
        let v = base * base * base;
        let accept = rand::random::<f64>();
        if accept < 1.0 - 0.0331 * normal.powi(4)
            || accept.ln() < 0.5 * normal * normal + d * (1.0 - v + v.ln())
        {
            return d * v;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_scorer_basic() {
        let scorer = ModelScorer::new(ScoringConfig::default());
        let model = CatalogModel {
            id: "test-model".into(),
            name: "Test".into(),
            provider: "test".into(),
            capabilities: vec![Capability::Chat { params: None }],
            pricing: Pricing {
                input: 1.0,
                output: 2.0,
                currency: "USD".into(),
                unit: "1M".into(),
            },
            context_window: 4096,
            family: "test".into(),
            retired: Some(false),
            ..Default::default()
        };

        let score = scorer.score_model(&model, &RoutingContext::default()).await;
        assert!(score >= 0.0 && score <= 100.0);
    }

    #[tokio::test]
    async fn test_sticky_session() {
        let scorer = ModelScorer::new(ScoringConfig::default());
        let model = CatalogModel {
            id: "sticky-model".into(),
            name: "Sticky".into(),
            provider: "test".into(),
            capabilities: vec![Capability::Chat { params: None }],
            pricing: Pricing {
                input: 1.0,
                output: 2.0,
                currency: "USD".into(),
                unit: "1M".into(),
            },
            context_window: 4096,
            family: "test".into(),
            retired: Some(false),
            ..Default::default()
        };

        let mut context = RoutingContext::default();
        context.session_id = Some("session-1".into());

        scorer.set_sticky("session-1", "sticky-model");
        let score = scorer.score_model(&model, &context).await;

        assert!(score > 50.0);
    }
}
