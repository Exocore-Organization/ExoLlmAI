-- Rollback fallback chains
DROP INDEX IF EXISTS idx_fallback_chains_name;
DROP TABLE IF EXISTS model_penalties;
DROP TABLE IF EXISTS fallback_chains;