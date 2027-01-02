use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use zip::ZipArchive;

use crate::scanner::new_id;

const MAX_ARCHIVE_ENTRIES: usize = 10_000;
const MAX_ARCHIVE_SIZE: u64 = 1_000_000_000;

#[derive(Debug, Error)]
pub enum PackageError {
    #[error("archive could not be opened: {0}")]
    OpenArchive(String),
    #[error("archive is unsafe: {0}")]
    UnsafeArchive(String),
    #[error("archive is too large")]
    TooLarge,
    #[error("filesystem operation failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("add-on folder already exists and is not managed by this installation")]
    UnmanagedConflict,
    #[error("managed add-on package not found")]
    PackageNotFound,
    #[error("backup could not be found or is incomplete")]
    InvalidBackup,
    #[error("The ZIP does not contain exactly the installed add-on folders for this provider project.")]
    UpdateFolderMismatch,
    #[error("The ZIP TOC versions do not match the selected release tag.")]
    UpdateVersionMismatch,
    #[error("The ZIP TOC files do not support the selected installation game flavor.")]
    UpdateFlavorMismatch,
    #[error("The update could not be fully restored. The original files are retained in the operation backup.")]
    UpdateRecoveryRequired,
}

#[derive(Debug)]
pub struct PackageInstall {
    pub folders: Vec<String>,
    pub backup_path: PathBuf,
    pub archive_name: String,
}

fn safe_relative_path(name: &str) -> Result<PathBuf, PackageError> {
    if name.contains(['\\', ':']) {
        return Err(PackageError::UnsafeArchive("archive paths must use forward slashes and contain no drive or stream prefixes".into()));
    }
    let path = Path::new(name);
    if path.is_absolute() {
        return Err(PackageError::UnsafeArchive("absolute paths are not allowed".into()));
    }
    let mut result = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(value) => result.push(value),
            Component::CurDir => {}
            Component::ParentDir => {
                return Err(PackageError::UnsafeArchive("parent traversal is not allowed".into()));
            }
            Component::Prefix(_) => {
                return Err(PackageError::UnsafeArchive("drive prefixes are not allowed".into()));
            }
            Component::RootDir => {
                return Err(PackageError::UnsafeArchive("root paths are not allowed".into()));
            }
        }
    }
    if result.as_os_str().is_empty() {
        return Err(PackageError::UnsafeArchive("empty paths are not allowed".into()));
    }
    Ok(result)
}

pub fn top_level_folders(archive_path: &Path) -> Result<Vec<String>, PackageError> {
    let file = fs::File::open(archive_path).map_err(|error| PackageError::OpenArchive(error.to_string()))?;
    let mut archive = ZipArchive::new(file).map_err(|error| PackageError::OpenArchive(error.to_string()))?;
    if archive.len() > MAX_ARCHIVE_ENTRIES {
        return Err(PackageError::TooLarge);
    }

    let mut folders = BTreeSet::new();
    let mut seen_paths = BTreeSet::new();
    let mut expanded_size = 0u64;
    for index in 0..archive.len() {
        let entry = archive.by_index(index).map_err(|error| PackageError::OpenArchive(error.to_string()))?;
        let relative = safe_relative_path(entry.name())?;
        if !seen_paths.insert(relative.clone()) {
            return Err(PackageError::UnsafeArchive("duplicate archive paths are not allowed".into()));
        }
        let unix_mode = entry.unix_mode().unwrap_or(0);
        if unix_mode & 0o170000 == 0o120000 {
            return Err(PackageError::UnsafeArchive("symbolic links are not allowed".into()));
        }
        expanded_size = expanded_size.saturating_add(entry.size());
        if expanded_size > MAX_ARCHIVE_SIZE {
            return Err(PackageError::TooLarge);
        }
        if !entry.is_dir() {
            let components: Vec<_> = relative.components().collect();
            if components.len() == 1 {
                return Err(PackageError::UnsafeArchive("files must be inside an add-on folder".into()));
            }
            let top = components.first().and_then(|component| component.as_os_str().to_str().map(str::to_owned));
            if let Some(top) = top {
                folders.insert(top);
            }
        }
    }
    if folders.is_empty() {
        return Err(PackageError::UnsafeArchive("the archive must contain at least one add-on folder".into()));
    }
    Ok(folders.into_iter().collect())
}

fn copy_directory(source: &Path, destination: &Path) -> Result<(), PackageError> {
    fs::create_dir_all(destination)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let source_path = entry.path();
        let destination_path = destination.join(entry.file_name());
        let metadata = fs::symlink_metadata(&source_path)?;
        if metadata.is_dir() {
            copy_directory(&source_path, &destination_path)?;
        } else if metadata.is_file() {
            fs::copy(&source_path, &destination_path)?;
        } else {
            return Err(PackageError::UnsafeArchive("existing add-on content contains a non-file entry".into()));
        }
    }
    Ok(())
}

fn extract_zip(archive_path: &Path, staging_root: &Path) -> Result<BTreeSet<String>, PackageError> {
    let file = fs::File::open(archive_path).map_err(|error| PackageError::OpenArchive(error.to_string()))?;
    let mut archive = ZipArchive::new(file).map_err(|error| PackageError::OpenArchive(error.to_string()))?;
    if archive.len() > MAX_ARCHIVE_ENTRIES {
        return Err(PackageError::TooLarge);
    }

    let mut folders = BTreeSet::new();
    let mut seen_paths = BTreeSet::new();
    let mut expanded_size = 0u64;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|error| PackageError::OpenArchive(error.to_string()))?;
        let relative = safe_relative_path(entry.name())?;
        if !seen_paths.insert(relative.clone()) {
            return Err(PackageError::UnsafeArchive("duplicate archive paths are not allowed".into()));
        }
        let unix_mode = entry.unix_mode().unwrap_or(0);
        if unix_mode & 0o170000 == 0o120000 {
            return Err(PackageError::UnsafeArchive("symbolic links are not allowed".into()));
        }
        expanded_size = expanded_size.saturating_add(entry.size());
        if expanded_size > MAX_ARCHIVE_SIZE {
            return Err(PackageError::TooLarge);
        }

        let components: Vec<_> = relative.components().collect();
        if components.len() == 1 && !entry.is_dir() {
            return Err(PackageError::UnsafeArchive("files must be inside an add-on folder".into()));
        }
        let top = components.first().and_then(|component| component.as_os_str().to_str().map(str::to_owned));
        if let Some(top) = top {
            if !entry.is_dir() {
                folders.insert(top);
            }
        }

        let destination = staging_root.join(&relative);
        if entry.is_dir() {
            fs::create_dir_all(&destination)?;
            continue;
        }
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut output = fs::File::create(&destination)?;
        let mut buffer = [0u8; 64 * 1024];
        let mut written = 0u64;
        loop {
            let count = entry.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            written += count as u64;
            if written > entry.size() { return Err(PackageError::TooLarge); }
            output.write_all(&buffer[..count])?;
        }
        output.flush()?;
    }

    if folders.is_empty() {
        return Err(PackageError::UnsafeArchive("the archive must contain at least one add-on folder".into()));
    }

    Ok(folders)
}

pub fn install_from_zip(
    archive_path: &Path,
    addons_path: &Path,
    backup_root: &Path,
    allowed_existing_folders: &BTreeSet<String>,
) -> Result<PackageInstall, PackageError> {
    let operation_id = new_id();
    let staging_root = backup_root.join(".staging").join(&operation_id);
    let backup_path = backup_root.join("backups").join(&operation_id);
    fs::create_dir_all(&staging_root)?;
    fs::create_dir_all(&backup_path)?;

    let folders = extract_zip(archive_path, &staging_root)?;

    for folder in &folders {
        let destination = addons_path.join(folder);
        if destination.exists() && !allowed_existing_folders.contains(folder) {
            return Err(PackageError::UnmanagedConflict);
        }
    }

    let staged_folders: Vec<String> = folders.iter().cloned().collect();
    let mut moved_existing = Vec::new();
    let mut installed = Vec::new();
    for folder in &staged_folders {
        let source = staging_root.join(folder);
        let destination = addons_path.join(folder);
        if destination.exists() {
            let backup_folder = backup_path.join(folder);
            copy_directory(&destination, &backup_folder)?;
            fs::remove_dir_all(&destination)?;
            moved_existing.push((folder.clone(), backup_folder));
        }
        fs::rename(&source, &destination)?;
        installed.push(folder.clone());
    }

    let archive_name = archive_path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "local archive".to_string());

    if fs::remove_dir_all(&staging_root).is_err() {
        tracing::warn!(path = %staging_root.display(), "failed to remove temporary archive staging directory");
    }

    Ok(PackageInstall {
        folders: staged_folders,
        backup_path,
        archive_name,
    })
}

// Every original directory is backed up before the first replacement. Both staging
// and the installed directories are on the same filesystem for atomic renames.
fn replace_staged_folders(
    addons_path: &Path,
    staged: &Path,
    displaced: &Path,
    folders: &BTreeMap<String, String>,
    require_existing: bool,
) -> Result<(), PackageError> {
    fs::create_dir_all(displaced)?;
    let mut existing = BTreeSet::new();
    for destination in folders.values() {
        match fs::symlink_metadata(addons_path.join(destination)) {
            Ok(metadata) if metadata.is_dir() => { existing.insert(destination); }
            Err(error) if !require_existing && error.kind() == std::io::ErrorKind::NotFound => {}
            _ => return Err(PackageError::UnmanagedConflict),
        }
    }
    let mut moved = Vec::new();
    let result = (|| {
        for (source, destination) in folders {
            let had_original = existing.contains(destination);
            if had_original { fs::rename(addons_path.join(destination), displaced.join(destination))?; }
            moved.push((source, destination, had_original, false));
            fs::rename(staged.join(source), addons_path.join(destination))?;
            moved.last_mut().unwrap().3 = true;
        }
        Ok::<(), std::io::Error>(())
    })();
    if let Err(error) = result {
        let mut recovered = true;
        for (source, destination, had_original, installed) in moved.into_iter().rev() {
            if installed && fs::rename(addons_path.join(destination), staged.join(source)).is_err() {
                recovered = false;
                continue;
            }
            if had_original && fs::rename(displaced.join(destination), addons_path.join(destination)).is_err() {
                recovered = false;
            }
        }
        return Err(if recovered { PackageError::Io(error) } else { PackageError::UpdateRecoveryRequired });
    }
    Ok(())
}

#[derive(Debug, Serialize, Deserialize)]
struct UpdateBackupFolder {
    path: String,
    owner: Option<(String, String)>,
}

pub fn update_from_zip(
    archive_path: &Path,
    addons_path: &Path,
    backup_path: &Path,
    folders: &BTreeMap<String, String>,
    owners: &BTreeMap<String, (String, String)>,
    release_version: &[u32],
    flavor: crate::flavor::GameFlavor,
) -> Result<(), PackageError> {
    let staging = tempfile::Builder::new().prefix(".wam-update-").tempdir_in(addons_path)?;
    let staged = staging.path().join("new");
    fs::create_dir(&staged)?;
    let archive_folders = extract_zip(archive_path, &staged)?;
    if archive_folders != folders.keys().cloned().collect() {
        return Err(PackageError::UpdateFolderMismatch);
    }
    let scanned = crate::scanner::scan_addons_directory(&staged)
        .map_err(|error| PackageError::UnsafeArchive(error.to_string()))?;
    for folder in scanned.iter().filter(|folder| folders.contains_key(&folder.relative_path)) {
        let modules = crate::flavor::modules_for_flavor(&folder.modules, flavor);
        if modules.is_empty() {
            return Err(PackageError::UpdateFlavorMismatch);
        }
        let version = modules.into_iter().map(|module| crate::providers::numeric_version(module.version.as_deref()?))
            .collect::<Option<Vec<_>>>().and_then(|versions| versions.into_iter().max());
        if version.as_deref() != Some(release_version) {
            return Err(PackageError::UpdateVersionMismatch);
        }
    }
    fs::create_dir_all(backup_path)?;
    for destination in folders.values() {
        let source = addons_path.join(destination);
        if !fs::symlink_metadata(&source)?.is_dir() { return Err(PackageError::UnmanagedConflict); }
        copy_directory(&source, &backup_path.join(destination))?;
    }
    let manifest: Vec<_> = folders.values().map(|path| UpdateBackupFolder {
        path: path.clone(), owner: owners.get(path).cloned(),
    }).collect();
    let manifest_file = fs::File::create(backup_path.join(".wam-update.json"))?;
    serde_json::to_writer(&manifest_file, &manifest).map_err(std::io::Error::other)?;
    manifest_file.sync_all()?;
    let result = replace_staged_folders(addons_path, &staged, &staging.path().join("old"), folders, true);
    if matches!(result, Err(PackageError::UpdateRecoveryRequired)) { let _ = staging.keep(); }
    result
}

pub fn restore_update_backup(
    addons_path: &Path,
    backup_path: &Path,
    packages: &[crate::domain::ManagedPackage],
) -> Result<(), PackageError> {
    let staging = tempfile::Builder::new().prefix(".wam-rollback-").tempdir_in(addons_path)?;
    let staged = staging.path().join("new");
    fs::create_dir(&staged)?;
    let mut folders = BTreeMap::new();
    let manifest: Vec<UpdateBackupFolder> = serde_json::from_reader(fs::File::open(backup_path.join(".wam-update.json"))?)
        .map_err(|_| PackageError::InvalidBackup)?;
    for folder in manifest {
        let name = folder.path;
        if safe_relative_path(&name)?.components().count() != 1 { return Err(PackageError::InvalidBackup); }
        let destination = if let Some((package_id, logical_folder)) = folder.owner {
            let package = packages.iter().find(|package| package.id == package_id && package.folders.contains(&logical_folder))
                .ok_or(PackageError::PackageNotFound)?;
            if package.enabled { logical_folder } else { format!("{logical_folder}.wam-disabled") }
        } else {
            if packages.iter().any(|package| package.folders.iter().any(|folder| {
                let current = if package.enabled { folder.clone() } else { format!("{folder}.wam-disabled") };
                current == name
            })) { return Err(PackageError::UnmanagedConflict); }
            name.clone()
        };
        if safe_relative_path(&destination)?.components().count() != 1 || folders.contains_key(&name)
            || folders.values().any(|existing| existing == &destination) {
            return Err(PackageError::InvalidBackup);
        }
        let source = backup_path.join(&name);
        if !fs::symlink_metadata(&source)?.is_dir() { return Err(PackageError::InvalidBackup); }
        copy_directory(&source, &staged.join(&name))?;
        folders.insert(name, destination);
    }
    if folders.is_empty() { return Err(PackageError::InvalidBackup); }
    let result = replace_staged_folders(addons_path, &staged, &staging.path().join("old"), &folders, false);
    if matches!(result, Err(PackageError::UpdateRecoveryRequired)) { let _ = staging.keep(); }
    result
}

pub fn remove_managed_folders(
    addons_path: &Path,
    folders: &[String],
    backup_path: &Path,
) -> Result<(), PackageError> {
    fs::create_dir_all(backup_path)?;
    let mut backed_up = Vec::new();
    for folder in folders {
        let source = addons_path.join(folder);
        if !source.exists() {
            continue;
        }
        let destination = backup_path.join(folder);
        copy_directory(&source, &destination)?;
        fs::remove_dir_all(&source)?;
        backed_up.push(folder.clone());
    }
    let _ = backed_up;
    Ok(())
}

pub fn set_disabled(
    addons_path: &Path,
    folder: &str,
    enabled: bool,
) -> Result<(), PackageError> {
    let enabled_path = addons_path.join(folder);
    let disabled_path = addons_path.join(format!("{folder}.wam-disabled"));
    if enabled {
        if disabled_path.is_dir() {
            fs::rename(disabled_path, enabled_path)?;
        } else if !enabled_path.is_dir() {
            return Err(PackageError::PackageNotFound);
        }
    } else if enabled_path.is_dir() {
        fs::rename(enabled_path, disabled_path)?;
    } else if !disabled_path.is_dir() {
        return Err(PackageError::PackageNotFound);
    }
    Ok(())
}

pub fn restore_backup(addons_path: &Path, backup_path: &Path, folders: &[String]) -> Result<(), PackageError> {
    if !backup_path.is_dir() {
        return Err(PackageError::InvalidBackup);
    }
    for folder in folders {
        let backup_folder = backup_path.join(folder);
        if !backup_folder.is_dir() {
            continue;
        }
        let destination = addons_path.join(folder);
        if destination.is_dir() {
            fs::remove_dir_all(&destination)?;
        } else if destination.exists() {
            fs::remove_file(&destination)?;
        }
        copy_directory(&backup_folder, &destination)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        remove_managed_folders, restore_backup, safe_relative_path, set_disabled,
    };
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn rejects_archive_traversal_and_absolute_paths() {
        assert!(safe_relative_path("../Example/file.lua").is_err());
        assert!(safe_relative_path("/tmp/Example/file.lua").is_err());
        assert!(safe_relative_path("./Example/file.lua").is_ok());
    }

    #[test]
    fn disable_round_trip_and_remove_restore_round_trip_preserve_files() {
        let root = tempdir().unwrap();
        let addons = root.path().join("AddOns");
        fs::create_dir(&addons).unwrap();
        let addon = addons.join("Example");
        fs::create_dir(&addon).unwrap();
        fs::write(addon.join("Example.toc"), b"## Title: Example\n").unwrap();

        set_disabled(&addons, "Example", false).unwrap();
        assert!(!addon.exists());
        assert!(addons.join("Example.wam-disabled").is_dir());
        set_disabled(&addons, "Example", true).unwrap();
        assert!(addon.exists());

        let backup = root.path().join("backup");
        remove_managed_folders(&addons, &["Example".to_string()], &backup).unwrap();
        assert!(!addon.exists());
        restore_backup(&addons, &backup, &["Example".to_string()]).unwrap();
        assert_eq!(
            fs::read_to_string(addon.join("Example.toc")).unwrap(),
            "## Title: Example\n"
        );
    }
}
