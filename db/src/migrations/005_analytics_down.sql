-- Rollback analytics
DROP INDEX IF EXISTS idx_model_daily_aggregates_date;
DROP INDEX IF EXISTS idx_key_daily_aggregates_date;
DROP INDEX IF EXISTS idx_daily_aggregates_date;
DROP INDEX IF EXISTS idx_usage_analytics_model_id;
DROP INDEX IF EXISTS idx_usage_analytics_key_id;
DROP INDEX IF EXISTS idx_usage_analytics_timestamp;
DROP TABLE IF EXISTS model_daily_aggregates;
DROP TABLE IF EXISTS key_daily_aggregates;
DROP TABLE IF EXISTS daily_aggregates;
DROP TABLE IF EXISTS usage_analytics;