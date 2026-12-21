-- API Keys table
CREATE TABLE IF NOT EXISTS api_keys (
    id TEXT PRIMARY KEY,
    provider TEXT NOT NULL,
    name TEXT NOT NULL,
    encrypted_key TEXT NOT NULL,
    salt TEXT NOT NULL,
    metadata TEXT, -- JSON
    rate_limit_rpm INTEGER,
    rate_limit_rpd INTEGER,
    rate_limit_tpm INTEGER,
    rate_limit_tpd INTEGER,
    allowed_models TEXT, -- JSON array
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at TEXT NOT NULL DEFAULT (datetime('now')),
    last_used_at TEXT,
    usage_count INTEGER DEFAULT 0
);

CREATE TABLE IF NOT EXISTS key_usage_log (
    id TEXT PRIMARY KEY,
    key_id TEXT NOT NULL REFERENCES api_keys(id) ON DELETE CASCADE,
    timestamp TEXT NOT NULL DEFAULT (datetime('now')),
    tokens_used INTEGER DEFAULT 0,
    cost_usd REAL DEFAULT 0,
    model_id TEXT,
    success INTEGER DEFAULT 1,
    error TEXT
);

CREATE INDEX IF NOT EXISTS idx_api_keys_provider ON api_keys(provider);
CREATE INDEX IF NOT EXISTS idx_key_usage_log_key_id ON key_usage_log(key_id);
CREATE INDEX IF NOT EXISTS idx_key_usage_log_timestamp ON key_usage_log(timestamp);