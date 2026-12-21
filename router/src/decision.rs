use crate::{Error, ModelScorer, Result};
use exollmapi_core::types::*;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;
use tracing::debug;

#[derive(Debug, Clone)]
pub struct RoutingPolicy {
    pub name: String,
    pub selector: SelectorType,
    pub fallback_enabled: bool,
    pub max_fallbacks: usize,
    pub require_capabilities: Vec<CapabilityType>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectorType {
    BestScore,
    RoundRobin,
    LeastLoaded,
    CostOptimized,
    LatencyOptimized,
}

#[derive(Clone)]
pub struct Router {
    scorer: Arc<ModelScorer>,
    policies: Arc<RwLock<HashMap<String, RoutingPolicy>>>,
    default_policy: String,
    fallback_chains: Arc<RwLock<HashMap<String, FallbackChain>>>,
    model_groups: Arc<RwLock<HashMap<String, Vec<String>>>>,
}

impl Router {
    pub fn new(scorer: Arc<ModelScorer>) -> Self {
        let mut policies = HashMap::new();
        policies.insert(
            "default".into(),
            RoutingPolicy {
                name: "default".into(),
                selector: SelectorType::BestScore,
                fallback_enabled: true,
                max_fallbacks: 3,
                require_capabilities: vec![],
            },
        );
        policies.insert(
            "speed".into(),
            RoutingPolicy {
                name: "speed".into(),
                selector: SelectorType::LatencyOptimized,
                fallback_enabled: true,
                max_fallbacks: 2,
                require_capabilities: vec![],
            },
        );
        policies.insert(
            "cost".into(),
            RoutingPolicy {
                name: "cost".into(),
                selector: SelectorType::CostOptimized,
                fallback_enabled: true,
                max_fallbacks: 3,
                require_capabilities: vec![],
            },
        );
        policies.insert(
            "quality".into(),
            RoutingPolicy {
                name: "quality".into(),
                selector: SelectorType::BestScore,
                fallback_enabled: true,
                max_fallbacks: 2,
                require_capabilities: vec![],
            },
        );

        Self {
            scorer,
            policies: Arc::new(RwLock::new(policies)),
            default_policy: "default".into(),
            fallback_chains: Arc::new(RwLock::new(HashMap::new())),
            model_groups: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// Feed a completed upstream attempt back into the scorer so subsequent
    /// routing decisions learn from real latency and success outcomes.
    pub fn record_model_outcome(
        &self,
        model_id: &str,
        latency_ms: u64,
        success: bool,
        tokens: u32,
    ) {
        self.scorer
            .record_request(model_id, latency_ms, success, tokens);
    }

    /// Rank the supplied catalog candidates using runtime metrics and the
    /// configured routing priority. The caller remains responsible for applying
    /// an explicit pinned-model preference before using this order.
    pub async fn rank_models(
        &self,
        models: &[CatalogModel],
        context: &RoutingContext,
    ) -> Vec<ModelScore> {
        self.scorer.score_models(models, context).await
    }

    pub async fn route(
        &self,
        context: &RoutingContext,
        available_models: &[CatalogModel],
    ) -> Result<RoutingDecision> {
        let policy_name = context
            .priority
            .as_ref()
            .map(|p| match p {
                RoutingPriority::Speed => "speed",
                RoutingPriority::Cost => "cost",
                RoutingPriority::Quality => "quality",
                _ => "default",
            })
            .unwrap_or(&self.default_policy);

        let policies = self.policies.read().await;
        let policy = policies
            .get(policy_name)
            .or_else(|| policies.get(&self.default_policy))
            .cloned()
            .ok_or_else(|| Error::Routing(format!("No routing policy found: {}", policy_name)))?;

        let mut candidates = available_models.to_vec();

        if let Some(group_id) = self.get_model_group_for_context(context).await {
            if let Some(group_models) = self.model_groups.read().await.get(&group_id) {
                candidates.retain(|m| group_models.contains(&m.id));
            }
        }

        candidates.retain(|m| !m.retired.unwrap_or(false));

        if let Some(caps) = &context.required_capabilities {
            candidates.retain(|m| ModelScorer::model_has_capabilities(m, caps));
        }

        if candidates.is_empty() {
            return Err(Error::Routing("No suitable models available".into()));
        }

        let scores = self.scorer.score_models(&candidates, context).await;

        if scores.is_empty() {
            return Err(Error::Routing("All candidates filtered out".into()));
        }

        let primary = self.select_primary(&scores, &policy).await;

        let fallback_chain = if policy.fallback_enabled {
            self.build_fallback_chain(&primary, &scores, policy.max_fallbacks, context)
                .await
        } else {
            None
        };

        debug!(
            "Routed to {} with fallback chain: {:?}",
            primary.model_id, fallback_chain
        );

        let provider_id = candidates
            .iter()
            .find(|model| model.id == primary.model_id)
            .map(|model| model.provider.clone())
            .unwrap_or_else(|| "unknown".into());
        let score = primary.effective_score;
        Ok(RoutingDecision {
            model_id: primary.model_id,
            provider_id,
            fallback_chain,
            score,
        })
    }

    async fn select_primary(&self, scores: &[ModelScore], policy: &RoutingPolicy) -> ModelScore {
        match policy.selector {
            SelectorType::BestScore => scores[0].clone(),
            SelectorType::CostOptimized => scores
                .iter()
                .min_by(|a, b| a.factors.cost.partial_cmp(&b.factors.cost).unwrap())
                .cloned()
                .unwrap_or_else(|| scores[0].clone()),
            SelectorType::LatencyOptimized => scores
                .iter()
                .min_by(|a, b| a.factors.latency.partial_cmp(&b.factors.latency).unwrap())
                .cloned()
                .unwrap_or_else(|| scores[0].clone()),
            SelectorType::RoundRobin => scores[0].clone(),
            SelectorType::LeastLoaded => scores[0].clone(),
        }
    }

    async fn build_fallback_chain(
        &self,
        primary: &ModelScore,
        scores: &[ModelScore],
        max_fallbacks: usize,
        context: &RoutingContext,
    ) -> Option<Vec<String>> {
        let chain_id = if context.fallback_chain_id.is_some() {
            context.fallback_chain_id.clone()
        } else {
            self.get_default_fallback_chain_id().await
        };

        if let Some(chain_id) = chain_id {
            if let Some(chain) = self.fallback_chains.read().await.get(&chain_id) {
                let fallbacks: Vec<String> = chain
                    .models
                    .iter()
                    .filter(|m| **m != primary.model_id)
                    .take(max_fallbacks)
                    .cloned()
                    .collect();
                if !fallbacks.is_empty() {
                    return Some(fallbacks);
                }
            }
        }

        let fallbacks: Vec<String> = scores
            .iter()
            .filter(|s| s.model_id != primary.model_id)
            .take(max_fallbacks)
            .map(|s| s.model_id.clone())
            .collect();

        if fallbacks.is_empty() {
            None
        } else {
            Some(fallbacks)
        }
    }

    async fn get_model_group_for_context(&self, context: &RoutingContext) -> Option<String> {
        context.client_profile_id.clone()
    }

    async fn get_default_fallback_chain_id(&self) -> Option<String> {
        self.fallback_chains.read().await.keys().next().cloned()
    }

    pub async fn add_policy(&self, policy: RoutingPolicy) {
        self.policies
            .write()
            .await
            .insert(policy.name.clone(), policy);
    }

    pub async fn add_fallback_chain(&self, chain: FallbackChain) {
        self.fallback_chains
            .write()
            .await
            .insert(chain.id.clone(), chain);
    }

    pub async fn add_model_group(&self, group_id: String, models: Vec<String>) {
        self.model_groups.write().await.insert(group_id, models);
    }

    pub async fn record_result(&self, model_id: &str, latency_ms: u64, success: bool, tokens: u32) {
        self.scorer
            .record_request(model_id, latency_ms, success, tokens);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ScoringConfig;

    #[tokio::test]
    async fn test_router_basic() {
        let scorer = Arc::new(ModelScorer::new(ScoringConfig::default()));
        let router = Router::new(scorer);

        let models = vec![CatalogModel {
            id: "model-a".into(),
            name: "Model A".into(),
            provider: "openai".into(),
            capabilities: vec![Capability::Chat { params: None }],
            pricing: Pricing {
                input: 1.0,
                output: 2.0,
                currency: "USD".into(),
                unit: "1M".into(),
            },
            context_window: 4096,
            family: "gpt".into(),
            retired: Some(false),
            ..Default::default()
        }];

        let context = RoutingContext::default();
        let decision = router.route(&context, &models).await.unwrap();
        assert_eq!(decision.model_id, "model-a");
    }
}
