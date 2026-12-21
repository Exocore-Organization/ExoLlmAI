-- Rollback catalog
DROP INDEX IF EXISTS idx_catalog_retired;
DROP INDEX IF EXISTS idx_catalog_family;
DROP INDEX IF EXISTS idx_catalog_provider;
DROP TABLE IF EXISTS catalog_versions;
DROP TABLE IF EXISTS catalog_models;