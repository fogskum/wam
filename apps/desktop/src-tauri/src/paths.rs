use std::fs;
use std::path::{Path, PathBuf};

use thiserror::Error;

#[derive(Debug, Error)]
pub enum PathError {
    #[error("could not determine the home directory")]
    NoHomeDirectory,
    #[error("could not create application directory: {0}")]
    CreateDirectory(#[from] std::io::Error),
}

pub fn absolute_xdg(value: Option<String>, fallback: &Path) -> PathBuf {
    match value {
        Some(value) if Path::new(&value).is_absolute() => PathBuf::from(value),
        _ => fallback.to_path_buf(),
    }
}

pub fn application_paths() -> Result<ApplicationPaths, PathError> {
    let home = dirs::home_dir().ok_or(PathError::NoHomeDirectory)?;

    let config = absolute_xdg(
        std::env::var("XDG_CONFIG_HOME").ok(),
        &home.join(".config"),
    )
    .join("wow-addon-manager");
    let data = absolute_xdg(
        std::env::var("XDG_DATA_HOME").ok(),
        &home.join(".local/share"),
    )
    .join("wow-addon-manager");
    let cache = absolute_xdg(
        std::env::var("XDG_CACHE_HOME").ok(),
        &home.join(".cache"),
    )
    .join("wow-addon-manager");

    fs::create_dir_all(&data)?;
    fs::create_dir_all(&data.join("logs"))?;
    fs::create_dir_all(&data.join("backups"))?;
    fs::create_dir_all(&cache)?;

    Ok(ApplicationPaths {
        config,
        data: data.clone(),
        cache,
        database: data.join("wow-addon-manager.sqlite"),
        log_directory: data.join("logs"),
        backup_directory: data.join("backups"),
    })
}

#[allow(dead_code)]
pub struct ApplicationPaths {
    pub config: PathBuf,
    pub data: PathBuf,
    pub cache: PathBuf,
    pub database: PathBuf,
    pub log_directory: PathBuf,
    pub backup_directory: PathBuf,
}
