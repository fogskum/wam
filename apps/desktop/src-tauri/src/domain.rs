use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Installation {
    pub id: String,
    pub name: String,
    pub addons_path: String,
    pub last_scanned_at: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TocModule {
    pub relative_path: String,
    pub title: Option<String>,
    pub author: Option<String>,
    pub version: Option<String>,
    pub interface_name: Option<String>,
    pub notes: Option<String>,
    pub dependencies: Vec<String>,
    pub optional_dependencies: Vec<String>,
    pub unknown_fields: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AddonFolder {
    pub id: String,
    pub relative_path: String,
    pub status: FolderStatus,
    pub modules: Vec<TocModule>,
    pub new_since_previous_scan: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum FolderStatus {
    Adopted,
    Unmanaged,
    Missing,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagedPackage {
    pub id: String,
    pub installation_id: String,
    pub name: String,
    pub enabled: bool,
    pub source_name: Option<String>,
    pub folders: Vec<String>,
    pub backup_path: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AddonOperation {
    pub id: String,
    pub installation_id: String,
    pub package_id: Option<String>,
    pub operation_type: String,
    pub status: String,
    pub summary: String,
    pub backup_path: Option<String>,
    pub started_at: String,
    pub completed_at: Option<String>,
}
