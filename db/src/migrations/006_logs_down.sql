-- Rollback logs
DROP INDEX IF EXISTS idx_request_logs_request_id;
DROP INDEX IF EXISTS idx_request_logs_key_id;
DROP INDEX IF EXISTS idx_request_logs_level;
DROP INDEX IF EXISTS idx_request_logs_timestamp;
DROP TABLE IF EXISTS request_logs;