use std::collections::BTreeSet;
use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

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
}

#[derive(Debug)]
pub struct PackageInstall {
    pub folders: Vec<String>,
    pub backup_path: PathBuf,
    pub archive_name: String,
}

fn safe_relative_path(name: &str) -> Result<PathBuf, PackageError> {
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
        if components.len() == 1 {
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
        loop {
            let count = entry.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            output.write_all(&buffer[..count])?;
        }
        output.flush()?;
    }

    if folders.is_empty() {
        return Err(PackageError::UnsafeArchive("the archive must contain at least one add-on folder".into()));
    }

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
