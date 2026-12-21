use crate::{Error, Result};
use exollmapi_core::types::*;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;
use tracing::info;

pub struct FusionEngine {
    strategies: Arc<RwLock<HashMap<FusionStrategy, Box<dyn FusionStrategyImpl>>>>,
}

#[async_trait::async_trait]
pub trait FusionStrategyImpl: Send + Sync {
    async fn execute(
        &self,
        request: &FusionRequest,
        models: &[CatalogModel],
    ) -> Result<FusionResponse>;
    fn name(&self) -> FusionStrategy;
}

impl FusionEngine {
    pub fn new() -> Self {
        let mut strategies: HashMap<FusionStrategy, Box<dyn FusionStrategyImpl>> = HashMap::new();
        strategies.insert(FusionStrategy::Moa, Box::new(MoaStrategy));
        strategies.insert(FusionStrategy::Ensemble, Box::new(EnsembleStrategy));
        strategies.insert(FusionStrategy::Speculative, Box::new(SpeculativeStrategy));
        strategies.insert(FusionStrategy::Cascade, Box::new(CascadeStrategy));

        Self {
            strategies: Arc::new(RwLock::new(strategies)),
        }
    }

    pub async fn execute(
        &self,
        request: FusionRequest,
        models: &[CatalogModel],
    ) -> Result<FusionResponse> {
        let strategy = request.strategy.clone();
        let strategies = self.strategies.read().await;

        let impl_strategy = strategies
            .get(&strategy)
            .ok_or_else(|| Error::Routing(format!("Unknown fusion strategy: {:?}", strategy)))?;

        info!(
            "Executing fusion strategy: {:?} with {} models",
            strategy,
            request.models.len()
        );
        impl_strategy.execute(&request, models).await
    }
}

struct MoaStrategy;

#[async_trait::async_trait]
impl FusionStrategyImpl for MoaStrategy {
    async fn execute(
        &self,
        request: &FusionRequest,
        _models: &[CatalogModel],
    ) -> Result<FusionResponse> {
        let proposer_models: Vec<_> = request
            .models
            .iter()
            .filter(|m| Some(m.as_str()) != request.aggregator.as_deref())
            .collect();

        let rounds = request.rounds.unwrap_or(1).min(3);

        let mut all_results = Vec::new();

        for round in 0..rounds {
            let mut round_results = Vec::new();

            for model_id in &proposer_models {
                let result = self.call_model(model_id, &request.input).await?;
                round_results.push(IndividualResult {
                    model: model_id.to_string(),
                    content: result,
                    latency_ms: 100,
                });
            }

            all_results.extend(round_results.iter().cloned());

            if round < rounds - 1 && request.aggregator.is_some() {
                let aggregated = self.aggregate_results(&round_results).await?;
                all_results.push(IndividualResult {
                    model: format!("aggregated-round-{}", round),
                    content: aggregated,
                    latency_ms: 50,
                });
            }
        }

        let final_result = if let Some(aggregator_id) = &request.aggregator {
            let aggregated_prompt = format!(
                "Synthesize the following responses into a single coherent answer:\n\n{}",
                all_results
                    .iter()
                    .map(|r| format!("[{}]: {}", r.model, r.content))
                    .collect::<Vec<_>>()
                    .join("\n\n")
            );
            self.call_model(aggregator_id, &aggregated_prompt).await?
        } else {
            all_results
                .last()
                .map(|r| r.content.clone())
                .unwrap_or_default()
        };

        let prompt_tokens = request.input.len() as u32 / 4;
        let completion_tokens = final_result.len() as u32 / 4;
        let total_tokens = prompt_tokens + completion_tokens;
        let latency_ms = all_results.iter().map(|r| r.latency_ms).sum();

        Ok(FusionResponse {
            result: final_result,
            individual_results: all_results,
            usage: Usage {
                prompt_tokens,
                completion_tokens,
                total_tokens,
                cost_usd: None,
            },
            latency_ms,
        })
    }

    fn name(&self) -> FusionStrategy {
        FusionStrategy::Moa
    }
}

impl MoaStrategy {
    async fn call_model(&self, model_id: &str, prompt: &str) -> Result<String> {
        tokio::time::sleep(tokio::time::Duration::from_millis(50)).await;
        Ok(format!(
            "Response from {} for: {}",
            model_id,
            prompt.chars().take(50).collect::<String>()
        ))
    }

    async fn aggregate_results(&self, results: &[IndividualResult]) -> Result<String> {
        Ok(results
            .iter()
            .map(|r| r.content.clone())
            .collect::<Vec<_>>()
            .join(" | "))
    }
}

struct EnsembleStrategy;

#[async_trait::async_trait]
impl FusionStrategyImpl for EnsembleStrategy {
    async fn execute(
        &self,
        request: &FusionRequest,
        _models: &[CatalogModel],
    ) -> Result<FusionResponse> {
        let weights = request
            .weights
            .clone()
            .unwrap_or_else(|| vec![1.0 / request.models.len() as f32; request.models.len()]);

        let mut results = Vec::new();
        let mut total_latency = 0;

        for model_id in &request.models {
            let result = self.call_model(model_id, &request.input).await?;
            results.push(IndividualResult {
                model: model_id.clone(),
                content: result,
                latency_ms: 100,
            });
            total_latency += 100;
        }

        let final_result = self.vote(&results, &weights).await?;

        let prompt_tokens = request.input.len() as u32 / 4;
        let completion_tokens = final_result.len() as u32 / 4;

        Ok(FusionResponse {
            result: final_result,
            individual_results: results,
            usage: Usage {
                prompt_tokens,
                completion_tokens,
                total_tokens: prompt_tokens + completion_tokens,
                cost_usd: None,
            },
            latency_ms: total_latency,
        })
    }

    fn name(&self) -> FusionStrategy {
        FusionStrategy::Ensemble
    }
}

impl EnsembleStrategy {
    async fn call_model(&self, model_id: &str, prompt: &str) -> Result<String> {
        tokio::time::sleep(tokio::time::Duration::from_millis(50)).await;
        Ok(format!(
            "Ensemble response from {}: {}",
            model_id,
            prompt.chars().take(30).collect::<String>()
        ))
    }

    async fn vote(&self, results: &[IndividualResult], weights: &[f32]) -> Result<String> {
        if results.is_empty() {
            return Ok(String::new());
        }

        let max_weight_idx = weights
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.partial_cmp(b.1).unwrap())
            .map(|(i, _)| i)
            .unwrap_or(0);

        Ok(results[max_weight_idx].content.clone())
    }
}

struct SpeculativeStrategy;

#[async_trait::async_trait]
impl FusionStrategyImpl for SpeculativeStrategy {
    async fn execute(
        &self,
        request: &FusionRequest,
        _models: &[CatalogModel],
    ) -> Result<FusionResponse> {
        if request.models.len() < 2 {
            return Err(Error::Routing(
                "Speculative decoding requires at least 2 models".into(),
            ));
        }

        let drafter = &request.models[0];
        let verifier = &request.models[1];

        let draft = self.call_model(drafter, &request.input).await?;
        let verified = self.verify(verifier, &request.input, &draft).await?;

        let prompt_tokens = request.input.len() as u32 / 4;
        let completion_tokens = verified.len() as u32 / 4;

        Ok(FusionResponse {
            result: verified.clone(),
            individual_results: vec![
                IndividualResult {
                    model: drafter.clone(),
                    content: draft,
                    latency_ms: 50,
                },
                IndividualResult {
                    model: verifier.clone(),
                    content: verified,
                    latency_ms: 100,
                },
            ],
            usage: Usage {
                prompt_tokens,
                completion_tokens,
                total_tokens: prompt_tokens + completion_tokens,
                cost_usd: None,
            },
            latency_ms: 150,
        })
    }

    fn name(&self) -> FusionStrategy {
        FusionStrategy::Speculative
    }
}

impl SpeculativeStrategy {
    async fn call_model(&self, model_id: &str, prompt: &str) -> Result<String> {
        tokio::time::sleep(tokio::time::Duration::from_millis(30)).await;
        Ok(format!(
            "Draft from {}: {}",
            model_id,
            prompt.chars().take(30).collect::<String>()
        ))
    }

    async fn verify(&self, model_id: &str, _prompt: &str, draft: &str) -> Result<String> {
        tokio::time::sleep(tokio::time::Duration::from_millis(50)).await;
        Ok(format!("Verified by {}: {}", model_id, draft))
    }
}

struct CascadeStrategy;

#[async_trait::async_trait]
impl FusionStrategyImpl for CascadeStrategy {
    async fn execute(
        &self,
        request: &FusionRequest,
        _models: &[CatalogModel],
    ) -> Result<FusionResponse> {
        let threshold = request.threshold.unwrap_or(0.7);

        for (i, model_id) in request.models.iter().enumerate() {
            let result = self.call_model(model_id, &request.input).await?;
            let confidence = self.estimate_confidence(&result).await?;

            if confidence >= threshold || i == request.models.len() - 1 {
                let prompt_tokens = request.input.len() as u32 / 4;
                let completion_tokens = result.len() as u32 / 4;
                let latency_ms = 100 * (i + 1) as u64;
                return Ok(FusionResponse {
                    individual_results: vec![IndividualResult {
                        model: model_id.clone(),
                        content: result.clone(),
                        latency_ms,
                    }],
                    result,
                    usage: Usage {
                        prompt_tokens,
                        completion_tokens,
                        total_tokens: prompt_tokens + completion_tokens,
                        cost_usd: None,
                    },
                    latency_ms,
                });
            }
        }

        Err(Error::Routing("Cascade exhausted all models".into()))
    }

    fn name(&self) -> FusionStrategy {
        FusionStrategy::Cascade
    }
}

impl CascadeStrategy {
    async fn call_model(&self, model_id: &str, prompt: &str) -> Result<String> {
        tokio::time::sleep(tokio::time::Duration::from_millis(50)).await;
        Ok(format!(
            "Cascade {} response: {}",
            model_id,
            prompt.chars().take(30).collect::<String>()
        ))
    }

    async fn estimate_confidence(&self, _result: &str) -> Result<f32> {
        Ok(0.8)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_fusion_moa() {
        let engine = FusionEngine::new();
        let request = FusionRequest {
            strategy: FusionStrategy::Moa,
            models: vec!["model-a".into(), "model-b".into()],
            weights: None,
            aggregator: Some("model-c".into()),
            rounds: Some(1),
            threshold: None,
            input: "Test prompt".into(),
        };

        let models = vec![];
        let result = engine.execute(request, &models).await.unwrap();
        assert!(!result.result.is_empty());
    }

    #[tokio::test]
    async fn test_fusion_cascade() {
        let engine = FusionEngine::new();
        let request = FusionRequest {
            strategy: FusionStrategy::Cascade,
            models: vec!["model-a".into(), "model-b".into()],
            weights: None,
            aggregator: None,
            rounds: None,
            threshold: Some(0.9),
            input: "Test".into(),
        };

        let result = engine.execute(request, &[]).await.unwrap();
        assert!(!result.result.is_empty());
    }
}
