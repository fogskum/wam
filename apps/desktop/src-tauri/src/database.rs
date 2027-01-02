use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OptionalExtension};
use thiserror::Error;

use std::collections::BTreeSet;
use std::fs;
use std::path::Component;

use crate::domain::{AddonFolder, AddonOperation, FolderStatus, Installation, ManagedPackage, TocModule, ProviderReference};
use crate::providers::{FolderCheck, ProviderInfo, PROVIDERS};
use crate::package_manager::{
    install_from_zip, remove_managed_folders, restore_backup, set_disabled, top_level_folders, PackageError,
};
use crate::scanner::{now, scan_addons_directory, validate_addons_directory, new_id};

const MIGRATION_001: &str = include_str!("../migrations/001_initial.sql");
const MIGRATION_002: &str = include_str!("../migrations/002_phase2.sql");
const MIGRATION_004: &str = include_str!("../migrations/004_provider_scans.sql");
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
        if migrated > 4 { return Err(DatabaseError::UnsupportedSchema); }
        for (version, sql) in [(1, MIGRATION_001), (2, MIGRATION_002), (3, MIGRATION_003), (4, MIGRATION_004)] {
            if migrated < version {
                let transaction = connection.transaction()?;
                transaction.execute_batch(sql)?;
                transaction.commit()?;
            }
        }
        Ok(Self { connection, provider_revision: 0 })
    }

    pub fn list_installations(&self) -> Result<Vec<Installation>, DatabaseError> {
        let mut statement = self.connection.prepare(
            "SELECT id, name, addons_path, last_scanned_at FROM game_installations ORDER BY created_at",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(Installation {
                id: row.get(0)?,
                name: row.get(1)?,
                addons_path: row.get(2)?,
                last_scanned_at: row.get(3)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(DatabaseError::from)
    }

    pub fn add_installation(
        &self,
        name: &str,
        addons_path: &Path,
    ) -> Result<Installation, DatabaseError> {
        let name = validate_installation_name(name)?;
        let canonical = validate_addons_directory(addons_path)?;
        let canonical_text = canonical.to_string_lossy().to_string();
        let existing = self.connection.query_row(
            "SELECT id, name, addons_path, last_scanned_at FROM game_installations WHERE addons_path = ?1",
            [&canonical_text],
            |row| {
                Ok(Installation {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    addons_path: row.get(2)?,
                    last_scanned_at: row.get(3)?,
                })
            },
        ).optional()?;
        if let Some(existing) = existing {
            return Ok(existing);
        }
        let installation = Installation {
            id: new_id(),
            name: name.to_string(),
            addons_path: canonical_text,
            last_scanned_at: None,
        };
        let timestamp = now();
        self.connection.execute(
            "INSERT INTO game_installations (id, name, addons_path, created_at, last_scanned_at)
             VALUES (?1, ?2, ?3, ?4, NULL)",
            params![installation.id, installation.name, installation.addons_path, timestamp],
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
            folders.push(AddonFolder {
                id: id.clone(),
                relative_path,
                status,
                modules: self.list_modules_for_folder(&id)?,
                new_since_previous_scan: newly_seen,
                provider_ref,
            });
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
            "SELECT provider, project_id, latest_version, last_checked_at, last_error
             FROM addon_provider_refs WHERE installation_id = ?1 AND folder_key = ?2",
            params![installation, path],
            |row| Ok(ProviderReference {
                provider: row.get(0)?, project_id: row.get(1)?, latest_version: row.get(2)?,
                last_checked_at: row.get(3)?, last_error: row.get(4)?,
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
                     (installation_id, folder_key, provider, project_id, latest_version, last_checked_at, last_error)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                     ON CONFLICT(installation_id, folder_key) DO UPDATE SET
                     provider = excluded.provider, project_id = excluded.project_id,
                     latest_version = excluded.latest_version, last_checked_at = excluded.last_checked_at,
                     last_error = excluded.last_error",
                    params![installation_id, path, reference.provider,
                        reference.project_id, reference.latest_version, reference.last_checked_at, reference.last_error],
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
        let row: Option<(String, Option<String>, Option<String>, String)> = self.connection.query_row(
            "SELECT installation_id, package_id, backup_path, summary
             FROM addon_operations WHERE id = ?1",
            [operation_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        ).optional()?;
        let (installation_id, package_id, backup_path, summary) = row.ok_or(DatabaseError::PackageNotFound)?;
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
        let rollback_id = self.start_operation(
            &installation_id,
            package_id.as_deref(),
            "Rollback",
            &format!("Rolling back operation: {summary}"),
            Some(&backup_path.to_string_lossy()),
        )?;
        self.provider_revision += 1;
        match restore_backup(&addons_path, &backup_path, &folders) {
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
    fn provider_migration_upgrades_existing_databases_and_reopens_without_data_loss() {
        for version in [0, 1, 2, 3] {
            let root = tempdir().unwrap();
            let path = root.path().join("db.sqlite");
            if version > 0 {
                let connection = rusqlite::Connection::open(&path).unwrap();
                connection.execute_batch(super::MIGRATION_001).unwrap();
                connection.execute(
                    "INSERT INTO game_installations (id, name, addons_path, created_at) VALUES ('old', 'Existing', '/existing', 'before')", [],
                ).unwrap();
                if version >= 2 { connection.execute_batch(super::MIGRATION_002).unwrap(); }
                if version == 3 { connection.execute_batch(super::MIGRATION_003).unwrap(); }
            }
            let database = Database::open(&path).unwrap();
            let schema: i64 = database.connection.query_row("SELECT MAX(version) FROM schema_version", [], |row| row.get(0)).unwrap();
            assert_eq!(schema, 4);
            assert!(database.list_providers().unwrap().iter().all(|p| p.scan_enabled));
            assert_eq!(database.list_installations().unwrap().len(), usize::from(version > 0));
            assert_eq!(database.list_providers().unwrap()[0].id, "github");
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
        let installation = database.add_installation("Test", &addons).unwrap();
        let package = database.install_local_zip(&installation.id, &archive, &root.path().join("backups"), None).unwrap();
        let folder = database.list_addons(&installation.id).unwrap().remove(0);
        assert_eq!(folder.modules[0].provider_hints["x-github"], ["Owner/Example"]);
        database.save_provider_checks(&installation.id, database.provider_revision(), &[FolderCheck {
            folder_id: folder.id,
            reference: Some(ProviderReference {
                provider: "github".into(), project_id: "owner/example".into(),
                latest_version: Some("v2".into()), last_checked_at: Some("checked".into()), last_error: None,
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
        let installation = database.add_installation("Test", &addons).unwrap();
        database.scan_installation(&installation.id).unwrap();
        let checks: Vec<_> = database.list_addons(&installation.id).unwrap().into_iter().map(|folder| {
            super::FolderCheck {
                folder_id: folder.id,
                reference: Some(crate::domain::ProviderReference {
                    provider: "github".into(), project_id: format!("owner/{}", folder.relative_path),
                    latest_version: Some("v1".into()), last_checked_at: None, last_error: None,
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

        let installation = database.add_installation("  Retail  ", &addons).unwrap();
        assert_eq!(installation.name, "Retail");
        database.scan_installation(&installation.id).unwrap();
        database.rename_installation(&installation.id, "  Raid  ").unwrap();
        drop(database);

        let database = Database::open(&database_path).unwrap();
        let stored = database.list_installations().unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].id, installation.id);
        assert_eq!(stored[0].name, "Raid");
        assert_eq!(stored[0].addons_path, installation.addons_path);
        assert_eq!(database.list_addons(&installation.id).unwrap().len(), 1);

        let existing = database.add_installation("Another name", &addons).unwrap();
        assert_eq!(existing.id, installation.id);
        assert_eq!(existing.name, "Raid");
    }

    #[test]
    fn rejects_blank_names_and_unknown_installations() {
        let root = tempdir().unwrap();
        let database = Database::open(&root.path().join("test.sqlite")).unwrap();
        assert!(matches!(
            database.add_installation(" \t ", root.path()),
            Err(DatabaseError::InvalidInstallationName)
        ));
        let installation = database.add_installation("Retail", root.path()).unwrap();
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
        let installation = database.add_installation("Retail", &addons).unwrap();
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
            .add_installation("Test", &addons)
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
