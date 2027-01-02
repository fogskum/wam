use std::sync::Mutex;

use crate::{database::Database, providers::Registry};

pub fn scan(
    database: &Mutex<Database>,
    providers: &Registry,
    installation_id: &str,
    refresh_local: bool,
) -> Result<(), String> {
    let (folders, order, revision, flavor) = {
        let mut database = database.lock().map_err(|_| "Database lock failed.")?;
        if refresh_local {
            database
                .scan_installation(installation_id)
                .map_err(|error| error.to_string())?;
        }
        let folders = database
            .list_addons(installation_id)
            .map_err(|error| error.to_string())?;
        let order = database
            .list_providers()
            .map_err(|error| error.to_string())?
            .into_iter()
            .filter(|provider| provider.scan_enabled)
            .map(|provider| provider.id)
            .collect::<Vec<_>>();
        (folders, order, database.provider_revision(), database.installation_flavor(installation_id).map_err(|error| error.to_string())?)
    };
    let checks = providers.check_addons_for_flavor(&folders, &order, flavor);
    database
        .lock()
        .map_err(|_| "Database lock failed.")?
        .save_provider_checks(installation_id, revision, &checks)
        .map_err(|error| error.to_string())?;
    let errors: Vec<_> = checks
        .iter()
        .filter_map(|check| {
            check.error.as_ref().map(|error| {
                let name = folders
                    .iter()
                    .find(|folder| folder.id == check.folder_id)
                    .map(|folder| folder.relative_path.as_str())
                    .unwrap_or("Add-on");
                format!("{name}: {error}")
            })
        })
        .collect();
    if errors.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "Local scan completed, but some provider checks failed:\n{}",
            errors.join("\n")
        ))
    }
}
