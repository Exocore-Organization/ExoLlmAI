-- Logs table
CREATE TABLE IF NOT EXISTS request_logs (
    id TEXT PRIMARY KEY,
    timestamp TEXT NOT NULL DEFAULT (datetime('now')),
    level TEXT NOT NULL,
    method TEXT,
    path TEXT,
    status_code INTEGER,
    latency_ms INTEGER,
    key_id TEXT,
    model TEXT,
    provider TEXT,
    request_id TEXT NOT NULL,
    error TEXT,
    request_body TEXT,
    response_body TEXT
);

CREATE INDEX IF NOT EXISTS idx_request_logs_timestamp ON request_logs(timestamp);
CREATE INDEX IF NOT EXISTS idx_request_logs_level ON request_logs(level);
CREATE INDEX IF NOT EXISTS idx_request_logs_key_id ON request_logs(key_id);
CREATE INDEX IF NOT EXISTS idx_request_logs_request_id ON request_logs(request_id);