-- Rollback custom models
DROP INDEX IF EXISTS idx_custom_models_retired;
DROP INDEX IF EXISTS idx_custom_models_enabled;
DROP INDEX IF EXISTS idx_custom_models_provider;
DROP TABLE IF EXISTS custom_models;