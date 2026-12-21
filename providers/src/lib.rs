pub mod base;
pub mod registry;

pub use base::{ProviderError, ProviderRegistry, ProviderResult};
pub use registry::{PROVIDERS, ProviderDef, ProviderKind};

pub use exollmapi_core::Result as ProviderCoreResult;

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_provider_registry() {
        let registry = ProviderRegistry::new();
        assert_eq!(registry.list().len(), 105);
        assert!(registry.get("google").is_some());
        assert!(registry.get("cloudflare").is_some());
    }
}
