-- Consolidated original FreeLLMAPI schema (mirrors migrations 001..057 final state).
-- Replaces the legacy skeleton tables from 001..010 with the original design.

DROP TABLE IF EXISTS sessions;
DROP TABLE IF EXISTS users;
DROP TABLE IF EXISTS api_keys;
DROP TABLE IF EXISTS catalog_models;
DROP TABLE IF EXISTS catalog_versions;
DROP TABLE IF EXISTS key_usage_log;
DROP TABLE IF EXISTS fallback_chains;
DROP TABLE IF EXISTS model_penalties;
DROP TABLE IF EXISTS usage_analytics;
DROP TABLE IF EXISTS daily_aggregates;
DROP TABLE IF EXISTS key_daily_aggregates;
DROP TABLE IF EXISTS model_daily_aggregates;
DROP TABLE IF EXISTS request_logs;
DROP TABLE IF EXISTS custom_models;
DROP TABLE IF EXISTS config;
DROP TABLE IF EXISTS rate_limit_counters;
DROP TABLE IF EXISTS provider_quotas;
DROP TABLE IF EXISTS key_budgets;
DROP TABLE IF EXISTS budget_alerts;
DROP TABLE IF EXISTS quota_forecasts;
DROP TABLE IF EXISTS oidc_states;

-- ── Catalog / models ────────────────────────────────────────────────────────
CREATE TABLE IF NOT EXISTS models (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  platform TEXT NOT NULL,
  model_id TEXT NOT NULL,
  display_name TEXT NOT NULL,
  intelligence_rank INTEGER NOT NULL,
  speed_rank INTEGER NOT NULL,
  size_label TEXT NOT NULL DEFAULT '',
  rpm_limit INTEGER,
  rpd_limit INTEGER,
  tpm_limit INTEGER,
  tpd_limit INTEGER,
  monthly_token_budget TEXT NOT NULL DEFAULT '',
  context_window INTEGER,
  enabled INTEGER NOT NULL DEFAULT 1,
  supports_vision INTEGER NOT NULL DEFAULT 0,
  key_id INTEGER,
  supports_tools INTEGER NOT NULL DEFAULT 0,
  paid_input_per_m REAL,
  paid_output_per_m REAL,
  source TEXT NOT NULL DEFAULT 'catalog',
  endpoint_scope TEXT NOT NULL DEFAULT '',
  UNIQUE(platform, model_id, endpoint_scope)
);
CREATE INDEX IF NOT EXISTS idx_models_endpoint_scope ON models(endpoint_scope) WHERE endpoint_scope <> '';

CREATE TABLE IF NOT EXISTS model_overrides (
  platform TEXT NOT NULL,
  model_id TEXT NOT NULL,
  overrides_json TEXT NOT NULL DEFAULT '{}',
  updated_at TEXT NOT NULL DEFAULT (datetime('now')),
  PRIMARY KEY (platform, model_id)
);

CREATE TABLE IF NOT EXISTS catalog_model_tombstones (
  kind TEXT NOT NULL DEFAULT 'chat',
  platform TEXT NOT NULL,
  model_id TEXT NOT NULL,
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  source TEXT NOT NULL DEFAULT 'user',
  reason TEXT,
  PRIMARY KEY (kind, platform, model_id)
);

CREATE TABLE IF NOT EXISTS custom_model_tombstones (
  endpoint_scope TEXT NOT NULL,
  model_id TEXT NOT NULL,
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  PRIMARY KEY (endpoint_scope, model_id)
);

CREATE TABLE IF NOT EXISTS fallback_config (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  model_db_id INTEGER NOT NULL REFERENCES models(id),
  priority INTEGER NOT NULL,
  enabled INTEGER NOT NULL DEFAULT 1,
  UNIQUE(model_db_id)
);

CREATE TABLE IF NOT EXISTS embedding_models (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  family TEXT NOT NULL,
  platform TEXT NOT NULL,
  model_id TEXT NOT NULL,
  display_name TEXT NOT NULL,
  dimensions INTEGER NOT NULL,
  max_input_tokens INTEGER,
  priority INTEGER NOT NULL DEFAULT 0,
  enabled INTEGER NOT NULL DEFAULT 1,
  quota_label TEXT NOT NULL DEFAULT '',
  key_id INTEGER,
  rpm_limit INTEGER,
  rpd_limit INTEGER,
  tpm_limit INTEGER,
  tpd_limit INTEGER,
  input_type TEXT,
  source TEXT NOT NULL DEFAULT 'catalog',
  UNIQUE(platform, model_id)
);

CREATE TABLE IF NOT EXISTS media_models (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  platform TEXT NOT NULL,
  model_id TEXT NOT NULL,
  display_name TEXT NOT NULL,
  modality TEXT NOT NULL,
  priority INTEGER NOT NULL DEFAULT 0,
  enabled INTEGER NOT NULL DEFAULT 1,
  quota_label TEXT NOT NULL DEFAULT '',
  key_id INTEGER,
  meta_json TEXT,
  endpoint_scope TEXT NOT NULL DEFAULT '',
  source TEXT NOT NULL DEFAULT 'catalog',
  UNIQUE(platform, model_id, endpoint_scope)
);
CREATE INDEX IF NOT EXISTS idx_media_models_key_id ON media_models(key_id);

CREATE TABLE IF NOT EXISTS quirks (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  slug TEXT NOT NULL UNIQUE,
  title TEXT NOT NULL,
  body TEXT NOT NULL DEFAULT '',
  severity TEXT NOT NULL DEFAULT 'info',
  created_at_ms INTEGER NOT NULL,
  updated_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS quirk_targets (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  quirk_id INTEGER NOT NULL REFERENCES quirks(id) ON DELETE CASCADE,
  platform TEXT,
  model_glob TEXT
);
CREATE INDEX IF NOT EXISTS idx_quirk_targets_quirk ON quirk_targets(quirk_id);

-- ── Keys / identity / access ────────────────────────────────────────────────
CREATE TABLE IF NOT EXISTS api_keys (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  platform TEXT NOT NULL,
  label TEXT NOT NULL DEFAULT '',
  encrypted_key TEXT NOT NULL,
  iv TEXT NOT NULL,
  auth_tag TEXT NOT NULL,
  status TEXT NOT NULL DEFAULT 'unknown',
  enabled INTEGER NOT NULL DEFAULT 1,
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  last_checked_at TEXT,
  base_url TEXT,
  last_health_error TEXT,
  model_scope_json TEXT,
  proxy_encrypted TEXT,
  proxy_iv TEXT,
  proxy_auth_tag TEXT,
  monthly_request_cap INTEGER NOT NULL DEFAULT 0,
  monthly_token_cap INTEGER NOT NULL DEFAULT 0,
  group_label TEXT,
  last_healthy_at TEXT,
  verification_basis TEXT
);
CREATE INDEX IF NOT EXISTS idx_api_keys_platform ON api_keys(platform);

CREATE TABLE IF NOT EXISTS users (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  email TEXT NOT NULL UNIQUE,
  password_hash TEXT NOT NULL,
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  has_local_password INTEGER NOT NULL DEFAULT 1
);

CREATE TABLE IF NOT EXISTS sessions (
  token_hash TEXT PRIMARY KEY,
  user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  expires_at_ms INTEGER NOT NULL,
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  auth_source TEXT NOT NULL DEFAULT 'password',
  reauthenticated_at_ms INTEGER
);
CREATE INDEX IF NOT EXISTS idx_sessions_user ON sessions(user_id);

CREATE TABLE IF NOT EXISTS user_oidc_identities (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  issuer TEXT NOT NULL,
  subject TEXT NOT NULL,
  email TEXT,
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  UNIQUE (issuer, subject)
);

CREATE TABLE IF NOT EXISTS client_profiles (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  name TEXT NOT NULL,
  token_hash TEXT NOT NULL UNIQUE,
  encrypted_key TEXT NOT NULL,
  iv TEXT NOT NULL,
  auth_tag TEXT NOT NULL,
  system_prompt TEXT,
  enabled INTEGER NOT NULL DEFAULT 1,
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS url_tokens (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  token_hash TEXT NOT NULL UNIQUE,
  label TEXT NOT NULL DEFAULT '',
  token_prefix TEXT NOT NULL,
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  last_used_at TEXT,
  revoked_at TEXT
);

-- ── Routing / profiles / settings / quota ───────────────────────────────────
CREATE TABLE IF NOT EXISTS profiles (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  name TEXT NOT NULL,
  emoji TEXT NOT NULL DEFAULT '',
  color TEXT NOT NULL DEFAULT '#6366f1',
  type TEXT NOT NULL DEFAULT 'custom',
  is_favorite INTEGER NOT NULL DEFAULT 0,
  sort_order INTEGER NOT NULL DEFAULT 0,
  auto_sort TEXT,
  layout_config TEXT,
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  routing_strategy TEXT,
  auto_include_new_models INTEGER NOT NULL DEFAULT 1
);

CREATE TABLE IF NOT EXISTS profile_models (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  profile_id INTEGER NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
  model_db_id INTEGER NOT NULL REFERENCES models(id) ON DELETE CASCADE,
  priority INTEGER NOT NULL,
  enabled INTEGER NOT NULL DEFAULT 1,
  UNIQUE(profile_id, model_db_id)
);

CREATE TABLE IF NOT EXISTS settings (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS provider_quota_state (
  platform TEXT NOT NULL,
  key_id INTEGER NOT NULL,
  quota_pool_key TEXT NOT NULL,
  metric TEXT NOT NULL,
  limit_value INTEGER,
  remaining_value INTEGER,
  reset_at TEXT,
  reset_strategy TEXT NOT NULL DEFAULT 'unknown',
  source TEXT NOT NULL DEFAULT 'probe',
  confidence REAL NOT NULL DEFAULT 0,
  notes TEXT,
  observed_at TEXT NOT NULL DEFAULT (datetime('now')),
  updated_at TEXT NOT NULL DEFAULT (datetime('now')),
  PRIMARY KEY (platform, key_id, quota_pool_key, metric)
);
CREATE INDEX IF NOT EXISTS idx_provider_quota_state_platform ON provider_quota_state(platform, key_id, updated_at);
CREATE INDEX IF NOT EXISTS idx_provider_quota_state_reset_at ON provider_quota_state(reset_at);

CREATE TABLE IF NOT EXISTS provider_quota_observations (
  id TEXT PRIMARY KEY,
  platform TEXT NOT NULL,
  key_id INTEGER NOT NULL,
  provider_account_id TEXT,
  model_id TEXT,
  quota_pool_key TEXT NOT NULL,
  metric TEXT NOT NULL,
  status_code INTEGER,
  limit_value INTEGER,
  remaining_value INTEGER,
  reset_at TEXT,
  retry_after_ms INTEGER,
  reset_strategy TEXT NOT NULL DEFAULT 'unknown',
  source TEXT NOT NULL DEFAULT 'probe',
  confidence REAL NOT NULL DEFAULT 0,
  notes TEXT,
  raw_json TEXT,
  endpoint TEXT,
  observed_at TEXT NOT NULL DEFAULT (datetime('now')),
  created_at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX IF NOT EXISTS idx_provider_quota_observations_platform ON provider_quota_observations(platform, key_id, observed_at);
CREATE INDEX IF NOT EXISTS idx_provider_quota_observations_reset_at ON provider_quota_observations(reset_at);

-- ── Requests / telemetry / analytics ────────────────────────────────────────
CREATE TABLE IF NOT EXISTS requests (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  platform TEXT NOT NULL,
  model_id TEXT NOT NULL,
  key_id INTEGER,
  status TEXT NOT NULL,
  input_tokens INTEGER NOT NULL DEFAULT 0,
  output_tokens INTEGER NOT NULL DEFAULT 0,
  latency_ms INTEGER NOT NULL DEFAULT 0,
  error TEXT,
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  requested_model TEXT,
  ttfb_ms INTEGER,
  client_agent TEXT,
  client_ip TEXT,
  client_user_agent TEXT,
  served_model TEXT,
  model_db_id INTEGER,
  caller TEXT,
  request_type TEXT NOT NULL DEFAULT 'chat',
  failure_attribution TEXT,
  media_model_db_id INTEGER
);
CREATE INDEX IF NOT EXISTS idx_requests_created_at ON requests(created_at);
CREATE INDEX IF NOT EXISTS idx_requests_platform ON requests(platform);
CREATE INDEX IF NOT EXISTS idx_requests_key_id ON requests(key_id);
CREATE INDEX IF NOT EXISTS idx_requests_media_model_db_id ON requests(media_model_db_id);

CREATE TABLE IF NOT EXISTS request_attempts (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  request_id INTEGER NOT NULL REFERENCES requests(id) ON DELETE CASCADE,
  ordinal INTEGER NOT NULL,
  platform TEXT NOT NULL,
  model_id TEXT NOT NULL,
  key_ordinal INTEGER NOT NULL,
  outcome TEXT NOT NULL,
  start_offset_ms INTEGER NOT NULL DEFAULT 0,
  duration_ms INTEGER NOT NULL DEFAULT 0,
  error_summary TEXT,
  key_label TEXT
);

CREATE TABLE IF NOT EXISTS request_hourly (
  hour TEXT PRIMARY KEY,
  total_requests INTEGER NOT NULL DEFAULT 0,
  success_count INTEGER NOT NULL DEFAULT 0,
  error_count INTEGER NOT NULL DEFAULT 0,
  input_tokens INTEGER NOT NULL DEFAULT 0,
  output_tokens INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_request_hourly_hour ON request_hourly(hour);

CREATE TABLE IF NOT EXISTS key_monthly_usage (
  key_id INTEGER NOT NULL,
  month TEXT NOT NULL,
  requests INTEGER NOT NULL DEFAULT 0,
  tokens INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (key_id, month)
);

CREATE TABLE IF NOT EXISTS model_monthly_usage (
  platform TEXT NOT NULL,
  model_id TEXT NOT NULL,
  month TEXT NOT NULL,
  tokens INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (platform, model_id, month)
);

CREATE TABLE IF NOT EXISTS cloudflare_neuron_usage (
  day TEXT NOT NULL,
  account_id TEXT NOT NULL,
  model_id TEXT NOT NULL,
  calls INTEGER NOT NULL DEFAULT 0,
  settled_calls INTEGER NOT NULL DEFAULT 0,
  input_tokens INTEGER NOT NULL DEFAULT 0,
  output_tokens INTEGER NOT NULL DEFAULT 0,
  neurons REAL NOT NULL DEFAULT 0,
  remote_neurons REAL,
  remote_checked_at_ms INTEGER,
  PRIMARY KEY (day, account_id, model_id)
);

CREATE TABLE IF NOT EXISTS search_requests (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  engine_id TEXT NOT NULL,
  platform TEXT NOT NULL,
  key_id INTEGER,
  status TEXT NOT NULL CHECK (status IN ('ok', 'error')),
  latency_ms INTEGER NOT NULL DEFAULT 0,
  result_count INTEGER NOT NULL DEFAULT 0,
  client_agent TEXT,
  error TEXT
);

CREATE TABLE IF NOT EXISTS decision_requests (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  model_id TEXT NOT NULL,
  platform TEXT NOT NULL,
  key_id INTEGER,
  status TEXT NOT NULL CHECK (status IN ('ok', 'error')),
  latency_ms INTEGER NOT NULL DEFAULT 0,
  question_count INTEGER NOT NULL DEFAULT 0,
  input_tokens INTEGER NOT NULL DEFAULT 0,
  client_agent TEXT,
  error TEXT
);

-- ── Rate limiting / probing / caching / idempotency ─────────────────────────
CREATE TABLE IF NOT EXISTS rate_limit_usage (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  platform TEXT NOT NULL,
  model_id TEXT NOT NULL,
  key_id INTEGER NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('request', 'tokens')),
  tokens INTEGER NOT NULL DEFAULT 0,
  created_at_ms INTEGER NOT NULL,
  created_at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX IF NOT EXISTS idx_rate_limit_usage_lookup ON rate_limit_usage(platform, model_id, key_id, kind, created_at_ms);

CREATE TABLE IF NOT EXISTS rate_limit_cooldowns (
  platform TEXT NOT NULL,
  model_id TEXT NOT NULL,
  key_id INTEGER NOT NULL,
  expires_at_ms INTEGER NOT NULL,
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  source TEXT NOT NULL DEFAULT 'heuristic',
  set_at_ms INTEGER,
  PRIMARY KEY (platform, model_id, key_id)
);
CREATE INDEX IF NOT EXISTS idx_rate_limit_cooldowns_expires ON rate_limit_cooldowns(expires_at_ms);

CREATE TABLE IF NOT EXISTS model_probe_status (
  platform TEXT NOT NULL,
  model_id TEXT NOT NULL,
  endpoint_scope TEXT,
  key_id INTEGER NOT NULL,
  status TEXT NOT NULL DEFAULT 'unknown',
  last_probed_at TEXT,
  last_error TEXT,
  latency_ms INTEGER,
  PRIMARY KEY (platform, model_id, endpoint_scope, key_id)
);

CREATE TABLE IF NOT EXISTS response_cache (
  cache_key TEXT PRIMARY KEY,
  body_json TEXT NOT NULL,
  platform TEXT NOT NULL,
  model_id TEXT NOT NULL,
  key_id INTEGER,
  prompt_tokens INTEGER NOT NULL,
  completion_tokens INTEGER NOT NULL,
  hit_count INTEGER NOT NULL DEFAULT 0,
  created_at_ms INTEGER NOT NULL,
  last_hit_at_ms INTEGER,
  expires_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS idempotency_claims (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  key_hash TEXT NOT NULL UNIQUE,
  request_fingerprint TEXT NOT NULL,
  response_status INTEGER NOT NULL,
  response_body TEXT NOT NULL,
  execution_id TEXT,
  created_at_ms INTEGER NOT NULL,
  expires_at_ms INTEGER NOT NULL
);

-- ── Ops / UI ────────────────────────────────────────────────────────────────
CREATE TABLE IF NOT EXISTS server_logs (
  id INTEGER PRIMARY KEY,
  level TEXT CHECK(level IN ('warn','error')),
  source TEXT,
  provider TEXT,
  model TEXT,
  event TEXT,
  request_id TEXT,
  message TEXT NOT NULL,
  created_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS backups (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  filename TEXT NOT NULL,
  filepath TEXT,
  filesize INTEGER NOT NULL,
  is_full INTEGER NOT NULL DEFAULT 1,
  source TEXT NOT NULL DEFAULT 'manual',
  created_at TEXT NOT NULL,
  tables_json TEXT NOT NULL DEFAULT '[]'
);

CREATE TABLE IF NOT EXISTS playground_conversations (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  title TEXT NOT NULL DEFAULT '',
  messages_json TEXT NOT NULL DEFAULT '[]',
  model TEXT,
  system_prompt TEXT,
  created_at_ms INTEGER NOT NULL,
  updated_at_ms INTEGER NOT NULL
);

-- ── Monthly usage triggers (mirror 20260914 / 20261111) ─────────────────────
CREATE TRIGGER IF NOT EXISTS requests_key_monthly_usage
AFTER INSERT ON requests
WHEN NEW.key_id IS NOT NULL AND NEW.status = 'success'
  AND strftime('%Y-%m', NEW.created_at) IS NOT NULL
BEGIN
  INSERT INTO key_monthly_usage (key_id, month, requests, tokens)
  VALUES (NEW.key_id, strftime('%Y-%m', NEW.created_at), 1,
          MAX(0, NEW.input_tokens) + MAX(0, NEW.output_tokens))
  ON CONFLICT(key_id, month) DO UPDATE SET
    requests = requests + 1,
    tokens = tokens + excluded.tokens;
END;

CREATE TRIGGER IF NOT EXISTS requests_model_monthly_usage
AFTER INSERT ON requests
WHEN NEW.request_type = 'chat'
  AND strftime('%Y-%m', NEW.created_at) IS NOT NULL
BEGIN
  INSERT INTO model_monthly_usage (platform, model_id, month, tokens)
  VALUES (NEW.platform, NEW.model_id, strftime('%Y-%m', NEW.created_at),
          NEW.input_tokens + NEW.output_tokens)
  ON CONFLICT(platform, model_id, month) DO UPDATE SET
    tokens = tokens + excluded.tokens;
END;
