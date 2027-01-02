use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Installation {
    pub id: String,
    pub name: String,
    pub addons_path: String,
    pub flavor: crate::flavor::GameFlavor,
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
    #[serde(skip_serializing)]
    pub provider_hints: std::collections::BTreeMap<String, Vec<String>>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AddonFolder {
    pub id: String,
    pub relative_path: String,
    pub status: FolderStatus,
    pub modules: Vec<TocModule>,
    pub new_since_previous_scan: bool,
    pub provider_ref: Option<ProviderReference>,
    pub github_update: Option<UpdateTarget>,
    pub curseforge_update: Option<UpdateTarget>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateTarget {
    pub project_id: Option<String>,
    pub version: Option<Vec<u32>>,
    pub local_name: String,
    pub part_of: Option<String>,
    pub inferred: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderReference {
    pub provider: String,
    pub project_id: String,
    pub latest_version: Option<String>,
    pub latest_release_version: Option<Vec<u32>>,
    pub last_checked_at: Option<String>,
    pub last_error: Option<String>,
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
