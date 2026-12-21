-- Rollback budget
DROP TABLE IF EXISTS quota_forecasts;
DROP INDEX IF EXISTS idx_budget_alerts_acknowledged;
DROP INDEX IF EXISTS idx_budget_alerts_provider;
DROP INDEX IF EXISTS idx_budget_alerts_key_id;
DROP TABLE IF EXISTS budget_alerts;
DROP TABLE IF EXISTS key_budgets;