ALTER TABLE game_installations ADD COLUMN flavor TEXT NOT NULL DEFAULT 'retail'
    CHECK (flavor IN ('retail', 'classic-era', 'classic-progression', 'classic-tbc', 'classic-wrath', 'classic-cataclysm', 'classic-mists', 'forever', 'ptr', 'beta'));
INSERT INTO schema_version (version) VALUES (6);
