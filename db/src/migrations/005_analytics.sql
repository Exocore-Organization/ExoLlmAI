-- Analytics tables
CREATE TABLE IF NOT EXISTS usage_analytics (
    id TEXT PRIMARY KEY,
    timestamp TEXT NOT NULL DEFAULT (datetime('now')),
    key_id TEXT REFERENCES api_keys(id) ON DELETE SET NULL,
    model_id TEXT,
    provider TEXT,
    request_type TEXT,
    tokens_prompt INTEGER DEFAULT 0,
    tokens_completion INTEGER DEFAULT 0,
    tokens_total INTEGER DEFAULT 0,
    cost_usd REAL DEFAULT 0,
    latency_ms INTEGER DEFAULT 0,
    status_code INTEGER,
    error_type TEXT,
    fallback_used INTEGER DEFAULT 0,
    fallback_from TEXT
);

CREATE TABLE IF NOT EXISTS daily_aggregates (
    date TEXT PRIMARY KEY,
    total_requests INTEGER DEFAULT 0,
    total_tokens INTEGER DEFAULT 0,
    total_cost_usd REAL DEFAULT 0,
    unique_keys INTEGER DEFAULT 0,
    unique_models INTEGER DEFAULT 0,
    avg_latency_ms REAL DEFAULT 0,
    error_rate REAL DEFAULT 0,
    fallback_rate REAL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS key_daily_aggregates (
    date TEXT NOT NULL,
    key_id TEXT NOT NULL REFERENCES api_keys(id) ON DELETE CASCADE,
    requests INTEGER DEFAULT 0,
    tokens INTEGER DEFAULT 0,
    cost_usd REAL DEFAULT 0,
    avg_latency_ms REAL DEFAULT 0,
    errors INTEGER DEFAULT 0,
    fallbacks INTEGER DEFAULT 0,
    PRIMARY KEY (date, key_id)
);

CREATE TABLE IF NOT EXISTS model_daily_aggregates (
    date TEXT NOT NULL,
    model_id TEXT NOT NULL,
    requests INTEGER DEFAULT 0,
    tokens INTEGER DEFAULT 0,
    cost_usd REAL DEFAULT 0,
    avg_latency_ms REAL DEFAULT 0,
    errors INTEGER DEFAULT 0,
    fallbacks INTEGER DEFAULT 0,
    PRIMARY KEY (date, model_id)
);

CREATE INDEX IF NOT EXISTS idx_usage_analytics_timestamp ON usage_analytics(timestamp);
CREATE INDEX IF NOT EXISTS idx_usage_analytics_key_id ON usage_analytics(key_id);
CREATE INDEX IF NOT EXISTS idx_usage_analytics_model_id ON usage_analytics(model_id);
CREATE INDEX IF NOT EXISTS idx_daily_aggregates_date ON daily_aggregates(date);
CREATE INDEX IF NOT EXISTS idx_key_daily_aggregates_date ON key_daily_aggregates(date);
CREATE INDEX IF NOT EXISTS idx_model_daily_aggregates_date ON model_daily_aggregates(date);