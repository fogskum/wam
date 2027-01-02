use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OptionalExtension};
use thiserror::Error;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Component;

use crate::domain::{AddonFolder, AddonOperation, FolderStatus, Installation, ManagedPackage, TocModule, ProviderReference};
use crate::flavor::GameFlavor;
use crate::providers::{FolderCheck, ProviderInfo, PROVIDERS};
use crate::package_manager::{
    install_from_zip, remove_managed_folders, restore_backup, set_disabled, top_level_folders, PackageError,
};
use crate::scanner::{now, scan_addons_directory, validate_addons_directory, new_id};

const MIGRATION_001: &str = include_str!("../migrations/001_initial.sql");
const MIGRATION_002: &str = include_str!("../migrations/002_phase2.sql");
const MIGRATION_004: &str = include_str!("../migrations/004_provider_scans.sql");
const MIGRATION_006: &str = include_str!("../migrations/006_installation_flavors.sql");
const MIGRATION_005: &str = include_str!("../migrations/005_release_versions.sql");
const MIGRATION_003: &str = include_str!("../migrations/003_providers.sql");

#[derive(Debug, Error)]
pub enum DatabaseError {
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("add-ons directory is invalid: {0}")]
    InvalidDirectory(#[from] crate::scanner::ScanError),
    #[error("JSON serialization failed: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Installation name cannot be empty.")]
    InvalidInstallationName,
    #[error("Invalid installation game flavor.")]
    InvalidInstallationFlavor,
    #[error("Installation not found.")]
    InstallationNotFound,
    #[error("package operation failed: {0}")]
    Package(#[from] PackageError),
    #[error("add-on package not found")]
    PackageNotFound,
    #[error("add-on folder not found")]
    AddonFolderNotFound,
    #[error("add-on folder path is invalid")]
    InvalidAddonFolderPath,
    #[error("could not remove add-on folder: {0}")]
    RemoveAddonFolder(#[source] std::io::Error),
    #[error("Provider order must contain each implemented provider exactly once.")]
    InvalidProviderOrder,
    #[error("Add-ons or provider settings changed during the release check. Rescan to retry.")]
    StaleProviderCheck,
    #[error("The database schema is newer than this application supports.")]
    UnsupportedSchema,
    #[error("A newer comparable provider release is not available for the installed add-on. Rescan and try again.")]
    NoProviderUpdate,
    #[error("Confirm the inferred relationship between the local add-on and this provider project before updating.")]
    UpdateConfirmationRequired,
}

fn validate_installation_name(name: &str) -> Result<&str, DatabaseError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(DatabaseError::InvalidInstallationName);
    }
    Ok(name)
}

pub struct Database {
    connection: Connection,
    provider_revision: u64,
}

impl Database {
    pub fn open(path: &Path) -> Result<Self, DatabaseError> {
        let mut connection = Connection::open(path)?;
        connection.execute_batch("PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 5000;")?;
        let has_schema: bool = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'schema_version')",
            [], |row| row.get(0),
        )?;
        let migrated: i64 = if has_schema {
            connection.query_row("SELECT COALESCE(MAX(version), 0) FROM schema_version", [], |row| row.get(0))?
        } else { 0 };
        if migrated > 6 { return Err(DatabaseError::UnsupportedSchema); }
        for (version, sql) in [(1, MIGRATION_001), (2, MIGRATION_002), (3, MIGRATION_003), (4, MIGRATION_004), (5, MIGRATION_005), (6, MIGRATION_006)] {
            if migrated < version {
                let transaction = connection.transaction()?;
                transaction.execute_batch(sql)?;
                if version == 6 {
                    let installations = {
                        let mut statement = transaction.prepare("SELECT id, addons_path FROM game_installations")?;
                        let rows = statement.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?;
                        rows.collect::<Result<Vec<_>, _>>()?
                    };
                    for (id, path) in installations {
                        transaction.execute("UPDATE game_installations SET flavor = ?1 WHERE id = ?2",
                            params![GameFlavor::detect(Path::new(&path)).as_str(), id])?;
                    }
                    // Cached versions were selected before flavor compatibility was available.
                    transaction.execute("UPDATE addon_provider_refs SET latest_version = NULL, latest_release_version = NULL, last_checked_at = NULL, last_error = NULL", [])?;
                }
                transaction.commit()?;
            }
        }
        Ok(Self { connection, provider_revision: 0 })
    }

    pub fn list_installations(&self) -> Result<Vec<Installation>, DatabaseError> {
        let mut statement = self.connection.prepare(
            "SELECT id, name, addons_path, last_scanned_at, flavor FROM game_installations ORDER BY created_at",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(Installation {
                id: row.get(0)?,
                name: row.get(1)?,
                addons_path: row.get(2)?,
                last_scanned_at: row.get(3)?,
                flavor: GameFlavor::parse(&row.get::<_, String>(4)?).ok_or(rusqlite::Error::InvalidQuery)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(DatabaseError::from)
    }

    pub fn add_installation(
        &self,
        name: &str,
        addons_path: &Path,
        flavor: Option<GameFlavor>,
    ) -> Result<Installation, DatabaseError> {
        let name = validate_installation_name(name)?;
        let canonical = validate_addons_directory(addons_path)?;
        let canonical_text = canonical.to_string_lossy().to_string();
        let existing = self.connection.query_row(
            "SELECT id, name, addons_path, last_scanned_at, flavor FROM game_installations WHERE addons_path = ?1",
            [&canonical_text],
            |row| {
                Ok(Installation {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    addons_path: row.get(2)?,
                    last_scanned_at: row.get(3)?,
                    flavor: GameFlavor::parse(&row.get::<_, String>(4)?).ok_or(rusqlite::Error::InvalidQuery)?,
                })
            },
        ).optional()?;
        if let Some(existing) = existing {
            return Ok(existing);
        }
        let installation = Installation {
            id: new_id(),
            name: name.to_string(),
            flavor: flavor.unwrap_or_else(|| GameFlavor::detect(&canonical)),
            addons_path: canonical_text,
            last_scanned_at: None,
        };
        let timestamp = now();
        self.connection.execute(
            "INSERT INTO game_installations (id, name, addons_path, created_at, last_scanned_at, flavor)
             VALUES (?1, ?2, ?3, ?4, NULL, ?5)",
            params![installation.id, installation.name, installation.addons_path, timestamp, installation.flavor.as_str()],
        )?;
        Ok(installation)
    }

    pub fn rename_installation(&self, installation_id: &str, name: &str) -> Result<(), DatabaseError> {
        let name = validate_installation_name(name)?;
        let changed = self.connection.execute(
            "UPDATE game_installations SET name = ?1 WHERE id = ?2",
            params![name, installation_id],
        )?;
        if changed == 0 {
            return Err(DatabaseError::InstallationNotFound);
        }
        Ok(())
    }

    pub fn installation_flavor(&self, installation_id: &str) -> Result<GameFlavor, DatabaseError> {
        let value: String = self.connection.query_row(
            "SELECT flavor FROM game_installations WHERE id = ?1", [installation_id], |row| row.get(0),
        ).optional()?.ok_or(DatabaseError::InstallationNotFound)?;
        GameFlavor::parse(&value).ok_or(DatabaseError::InvalidInstallationFlavor)
    }

    pub fn set_installation_flavor(&mut self, installation_id: &str, flavor: GameFlavor) -> Result<(), DatabaseError> {
        if self.installation_flavor(installation_id)? == flavor { return Ok(()); }
        let transaction = self.connection.transaction()?;
        transaction.execute("UPDATE game_installations SET flavor = ?1 WHERE id = ?2", params![flavor.as_str(), installation_id])?;
        transaction.execute("UPDATE addon_provider_refs SET latest_version = NULL, latest_release_version = NULL, last_checked_at = NULL, last_error = NULL WHERE installation_id = ?1", [installation_id])?;
        transaction.commit()?;
        self.provider_revision += 1;
        Ok(())
    }

    pub fn scan_installation(&mut self, installation_id: &str) -> Result<(), DatabaseError> {
        let addons_path: String = self.connection.query_row(
            "SELECT addons_path FROM game_installations WHERE id = ?1",
            [installation_id],
            |row| row.get(0),
        )?;
        let canonical = validate_addons_directory(Path::new(&addons_path))?;
        let folders = scan_addons_directory(&canonical)?;

        let timestamp = now();
        let scan_id = new_id();
        let warning_count: usize = folders.iter().map(|folder| folder.warning_count).sum();
        let transaction = self.connection.transaction()?;
        transaction.execute(
            "INSERT INTO scan_runs (id, installation_id, started_at, completed_at, result, warning_count)
             VALUES (?1, ?2, ?3, ?4, 'Completed', ?5)",
            params![scan_id, installation_id, timestamp, timestamp, warning_count as i64],
        )?;

        transaction.execute(
            "UPDATE addon_folders SET present_in_latest_scan = 0, newly_seen = 0
             WHERE installation_id = ?1",
            [installation_id],
        )?;

        for folder in folders {
            let existing_id: Option<String> = transaction.query_row(
                "SELECT id FROM addon_folders
                 WHERE installation_id = ?1 AND relative_path = ?2",
                params![installation_id, folder.relative_path],
                |row| row.get(0),
            ).optional()?;
            let first_seen = existing_id.is_none();
            let folder_id = existing_id.unwrap_or_else(new_id);
            if first_seen {
                transaction.execute(
                    "INSERT INTO addon_folders
                     (id, installation_id, relative_path, first_seen_at, last_seen_at, last_seen_scan_id,
                      present_in_latest_scan, newly_seen)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, 1)",
                    params![folder_id, installation_id, folder.relative_path, timestamp, timestamp, scan_id],
                )?;
            } else {
                transaction.execute(
                    "UPDATE addon_folders
                     SET last_seen_at = ?1, last_seen_scan_id = ?2,
                         present_in_latest_scan = 1, newly_seen = 0
                     WHERE id = ?3",
                    params![timestamp, scan_id, folder_id],
                )?;
            }

            transaction.execute(
                "DELETE FROM toc_modules WHERE addon_folder_id = ?1",
                [&folder_id],
            )?;
            for module in folder.modules {
                insert_module(&transaction, &folder_id, &module)?;
            }
        }
        transaction.execute(
            "UPDATE game_installations SET last_scanned_at = ?1 WHERE id = ?2",
            params![timestamp, installation_id],
        )?;
        transaction.commit()?;
        self.provider_revision += 1;
        Ok(())
    }

    pub fn list_addons(&self, installation_id: &str) -> Result<Vec<AddonFolder>, DatabaseError> {
        let flavor = self.installation_flavor(installation_id)?;
        let mut statement = self.connection.prepare(
            "SELECT id, relative_path, adopted_at, present_in_latest_scan, newly_seen
             FROM addon_folders WHERE installation_id = ?1
             ORDER BY relative_path",
        )?;
        let rows = statement.query_map([installation_id], |row| {
            let id: String = row.get(0)?;
            let relative_path: String = row.get(1)?;
            let adopted_at: Option<String> = row.get(2)?;
            let present: i64 = row.get(3)?;
            let newly_seen: i64 = row.get(4)?;
            Ok((id, relative_path, adopted_at, present != 0, newly_seen != 0))
        })?;

        let mut folders = Vec::new();
        let managed = self.list_managed_packages(installation_id)?;
        for row in rows {
            let (id, relative_path, adopted_at, present, newly_seen) = row?;
            let status = if !present {
                FolderStatus::Missing
            } else if adopted_at.is_some() {
                FolderStatus::Adopted
            } else {
                FolderStatus::Unmanaged
            };
            let provider_ref = self.provider_reference(installation_id, &relative_path)?;
            let mut folder = AddonFolder {
                id: id.clone(),
                relative_path,
                status,
                modules: self.list_modules_for_folder(&id)?,
                new_since_previous_scan: newly_seen,
                provider_ref,
                github_update: None,
                curseforge_update: None,
            };
            folder.github_update = crate::providers::update_target(&folder, "github", flavor);
            folder.curseforge_update = crate::providers::update_target(&folder, "curseforge", flavor);
            for target in [&mut folder.github_update, &mut folder.curseforge_update].into_iter().flatten() {
                if let Some(base) = folder.relative_path.strip_suffix(".wam-disabled") {
                    if managed.iter().any(|package| !package.enabled && package.folders.iter().any(|name| name == base)) {
                        target.local_name = base.to_ascii_lowercase();
                    }
                }
            }
            folders.push(folder);
        }
        Ok(folders)
    }

    fn list_modules_for_folder(&self, folder_id: &str) -> Result<Vec<TocModule>, DatabaseError> {
        let mut statement = self.connection.prepare(
            "SELECT relative_path, title, author, version, interface_name, notes,
                    dependencies_json, optional_dependencies_json, unknown_fields_json, warnings_json,
                    provider_hints_json
             FROM toc_modules WHERE addon_folder_id = ?1 ORDER BY relative_path",
        )?;
        let rows = statement.query_map([folder_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, String>(7)?,
                row.get::<_, String>(8)?,
                row.get::<_, String>(9)?,
                row.get::<_, String>(10)?,
            ))
        })?;
        let mut modules = Vec::new();
        for row in rows {
            let (relative_path, title, author, version, interface_name, notes,
                 dependencies, optional_dependencies, unknown_fields, warnings, provider_hints) = row?;
            modules.push(TocModule {
                relative_path,
                title,
                author,
                version,
                interface_name,
                notes,
                dependencies: serde_json::from_str(&dependencies)?,
                optional_dependencies: serde_json::from_str(&optional_dependencies)?,
                unknown_fields: serde_json::from_str(&unknown_fields)?,
                warnings: serde_json::from_str(&warnings)?,
                provider_hints: serde_json::from_str(&provider_hints)?,
            });
        }
        Ok(modules)
    }

    pub fn provider_revision(&self) -> u64 { self.provider_revision }

    pub fn list_providers(&self) -> Result<Vec<ProviderInfo>, DatabaseError> {
        let mut statement = self.connection.prepare("SELECT provider, scan_enabled FROM provider_priority ORDER BY position")?;
        let ids = statement.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        if ids.len() != PROVIDERS.len() || ids.iter().any(|(id, _)| !PROVIDERS.iter().any(|(known, _)| id == known)) {
            return Err(DatabaseError::InvalidProviderOrder);
        }
        Ok(ids.into_iter().map(|(id, scan_enabled)| {
            let name = PROVIDERS.iter().find(|(known, _)| *known == id).unwrap().1.to_string();
            ProviderInfo { id, name, scan_enabled }
        }).collect())
    }

    pub fn set_provider_scan_enabled(&mut self, id: &str, enabled: bool) -> Result<(), DatabaseError> {
        if self.connection.execute(
            "UPDATE provider_priority SET scan_enabled = ?1 WHERE provider = ?2",
            params![enabled, id],
        )? == 0 {
            return Err(DatabaseError::InvalidProviderOrder);
        }
        self.provider_revision += 1;
        Ok(())
    }

    pub fn set_provider_order(&mut self, ids: &[String]) -> Result<(), DatabaseError> {
        let unique: BTreeSet<_> = ids.iter().map(String::as_str).collect();
        if ids.len() != PROVIDERS.len() || unique != PROVIDERS.iter().map(|(id, _)| *id).collect() {
            return Err(DatabaseError::InvalidProviderOrder);
        }
        let transaction = self.connection.transaction()?;
        // Free the unique priority slots without deleting provider settings.
        transaction.execute("UPDATE provider_priority SET position = -position - 1", [])?;
        for (position, id) in ids.iter().enumerate() {
            if transaction.execute("UPDATE provider_priority SET position = ?2 WHERE provider = ?1", params![id, position as i64])? != 1 {
                return Err(DatabaseError::InvalidProviderOrder);
            }
        }
        transaction.commit()?;
        self.provider_revision += 1;
        Ok(())
    }

    fn provider_reference(&self, installation: &str, path: &str) -> Result<Option<ProviderReference>, DatabaseError> {
        Ok(self.connection.query_row(
            "SELECT provider, project_id, latest_version, last_checked_at, last_error, latest_release_version
             FROM addon_provider_refs WHERE installation_id = ?1 AND folder_key = ?2",
            params![installation, path],
            |row| Ok(ProviderReference {
                provider: row.get(0)?, project_id: row.get(1)?, latest_version: row.get(2)?,
                last_checked_at: row.get(3)?, last_error: row.get(4)?,
                latest_release_version: row.get::<_, Option<String>>(5)?.and_then(|version| crate::providers::numeric_version(&version)),
            }),
        ).optional()?)
    }

    pub fn clear_addon_provider(&mut self, folder_id: &str) -> Result<(), DatabaseError> {
        let (installation, path): (String, String) = self.connection.query_row(
            "SELECT installation_id, relative_path FROM addon_folders WHERE id = ?1", [folder_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        ).optional()?.ok_or(DatabaseError::AddonFolderNotFound)?;
        self.connection.execute("DELETE FROM addon_provider_refs WHERE installation_id = ?1 AND folder_key = ?2",
            params![installation, path])?;
        self.provider_revision += 1;
        Ok(())
    }

    pub fn save_provider_checks(&mut self, installation_id: &str, revision: u64, checks: &[FolderCheck]) -> Result<(), DatabaseError> {
        if revision != self.provider_revision { return Err(DatabaseError::StaleProviderCheck); }
        let transaction = self.connection.transaction()?;
        for check in checks {
            if let Some(reference) = &check.reference {
                let path: String = transaction.query_row(
                    "SELECT relative_path FROM addon_folders WHERE id = ?1 AND installation_id = ?2 AND present_in_latest_scan = 1",
                    params![check.folder_id, installation_id], |row| row.get(0),
                )?;
                transaction.execute(
                    "INSERT INTO addon_provider_refs
                     (installation_id, folder_key, provider, project_id, latest_version, last_checked_at, last_error, latest_release_version)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                     ON CONFLICT(installation_id, folder_key) DO UPDATE SET
                     provider = excluded.provider, project_id = excluded.project_id,
                     latest_version = excluded.latest_version, last_checked_at = excluded.last_checked_at,
                     last_error = excluded.last_error, latest_release_version = excluded.latest_release_version",
                    params![installation_id, path, reference.provider,
                        reference.project_id, reference.latest_version, reference.last_checked_at, reference.last_error,
                        reference.latest_release_version.as_ref().map(|version| version.iter().map(u32::to_string).collect::<Vec<_>>().join("."))],
                )?;
            }
        }
        transaction.commit()?;
        self.provider_revision += 1;
        Ok(())
    }

    pub fn adopt_addon(&self, folder_id: &str) -> Result<(), DatabaseError> {
        let timestamp = now();
        let changed = self.connection.execute(
            "UPDATE addon_folders SET adopted_at = ?1
             WHERE id = ?2 AND present_in_latest_scan = 1",
            params![timestamp, folder_id],
        )?;
        if changed == 0 {
            return Err(DatabaseError::Sqlite(rusqlite::Error::QueryReturnedNoRows));
        }
        Ok(())
    }

    pub fn delete_addon_folder(&mut self, folder_id: &str) -> Result<(), DatabaseError> {
        let row: Option<(String, String)> = self.connection.query_row(
            "SELECT installation_id, relative_path FROM addon_folders
             WHERE id = ?1 AND present_in_latest_scan = 1",
            [folder_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        ).optional()?;
        let (installation_id, relative_path) = row.ok_or(DatabaseError::AddonFolderNotFound)?;

        let addons_path_text: String = self.connection.query_row(
            "SELECT addons_path FROM game_installations WHERE id = ?1",
            [&installation_id],
            |row| row.get(0),
        )?;
        let addons_path = validate_addons_directory(Path::new(&addons_path_text))?;

        let mut components = Path::new(&relative_path).components();
        match (components.next(), components.next()) {
            (Some(Component::Normal(_)), None) => {}
            _ => return Err(DatabaseError::InvalidAddonFolderPath),
        }

        let folder_path = addons_path.join(&relative_path);
        if !folder_path.is_dir() {
            return Err(DatabaseError::AddonFolderNotFound);
        }
        self.provider_revision += 1;
        fs::remove_dir_all(&folder_path).map_err(DatabaseError::RemoveAddonFolder)?;
        self.scan_installation(&installation_id)?;
        Ok(())
    }

    pub fn list_managed_packages(&self, installation_id: &str) -> Result<Vec<ManagedPackage>, DatabaseError> {
        let mut statement = self.connection.prepare(
            "SELECT id, installation_id, name, enabled, source_name, backup_path
             FROM managed_addon_packages
             WHERE installation_id = ?1 AND status = 'Installed' ORDER BY name",
        )?;
        let rows = statement.query_map([installation_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, Option<String>>(5)?,
            ))
        })?;
        let mut packages = Vec::new();
        for row in rows {
            let (id, installation_id, name, enabled, source_name, backup_path) = row?;
            let mut folder_statement = self.connection.prepare(
                "SELECT relative_path FROM managed_package_folders WHERE package_id = ?1 ORDER BY relative_path",
            )?;
            let folder_rows = folder_statement.query_map([&id], |folder_row| folder_row.get(0))?;
            let folders = folder_rows.collect::<Result<Vec<String>, _>>()?;
            packages.push(ManagedPackage {
                id,
                installation_id,
                name,
                enabled: enabled != 0,
                source_name,
                folders,
                backup_path,
            });
        }
        Ok(packages)
    }

    fn start_operation(
        &self,
        installation_id: &str,
        package_id: Option<&str>,
        operation_type: &str,
        summary: &str,
        backup_path: Option<&str>,
    ) -> Result<String, DatabaseError> {
        let id = new_id();
        let timestamp = now();
        self.connection.execute(
            "INSERT INTO addon_operations
             (id, installation_id, package_id, operation_type, status, summary, backup_path, started_at, completed_at)
             VALUES (?1, ?2, ?3, ?4, 'Running', ?5, ?6, ?7, NULL)",
            params![id, installation_id, package_id, operation_type, summary, backup_path, timestamp],
        )?;
        Ok(id)
    }

    fn finish_operation(&self, operation_id: &str, status: &str, summary: &str) -> Result<(), DatabaseError> {
        self.connection.execute(
            "UPDATE addon_operations SET status = ?1, summary = ?2, completed_at = ?3 WHERE id = ?4",
            params![status, summary, now(), operation_id],
        )?;
        Ok(())
    }

    pub fn list_operations(&self, installation_id: &str) -> Result<Vec<AddonOperation>, DatabaseError> {
        let mut statement = self.connection.prepare(
            "SELECT id, installation_id, package_id, operation_type, status, summary, backup_path, started_at, completed_at
             FROM addon_operations WHERE installation_id = ?1 ORDER BY started_at DESC LIMIT 100",
        )?;
        let rows = statement.query_map([installation_id], |row| {
            Ok(AddonOperation {
                id: row.get(0)?,
                installation_id: row.get(1)?,
                package_id: row.get(2)?,
                operation_type: row.get(3)?,
                status: row.get(4)?,
                summary: row.get(5)?,
                backup_path: row.get(6)?,
                started_at: row.get(7)?,
                completed_at: row.get(8)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(DatabaseError::from)
    }

    pub fn update_provider_zip(
        &mut self,
        provider: &str,
        installation_id: &str,
        project_id: &str,
        release_version: &[u32],
        archive_path: &Path,
        backup_root: &Path,
        confirmed_folder_ids: Option<&[String]>,
    ) -> Result<(), DatabaseError> {
        let addons_path: String = self.connection.query_row(
            "SELECT addons_path FROM game_installations WHERE id = ?1",
            [installation_id], |row| row.get(0),
        )?;
        let addons_path = validate_addons_directory(Path::new(&addons_path))?;
        // Refresh from disk after the network request in case the installation changed.
        self.scan_installation(installation_id)?;
        let packages = self.list_managed_packages(installation_id)?;
        let mut folders = BTreeMap::new();
        let mut owners = BTreeMap::new();
        let mut has_update = false;
        let local_folders = self.list_addons(installation_id)?;
        let candidates = crate::providers::update_candidates(&local_folders, provider, project_id);
        if candidates.iter().any(|folder| crate::providers::folder_update_target(folder, provider).is_some_and(|target| target.inferred)) {
            let expected: BTreeSet<_> = candidates.iter().map(|folder| folder.id.as_str()).collect();
            let confirmed: BTreeSet<_> = confirmed_folder_ids.unwrap_or_default().iter().map(String::as_str).collect();
            if expected != confirmed { return Err(DatabaseError::UpdateConfirmationRequired); }
        }
        for folder in candidates {
            let target = crate::providers::folder_update_target(folder, provider).ok_or(DatabaseError::NoProviderUpdate)?;
            let version = target.version.as_ref().ok_or(DatabaseError::NoProviderUpdate)?;
            if version.as_slice() > release_version { return Err(DatabaseError::NoProviderUpdate); }
            has_update |= version.as_slice() < release_version;
            let destination = folder.relative_path.clone();
            let mut source = destination.clone();
            for package in &packages {
                for logical_folder in &package.folders {
                    let current = if package.enabled { logical_folder.clone() } else { format!("{logical_folder}.wam-disabled") };
                    if current == destination {
                        if owners.insert(destination.clone(), (package.id.clone(), logical_folder.clone())).is_some() {
                            return Err(DatabaseError::Package(PackageError::UpdateFolderMismatch));
                        }
                        source = logical_folder.clone();
                    }
                }
            }
            if folders.insert(source, destination).is_some() {
                return Err(DatabaseError::Package(PackageError::UpdateFolderMismatch));
            }
        }
        if folders.is_empty() || !has_update { return Err(DatabaseError::NoProviderUpdate); }
        let provider_name = PROVIDERS.iter().find(|(id, _)| *id == provider).map(|(_, name)| *name).ok_or(DatabaseError::NoProviderUpdate)?;
        let backup_path = backup_root.join("backups").join(new_id());
        let operation_id = self.start_operation(
            installation_id, None, "Update", &format!("Updating {provider_name} project {project_id}"),
            Some(&backup_path.to_string_lossy()),
        )?;
        self.provider_revision += 1;
        let flavor = self.installation_flavor(installation_id)?;
        match crate::package_manager::update_from_zip(archive_path, &addons_path, &backup_path, &folders, &owners, release_version, flavor) {
            Ok(()) => {
                self.finish_operation(&operation_id, "Completed", &format!("Updated {provider_name} project {project_id}; backup retained"))?;
                self.scan_installation(installation_id)?;
                Ok(())
            }
            Err(error) => {
                let status = if matches!(error, PackageError::UpdateRecoveryRequired) { "Recovery required" } else { "Failed" };
                self.finish_operation(&operation_id, status, &format!("Update failed: {error}"))?;
                Err(error.into())
            }
        }
    }

    pub fn install_local_zip(
        &mut self,
        installation_id: &str,
        archive_path: &Path,
        backup_root: &Path,
        replacement_package_id: Option<&str>,
    ) -> Result<ManagedPackage, DatabaseError> {
        let addons_path_text: String = self.connection.query_row(
            "SELECT addons_path FROM game_installations WHERE id = ?1",
            [installation_id],
            |row| row.get(0),
        )?;
        let addons_path = validate_addons_directory(Path::new(&addons_path_text))?;
        let archive_path = archive_path.canonicalize().map_err(|_| PackageError::OpenArchive(
            "the local archive could not be opened".to_string(),
        ))?;
        top_level_folders(&archive_path).map_err(DatabaseError::Package)?;

        let mut allowed_existing = BTreeSet::new();
        let existing_package = if let Some(package_id) = replacement_package_id {
            let mut statement = self.connection.prepare(
                "SELECT id, installation_id, name, enabled, source_name, backup_path
                 FROM managed_addon_packages WHERE id = ?1",
            )?;
            let row = statement.query_row([package_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, Option<String>>(5)?,
                ))
            }).optional()?;
            let Some((id, owned_installation_id, name, enabled, source_name, backup_path)) = row else {
                return Err(DatabaseError::PackageNotFound);
            };
            if owned_installation_id != installation_id {
                return Err(DatabaseError::PackageNotFound);
            }
            let mut folder_statement = self.connection.prepare(
                "SELECT relative_path FROM managed_package_folders WHERE package_id = ?1",
            )?;
            let folder_rows = folder_statement.query_map([&id], |row| row.get(0))?;
            allowed_existing.extend(folder_rows.collect::<Result<Vec<String>, _>>()?);
            Some((id, name, enabled, source_name, backup_path))
        } else {
            None
        };

        let operation_package_id = replacement_package_id;
        let operation_id = self.start_operation(
            installation_id,
            operation_package_id,
            "Install",
            "Installing local ZIP",
            None,
        )?;
        self.provider_revision += 1;
        let install_result = install_from_zip(
            &archive_path,
            &addons_path,
            backup_root,
            &allowed_existing,
        );
        let install_result = match install_result {
            Ok(result) => result,
            Err(error) => {
                let summary = format!("Install failed: {error}");
                self.finish_operation(&operation_id, "Failed", &summary)?;
                return Err(DatabaseError::Package(error));
            }
        };

        let timestamp = now();
        let package_id = if let Some((id, _name, _enabled, _source_name, _backup_path)) = existing_package {
            let package_name = install_result.archive_name
                .trim_end_matches(".zip")
                .trim_end_matches(".ZIP")
                .to_string();
            self.connection.execute(
                "UPDATE managed_addon_packages
                 SET name = ?1, source_name = ?2, backup_path = ?3, updated_at = ?4
                 WHERE id = ?5",
                params![package_name, install_result.archive_name, install_result.backup_path.to_string_lossy().to_string(), timestamp, id],
            )?;
            self.connection.execute(
                "DELETE FROM managed_package_folders WHERE package_id = ?1",
                [&id],
            )?;
            id
        } else {
            let id = new_id();
            self.connection.execute(
                "INSERT INTO managed_addon_packages
                 (id, installation_id, name, enabled, source_name, backup_path, created_at, updated_at)
                 VALUES (?1, ?2, ?3, 1, ?4, ?5, ?6, ?7)",
                params![
                    id,
                    installation_id,
                    install_result.archive_name.trim_end_matches(".zip").trim_end_matches(".ZIP"),
                    install_result.archive_name,
                    install_result.backup_path.to_string_lossy().to_string(),
                    timestamp,
                    timestamp,
                ],
            )?;
            id
        };

        for folder in &install_result.folders {
            self.connection.execute(
                "INSERT OR IGNORE INTO managed_package_folders (package_id, relative_path) VALUES (?1, ?2)",
                params![package_id, folder],
            )?;
        }
        self.connection.execute(
            "UPDATE addon_operations SET package_id = ?1, status = 'Completed', summary = ?2, backup_path = ?3, completed_at = ?4
             WHERE id = ?5",
            params![
                package_id,
                format!("Installed {} folder(s)", install_result.folders.len()),
                install_result.backup_path.to_string_lossy().to_string(),
                now(),
                operation_id,
            ],
        )?;

        self.scan_installation(installation_id)?;
        let packages = self.list_managed_packages(installation_id)?;
        Ok(packages.into_iter().find(|package| package.id == package_id)
            .ok_or(DatabaseError::PackageNotFound)?)
    }

    pub fn remove_local_package(
        &mut self,
        package_id: &str,
        backup_root: &Path,
    ) -> Result<(), DatabaseError> {
        let row: Option<(String, String, i64)> = self.connection.query_row(
            "SELECT installation_id, name, enabled FROM managed_addon_packages WHERE id = ?1",
            [package_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        ).optional()?;
        let (installation_id, name, _enabled) = row.ok_or(DatabaseError::PackageNotFound)?;
        let addons_path_text: String = self.connection.query_row(
            "SELECT addons_path FROM game_installations WHERE id = ?1",
            [&installation_id],
            |row| row.get(0),
        )?;
        let addons_path = validate_addons_directory(Path::new(&addons_path_text))?;
        let mut folder_statement = self.connection.prepare(
            "SELECT relative_path FROM managed_package_folders WHERE package_id = ?1",
        )?;
        let folder_rows = folder_statement.query_map([package_id], |row| row.get(0))?;
        let folders = folder_rows.collect::<Result<Vec<String>, _>>()?;
        drop(folder_statement);
        let backup_path = backup_root.join("backups").join(new_id());
        let operation_id = self.start_operation(
            &installation_id,
            Some(package_id),
            "Remove",
            &format!("Removing {name}"),
            Some(&backup_path.to_string_lossy()),
        )?;

        self.provider_revision += 1;
        match remove_managed_folders(&addons_path, &folders, &backup_path) {
            Ok(()) => {
                self.connection.execute(
                    "UPDATE managed_addon_packages
                     SET status = 'Removed', backup_path = ?1, enabled = 0, updated_at = ?2
                     WHERE id = ?3",
                    params![backup_path.to_string_lossy().to_string(), now(), package_id],
                )?;
                self.finish_operation(
                    &operation_id,
                    "Completed",
                    &format!("Removed {name}; backup retained"),
                )?;
                self.scan_installation(&installation_id)?;
                Ok(())
            }
            Err(error) => {
                self.finish_operation(&operation_id, "Failed", &format!("Remove failed: {error}"))?;
                Err(DatabaseError::Package(error))
            }
        }
    }

    pub fn set_local_package_enabled(&mut self, package_id: &str, enabled: bool) -> Result<ManagedPackage, DatabaseError> {
        let row: Option<(String, String)> = self.connection.query_row(
            "SELECT installation_id, name FROM managed_addon_packages WHERE id = ?1",
            [package_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        ).optional()?;
        let (installation_id, name) = row.ok_or(DatabaseError::PackageNotFound)?;
        let addons_path_text: String = self.connection.query_row(
            "SELECT addons_path FROM game_installations WHERE id = ?1",
            [&installation_id],
            |row| row.get(0),
        )?;
        let addons_path = validate_addons_directory(Path::new(&addons_path_text))?;
        let mut folder_statement = self.connection.prepare(
            "SELECT relative_path FROM managed_package_folders WHERE package_id = ?1",
        )?;
        let folder_rows = folder_statement.query_map([package_id], |row| row.get(0))?;
        let folders = folder_rows.collect::<Result<Vec<String>, _>>()?;
        drop(folder_statement);

        self.provider_revision += 1;
        for folder in &folders {
            let disabled = format!("{folder}.wam-disabled");
            let (source, destination) = if enabled {
                (disabled.as_str(), folder.as_str())
            } else {
                (folder.as_str(), disabled.as_str())
            };
            let renamed = addons_path.join(source).is_dir();
            if renamed && addons_path.join(destination).exists() {
                return Err(DatabaseError::Package(PackageError::UnmanagedConflict));
            }
            set_disabled(&addons_path, folder, enabled)?;
            if renamed {
                let transaction = self.connection.transaction()?;
                transaction.execute(
                    "DELETE FROM addon_provider_refs WHERE installation_id = ?1 AND folder_key = ?2",
                    params![installation_id, destination],
                )?;
                transaction.execute(
                    "UPDATE addon_provider_refs SET folder_key = ?1 WHERE installation_id = ?2 AND folder_key = ?3",
                    params![destination, installation_id, source],
                )?;
                transaction.commit()?;
            }
        }
        self.connection.execute(
            "UPDATE managed_addon_packages SET enabled = ?1, updated_at = ?2 WHERE id = ?3",
            params![if enabled { 1 } else { 0 }, now(), package_id],
        )?;
        let operation_id = self.start_operation(
            &installation_id,
            Some(package_id),
            if enabled { "Enable" } else { "Disable" },
            &format!("{} {name}", if enabled { "Enabled" } else { "Disabled" }),
            None,
        )?;
        self.finish_operation(
            &operation_id,
            "Completed",
            &format!("{} {name}", if enabled { "Enabled" } else { "Disabled" }),
        )?;
        self.scan_installation(&installation_id)?;
        let packages = self.list_managed_packages(&installation_id)?;
        Ok(packages.into_iter().find(|package| package.id == package_id)
            .ok_or(DatabaseError::PackageNotFound)?)
    }

    pub fn rollback_operation(&mut self, operation_id: &str, _backup_root: &Path) -> Result<(), DatabaseError> {
        let row: Option<(String, Option<String>, Option<String>, String, String)> = self.connection.query_row(
            "SELECT installation_id, package_id, backup_path, summary, operation_type
             FROM addon_operations WHERE id = ?1",
            [operation_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
        ).optional()?;
        let (installation_id, package_id, backup_path, summary, operation_type) = row.ok_or(DatabaseError::PackageNotFound)?;
        let backup_path = match backup_path {
            Some(path) => PathBuf::from(path),
            None => return Err(DatabaseError::Package(PackageError::InvalidBackup)),
        };
        let addons_path_text: String = self.connection.query_row(
            "SELECT addons_path FROM game_installations WHERE id = ?1",
            [&installation_id],
            |row| row.get(0),
        )?;
        let addons_path = validate_addons_directory(Path::new(&addons_path_text))?;

        let mut folders = Vec::new();
        if let Some(package_id) = &package_id {
            let mut folder_statement = self.connection.prepare(
                "SELECT relative_path FROM managed_package_folders WHERE package_id = ?1",
            )?;
            let folder_rows = folder_statement.query_map([&package_id], |row| row.get(0))?;
            folders = folder_rows.collect::<Result<Vec<String>, _>>()?;
        }
        let backup_path_text = backup_path.to_string_lossy();
        let rollback_id = self.start_operation(
            &installation_id,
            package_id.as_deref(),
            "Rollback",
            &format!("Rolling back operation: {summary}"),
            if operation_type == "Update" { None } else { Some(&backup_path_text) },
        )?;
        self.provider_revision += 1;
        let result = if operation_type == "Update" {
            crate::package_manager::restore_update_backup(&addons_path, &backup_path, &self.list_managed_packages(&installation_id)?)
        } else {
            restore_backup(&addons_path, &backup_path, &folders)
        };
        match result {
            Ok(()) => {
                if let Some(package_id) = package_id.as_deref() {
                    self.connection.execute(
                        "UPDATE managed_addon_packages
                         SET status = 'Installed', enabled = 1, updated_at = ?1
                         WHERE id = ?2",
                        params![now(), package_id],
                    )?;
                }
                self.finish_operation(&rollback_id, "Completed", "Rollback completed")?;
                self.scan_installation(&installation_id)?;
                Ok(())
            }
            Err(error) => {
                self.finish_operation(&rollback_id, "Failed", &format!("Rollback failed: {error}"))?;
                Err(DatabaseError::Package(error))
            }
        }
    }
}

fn insert_module(
    transaction: &rusqlite::Transaction<'_>,
    folder_id: &str,
    module: &TocModule,
) -> Result<(), DatabaseError> {
    transaction.execute(
        "INSERT INTO toc_modules
         (id, addon_folder_id, relative_path, title, author, version, interface_name, notes,
          dependencies_json, optional_dependencies_json, unknown_fields_json, warnings_json, provider_hints_json, content_hash)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, '')",
        params![
            new_id(),
            folder_id,
            module.relative_path,
            module.title,
            module.author,
            module.version,
            module.interface_name,
            module.notes,
            serde_json::to_string(&module.dependencies)?,
            serde_json::to_string(&module.optional_dependencies)?,
            serde_json::to_string(&module.unknown_fields)?,
            serde_json::to_string(&module.warnings)?,
            serde_json::to_string(&module.provider_hints)?,
        ],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Database, DatabaseError};
    use crate::domain::FolderStatus;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn github_update_replaces_only_matching_folders_and_can_roll_back() {
        update_replaces_only_matching_folders_and_can_roll_back("github", "owner/example", "X-GitHub");
    }

    #[test]
    fn curseforge_update_replaces_only_matching_folders_and_can_roll_back() {
        update_replaces_only_matching_folders_and_can_roll_back("curseforge", "42", "X-Curse-Project-ID");
    }

    fn update_replaces_only_matching_folders_and_can_roll_back(provider: &str, project: &str, header: &str) {
        use std::io::Write;
        let root = tempdir().unwrap();
        let addons = root.path().join("AddOns");
        let addon = addons.join("Example");
        fs::create_dir_all(&addon).unwrap();
        fs::create_dir_all(addons.join("Unrelated")).unwrap();
        let original = format!("## {header}: {project}\n## Version: 1.9\n");
        fs::write(addon.join("Example.toc"), &original).unwrap();
        fs::write(addon.join("obsolete.lua"), "old").unwrap();
        fs::write(addons.join("Unrelated/Unrelated.toc"), "## Version: 9.0").unwrap();
        let mut database = Database::open(&root.path().join("db.sqlite")).unwrap();
        let installation = database.add_installation("Test", &addons, None).unwrap();
        database.scan_installation(&installation.id).unwrap();
        let version = vec![1, 10, 0, 0];
        let archive = root.path().join("release.zip");
        let write_zip = |extra: bool, tag: &str, interface: &str| {
            let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
            zip.add_directory("Example/", zip::write::SimpleFileOptions::default()).unwrap();
            zip.start_file("Example/Example.toc", zip::write::SimpleFileOptions::default()).unwrap();
            write!(zip, "## {header}: {project}\n## Version: {tag}\n## Interface: {interface}\n").unwrap();
            zip.start_file("Example/new.lua", zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(b"new").unwrap();
            if extra {
                zip.start_file("Unrelated/Unrelated.toc", zip::write::SimpleFileOptions::default()).unwrap();
                zip.write_all(b"## Version: 1.10").unwrap();
            }
            zip.finish().unwrap();
        };
        write_zip(true, "1.10", "120100");
        assert!(database.update_provider_zip(provider, &installation.id, project, &version, &archive, root.path(), None).is_err());
        assert_eq!(fs::read_to_string(addon.join("Example.toc")).unwrap(), original);
        write_zip(false, "1.9", "120100");
        assert!(database.update_provider_zip(provider, &installation.id, project, &version, &archive, root.path(), None).is_err());
        assert!(addon.join("obsolete.lua").exists());
        write_zip(false, "1.10", "11500");
        assert!(matches!(database.update_provider_zip(provider, &installation.id, project, &version, &archive, root.path(), None),
            Err(super::DatabaseError::Package(crate::package_manager::PackageError::UpdateFlavorMismatch))));
        assert_eq!(fs::read_to_string(addon.join("Example.toc")).unwrap(), original);
        write_zip(false, "1.10", "120100");
        database.update_provider_zip(provider, &installation.id, project, &version, &archive, root.path(), None).unwrap();
        assert!(!addon.join("obsolete.lua").exists());
        assert!(addon.join("new.lua").exists());
        let folders = database.list_addons(&installation.id).unwrap();
        assert_eq!(crate::providers::folder_update_target(&folders[0], provider).unwrap().version.as_ref(), Some(&version));
        assert!(matches!(folders[0].status, crate::domain::FolderStatus::Unmanaged));
        assert!(database.list_managed_packages(&installation.id).unwrap().is_empty());
        assert_eq!(fs::read_to_string(addons.join("Unrelated/Unrelated.toc")).unwrap(), "## Version: 9.0");
        assert!(database.update_provider_zip(provider, &installation.id, project, &version, &archive, root.path(), None).is_err());
        let operation = database.list_operations(&installation.id).unwrap().into_iter()
            .find(|operation| operation.operation_type == "Update" && operation.status == "Completed").unwrap();
        database.rollback_operation(&operation.id, root.path()).unwrap();
        assert_eq!(fs::read_to_string(addon.join("Example.toc")).unwrap(), original);
        assert!(addon.join("obsolete.lua").exists());
        assert!(!addon.join("new.lua").exists());
    }

    #[test]
    fn github_update_infers_skycoat_bundle_and_requires_confirmation_for_all_folders() {
        use std::io::Write;
        let root = tempdir().unwrap();
        let addons = root.path().join("AddOns");
        let names = ["Skycoat", "Skycoat_BetterBlizzFrames", "Skycoat_Palettes", "Skycoat_Preview"];
        for name in names {
            let folder = addons.join(name);
            fs::create_dir_all(&folder).unwrap();
            // Reproduce an existing inventory whose metadata predates X-Part-Of support.
            let companion = if name == "Skycoat" { "" } else { "## Dependencies: Skycoat\n" };
            fs::write(folder.join(format!("{name}.toc")), format!("## Title: {name}\n## Version: 1.0.4\n{companion}")).unwrap();
        }
        fs::create_dir_all(addons.join("Skycoat_Unrelated")).unwrap();
        fs::write(addons.join("Skycoat_Unrelated/Test.toc"), "## Version: 1.0.4").unwrap();
        let mut database = Database::open(&root.path().join("db.sqlite")).unwrap();
        let installation = database.add_installation("Forever", &addons, None).unwrap();
        database.scan_installation(&installation.id).unwrap();
        let folders = database.list_addons(&installation.id).unwrap();
        let matches = crate::providers::update_candidates(&folders, "github", "simonjacknine/skycoat");
        assert_eq!(matches.iter().map(|folder| folder.relative_path.as_str()).collect::<Vec<_>>(), names);
        assert!(matches.iter().all(|folder| folder.github_update.as_ref().unwrap().inferred));
        let ids: Vec<_> = matches.iter().map(|folder| folder.id.clone()).collect();
        let archive = root.path().join("Skycoat-1.0.5.zip");
        let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
        for name in names {
            zip.start_file(format!("{name}/{name}.toc"), zip::write::SimpleFileOptions::default()).unwrap();
            let companion = if name == "Skycoat" { "" } else { "## Dependencies: Skycoat\n## X-Part-Of: Skycoat\n" };
            write!(zip, "## Title: {name}\n## Version: 1.0.5\n{companion}").unwrap();
        }
        zip.finish().unwrap();
        let version = [1, 0, 5, 0];
        assert!(matches!(database.update_provider_zip("github", &installation.id, "simonjacknine/skycoat", &version, &archive, root.path(), None), Err(super::DatabaseError::UpdateConfirmationRequired)));
        assert!(matches!(database.update_provider_zip("github", &installation.id, "simonjacknine/skycoat", &version, &archive, root.path(), Some(&ids[..1])), Err(super::DatabaseError::UpdateConfirmationRequired)));
        database.update_provider_zip("github", &installation.id, "simonjacknine/skycoat", &version, &archive, root.path(), Some(&ids)).unwrap();
        for name in names {
            assert!(fs::read_to_string(addons.join(name).join(format!("{name}.toc"))).unwrap().contains("1.0.5"));
        }
        assert!(fs::read_to_string(addons.join("Skycoat_Unrelated/Test.toc")).unwrap().contains("1.0.4"));
        // A folder with an explicit reference to a different project cannot be a name-only match.
        fs::write(addons.join("Skycoat/Skycoat.toc"), "## Version: 1.0.5\n## X-GitHub: different/skycoat").unwrap();
        database.scan_installation(&installation.id).unwrap();
        let folders = database.list_addons(&installation.id).unwrap();
        assert!(crate::providers::update_candidates(&folders, "github", "simonjacknine/skycoat").is_empty());
    }

    #[test]
    fn github_update_preserves_disabled_managed_package() {
        use std::io::Write;
        let root = tempdir().unwrap();
        let addons = root.path().join("AddOns");
        fs::create_dir(&addons).unwrap();
        let archive = root.path().join("example.zip");
        let write_zip = |version| {
            let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
            zip.start_file("Example/Example.toc", zip::write::SimpleFileOptions::default()).unwrap();
            write!(zip, "## X-GitHub: owner/example\n## Version: {version}").unwrap();
            zip.finish().unwrap();
        };
        write_zip("1.0");
        let mut database = Database::open(&root.path().join("db.sqlite")).unwrap();
        let installation = database.add_installation("Test", &addons, None).unwrap();
        let package = database.install_local_zip(&installation.id, &archive, root.path(), None).unwrap();
        database.set_local_package_enabled(&package.id, false).unwrap();
        write_zip("2.0");
        database.update_provider_zip("github", &installation.id, "owner/example", &[2, 0, 0, 0], &archive, root.path(), None).unwrap();
        assert!(!addons.join("Example").exists());
        assert!(fs::read_to_string(addons.join("Example.wam-disabled/Example.toc")).unwrap().contains("2.0"));
        let packages = database.list_managed_packages(&installation.id).unwrap();
        assert_eq!(packages[0].id, package.id);
        assert!(!packages[0].enabled);
        let operation = database.list_operations(&installation.id).unwrap().into_iter()
            .find(|operation| operation.operation_type == "Update" && operation.status == "Completed").unwrap();
        database.set_local_package_enabled(&package.id, true).unwrap();
        database.rollback_operation(&operation.id, root.path()).unwrap();
        assert!(fs::read_to_string(addons.join("Example/Example.toc")).unwrap().contains("1.0"));
        assert!(!addons.join("Example.wam-disabled").exists());
        assert!(database.list_managed_packages(&installation.id).unwrap()[0].enabled);
    }

    #[test]
    fn provider_migration_upgrades_existing_databases_and_reopens_without_data_loss() {
        for version in [0, 1, 2, 3, 4, 5] {
            let root = tempdir().unwrap();
            let path = root.path().join("db.sqlite");
            if version > 0 {
                let connection = rusqlite::Connection::open(&path).unwrap();
                connection.execute_batch(super::MIGRATION_001).unwrap();
                connection.execute(
                    "INSERT INTO game_installations (id, name, addons_path, created_at) VALUES ('old', 'Existing', '/wow/_classic_era_/Interface/AddOns', 'before')", [],
                ).unwrap();
                if version >= 2 { connection.execute_batch(super::MIGRATION_002).unwrap(); }
                if version >= 3 {
                    connection.execute_batch(super::MIGRATION_003).unwrap();
                    connection.execute(
                        "INSERT INTO addon_provider_refs (installation_id, folder_key, provider, project_id, latest_version)
                         VALUES ('old', 'Example', 'github', 'owner/example', 'v2')", [],
                    ).unwrap();
                }
                if version >= 4 { connection.execute_batch(super::MIGRATION_004).unwrap(); }
                if version == 5 { connection.execute_batch(super::MIGRATION_005).unwrap(); }
            }
            let database = Database::open(&path).unwrap();
            let schema: i64 = database.connection.query_row("SELECT MAX(version) FROM schema_version", [], |row| row.get(0)).unwrap();
            assert_eq!(schema, 6);
            assert!(database.list_providers().unwrap().iter().all(|p| p.scan_enabled));
            assert_eq!(database.list_installations().unwrap().len(), usize::from(version > 0));
            if version > 0 { assert_eq!(database.installation_flavor("old").unwrap(), super::GameFlavor::ClassicEra); }
            assert_eq!(database.list_providers().unwrap()[0].id, "github");
            if version >= 3 {
                let reference = database.provider_reference("old", "Example").unwrap().unwrap();
                assert_eq!(reference.project_id, "owner/example");
                assert_eq!(reference.latest_version, None);
                assert_eq!(reference.latest_release_version, None);
            }
            drop(database);
            assert_eq!(Database::open(&path).unwrap().list_providers().unwrap().len(), 2);
        }
    }

    #[test]
    fn failed_provider_migration_rolls_back_all_of_its_changes() {
        let root = tempdir().unwrap();
        let path = root.path().join("db.sqlite");
        let connection = rusqlite::Connection::open(&path).unwrap();
        connection.execute_batch(super::MIGRATION_001).unwrap();
        connection.execute_batch(super::MIGRATION_002).unwrap();
        connection.execute_batch("CREATE TABLE provider_priority (provider TEXT);").unwrap();
        drop(connection);
        assert!(Database::open(&path).is_err());
        let connection = rusqlite::Connection::open(&path).unwrap();
        let version: i64 = connection.query_row("SELECT MAX(version) FROM schema_version", [], |row| row.get(0)).unwrap();
        assert_eq!(version, 2);
        let hints_column: i64 = connection.query_row(
            "SELECT COUNT(*) FROM pragma_table_info('toc_modules') WHERE name = 'provider_hints_json'", [], |row| row.get(0),
        ).unwrap();
        assert_eq!(hints_column, 0);
    }

    #[test]
    fn provider_order_is_validated_atomically_and_persisted() {
        let root = tempdir().unwrap();
        let path = root.path().join("db.sqlite");
        let mut database = Database::open(&path).unwrap();
        database.set_provider_scan_enabled("github", false).unwrap();
        database.set_provider_order(&["curseforge".into(), "github".into()]).unwrap();
        for order in [vec![], vec!["github".into()], vec!["github".into(), "github".into()],
            vec!["github".into(), "wago".into()]] {
            assert!(matches!(database.set_provider_order(&order), Err(DatabaseError::InvalidProviderOrder)));
            assert_eq!(database.list_providers().unwrap()[0].id, "curseforge");
        }
        drop(database);
        let providers = Database::open(&path).unwrap().list_providers().unwrap();
        assert_eq!(providers[0].id, "curseforge");
        assert!(providers[0].scan_enabled);
        assert!(!providers[1].scan_enabled);
    }

    #[test]
    fn provider_identity_and_hints_survive_restart_rescan_disable_and_enable() {
        use crate::domain::ProviderReference;
        use crate::providers::FolderCheck;
        use std::io::Write;
        let root = tempdir().unwrap();
        let addons = root.path().join("AddOns");
        fs::create_dir(&addons).unwrap();
        let archive = root.path().join("example.zip");
        let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
        zip.start_file("Example/Example.toc", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(b"## Title: Example\n## X-GitHub: Owner/Example\n").unwrap();
        zip.finish().unwrap();
        let path = root.path().join("db.sqlite");
        let mut database = Database::open(&path).unwrap();
        let installation = database.add_installation("Test", &addons, None).unwrap();
        let package = database.install_local_zip(&installation.id, &archive, &root.path().join("backups"), None).unwrap();
        let folder = database.list_addons(&installation.id).unwrap().remove(0);
        assert_eq!(folder.modules[0].provider_hints["x-github"], ["Owner/Example"]);
        database.save_provider_checks(&installation.id, database.provider_revision(), &[FolderCheck {
            folder_id: folder.id,
            reference: Some(ProviderReference {
                provider: "github".into(), project_id: "owner/example".into(),
                latest_version: Some("v2".into()), latest_release_version: Some(vec![2, 0, 0, 0]), last_checked_at: Some("checked".into()), last_error: None,
            }), error: None,
        }]).unwrap();
        drop(database);
        let mut database = Database::open(&path).unwrap();
        for enabled in [false, true] {
            database.set_local_package_enabled(&package.id, enabled).unwrap();
            let folders = database.list_addons(&installation.id).unwrap();
            let present = folders.iter().find(|folder| !matches!(folder.status, FolderStatus::Missing)).unwrap();
            let reference = present.provider_ref.as_ref().unwrap();
            assert_eq!(reference.provider, "github");
            assert_eq!(reference.project_id, "owner/example");
            assert_eq!(reference.latest_version.as_deref(), Some("v2"));
            assert_eq!(reference.latest_release_version, Some(vec![2, 0, 0, 0]));
        }
        fs::create_dir(addons.join("Example.wam-disabled")).unwrap();
        assert!(matches!(database.set_local_package_enabled(&package.id, false),
            Err(DatabaseError::Package(crate::package_manager::PackageError::UnmanagedConflict))));
        assert!(addons.join("Example/Example.toc").exists());
        let folder = database.list_addons(&installation.id).unwrap().into_iter()
            .find(|folder| !matches!(folder.status, FolderStatus::Missing)).unwrap();
        database.clear_addon_provider(&folder.id).unwrap();
        assert!(database.list_addons(&installation.id).unwrap().iter().all(|folder| folder.provider_ref.is_none()));
    }

    #[test]
    fn independent_folders_with_disabled_suffix_have_separate_provider_identities() {
        let root = tempdir().unwrap();
        let addons = root.path().join("AddOns");
        fs::create_dir_all(addons.join("Example")).unwrap();
        fs::create_dir_all(addons.join("Example.wam-disabled")).unwrap();
        let path = root.path().join("db.sqlite");
        let mut database = Database::open(&path).unwrap();
        let installation = database.add_installation("Test", &addons, None).unwrap();
        database.scan_installation(&installation.id).unwrap();
        let checks: Vec<_> = database.list_addons(&installation.id).unwrap().into_iter().map(|folder| {
            super::FolderCheck {
                folder_id: folder.id,
                reference: Some(crate::domain::ProviderReference {
                    provider: "github".into(), project_id: format!("owner/{}", folder.relative_path),
                    latest_version: Some("v1".into()), latest_release_version: None, last_checked_at: None, last_error: None,
                }), error: None,
            }
        }).collect();
        database.save_provider_checks(&installation.id, database.provider_revision(), &checks).unwrap();
        drop(database);
        let mut database = Database::open(&path).unwrap();
        database.scan_installation(&installation.id).unwrap();
        let folders = database.list_addons(&installation.id).unwrap();
        assert_eq!(folders[0].provider_ref.as_ref().unwrap().provider, "github");
        assert_eq!(folders[0].provider_ref.as_ref().unwrap().project_id, "owner/Example");
        assert_eq!(folders[1].provider_ref.as_ref().unwrap().project_id, "owner/Example.wam-disabled");
        database.clear_addon_provider(&folders[0].id).unwrap();
        let folders = database.list_addons(&installation.id).unwrap();
        assert!(folders[0].provider_ref.is_none());
        assert!(folders[1].provider_ref.is_some());
    }

    #[test]
    fn installation_names_are_persisted_without_changing_identity_or_addons() {
        let root = tempdir().unwrap();
        let addons = root.path().join("AddOns");
        fs::create_dir(&addons).unwrap();
        fs::create_dir(addons.join("Example")).unwrap();
        let database_path = root.path().join("test.sqlite");
        let mut database = Database::open(&database_path).unwrap();

        let installation = database.add_installation("  Retail  ", &addons, None).unwrap();
        assert_eq!(installation.name, "Retail");
        assert_eq!(installation.flavor, super::GameFlavor::Retail);
        database.set_installation_flavor(&installation.id, super::GameFlavor::ClassicMists).unwrap();
        database.scan_installation(&installation.id).unwrap();
        database.rename_installation(&installation.id, "  Raid  ").unwrap();
        drop(database);

        let database = Database::open(&database_path).unwrap();
        let stored = database.list_installations().unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].id, installation.id);
        assert_eq!(stored[0].name, "Raid");
        assert_eq!(stored[0].flavor, super::GameFlavor::ClassicMists);
        assert_eq!(stored[0].addons_path, installation.addons_path);
        assert_eq!(database.list_addons(&installation.id).unwrap().len(), 1);

        let existing = database.add_installation("Another name", &addons, None).unwrap();
        assert_eq!(existing.id, installation.id);
        assert_eq!(existing.name, "Raid");
    }

    #[test]
    fn rejects_blank_names_and_unknown_installations() {
        let root = tempdir().unwrap();
        let database = Database::open(&root.path().join("test.sqlite")).unwrap();
        assert!(matches!(
            database.add_installation(" \t ", root.path(), None),
            Err(DatabaseError::InvalidInstallationName)
        ));
        let installation = database.add_installation("Retail", root.path(), None).unwrap();
        assert!(matches!(
            database.rename_installation(&installation.id, "  "),
            Err(DatabaseError::InvalidInstallationName)
        ));
        assert!(matches!(
            database.rename_installation("missing", "Retail"),
            Err(DatabaseError::InstallationNotFound)
        ));
        assert_eq!(database.list_installations().unwrap()[0].name, "Retail");
    }

    #[test]
    fn deleting_an_addon_folder_removes_it_and_rescans() {
        let root = tempdir().unwrap();
        let addons = root.path().join("AddOns");
        fs::create_dir(&addons).unwrap();
        let addon = addons.join("Example");
        fs::create_dir(&addon).unwrap();
        fs::write(addon.join("Example.toc"), b"## Title: Example\n").unwrap();

        let mut database = Database::open(&root.path().join("test.sqlite")).unwrap();
        let installation = database.add_installation("Retail", &addons, None).unwrap();
        database.scan_installation(&installation.id).unwrap();
        let addon_record = database.list_addons(&installation.id).unwrap().remove(0);

        database.delete_addon_folder(&addon_record.id).unwrap();

        assert!(!addon.exists());
        let remaining = database.list_addons(&installation.id).unwrap();
        assert_eq!(remaining.len(), 1);
        assert!(matches!(remaining[0].status, FolderStatus::Missing));
    }

    #[test]
    fn repeated_scans_preserve_adoption_and_mark_missing_folders() {
        let root = tempdir().unwrap();
        let addons = root.path().join("AddOns");
        fs::create_dir(&addons).unwrap();
        let addon = addons.join("Example");
        fs::create_dir(&addon).unwrap();
        fs::write(addon.join("Example.toc"), b"## Title: Example\n").unwrap();

        let database_path = root.path().join("test.sqlite");
        let mut database = Database::open(&database_path).unwrap();
        let installation = database
            .add_installation("Test", &addons, None)
            .unwrap();
        database.scan_installation(&installation.id).unwrap();

        let initial = database.list_addons(&installation.id).unwrap();
        assert_eq!(initial.len(), 1);
        assert!(matches!(initial[0].status, FolderStatus::Unmanaged));
        assert!(initial[0].new_since_previous_scan);
        database.adopt_addon(&initial[0].id).unwrap();

        database.scan_installation(&installation.id).unwrap();
        let repeated = database.list_addons(&installation.id).unwrap();
        assert_eq!(repeated.len(), 1);
        assert!(matches!(repeated[0].status, FolderStatus::Adopted));
        assert!(!repeated[0].new_since_previous_scan);

        fs::remove_dir_all(addon).unwrap();
        database.scan_installation(&installation.id).unwrap();
        let missing = database.list_addons(&installation.id).unwrap();
        assert_eq!(missing.len(), 1);
        assert!(matches!(missing[0].status, FolderStatus::Missing));
    }
}
