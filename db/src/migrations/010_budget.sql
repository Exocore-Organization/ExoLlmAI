-- Budget tables
CREATE TABLE IF NOT EXISTS key_budgets (
    key_id TEXT PRIMARY KEY REFERENCES api_keys(id) ON DELETE CASCADE,
    rpm_limit INTEGER,
    rpd_limit INTEGER,
    tpm_limit INTEGER,
    tpd_limit INTEGER,
    cost_per_day_limit REAL,
    cost_per_month_limit REAL,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS budget_alerts (
    id TEXT PRIMARY KEY,
    key_id TEXT REFERENCES api_keys(id) ON DELETE CASCADE,
    provider TEXT,
    alert_type TEXT NOT NULL,
    level TEXT NOT NULL,
    message TEXT NOT NULL,
    acknowledged INTEGER DEFAULT 0,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    acknowledged_at TEXT
);

CREATE INDEX IF NOT EXISTS idx_budget_alerts_key_id ON budget_alerts(key_id);
CREATE INDEX IF NOT EXISTS idx_budget_alerts_provider ON budget_alerts(provider);
CREATE INDEX IF NOT EXISTS idx_budget_alerts_acknowledged ON budget_alerts(acknowledged);

-- Quota forecasts
CREATE TABLE IF NOT EXISTS quota_forecasts (
    key_id TEXT PRIMARY KEY REFERENCES api_keys(id) ON DELETE CASCADE,
    horizon_days INTEGER NOT NULL,
    projected_rpm REAL,
    projected_rpd REAL,
    projected_tpm REAL,
    projected_tpd REAL,
    projected_cost_per_day REAL,
    confidence_lower TEXT, -- JSON
    confidence_upper TEXT, -- JSON
    alerts TEXT, -- JSON
    generated_at TEXT NOT NULL DEFAULT (datetime('now'))
);