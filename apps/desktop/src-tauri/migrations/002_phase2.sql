INSERT INTO schema_version (version) VALUES (2);

CREATE TABLE managed_addon_packages (
    id TEXT PRIMARY KEY,
    installation_id TEXT NOT NULL REFERENCES game_installations(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1,
    source_name TEXT,
    backup_path TEXT,
    status TEXT NOT NULL DEFAULT 'Installed',
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE managed_package_folders (
    package_id TEXT NOT NULL REFERENCES managed_addon_packages(id) ON DELETE CASCADE,
    relative_path TEXT NOT NULL,
    PRIMARY KEY (package_id, relative_path)
);

CREATE TABLE addon_operations (
    id TEXT PRIMARY KEY,
    installation_id TEXT NOT NULL REFERENCES game_installations(id) ON DELETE CASCADE,
    package_id TEXT,
    operation_type TEXT NOT NULL,
    status TEXT NOT NULL,
    summary TEXT NOT NULL,
    backup_path TEXT,
    started_at TEXT NOT NULL,
    completed_at TEXT
);

CREATE INDEX idx_managed_packages_installation ON managed_addon_packages(installation_id);
CREATE INDEX idx_managed_folders_package ON managed_package_folders(package_id);
CREATE INDEX idx_addon_operations_installation ON addon_operations(installation_id, started_at);
