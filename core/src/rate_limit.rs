use crate::{Error, Result};
use dashmap::DashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;
use tokio::time::interval;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RateLimitKey {
    pub identifier: String,
    pub scope: RateLimitScope,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RateLimitScope {
    Global,
    PerKey,
    PerModel,
    PerProvider,
    PerIp,
    Custom(u64),
}

#[derive(Debug, Clone)]
pub struct RateLimitConfig {
    pub requests_per_minute: u32,
    pub requests_per_day: u32,
    pub tokens_per_minute: u32,
    pub tokens_per_day: u32,
    pub burst_allowance: f32,
}

#[derive(Debug, Clone)]
pub struct RateLimitState {
    pub minute_requests: u32,
    pub day_requests: u32,
    pub minute_tokens: u32,
    pub day_tokens: u32,
    pub minute_window_start: Instant,
    pub day_window_start: Instant,
}

impl Default for RateLimitState {
    fn default() -> Self {
        let now = Instant::now();
        Self {
            minute_requests: 0,
            day_requests: 0,
            minute_tokens: 0,
            day_tokens: 0,
            minute_window_start: now,
            day_window_start: now,
        }
    }
}

impl RateLimitState {
    pub fn check_and_increment(&mut self, tokens: u32, config: &RateLimitConfig) -> Result<()> {
        self.maybe_reset_windows();

        let burst_rpm = (config.requests_per_minute as f32 * config.burst_allowance) as u32;
        let burst_tpm = (config.tokens_per_minute as f32 * config.burst_allowance) as u32;

        if self.minute_requests >= burst_rpm {
            return Err(Error::RateLimit(format!(
                "RPM limit exceeded: {}/{}",
                self.minute_requests, burst_rpm
            )));
        }

        if self.day_requests >= config.requests_per_day {
            return Err(Error::RateLimit(format!(
                "RPD limit exceeded: {}/{}",
                self.day_requests, config.requests_per_day
            )));
        }

        if self.minute_tokens + tokens > burst_tpm {
            return Err(Error::RateLimit(format!(
                "TPM limit exceeded: {}/{}",
                self.minute_tokens + tokens,
                burst_tpm
            )));
        }

        if self.day_tokens + tokens > config.tokens_per_day {
            return Err(Error::RateLimit(format!(
                "TPD limit exceeded: {}/{}",
                self.day_tokens + tokens,
                config.tokens_per_day
            )));
        }

        self.minute_requests += 1;
        self.day_requests += 1;
        self.minute_tokens += tokens;
        self.day_tokens += tokens;

        Ok(())
    }

    fn maybe_reset_windows(&mut self) {
        let now = Instant::now();
        if now.duration_since(self.minute_window_start) >= Duration::from_secs(60) {
            self.minute_requests = 0;
            self.minute_tokens = 0;
            self.minute_window_start = now;
        }
        if now.duration_since(self.day_window_start) >= Duration::from_secs(86400) {
            self.day_requests = 0;
            self.day_tokens = 0;
            self.day_window_start = now;
        }
    }

    pub fn remaining(&self, config: &RateLimitConfig) -> RateLimitRemaining {
        let burst_rpm = (config.requests_per_minute as f32 * config.burst_allowance) as u32;
        let burst_tpm = (config.tokens_per_minute as f32 * config.burst_allowance) as u32;

        RateLimitRemaining {
            rpm: burst_rpm.saturating_sub(self.minute_requests),
            rpd: config.requests_per_day.saturating_sub(self.day_requests),
            tpm: burst_tpm.saturating_sub(self.minute_tokens),
            tpd: config.tokens_per_day.saturating_sub(self.day_tokens),
        }
    }
}

#[derive(Debug, Clone)]
pub struct RateLimitRemaining {
    pub rpm: u32,
    pub rpd: u32,
    pub tpm: u32,
    pub tpd: u32,
}

pub struct RateLimiter {
    states: Arc<DashMap<RateLimitKey, Mutex<RateLimitState>>>,
    default_config: RateLimitConfig,
    cleanup_interval: Duration,
}

impl RateLimiter {
    pub fn new(default_config: RateLimitConfig) -> Self {
        let limiter = Self {
            states: Arc::new(DashMap::new()),
            default_config,
            cleanup_interval: Duration::from_secs(300),
        };
        limiter.start_cleanup_task();
        limiter
    }

    fn start_cleanup_task(&self) {
        let states = self.states.clone();
        let cleanup_interval = self.cleanup_interval;
        tokio::spawn(async move {
            let mut ticker = interval(cleanup_interval);
            loop {
                ticker.tick().await;
                let now = Instant::now();
                states.retain(|_, state| {
                    let mut guard = state.blocking_lock();
                    guard.maybe_reset_windows();
                    now.duration_since(guard.day_window_start) < Duration::from_secs(86400 * 2)
                });
            }
        });
    }

    pub async fn check_limit(
        &self,
        key: RateLimitKey,
        tokens: u32,
        config: Option<&RateLimitConfig>,
    ) -> Result<RateLimitRemaining> {
        let config = config.unwrap_or(&self.default_config);

        let state = self
            .states
            .entry(key)
            .or_insert_with(|| Mutex::new(RateLimitState::default()));
        let mut guard = state.lock().await;

        guard.check_and_increment(tokens, config)?;
        Ok(guard.remaining(config))
    }

    pub async fn get_remaining(&self, key: &RateLimitKey) -> Option<RateLimitRemaining> {
        let state = self.states.get(key)?;
        let mut guard = state.lock().await;
        guard.maybe_reset_windows();
        Some(guard.remaining(&self.default_config))
    }

    pub async fn reset(&self, key: &RateLimitKey) -> bool {
        self.states.remove(key).is_some()
    }

    pub async fn get_all_keys(&self) -> Vec<RateLimitKey> {
        self.states
            .iter()
            .map(|entry| entry.key().clone())
            .collect()
    }
}

impl Default for RateLimiter {
    fn default() -> Self {
        Self::new(RateLimitConfig {
            requests_per_minute: 60,
            requests_per_day: 1000,
            tokens_per_minute: 50000,
            tokens_per_day: 1000000,
            burst_allowance: 1.5,
        })
    }
}

#[derive(Debug, Clone)]
pub struct TokenBucket {
    capacity: u32,
    tokens: f64,
    refill_rate: f64,
    last_refill: Instant,
}

impl TokenBucket {
    pub fn new(capacity: u32, refill_per_second: f64) -> Self {
        Self {
            capacity,
            tokens: capacity as f64,
            refill_rate: refill_per_second,
            last_refill: Instant::now(),
        }
    }

    pub fn try_consume(&mut self, tokens: u32) -> bool {
        self.refill();
        if self.tokens >= tokens as f64 {
            self.tokens -= tokens as f64;
            true
        } else {
            false
        }
    }

    pub fn available(&mut self) -> u32 {
        self.refill();
        self.tokens.floor() as u32
    }

    fn refill(&mut self) {
        let now = Instant::now();
        let elapsed = now.duration_since(self.last_refill).as_secs_f64();
        self.tokens = (self.tokens + elapsed * self.refill_rate).min(self.capacity as f64);
        self.last_refill = now;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_rate_limiter_basic() {
        let limiter = RateLimiter::new(RateLimitConfig {
            requests_per_minute: 10,
            requests_per_day: 100,
            tokens_per_minute: 1000,
            tokens_per_day: 10000,
            burst_allowance: 1.0,
        });

        let key = RateLimitKey {
            identifier: "test-key".into(),
            scope: RateLimitScope::PerKey,
        };

        for i in 1..=10 {
            let result = limiter.check_limit(key.clone(), 100, None).await;
            assert!(result.is_ok(), "Request {} should succeed", i);
        }

        let result = limiter.check_limit(key.clone(), 100, None).await;
        assert!(result.is_err(), "Request 11 should fail");
    }

    #[test]
    fn test_token_bucket() {
        let mut bucket = TokenBucket::new(100, 10.0);
        assert!(bucket.try_consume(50));
        assert_eq!(bucket.available(), 50);
        assert!(bucket.try_consume(50));
        assert_eq!(bucket.available(), 0);
        assert!(!bucket.try_consume(1));
    }
}
