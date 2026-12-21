-- Rate limit counters
CREATE TABLE IF NOT EXISTS rate_limit_counters (
    key TEXT PRIMARY KEY,
    scope TEXT NOT NULL,
    minute_count INTEGER DEFAULT 0,
    day_count INTEGER DEFAULT 0,
    minute_tokens INTEGER DEFAULT 0,
    day_tokens INTEGER DEFAULT 0,
    minute_window_start TEXT NOT NULL,
    day_window_start TEXT NOT NULL,
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE INDEX IF NOT EXISTS idx_rate_limit_counters_scope ON rate_limit_counters(scope);

-- Provider quotas
CREATE TABLE IF NOT EXISTS provider_quotas (
    provider TEXT PRIMARY KEY,
    rpm_limit INTEGER,
    rpd_limit INTEGER,
    tpm_limit INTEGER,
    tpd_limit INTEGER,
    rpm_used INTEGER DEFAULT 0,
    rpd_used INTEGER DEFAULT 0,
    tpm_used INTEGER DEFAULT 0,
    tpd_used INTEGER DEFAULT 0,
    minute_window_start TEXT,
    day_window_start TEXT,
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);