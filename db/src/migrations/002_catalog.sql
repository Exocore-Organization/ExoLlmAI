-- Catalog tables
CREATE TABLE IF NOT EXISTS catalog_models (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    provider TEXT NOT NULL,
    family TEXT,
    context_window INTEGER,
    pricing_input REAL,
    pricing_output REAL,
    pricing_currency TEXT DEFAULT 'USD',
    pricing_unit TEXT DEFAULT '1M',
    capabilities TEXT NOT NULL, -- JSON
    dimensions INTEGER,
    max_tokens INTEGER,
    similarity_metric TEXT,
    max_batch_size INTEGER,
    max_input_tokens INTEGER,
    retired INTEGER DEFAULT 0,
    deprecation_date TEXT,
    discovered_at TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS catalog_versions (
    version INTEGER PRIMARY KEY,
    timestamp TEXT NOT NULL,
    model_count INTEGER NOT NULL,
    signature TEXT,
    signed_at TEXT
);

CREATE INDEX IF NOT EXISTS idx_catalog_provider ON catalog_models(provider);
CREATE INDEX IF NOT EXISTS idx_catalog_family ON catalog_models(family);
CREATE INDEX IF NOT EXISTS idx_catalog_retired ON catalog_models(retired);