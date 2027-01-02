ALTER TABLE provider_priority ADD COLUMN scan_enabled INTEGER NOT NULL DEFAULT 1;
INSERT INTO schema_version (version) VALUES (4);
