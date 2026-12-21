//! Non-streaming response transforms ported from the TypeScript `lib/` helpers:
//!
//! - `structured-output.ts`: verify/heal JSON content for `response_format`
//!   requests so a model that wraps JSON in fences or prose does not silently
//!   answer with an essay.
//! - `think-tags.ts`: split a leading `<think>…</think>` block out of `content`
//!   into the OpenAI `reasoning_content` field.
//!
//! Streaming responses are passed through unchanged for now (the TS stream path
//! buffers structured-output requests; that remains a follow-up).

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JsonEnforcement {
    Ok { content: String, healed: bool },
    Fail,
}

fn parses(text: &str) -> bool {
    !text.is_empty() && serde_json::from_str::<serde_json::Value>(text).is_ok()
}

/// Candidate slices from the first `{` to the last `}` and from the first `[`
/// to the last `]`, longest first. Longest-first keeps an incidental bracket in
/// prose from shadowing the real payload.
fn candidate_slices(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    for (open, close) in [('{', '}'), ('[', ']')] {
        if let (Some(first), Some(last)) = (text.find(open), text.rfind(close)) {
            if last > first {
                out.push(&text[first..=last]);
            }
        }
    }
    out.sort_by_key(|slice| std::cmp::Reverse(slice.len()));
    out
}

fn fenced_body(text: &str) -> Option<&str> {
    let open = text.find("```")?;
    let after_open = &text[open + 3..];
    let after_lang = after_open
        .strip_prefix("json")
        .or_else(|| after_open.strip_prefix("JSON"))
        .unwrap_or(after_open);
    let body = after_lang.trim_start_matches([' ', '\t', '\r', '\n']);
    let close = body.find("```")?;
    Some(body[..close].trim())
}

/// Enforce JSON content, healing a fenced or prose-wrapped value when possible.
pub fn enforce_json_content(content: &str) -> JsonEnforcement {
    let trimmed = content.trim();
    if trimmed.is_empty() {
        return JsonEnforcement::Fail;
    }
    if parses(trimmed) {
        return JsonEnforcement::Ok {
            content: if trimmed.len() == content.len() {
                content.to_string()
            } else {
                trimmed.to_string()
            },
            healed: trimmed != content,
        };
    }
    if let Some(inner) = fenced_body(trimmed) {
        if parses(inner) {
            return JsonEnforcement::Ok {
                content: inner.to_string(),
                healed: true,
            };
        }
    }
    for slice in candidate_slices(trimmed) {
        if parses(slice) {
            return JsonEnforcement::Ok {
                content: slice.to_string(),
                healed: true,
            };
        }
    }
    JsonEnforcement::Fail
}

/// Split a leading `<think>…</think>` block from a message.
pub fn split_think_tags(content: &str) -> (String, Option<String>) {
    let trimmed = content.trim_start();
    let Some(rest) = trimmed.strip_prefix("<think") else {
        return (content.to_string(), None);
    };
    let Some(open_end) = rest.find('>') else {
        return (content.to_string(), None);
    };
    let after_open = &rest[open_end + 1..];
    let Some(close_start) = after_open.find("</think") else {
        return (content.to_string(), None);
    };
    let Some(close_end) = after_open[close_start..].find('>') else {
        return (content.to_string(), None);
    };
    let reasoning = after_open[..close_start].trim().to_string();
    let remainder = after_open[close_start + close_end + 1..]
        .trim_start()
        .to_string();
    if reasoning.is_empty() {
        return (remainder, None);
    }
    (remainder, Some(reasoning))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ThinkStreamState {
    Lead,
    Thinking,
    AfterClose,
    Passthrough,
}

pub struct ThinkTagStreamFilter {
    state: ThinkStreamState,
    pending: String,
}

impl Default for ThinkTagStreamFilter {
    fn default() -> Self {
        Self {
            state: ThinkStreamState::Lead,
            pending: String::new(),
        }
    }
}

impl ThinkTagStreamFilter {
    fn longest_close_prefix_suffix(text: &str) -> usize {
        const CLOSE: &str = "</think>";
        let max = text.len().min(CLOSE.len() - 1);
        for len in (1..=max).rev() {
            if text.ends_with(&CLOSE[..len]) {
                return len;
            }
        }
        0
    }

    pub fn push(&mut self, text: &str) -> (String, String) {
        let mut content = String::new();
        let mut reasoning = String::new();
        let mut input = format!("{}{}", self.pending, text);
        self.pending.clear();

        while !input.is_empty() {
            match self.state {
                ThinkStreamState::Lead => {
                    let trimmed = input.trim_start();
                    if trimmed.is_empty() {
                        if input.len() > 512 {
                            self.state = ThinkStreamState::Passthrough;
                            content.push_str(&input);
                        } else {
                            self.pending = input.clone();
                        }
                        input.clear();
                    } else if trimmed.starts_with("<think>") {
                        self.state = ThinkStreamState::Thinking;
                        input = trimmed
                            .strip_prefix("<think>")
                            .unwrap_or(trimmed)
                            .to_string();
                    } else if "<think>".starts_with(trimmed) {
                        self.pending = input.clone();
                        input.clear();
                    } else {
                        self.state = ThinkStreamState::Passthrough;
                        content.push_str(&input);
                        input.clear();
                    }
                }
                ThinkStreamState::Thinking => {
                    if let Some(index) = input.find("</think>") {
                        reasoning.push_str(&input[..index]);
                        input = input[index + "</think>".len()..].to_string();
                        self.state = ThinkStreamState::AfterClose;
                    } else {
                        let hold = Self::longest_close_prefix_suffix(&input);
                        if hold > 0 {
                            reasoning.push_str(&input[..input.len() - hold]);
                            self.pending = input[input.len() - hold..].to_string();
                        } else {
                            reasoning.push_str(&input);
                        }
                        input.clear();
                    }
                }
                ThinkStreamState::AfterClose => {
                    let trimmed = input.trim_start();
                    if !trimmed.is_empty() {
                        self.state = ThinkStreamState::Passthrough;
                    }
                    input = trimmed.to_string();
                }
                ThinkStreamState::Passthrough => {
                    content.push_str(&input);
                    input.clear();
                }
            }
        }
        (content, reasoning)
    }

    pub fn flush(&mut self) -> (String, String) {
        let held = std::mem::take(&mut self.pending);
        if self.state == ThinkStreamState::Thinking {
            self.state = ThinkStreamState::Passthrough;
            (String::new(), held)
        } else {
            self.state = ThinkStreamState::Passthrough;
            (held, String::new())
        }
    }
}

fn sse_content(bytes: &[u8]) -> Vec<String> {
    let mut content = Vec::new();
    let text = String::from_utf8_lossy(bytes);
    for line in text.lines() {
        let Some(data) = line.strip_prefix("data:") else {
            continue;
        };
        let data = data.trim();
        if data.is_empty() || data == "[DONE]" {
            continue;
        }
        if let Ok(chunk) = serde_json::from_str::<serde_json::Value>(data) {
            if let Some(delta) = chunk
                .pointer("/choices/0/delta/content")
                .and_then(serde_json::Value::as_str)
            {
                content.push(delta.to_string());
            }
        }
    }
    content
}

pub fn transform_sse_stream(bytes: &[u8], wants_json: bool) -> Option<Vec<u8>> {
    let mut filter = ThinkTagStreamFilter::default();
    let full_text = String::from_utf8_lossy(bytes);
    let text = full_text.as_ref();
    let mut output = String::new();
    let mut first_content = wants_json;

    if wants_json {
        let joined = sse_content(bytes).join("");
        match enforce_json_content(&joined) {
            JsonEnforcement::Ok { .. } => {}
            JsonEnforcement::Fail => return None,
        }
    }

    for line in text.split_inclusive('\n') {
        let line_body = line.trim_end_matches(['\r', '\n']);
        let newline = &line[line_body.len()..];
        let Some(data) = line_body.strip_prefix("data:") else {
            output.push_str(line);
            continue;
        };
        let data = data.trim();
        if data.is_empty() || data == "[DONE]" {
            output.push_str(line);
            continue;
        }
        let mut chunk = match serde_json::from_str::<serde_json::Value>(data) {
            Ok(chunk) => chunk,
            Err(_) => {
                output.push_str(line);
                continue;
            }
        };
        let raw = chunk
            .pointer("/choices/0/delta/content")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string);
        if let Some(raw) = raw {
            let (content, reasoning) = filter.push(&raw);
            let content = if wants_json && first_content {
                first_content = false;
                match enforce_json_content(&sse_content(bytes).join("")) {
                    JsonEnforcement::Ok { content, .. } => content,
                    JsonEnforcement::Fail => return None,
                }
            } else if wants_json {
                String::new()
            } else {
                content
            };
            if let Some(delta) = chunk.pointer_mut("/choices/0/delta") {
                delta["content"] = if content.is_empty() {
                    serde_json::Value::Null
                } else {
                    serde_json::json!(content)
                };
                if !reasoning.is_empty() {
                    delta["reasoning_content"] = serde_json::json!(reasoning);
                }
            }
        }
        output.push_str("data:");
        output.push_str(&chunk.to_string());
        output.push_str(newline);
    }

    let (tail_content, tail_reasoning) = filter.flush();
    if !tail_content.is_empty() || !tail_reasoning.is_empty() {
        let tail = serde_json::json!({
            "choices": [{
                "index": 0,
                "delta": {
                    "content": if tail_content.is_empty() { serde_json::Value::Null } else { serde_json::json!(tail_content) },
                    "reasoning_content": if tail_reasoning.is_empty() { serde_json::Value::Null } else { serde_json::json!(tail_reasoning) }
                },
                "finish_reason": null
            }]
        });
        output.push_str("data:");
        output.push_str(&tail.to_string());
        output.push('\n');
    }
    Some(output.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_json_passes_through() {
        assert_eq!(
            enforce_json_content("{\"city\":\"Paris\"}"),
            JsonEnforcement::Ok {
                content: "{\"city\":\"Paris\"}".into(),
                healed: false
            }
        );
    }

    #[test]
    fn fenced_json_is_healed() {
        let healed = enforce_json_content("```json\n{\"city\":\"Paris\"}\n```");
        assert_eq!(
            healed,
            JsonEnforcement::Ok {
                content: "{\"city\":\"Paris\"}".into(),
                healed: true
            }
        );
    }

    #[test]
    fn prose_wrapped_json_is_healed() {
        let healed = enforce_json_content("Here is the JSON: {\"city\":\"Paris\"} thanks");
        assert_eq!(
            healed,
            JsonEnforcement::Ok {
                content: "{\"city\":\"Paris\"}".into(),
                healed: true
            }
        );
    }

    #[test]
    fn prose_without_json_fails() {
        assert_eq!(enforce_json_content("Paris"), JsonEnforcement::Fail);
    }

    #[test]
    fn think_block_is_split() {
        let (content, reasoning) = split_think_tags("<think>plan</think>Answer");
        assert_eq!(content, "Answer");
        assert_eq!(reasoning.as_deref(), Some("plan"));
    }

    #[test]
    fn ordinary_content_is_untouched() {
        let (content, reasoning) = split_think_tags("Just an answer");
        assert_eq!(content, "Just an answer");
        assert_eq!(reasoning, None);
    }

    #[test]
    fn stream_filter_extracts_split_think_tag() {
        let mut filter = ThinkTagStreamFilter::default();
        let (content, reasoning) = filter.push("<thi");
        assert!(content.is_empty());
        assert!(reasoning.is_empty());
        let (content, reasoning) = filter.push("nk>plan</thi");
        assert!(content.is_empty());
        assert_eq!(reasoning, "plan");
        let (content, reasoning) = filter.push("nk>Answer");
        assert_eq!(content, "Answer");
        assert!(reasoning.is_empty());
    }

    #[test]
    fn sse_json_hold_rejects_prose_and_heals_fences() {
        let bytes = b"data: {\"choices\":[{\"delta\":{\"content\":\"Paris\"}}]}\n\n";
        assert!(transform_sse_stream(bytes, true).is_none());
        let bytes = b"data: {\"choices\":[{\"delta\":{\"content\":\"```json\\n{\\\"city\\\":\\\"Paris\\\"}\\n```\"}}]}\n\n";
        let output = String::from_utf8(transform_sse_stream(bytes, true).unwrap()).unwrap();
        assert!(output.contains("{\\\"city\\\":\\\"Paris\\\"}"));
    }
}
