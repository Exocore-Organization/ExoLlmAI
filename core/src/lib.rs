pub mod config;
pub mod crypto;
pub mod error;
pub mod fallback;
pub mod platform;
pub mod rate_limit;
pub mod types;
pub mod util;
pub mod wire;

pub use config::Config;
pub use crypto::*;
pub use error::{Error, Result};
pub use fallback::*;
pub use platform::{Platform, SEARCH_PLATFORMS, is_search_platform};
pub use rate_limit::{
    RateLimitConfig as RuntimeRateLimitConfig, RateLimitKey, RateLimitRemaining, RateLimitScope,
    RateLimitState, RateLimiter, TokenBucket,
};
pub use types::*;
pub use util::*;
pub use wire::*;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const USER_AGENT: &str = concat!("exollmapi/", env!("CARGO_PKG_VERSION"));

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_constant_works() {
        assert!(!VERSION.is_empty());
    }
}
