CREATE TABLE schema_version (
    version INTEGER PRIMARY KEY
);

INSERT INTO schema_version (version) VALUES (1);

CREATE TABLE game_installations (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    addons_path TEXT NOT NULL UNIQUE,
    created_at TEXT NOT NULL,
    last_scanned_at TEXT
);

CREATE TABLE scan_runs (
    id TEXT PRIMARY KEY,
    installation_id TEXT NOT NULL REFERENCES game_installations(id) ON DELETE CASCADE,
    started_at TEXT NOT NULL,
    completed_at TEXT,
    result TEXT NOT NULL,
    warning_count INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE addon_folders (
    id TEXT PRIMARY KEY,
    installation_id TEXT NOT NULL REFERENCES game_installations(id) ON DELETE CASCADE,
    relative_path TEXT NOT NULL,
    adopted_at TEXT,
    first_seen_at TEXT NOT NULL,
    last_seen_at TEXT NOT NULL,
    last_seen_scan_id TEXT REFERENCES scan_runs(id),
    present_in_latest_scan INTEGER NOT NULL DEFAULT 1,
    newly_seen INTEGER NOT NULL DEFAULT 0,
    UNIQUE (installation_id, relative_path)
);

CREATE TABLE toc_modules (
    id TEXT PRIMARY KEY,
    addon_folder_id TEXT NOT NULL REFERENCES addon_folders(id) ON DELETE CASCADE,
    relative_path TEXT NOT NULL,
    title TEXT,
    author TEXT,
    version TEXT,
    interface_name TEXT,
    notes TEXT,
    dependencies_json TEXT NOT NULL,
    optional_dependencies_json TEXT NOT NULL,
    unknown_fields_json TEXT NOT NULL,
    warnings_json TEXT NOT NULL,
    content_hash TEXT NOT NULL,
    UNIQUE (addon_folder_id, relative_path)
);

CREATE INDEX idx_addon_folders_installation ON addon_folders(installation_id);
CREATE INDEX idx_toc_modules_folder ON toc_modules(addon_folder_id);
