pub mod decision;
pub mod fusion;
pub mod penalty;
pub mod scoring;
pub mod sticky;

pub use decision::{Router, RoutingPolicy, SelectorType};
pub use exollmapi_core::{Error, Result};
pub use fusion::{FusionEngine, FusionStrategyImpl};
pub use penalty::{PenaltyConfig, PenaltyInspector};
pub use scoring::{ModelScorer, ScoreFactors, ScoringConfig};
pub use sticky::StickySessionManager;

pub use exollmapi_core::types::{
    FallbackChain, FusionStrategy, RoutingContext, RoutingDecision, RoutingPriority,
};

#[cfg(test)]
mod tests {
    use super::*;
    use exollmapi_core::types::*;

    #[tokio::test]
    async fn test_scoring_basic() {
        let scorer = ModelScorer::new(ScoringConfig::default());
        let models = vec![
            CatalogModel {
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
            },
            CatalogModel {
                id: "model-b".into(),
                name: "Model B".into(),
                provider: "anthropic".into(),
                capabilities: vec![Capability::Chat { params: None }],
                pricing: Pricing {
                    input: 0.5,
                    output: 1.5,
                    currency: "USD".into(),
                    unit: "1M".into(),
                },
                context_window: 8192,
                family: "claude".into(),
                retired: Some(false),
                ..Default::default()
            },
        ];

        let scores = scorer
            .score_models(&models, &RoutingContext::default())
            .await;
        assert_eq!(scores.len(), 2);
    }
}
