-- Fallback chains
CREATE TABLE IF NOT EXISTS fallback_chains (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    models TEXT NOT NULL, -- JSON array
    strategy TEXT NOT NULL DEFAULT 'sequential',
    conditions TEXT, -- JSON array
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS model_penalties (
    model_id TEXT PRIMARY KEY,
    penalty_score REAL DEFAULT 0,
    failure_count INTEGER DEFAULT 0,
    last_failure TEXT,
    error_types TEXT -- JSON array
);

CREATE INDEX IF NOT EXISTS idx_fallback_chains_name ON fallback_chains(name);