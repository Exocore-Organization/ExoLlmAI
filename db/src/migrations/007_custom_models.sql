-- Custom models
CREATE TABLE IF NOT EXISTS custom_models (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    provider TEXT NOT NULL,
    model_id TEXT NOT NULL,
    endpoint TEXT,
    api_key_id TEXT REFERENCES api_keys(id) ON DELETE SET NULL,
    capabilities TEXT NOT NULL, -- JSON
    context_window INTEGER,
    pricing_input REAL,
    pricing_output REAL,
    pricing_currency TEXT DEFAULT 'USD',
    enabled INTEGER DEFAULT 1,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at TEXT NOT NULL DEFAULT (datetime('now')),
    retired INTEGER DEFAULT 0,
    tombstone_at TEXT
);

CREATE INDEX IF NOT EXISTS idx_custom_models_provider ON custom_models(provider);
CREATE INDEX IF NOT EXISTS idx_custom_models_enabled ON custom_models(enabled);
CREATE INDEX IF NOT EXISTS idx_custom_models_retired ON custom_models(retired);