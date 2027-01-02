ALTER TABLE addon_provider_refs ADD COLUMN latest_release_version TEXT;
INSERT INTO schema_version (version) VALUES (5);
