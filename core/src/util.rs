use crate::{Error, Result};
use rand;
use std::collections::HashMap;
use std::net::IpAddr;
use std::time::{Duration, Instant};
use url::Url;

pub fn parse_proxy_url(url: &str) -> Result<Url> {
    Url::parse(url).map_err(|e| Error::Validation(format!("Invalid proxy URL: {}", e)))
}

pub fn is_private_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ipv4) => {
            ipv4.is_loopback()
                || ipv4.is_private()
                || ipv4.is_link_local()
                || ipv4.is_documentation()
        }
        IpAddr::V6(ipv6) => {
            ipv6.is_loopback()
                || ipv6.is_unicast_link_local()
                || ipv6.to_ipv4().map_or(false, |v4| v4.is_private())
        }
    }
}

pub fn sanitize_header_value(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_ascii_graphic() || *c == ' ')
        .collect::<String>()
        .trim()
        .to_string()
}

pub fn mask_api_key(key: &str) -> String {
    if key.len() < 5 {
        "****".to_string()
    } else if key.len() <= 8 {
        format!("****{}", &key[key.len() - 2..])
    } else {
        format!("{}...{}", &key[..4], &key[key.len() - 4..])
    }
}

pub fn redact_secrets(text: &str, secrets: &[&str]) -> String {
    let mut result = text.to_string();
    for secret in secrets {
        if !secret.is_empty() {
            result = result.replace(secret, &mask_api_key(secret));
        }
    }
    result
}

pub fn calculate_backoff(attempt: u32, base_ms: u64, max_ms: u64) -> Duration {
    let exp_backoff = base_ms * 2_u64.pow(attempt.saturating_sub(1));
    let jitter = rand::random::<u64>() % 1000;
    Duration::from_millis((exp_backoff + jitter).min(max_ms))
}

pub fn truncate_string(s: &str, max_len: usize) -> String {
    if s.len() <= max_len {
        s.to_string()
    } else {
        format!("{}...", &s[..max_len.saturating_sub(3)])
    }
}

pub fn parse_comma_separated(s: &str) -> Vec<String> {
    s.split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

pub fn merge_maps<K: Eq + std::hash::Hash + Clone, V: Clone>(
    base: &mut HashMap<K, V>,
    overlay: HashMap<K, V>,
) {
    for (k, v) in overlay {
        base.insert(k, v);
    }
}

pub struct TimedCache<K, V> {
    data: HashMap<K, (V, Instant)>,
    ttl: Duration,
    max_size: usize,
}

impl<K: Eq + std::hash::Hash + Clone, V: Clone> TimedCache<K, V> {
    pub fn new(ttl: Duration, max_size: usize) -> Self {
        Self {
            data: HashMap::new(),
            ttl,
            max_size,
        }
    }

    pub fn get(&mut self, key: &K) -> Option<V> {
        self.cleanup();
        self.data.get(key).map(|(v, _)| v.clone())
    }

    pub fn insert(&mut self, key: K, value: V) {
        self.cleanup();
        if self.data.len() >= self.max_size {
            if let Some(oldest) = self
                .data
                .iter()
                .min_by_key(|(_, (_, t))| *t)
                .map(|(k, _)| k.clone())
            {
                self.data.remove(&oldest);
            }
        }
        self.data.insert(key, (value, Instant::now()));
    }

    pub fn remove(&mut self, key: &K) -> Option<V> {
        self.data.remove(key).map(|(v, _)| v)
    }

    fn cleanup(&mut self) {
        let now = Instant::now();
        self.data
            .retain(|_, (_, t)| now.duration_since(*t) < self.ttl);
    }
}

pub fn format_duration(d: Duration) -> String {
    let secs = d.as_secs();
    if secs < 60 {
        format!("{}s", secs)
    } else if secs < 3600 {
        format!("{}m {}s", secs / 60, secs % 60)
    } else {
        format!("{}h {}m", secs / 3600, (secs % 3600) / 60)
    }
}

pub fn format_bytes(bytes: u64) -> String {
    const UNITS: &[&str] = &["B", "KB", "MB", "GB", "TB"];
    let mut size = bytes as f64;
    let mut unit_idx = 0;
    while size >= 1024.0 && unit_idx < UNITS.len() - 1 {
        size /= 1024.0;
        unit_idx += 1;
    }
    format!("{:.1} {}", size, UNITS[unit_idx])
}

pub fn generate_request_id() -> String {
    use uuid::Uuid;
    Uuid::now_v7().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_mask_api_key() {
        assert_eq!(mask_api_key("sk-1234567890"), "sk-1...7890");
        assert_eq!(mask_api_key("short"), "****rt");
        assert_eq!(mask_api_key("abcd"), "****");
        assert_eq!(mask_api_key(""), "****");
    }

    #[test]
    fn test_truncate_string() {
        assert_eq!(truncate_string("hello", 10), "hello");
        assert_eq!(truncate_string("hello world", 8), "hello...");
    }

    #[test]
    fn test_parse_comma_separated() {
        let expected: Vec<String> = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        assert_eq!(parse_comma_separated("a, b, c"), expected);
        let expected2: Vec<String> = vec!["a".to_string(), "b".to_string()];
        assert_eq!(parse_comma_separated("a,,b"), expected2);
        let empty: Vec<String> = Vec::new();
        assert_eq!(parse_comma_separated(""), empty);
    }

    #[test]
    fn test_format_bytes() {
        assert_eq!(format_bytes(500), "500.0 B");
        assert_eq!(format_bytes(1536), "1.5 KB");
        assert_eq!(format_bytes(1048576), "1.0 MB");
    }
}
