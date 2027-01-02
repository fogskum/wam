mod database;
mod flavor;
mod diagnostics;
mod domain;
mod paths;
mod package_manager;
mod providers;
mod provider_scan;
mod scanner;
mod toc;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use tauri::State;

use database::Database;
use domain::{AddonFolder, AddonOperation, Installation, ManagedPackage};

struct AppState {
    database: Arc<Mutex<Database>>,
    backup_directory: PathBuf,
    providers: Arc<providers::Registry>,
    provider_scan: Arc<Mutex<()>>,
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
    let order = state.database.lock().map_err(|_| "Database lock failed.")?
        .list_providers().map_err(|error| error.to_string())?
        .into_iter().map(|provider| provider.id).collect::<Vec<_>>();
    tauri::async_runtime::spawn_blocking(move || {
        registry.search(&query, &order).map_err(|error| error.to_string())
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
async fn update_github_addon(
    state: State<'_, AppState>,
    installation_id: String,
    addon_id: String,
    release_id: String,
    asset_id: String,
    confirmed_folder_ids: Option<Vec<String>>,
) -> Result<(), String> {
    update_provider_addon(state, "github", installation_id, addon_id, release_id, asset_id, confirmed_folder_ids).await
}

#[tauri::command]
async fn update_curseforge_addon(
    state: State<'_, AppState>,
    installation_id: String,
    addon_id: String,
    release_id: String,
    asset_id: String,
    confirmed_folder_ids: Option<Vec<String>>,
) -> Result<(), String> {
    update_provider_addon(state, "curseforge", installation_id, addon_id, release_id, asset_id, confirmed_folder_ids).await
}

async fn update_provider_addon(
    state: State<'_, AppState>,
    provider: &'static str,
    installation_id: String,
    addon_id: String,
    release_id: String,
    asset_id: String,
    confirmed_folder_ids: Option<Vec<String>>,
) -> Result<(), String> {
    let registry = state.providers.clone();
    let database = state.database.clone();
    let backup_root = state.backup_directory.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let project_id = if provider == "github" {
            providers::github::project_id(&addon_id).map_err(|error| error.to_string())?
        } else {
            addon_id
        };
        let directory = tempfile::tempdir().map_err(|error| error.to_string())?;
        let archive = directory.path().join("update.zip");
        let flavor = database.lock().map_err(|_| "Database lock failed.")?
            .installation_flavor(&installation_id).map_err(|error| error.to_string())?;
        let release = registry.download_update(provider, &project_id, &release_id, &asset_id, flavor, &archive)
            .map_err(|error| error.to_string())?;
        let version = release.github_version.or(release.curseforge_version).ok_or("This release's version cannot be compared.")?;
        let mut database = database.lock().map_err(|_| "Database lock failed.")?;
        if database.installation_flavor(&installation_id).map_err(|error| error.to_string())? != flavor {
            return Err("Installation game flavor changed during download. Try again.".to_string());
        }
        database.update_provider_zip(provider, &installation_id, &project_id, &version, &archive, &backup_root, confirmed_folder_ids.as_deref())
            .map_err(|error| error.to_string())
    }).await.map_err(|_| "Provider update task failed.".to_string())?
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
    flavor: flavor::GameFlavor,
) -> Result<Installation, String> {
    let database = state.database.lock().map_err(|_| "database lock failed")?;
    database
        .add_installation(&name, std::path::Path::new(&addons_path), Some(flavor))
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
fn set_installation_flavor(state: State<'_, AppState>, installation_id: String, flavor: flavor::GameFlavor) -> Result<(), String> {
    state.database.lock().map_err(|_| "Database lock failed.")?
        .set_installation_flavor(&installation_id, flavor).map_err(|error| error.to_string())
}

#[tauri::command]
async fn scan_installation(
    state: State<'_, AppState>,
    installation_id: String,
    refresh_local: Option<bool>,
) -> Result<(), String> {
    let database = state.database.clone();
    let providers = state.providers.clone();
    let gate = state.provider_scan.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = gate.try_lock().map_err(|_| "An add-on scan is already running.")?;
        provider_scan::scan(&database, &providers, &installation_id, refresh_local.unwrap_or(true))
    }).await.map_err(|_| "Provider scan task failed.".to_string())?
}

#[tauri::command]
fn list_providers(state: State<'_, AppState>) -> Result<Vec<providers::ProviderInfo>, String> {
    state.database.lock().map_err(|_| "Database lock failed.")?
        .list_providers().map_err(|error| error.to_string())
}

#[tauri::command]
fn set_provider_scan_enabled(state: State<'_, AppState>, provider_id: String, enabled: bool) -> Result<(), String> {
    state.database.lock().map_err(|_| "Database lock failed.")?
        .set_provider_scan_enabled(&provider_id, enabled).map_err(|error| error.to_string())
}

#[tauri::command]
fn set_provider_order(state: State<'_, AppState>, provider_ids: Vec<String>) -> Result<(), String> {
    state.database.lock().map_err(|_| "Database lock failed.")?
        .set_provider_order(&provider_ids).map_err(|error| error.to_string())
}

#[tauri::command]
fn clear_addon_provider(state: State<'_, AppState>, folder_id: String) -> Result<(), String> {
    state.database.lock().map_err(|_| "Database lock failed.")?
        .clear_addon_provider(&folder_id).map_err(|error| error.to_string())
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
        .plugin(tauri_plugin_opener::init())
        .manage(AppState {
            database: Arc::new(Mutex::new(database)),
            backup_directory: application_paths.backup_directory,
            providers: Arc::new(providers),
            provider_scan: Arc::new(Mutex::new(())),
        })
        .invoke_handler(tauri::generate_handler![
            list_installations,
            validate_addons_directory,
            add_installation,
            rename_installation,
            set_installation_flavor,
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
            update_github_addon,
            update_curseforge_addon,
            list_providers,
            set_provider_order,
            set_provider_scan_enabled,
            clear_addon_provider,
        ])
        .run(tauri::generate_context!())
        .expect("error while running the application");
}
