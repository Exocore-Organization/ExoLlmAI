use serde_json::Value;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

fn learned_caps() -> &'static Mutex<HashMap<String, i64>> {
    static CAPS: OnceLock<Mutex<HashMap<String, i64>>> = OnceLock::new();
    CAPS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn stats_key(platform: &str, model_id: &str, endpoint_scope: Option<&str>) -> String {
    match endpoint_scope {
        Some(scope) if !scope.is_empty() => {
            format!("{platform}|{model_id}|{scope}")
        }
        _ => format!("{platform}|{model_id}"),
    }
}

pub fn parse_max_tokens_ceiling(message: &str) -> Option<i64> {
    let lower = message.to_lowercase();
    let param = lower.contains("max_tokens")
        || lower.contains("max_completion_tokens")
        || lower.contains("max_output_tokens")
        || lower.contains("max output tokens");
    if !param {
        return None;
    }
    let phrases = [
        "less than or equal to",
        "must be less than",
        "at most",
        "no more than",
        "cannot exceed",
        "must not exceed",
        "maximum allowed value",
        "maximum value",
        "maximum is",
        "exceeds the maximum",
        "exceeds the model's maximum",
    ];
    for phrase in phrases {
        let Some(phrase_at) = lower.find(phrase) else {
            continue;
        };
        let clause = &lower[phrase_at..lower.len().min(phrase_at + 80)];
        let mut digits = String::new();
        let mut found = false;
        for ch in clause.chars() {
            if ch.is_ascii_digit() {
                digits.push(ch);
                found = true;
            } else if found {
                break;
            }
        }
        if found {
            if let Ok(number) = digits.parse::<i64>() {
                if number >= 1024 {
                    return Some(number);
                }
            }
        }
    }
    None
}

pub fn learn_output_cap(
    platform: &str,
    model_id: &str,
    endpoint_scope: Option<&str>,
    status: u16,
    message: &str,
) -> Option<i64> {
    if status != 0 && status != 400 && status != 422 {
        return None;
    }
    let ceiling = parse_max_tokens_ceiling(message)?;
    let key = stats_key(platform, model_id, endpoint_scope);
    let mut caps = learned_caps().lock().ok()?;
    let value = caps
        .get(&key)
        .map(|current| (*current).min(ceiling))
        .unwrap_or(ceiling);
    caps.insert(key, value);
    Some(value)
}

pub fn learned_output_cap(
    platform: &str,
    model_id: &str,
    endpoint_scope: Option<&str>,
) -> Option<i64> {
    learned_caps()
        .lock()
        .ok()?
        .get(&stats_key(platform, model_id, endpoint_scope))
        .copied()
}

pub fn parse_context_floor(value: Option<&str>) -> Option<i64> {
    let value = value?.trim().to_ascii_lowercase();
    match value.as_str() {
        "" | "off" | "0" => None,
        "32k" => Some(32 * 1024),
        "128k" => Some(128 * 1024),
        "512k" => Some(512 * 1024),
        "1m" => Some(1024 * 1024),
        other => other.parse::<i64>().ok().filter(|number| *number > 0),
    }
}

pub fn is_private_literal_host(host: &str) -> bool {
    let host = host
        .trim_matches(|ch| ch == '[' || ch == ']')
        .trim_end_matches('.');
    if host.eq_ignore_ascii_case("localhost") || host.to_ascii_lowercase().ends_with(".localhost") {
        return true;
    }
    let Ok(ip) = host.parse::<IpAddr>() else {
        return false;
    };
    match ip {
        IpAddr::V4(ip) => {
            ip.is_loopback()
                || ip.is_link_local()
                || ip.is_private()
                || ip == Ipv4Addr::new(100, 100, 100, 200)
                || ip == Ipv4Addr::new(192, 0, 0, 192)
        }
        IpAddr::V6(ip) => {
            ip.is_loopback() || ip.is_unique_local() || (ip.segments()[0] & 0xffc0) == 0xfe80
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetryHintTracker {
    min_ms: Option<i64>,
    unknown: bool,
    attempts: u32,
}

impl Default for RetryHintTracker {
    fn default() -> Self {
        Self {
            min_ms: None,
            unknown: false,
            attempts: 0,
        }
    }
}

impl RetryHintTracker {
    pub fn record(&mut self, status: u16, retry_after_ms: Option<i64>) {
        self.attempts = self.attempts.saturating_add(1);
        if status != 429 || retry_after_ms.is_none() {
            self.unknown = true;
            return;
        }
        let hint = retry_after_ms.unwrap();
        self.min_ms = Some(self.min_ms.map_or(hint, |current| current.min(hint)));
    }

    pub fn retry_after_ms(&self) -> Option<i64> {
        if self.attempts == 0 || self.unknown {
            None
        } else {
            self.min_ms
        }
    }
}

pub fn normalize_reasoning_effort(value: Option<&Value>) -> Option<&'static str> {
    let value = value?.as_str()?.trim().to_ascii_lowercase();
    match value.as_str() {
        "none" | "minimal" | "low" | "medium" | "high" => match value.as_str() {
            "none" => Some("none"),
            "minimal" => Some("minimal"),
            "low" => Some("low"),
            "medium" => Some("medium"),
            "high" => Some("high"),
            _ => None,
        },
        "max" | "maximum" | "highest" | "ultra" | "xhigh" | "x-high" => Some("high"),
        "mid" | "moderate" | "balanced" | "normal" | "standard" => Some("medium"),
        "min" | "minimum" | "lowest" | "xlow" | "x-low" => Some("minimal"),
        "off" | "disabled" | "disable" => Some("none"),
        _ => None,
    }
}

fn tool_capability_state()
-> &'static Mutex<(HashMap<String, Vec<Instant>>, HashMap<String, Instant>)> {
    static STATE: OnceLock<Mutex<(HashMap<String, Vec<Instant>>, HashMap<String, Instant>)>> =
        OnceLock::new();
    STATE.get_or_init(|| Mutex::new((HashMap::new(), HashMap::new())))
}

pub fn note_tool_rejection(platform: &str, model_id: &str, endpoint_scope: Option<&str>) {
    let key = stats_key(platform, model_id, endpoint_scope);
    if let Ok(mut state) = tool_capability_state().lock() {
        let now = Instant::now();
        let recent = state
            .0
            .entry(key.clone())
            .or_default()
            .iter()
            .copied()
            .filter(|time| now.duration_since(*time) < Duration::from_secs(60 * 60))
            .collect::<Vec<_>>();
        let mut recent = recent;
        recent.push(now);
        if recent.len() >= 3 {
            state.0.remove(&key);
            state.1.insert(key, now + Duration::from_secs(6 * 60 * 60));
        } else {
            state.0.insert(key, recent);
        }
    }
}

pub fn clear_tool_rejections(platform: &str, model_id: &str, endpoint_scope: Option<&str>) {
    let key = stats_key(platform, model_id, endpoint_scope);
    if let Ok(mut state) = tool_capability_state().lock() {
        state.0.remove(&key);
        state.1.remove(&key);
    }
}

pub fn is_tool_benched(platform: &str, model_id: &str, endpoint_scope: Option<&str>) -> bool {
    let key = stats_key(platform, model_id, endpoint_scope);
    let Ok(mut state) = tool_capability_state().lock() else {
        return false;
    };
    let Some(until) = state.1.get(&key).copied() else {
        return false;
    };
    if Instant::now() >= until {
        state.1.remove(&key);
        false
    } else {
        true
    }
}

pub fn validate_tool_arguments_basic(arguments: &str, schema: &Value) -> Result<(), String> {
    let parsed: Value = serde_json::from_str(arguments)
        .map_err(|_| "tool arguments are not valid JSON".to_string())?;
    if !parsed.is_object() {
        return Err("tool arguments must be a JSON object".into());
    }
    let object = parsed.as_object().unwrap();
    if let Some(required) = schema.get("required").and_then(Value::as_array) {
        for name in required.iter().filter_map(Value::as_str) {
            if !object.contains_key(name) {
                return Err(format!("missing required tool argument '{name}'"));
            }
        }
    }
    if let Some(properties) = schema.get("properties").and_then(Value::as_object) {
        for (name, property) in properties {
            let Some(value) = object.get(name) else {
                continue;
            };
            if let Some(expected) = property.get("type").and_then(Value::as_str) {
                let matches = match expected {
                    "string" => value.is_string(),
                    "number" | "integer" => value.is_number(),
                    "boolean" => value.is_boolean(),
                    "array" => value.is_array(),
                    "object" => value.is_object(),
                    "null" => value.is_null(),
                    _ => true,
                };
                if !matches {
                    return Err(format!("tool argument '{name}' must be {expected}"));
                }
            }
        }
    }
    Ok(())
}

pub fn could_become_dialect_marker(text: &str) -> bool {
    const MARKERS: [&str; 6] = [
        "<|tool_calls_section_begin|>",
        "<|tool_call_begin|>",
        "<tool_call>",
        "<function=",
        "<dots_function_call>",
        "<function_calls>",
    ];
    let text = text.trim_start();
    text.is_empty()
        || MARKERS
            .iter()
            .any(|marker| marker.starts_with(text) && text.len() < marker.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_output_token_ceiling_only_when_parameter_and_phrase_match() {
        assert_eq!(
            parse_max_tokens_ceiling("max_tokens must be less than or equal to 65536"),
            Some(65536)
        );
        assert_eq!(
            parse_max_tokens_ceiling("input context exceeds 30000 TPM"),
            None
        );
    }

    #[test]
    fn retry_hints_require_every_attempt_to_be_a_429_with_a_hint() {
        let mut hints = RetryHintTracker::default();
        hints.record(429, Some(31_000));
        hints.record(429, Some(45_000));
        assert_eq!(hints.retry_after_ms(), Some(31_000));
        hints.record(500, None);
        assert_eq!(hints.retry_after_ms(), None);
    }

    #[test]
    fn private_literal_hosts_include_loopback_private_and_metadata() {
        assert!(is_private_literal_host("127.0.0.1"));
        assert!(is_private_literal_host("10.0.0.1"));
        assert!(is_private_literal_host("169.254.169.254"));
        assert!(is_private_literal_host("localhost"));
        assert!(!is_private_literal_host("example.com"));
    }

    #[test]
    fn tool_arguments_validate_required_and_basic_types() {
        let schema = serde_json::json!({
            "type": "object",
            "required": ["city"],
            "properties": {
                "city": { "type": "string" },
                "days": { "type": "integer" }
            }
        });
        assert!(validate_tool_arguments_basic(r#"{"city":"Paris","days":3}"#, &schema).is_ok());
        assert!(validate_tool_arguments_basic(r#"{"days":3}"#, &schema).is_err());
        assert!(validate_tool_arguments_basic(r#"{"city":42}"#, &schema).is_err());
    }
}
