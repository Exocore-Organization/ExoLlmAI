use std::fs;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use serde_json::{Map, Value, json};
use thiserror::Error;

const API_BASE_URL: &str = "http://127.0.0.1:20087/v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Agent {
    ClaudeCode,
    Codex,
}

impl Agent {
    pub const ALL: [Self; 2] = [Self::ClaudeCode, Self::Codex];

    pub const fn id(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude-code",
            Self::Codex => "codex",
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::ClaudeCode => "Claude Code (settings.json)",
            Self::Codex => "OpenAI Codex CLI (config.toml)",
        }
    }

    pub fn config_path(self, home: &Path) -> PathBuf {
        match self {
            Self::ClaudeCode => home.join(".claude").join("settings.json"),
            Self::Codex => home.join(".codex").join("config.toml"),
        }
    }

    pub fn merge_config(self, current: Option<&str>) -> Result<String, AgentSetupError> {
        match self {
            Self::ClaudeCode => merge_claude_settings(current),
            Self::Codex => merge_codex_config(current),
        }
    }

    pub fn from_id(id: &str) -> Result<Self, AgentSetupError> {
        id.parse()
    }
}

impl FromStr for Agent {
    type Err = AgentSetupError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.to_ascii_lowercase().as_str() {
            "claude-code" | "claude" => Ok(Self::ClaudeCode),
            "codex" | "codex-cli" => Ok(Self::Codex),
            _ => Err(AgentSetupError::UnsupportedAgent(value.to_owned())),
        }
    }
}

#[derive(Debug, Error)]
pub enum AgentSetupError {
    #[error("unsupported agent `{0}`; supported agents: claude-code, codex")]
    UnsupportedAgent(String),
    #[error("invalid existing agent config: {0}")]
    InvalidConfig(String),
    #[error("could not access agent config: {0}")]
    Io(#[from] std::io::Error),
    #[error("could not serialize agent config: {0}")]
    Serialization(#[from] serde_json::Error),
    #[error("could not serialize Codex TOML config: {0}")]
    TomlSerialization(#[from] toml::ser::Error),
}

pub fn write_config(agent: Agent, home: &Path) -> Result<PathBuf, AgentSetupError> {
    let path = agent.config_path(home);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let existing = match fs::read_to_string(&path) {
        Ok(contents) => Some(contents),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    let updated = agent.merge_config(existing.as_deref())?;
    fs::write(&path, updated)?;
    Ok(path)
}

fn merge_claude_settings(current: Option<&str>) -> Result<String, AgentSetupError> {
    let mut settings: Value = match current {
        Some(contents) => serde_json::from_str(contents)
            .map_err(|error| AgentSetupError::InvalidConfig(error.to_string()))?,
        None => json!({}),
    };
    let root = settings
        .as_object_mut()
        .ok_or_else(|| AgentSetupError::InvalidConfig("settings must be a JSON object".into()))?;
    let env = root
        .entry("env")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| AgentSetupError::InvalidConfig("settings.env must be an object".into()))?;
    env.insert(
        "ANTHROPIC_BASE_URL".into(),
        Value::String(API_BASE_URL.into()),
    );
    serde_json::to_string_pretty(&settings).map_err(Into::into)
}

fn merge_codex_config(current: Option<&str>) -> Result<String, AgentSetupError> {
    let mut config: toml::Value = match current {
        Some(contents) => toml::from_str(contents)
            .map_err(|error: toml::de::Error| AgentSetupError::InvalidConfig(error.to_string()))?,
        None => toml::Value::Table(toml::map::Map::new()),
    };
    let root = config.as_table_mut().ok_or_else(|| {
        AgentSetupError::InvalidConfig("Codex config must be a TOML table".into())
    })?;
    root.insert(
        "model_provider".into(),
        toml::Value::String("exollmai".into()),
    );
    let providers = root
        .entry("model_providers")
        .or_insert_with(|| toml::Value::Table(toml::map::Map::new()))
        .as_table_mut()
        .ok_or_else(|| {
            AgentSetupError::InvalidConfig("model_providers must be a TOML table".into())
        })?;
    let provider = providers
        .entry("exollmai")
        .or_insert_with(|| toml::Value::Table(toml::map::Map::new()))
        .as_table_mut()
        .ok_or_else(|| {
            AgentSetupError::InvalidConfig("model_providers.exollmai must be a table".into())
        })?;
    provider.insert("name".into(), toml::Value::String("ExoLlmAI".into()));
    provider.insert("base_url".into(), toml::Value::String(API_BASE_URL.into()));
    provider.insert("wire_api".into(), toml::Value::String("responses".into()));
    provider.insert("requires_openai_auth".into(), toml::Value::Boolean(true));
    toml::to_string_pretty(&config).map_err(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_settings_merge_preserves_existing_values() {
        let output = Agent::ClaudeCode
            .merge_config(Some(
                r#"{"theme":"dark","env":{"ANTHROPIC_AUTH_TOKEN":"kept"}}"#,
            ))
            .unwrap();
        let value: Value = serde_json::from_str(&output).unwrap();
        assert_eq!(value["theme"], "dark");
        assert_eq!(value["env"]["ANTHROPIC_AUTH_TOKEN"], "kept");
        assert_eq!(value["env"]["ANTHROPIC_BASE_URL"], API_BASE_URL);
    }

    #[test]
    fn codex_config_adds_provider_without_dropping_other_settings() {
        let output = Agent::Codex
            .merge_config(Some("model = \"gpt-test\"\n"))
            .unwrap();
        let value: toml::Value = toml::from_str(&output).unwrap();
        assert_eq!(value["model"].as_str(), Some("gpt-test"));
        assert_eq!(
            value["model_providers"]["exollmai"]["base_url"].as_str(),
            Some(API_BASE_URL)
        );
        assert_eq!(value["model_provider"].as_str(), Some("exollmai"));
    }

    #[test]
    fn config_path_is_agent_specific() {
        let home = Path::new("/home/test-user");
        assert_eq!(
            Agent::ClaudeCode.config_path(home),
            home.join(".claude/settings.json")
        );
        assert_eq!(
            Agent::Codex.config_path(home),
            home.join(".codex/config.toml")
        );
    }

    #[test]
    fn write_config_updates_existing_settings_in_place() {
        let home = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../target")
            .join(format!("desktop-config-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        let path = Agent::ClaudeCode.config_path(&home);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, r#"{"env":{"ANTHROPIC_AUTH_TOKEN":"kept"}}"#).unwrap();

        assert_eq!(write_config(Agent::ClaudeCode, &home).unwrap(), path);
        let value: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(value["env"]["ANTHROPIC_AUTH_TOKEN"], "kept");
        assert_eq!(value["env"]["ANTHROPIC_BASE_URL"], API_BASE_URL);
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn malformed_existing_settings_are_not_overwritten() {
        let home = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../target")
            .join(format!(
                "desktop-config-invalid-test-{}",
                std::process::id()
            ));
        let _ = fs::remove_dir_all(&home);
        let path = Agent::ClaudeCode.config_path(&home);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "{not-json").unwrap();

        assert!(write_config(Agent::ClaudeCode, &home).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "{not-json");
        fs::remove_dir_all(home).unwrap();
    }
}
