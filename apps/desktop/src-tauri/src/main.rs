mod database;
mod diagnostics;
mod domain;
mod paths;
mod package_manager;
mod providers;
mod scanner;
mod toc;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use tauri::State;

use database::Database;
use domain::{AddonFolder, AddonOperation, Installation, ManagedPackage};

struct AppState {
    database: Mutex<Database>,
    backup_directory: PathBuf,
    providers: Arc<providers::Registry>,
}

#[tauri::command]
async fn has_curseforge_api_key(state: State<'_, AppState>) -> Result<bool, String> {
    let registry = state.providers.clone();
    tauri::async_runtime::spawn_blocking(move || {
        providers::has_key(registry.credentials.as_ref()).map_err(|error| error.to_string())
    })
    .await
    .map_err(|_| "Credential task failed.".to_string())?
}

#[tauri::command]
async fn set_curseforge_api_key(state: State<'_, AppState>, api_key: String) -> Result<(), String> {
    let registry = state.providers.clone();
    tauri::async_runtime::spawn_blocking(move || {
        providers::set_key(registry.credentials.as_ref(), &api_key).map_err(|error| error.to_string())
    })
    .await
    .map_err(|_| "Credential task failed.".to_string())?
}

#[tauri::command]
async fn search_remote_addons(
    state: State<'_, AppState>,
    query: String,
) -> Result<Vec<providers::RemoteAddon>, String> {
    let registry = state.providers.clone();
    tauri::async_runtime::spawn_blocking(move || {
        registry.search(&query).map_err(|error| error.to_string())
    })
    .await
    .map_err(|_| "Provider task failed.".to_string())?
}

#[tauri::command]
async fn list_remote_releases(
    state: State<'_, AppState>,
    provider: String,
    addon_id: String,
) -> Result<Vec<providers::RemoteRelease>, String> {
    let registry = state.providers.clone();
    tauri::async_runtime::spawn_blocking(move || {
        registry.releases(&provider, &addon_id).map_err(|error| error.to_string())
    })
    .await
    .map_err(|_| "Provider task failed.".to_string())?
}

#[tauri::command]
fn list_installations(state: State<'_, AppState>) -> Result<Vec<Installation>, String> {
    let database = state.database.lock().map_err(|_| "database lock failed")?;
    database.list_installations().map_err(|error| error.to_string())
}

#[tauri::command]
fn validate_addons_directory(path: String) -> Result<String, String> {
    let canonical = scanner::validate_addons_directory(std::path::Path::new(&path))
        .map_err(|error| error.to_string())?;
    Ok(canonical.to_string_lossy().to_string())
}

#[tauri::command]
fn add_installation(
    state: State<'_, AppState>,
    name: String,
    addons_path: String,
) -> Result<Installation, String> {
    let database = state.database.lock().map_err(|_| "database lock failed")?;
    database
        .add_installation(&name, std::path::Path::new(&addons_path))
        .map_err(|error| error.to_string())
}

#[tauri::command]
fn rename_installation(
    state: State<'_, AppState>,
    installation_id: String,
    name: String,
) -> Result<(), String> {
    let database = state.database.lock().map_err(|_| "database lock failed")?;
    database
        .rename_installation(&installation_id, &name)
        .map_err(|error| error.to_string())
}

#[tauri::command]
fn scan_installation(state: State<'_, AppState>, installation_id: String) -> Result<(), String> {
    let mut database = state.database.lock().map_err(|_| "database lock failed")?;
    database
        .scan_installation(&installation_id)
        .map_err(|error| error.to_string())
}

#[tauri::command]
fn list_addons(
    state: State<'_, AppState>,
    installation_id: String,
) -> Result<Vec<AddonFolder>, String> {
    let database = state.database.lock().map_err(|_| "database lock failed")?;
    database
        .list_addons(&installation_id)
        .map_err(|error| error.to_string())
}

#[tauri::command]
fn adopt_addon(state: State<'_, AppState>, folder_id: String) -> Result<(), String> {
    let database = state.database.lock().map_err(|_| "database lock failed")?;
    database.adopt_addon(&folder_id).map_err(|error| error.to_string())
}

#[tauri::command]
fn delete_addon_folder(state: State<'_, AppState>, folder_id: String) -> Result<(), String> {
    let mut database = state.database.lock().map_err(|_| "database lock failed")?;
    database
        .delete_addon_folder(&folder_id)
        .map_err(|error| error.to_string())
}

#[tauri::command]
fn export_diagnostics(state: State<'_, AppState>, destination_path: String) -> Result<(), String> {
    let database = state.database.lock().map_err(|_| "database lock failed")?;
    diagnostics::export_diagnostics(&database, std::path::Path::new(&destination_path))
}

#[tauri::command]
fn list_managed_packages(
    state: State<'_, AppState>,
    installation_id: String,
) -> Result<Vec<ManagedPackage>, String> {
    let database = state.database.lock().map_err(|_| "database lock failed")?;
    database
        .list_managed_packages(&installation_id)
        .map_err(|error| error.to_string())
}

#[tauri::command]
fn list_addon_operations(
    state: State<'_, AppState>,
    installation_id: String,
) -> Result<Vec<AddonOperation>, String> {
    let database = state.database.lock().map_err(|_| "database lock failed")?;
    database
        .list_operations(&installation_id)
        .map_err(|error| error.to_string())
}

#[tauri::command]
fn install_local_zip(
    state: State<'_, AppState>,
    installation_id: String,
    archive_path: String,
    replacement_package_id: Option<String>,
) -> Result<ManagedPackage, String> {
    let mut database = state.database.lock().map_err(|_| "database lock failed")?;
    database
        .install_local_zip(
            &installation_id,
            std::path::Path::new(&archive_path),
            &state.backup_directory,
            replacement_package_id.as_deref(),
        )
        .map_err(|error| error.to_string())
}

#[tauri::command]
fn remove_local_package(
    state: State<'_, AppState>,
    package_id: String,
) -> Result<(), String> {
    let mut database = state.database.lock().map_err(|_| "database lock failed")?;
    database
        .remove_local_package(&package_id, &state.backup_directory)
        .map_err(|error| error.to_string())
}

#[tauri::command]
fn set_local_package_enabled(
    state: State<'_, AppState>,
    package_id: String,
    enabled: bool,
) -> Result<ManagedPackage, String> {
    let mut database = state.database.lock().map_err(|_| "database lock failed")?;
    database
        .set_local_package_enabled(&package_id, enabled)
        .map_err(|error| error.to_string())
}

#[tauri::command]
fn rollback_addon_operation(
    state: State<'_, AppState>,
    operation_id: String,
) -> Result<(), String> {
    let mut database = state.database.lock().map_err(|_| "database lock failed")?;
    database
        .rollback_operation(&operation_id, &state.backup_directory)
        .map_err(|error| error.to_string())
}

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let application_paths = paths::application_paths().expect("failed to initialise application paths");
    let database = Database::open(&application_paths.database)
        .expect("failed to open the application database");
    let providers = providers::Registry::new();

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState {
            database: Mutex::new(database),
            backup_directory: application_paths.backup_directory,
            providers: Arc::new(providers),
        })
        .invoke_handler(tauri::generate_handler![
            list_installations,
            validate_addons_directory,
            add_installation,
            rename_installation,
            scan_installation,
            list_addons,
            adopt_addon,
            delete_addon_folder,
            export_diagnostics,
            list_managed_packages,
            list_addon_operations,
            install_local_zip,
            remove_local_package,
            set_local_package_enabled,
            rollback_addon_operation,
            has_curseforge_api_key,
            set_curseforge_api_key,
            search_remote_addons,
            list_remote_releases,
        ])
        .run(tauri::generate_context!())
        .expect("error while running the application");
}
