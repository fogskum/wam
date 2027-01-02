ALTER TABLE toc_modules ADD COLUMN provider_hints_json TEXT NOT NULL DEFAULT '{}';

CREATE TABLE provider_priority (
    provider TEXT PRIMARY KEY,
    position INTEGER NOT NULL UNIQUE
);
INSERT INTO provider_priority VALUES ('github', 0), ('curseforge', 1);

CREATE TABLE addon_provider_refs (
    installation_id TEXT NOT NULL REFERENCES game_installations(id) ON DELETE CASCADE,
    folder_key TEXT NOT NULL,
    provider TEXT NOT NULL,
    project_id TEXT NOT NULL,
    latest_version TEXT,
    last_checked_at TEXT,
    last_error TEXT,
    PRIMARY KEY (installation_id, folder_key)
);

INSERT INTO schema_version (version) VALUES (3);
