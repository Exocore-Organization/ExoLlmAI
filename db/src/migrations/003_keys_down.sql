-- Rollback keys
DROP INDEX IF EXISTS idx_key_usage_log_timestamp;
DROP INDEX IF EXISTS idx_key_usage_log_key_id;
DROP INDEX IF EXISTS idx_api_keys_provider;
DROP TABLE IF EXISTS key_usage_log;
DROP TABLE IF EXISTS api_keys;