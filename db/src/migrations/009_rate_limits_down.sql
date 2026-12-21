-- Rollback rate limits
DROP TABLE IF EXISTS provider_quotas;
DROP INDEX IF EXISTS idx_rate_limit_counters_scope;
DROP TABLE IF EXISTS rate_limit_counters;