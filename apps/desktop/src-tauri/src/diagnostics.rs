use std::fs;
use std::path::Path;

use serde::Serialize;

use crate::database::Database;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct DiagnosticBundle {
    application_version: String,
    phase: String,
    installation_count: usize,
    addon_status_counts: serde_json::Map<String, serde_json::Value>,
    warnings: Vec<String>,
}

pub fn export_diagnostics(database: &Database, destination: &Path) -> Result<(), String> {
    let installations = database.list_installations().map_err(|error| error.to_string())?;
    let mut counts = serde_json::Map::new();
    counts.insert("Adopted".into(), serde_json::Value::from(0));
    counts.insert("Unmanaged".into(), serde_json::Value::from(0));
    counts.insert("Missing".into(), serde_json::Value::from(0));

    for installation in &installations {
        for addon in database
            .list_addons(&installation.id)
            .map_err(|error| error.to_string())?
        {
            let key = match addon.status {
                crate::domain::FolderStatus::Adopted => "Adopted",
                crate::domain::FolderStatus::Unmanaged => "Unmanaged",
                crate::domain::FolderStatus::Missing => "Missing",
            };
            let count = counts[key].as_u64().unwrap_or(0);
            counts.insert(key.into(), serde_json::Value::from(count + 1));
        }
    }

    let bundle = DiagnosticBundle {
        application_version: env!("CARGO_PKG_VERSION").to_string(),
        phase: "Phase 1".to_string(),
        installation_count: installations.len(),
        addon_status_counts: counts,
        warnings: vec![
            "Absolute installation paths and credential values are intentionally excluded"
                .to_string(),
        ],
    };
    let json = serde_json::to_vec_pretty(&bundle).map_err(|error| error.to_string())?;
    fs::write(destination, json).map_err(|error| error.to_string())
}
