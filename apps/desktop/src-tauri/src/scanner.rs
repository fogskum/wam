use std::fs;
use std::path::{Path, PathBuf};

use thiserror::Error;
use uuid::Uuid;

use crate::domain::TocModule;
use crate::toc::parse_toc;

#[derive(Debug, Error)]
pub enum ScanError {
    #[error("the AddOns path does not exist or is not accessible")]
    Inaccessible,
    #[error("could not read AddOns directory {path}: {source}")]
    ReadDirectory {
        path: String,
        source: std::io::Error,
    },
}

#[derive(Debug)]
pub struct ScannedFolder {
    pub relative_path: String,
    pub modules: Vec<TocModule>,
    pub warning_count: usize,
}

pub fn validate_addons_directory(path: &Path) -> Result<PathBuf, ScanError> {
    let canonical = path.canonicalize().map_err(|_| ScanError::Inaccessible)?;
    let metadata = fs::metadata(&canonical).map_err(|_| ScanError::Inaccessible)?;
    if !metadata.is_dir() {
        return Err(ScanError::Inaccessible);
    }
    Ok(canonical)
}

pub fn scan_addons_directory(path: &Path) -> Result<Vec<ScannedFolder>, ScanError> {
    let mut folders = Vec::new();
    let entries = fs::read_dir(path).map_err(|source| ScanError::ReadDirectory {
        path: path.display().to_string(),
        source,
    })?;

    for entry in entries {
        let entry = entry.map_err(|source| ScanError::ReadDirectory {
            path: path.display().to_string(),
            source,
        })?;
        let metadata = entry.metadata().map_err(|source| ScanError::ReadDirectory {
            path: path.display().to_string(),
            source,
        })?;
        if !metadata.is_dir() {
            continue;
        }
        let folder_path = entry.path();
        let relative_path = entry
            .file_name()
            .to_string_lossy()
            .to_string();

        let mut toc_paths = Vec::new();
        let children = fs::read_dir(&folder_path).map_err(|source| ScanError::ReadDirectory {
            path: folder_path.display().to_string(),
            source,
        })?;
        for child in children {
            let child = child.map_err(|source| ScanError::ReadDirectory {
                path: folder_path.display().to_string(),
                source,
            })?;
            if child.file_type().map(|kind| kind.is_file()).unwrap_or(false) {
                let name = child.file_name();
                if name.to_string_lossy().to_ascii_lowercase().ends_with(".toc") {
                    toc_paths.push(child.path());
                }
            }
        }
        toc_paths.sort();

        let mut modules = Vec::new();
        let mut warning_count = 0;
        for toc_path in toc_paths {
            match parse_toc(&toc_path) {
                Ok(mut module) => {
                    warning_count += module.warnings.len();
                    module.relative_path = toc_path
                        .strip_prefix(&folder_path)
                        .unwrap_or(&toc_path)
                        .to_string_lossy()
                        .to_string();
                    modules.push(module);
                }
                Err(error) => {
                    tracing::warn!(?error, "failed to parse TOC file");
                }
            }
        }

        folders.push(ScannedFolder {
            relative_path,
            modules,
            warning_count,
        });
    }
    folders.sort_by(|left, right| left.relative_path.cmp(&right.relative_path));
    Ok(folders)
}

pub fn now() -> String {
    chrono::Utc::now().to_rfc3339()
}

pub fn new_id() -> String {
    Uuid::new_v4().to_string()
}

#[cfg(test)]
mod tests {
    use super::{scan_addons_directory, validate_addons_directory};
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn scans_only_immediate_folder_children() {
        let root = tempdir().unwrap();
        let addon = root.path().join("ExampleAddon");
        fs::create_dir(&addon).unwrap();
        fs::write(
            addon.join("ExampleAddon.toc"),
            b"## Title: Example\n## Version: 1.0\n",
        )
        .unwrap();
        fs::create_dir(root.path().join("NestedParent")).unwrap();
        fs::create_dir(root.path().join("NestedParent").join("NestedAddon")).unwrap();

        let addons = validate_addons_directory(root.path()).unwrap();
        let folders = scan_addons_directory(&addons).unwrap();
        assert_eq!(folders.len(), 2);
        assert!(folders.iter().any(|folder| folder.relative_path == "ExampleAddon"));
        assert_eq!(folders[0].relative_path, "ExampleAddon");
    }

    #[test]
    fn rejects_a_file_selected_as_addons_directory() {
        let root = tempdir().unwrap();
        let file = root.path().join("AddOns.txt");
        fs::write(&file, b"not a directory").unwrap();
        assert!(validate_addons_directory(&file).is_err());
    }
}
