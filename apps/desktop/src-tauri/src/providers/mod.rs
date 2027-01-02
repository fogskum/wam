mod credentials;
mod curseforge;
pub(crate) mod github;

use serde::Serialize;
use std::sync::Arc;
use thiserror::Error;
use std::collections::{BTreeSet, HashMap};

use crate::flavor::{self, GameFlavor};
use crate::domain::{AddonFolder, FolderStatus, ProviderReference};

use credentials::CredentialStore;
pub use credentials::{has_key, set_key, OsCredentialStore};
use curseforge::{CurseForge, HttpTransport};

#[derive(Debug, Clone, Error)]
pub enum ProviderError {
    #[error("The credential store is unavailable.")]
    CredentialStore,
    #[error("A CurseForge API key has not been configured.")]
    MissingKey,
    #[error("The CurseForge API key is empty or invalid.")]
    InvalidKey,
    #[error("Search query must contain 1 to 200 characters.")]
    InvalidQuery,
    #[error("Invalid provider or add-on ID.")]
    InvalidId,
    #[error("Provider is not implemented.")]
    UnsupportedProvider,
    #[error("Provider authentication failed or access was denied.")]
    Authentication,
    #[error("Provider rate limit reached.")]
    RateLimited,
    #[error("Provider request timed out.")]
    Timeout,
    #[error("Provider request failed.")]
    Network,
    #[error("Provider returned HTTP {0}.")]
    HttpStatus(u16),
    #[error("Provider response is invalid or too large.")]
    InvalidResponse,
    #[error("CurseForge returned too many releases to list safely.")]
    TooManyReleases,
    #[error("Conflicting provider project references in add-on metadata.")]
    AmbiguousReference,
    #[error("The declared project reference is invalid.")]
    InvalidReference,
    #[error("The assigned provider no longer reports a published stable release.")]
    ReleaseNotFound,
    #[error("The declared project differs from the saved provider match. Clear the match before rescanning.")]
    ChangedReference,
    #[error("This provider release or ZIP asset is unavailable for updating.")]
    InvalidUpdate,
    #[error("The ZIP download failed or exceeded its size limit.")]
    DownloadFailed,
    #[error("The selected release or ZIP asset is incompatible with the installation game flavor.")]
    IncompatibleFlavor,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAddon {
    pub provider: String,
    pub id: String,
    pub name: String,
    pub summary: String,
    pub website_url: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteRelease {
    pub id: String,
    pub display_name: String,
    pub file_name: String,
    pub release_type: String,
    pub game_versions: Vec<String>,
    pub compatible_flavors: Vec<GameFlavor>,
    pub available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tag_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub github_version: Option<Vec<u32>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub curseforge_version: Option<Vec<u32>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub update_assets: Vec<UpdateAsset>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateAsset {
    pub id: String,
    pub name: String,
    pub compatible_flavors: Vec<GameFlavor>,
}

// Compare stable numeric versions, allowing v prefixes and omitted trailing zeroes.
pub fn numeric_version(value: &str) -> Option<Vec<u32>> {
    let value = value.trim();
    let value = value.strip_prefix(['v', 'V']).unwrap_or(value);
    let mut parts = value.split('.').map(|part| {
        if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) { return None; }
        part.parse::<u32>().ok()
    }).collect::<Option<Vec<_>>>()?;
    if parts.len() > 4 { return None; }
    while parts.len() < 4 { parts.push(0); }
    Some(parts)
}

trait Provider: Send + Sync {
    fn id(&self) -> &'static str;
    fn search(&self, query: &str) -> Result<Vec<RemoteAddon>, ProviderError>;
    fn releases(&self, addon_id: &str) -> Result<Vec<RemoteRelease>, ProviderError>;
    fn download_update(&self, _addon_id: &str, _release_id: &str, _asset_id: &str, _flavor: GameFlavor, _destination: &std::path::Path) -> Result<RemoteRelease, ProviderError> {
        Err(ProviderError::UnsupportedProvider)
    }
    fn latest(&self, addon_id: &str) -> Result<Option<RemoteRelease>, ProviderError> {
        Ok(self.releases(addon_id)?.into_iter().find(|release| release.release_type == "release"))
    }
    fn latest_for_flavor(&self, addon_id: &str, flavor: GameFlavor) -> Result<Option<RemoteRelease>, ProviderError> {
        let latest = self.latest(addon_id)?;
        if latest.as_ref().is_none_or(|release| flavor::permits(&release.compatible_flavors, flavor)) {
            return Ok(latest);
        }
        Ok(self.releases(addon_id)?.into_iter().find(|release| {
            release.release_type == "release" && flavor::permits(&release.compatible_flavors, flavor)
        }))
    }

}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderInfo {
    pub scan_enabled: bool,
    pub id: String,
    pub name: String,
}

pub const PROVIDERS: &[(&str, &str)] = &[("github", "GitHub"), ("curseforge", "CurseForge")];

pub struct FolderCheck {
    pub folder_id: String,
    pub reference: Option<ProviderReference>,
    pub error: Option<String>,
}

pub struct Registry {
    providers: Vec<Box<dyn Provider>>,
    pub credentials: Arc<dyn CredentialStore>,
}

impl Registry {
    pub fn new() -> Self {
        let credentials: Arc<dyn CredentialStore> = Arc::new(OsCredentialStore);
        let transport = HttpTransport::new();
        Self {
            providers: vec![Box::new(github::GitHub::new()), Box::new(CurseForge::new(
                credentials.clone(),
                Box::new(transport),
            ))],
            credentials,
        }
    }

    pub fn search(&self, query: &str, order: &[String]) -> Result<Vec<RemoteAddon>, ProviderError> {
        let query = query.trim();
        if query.is_empty() || query.chars().count() > 200 || query.chars().any(char::is_control) {
            return Err(ProviderError::InvalidQuery);
        }
        for id in order {
            let provider = self.provider(id)?;
            let results = provider.search(query)?;
            if !results.is_empty() {
                return Ok(results);
            }
        }
        Ok(Vec::new())
    }

    fn provider(&self, id: &str) -> Result<&dyn Provider, ProviderError> {
        self.providers.iter().find(|provider| provider.id() == id)
            .map(|provider| provider.as_ref()).ok_or(ProviderError::UnsupportedProvider)
    }

    #[cfg(test)]
    pub fn check_addons(&self, folders: &[AddonFolder], order: &[String]) -> Vec<FolderCheck> {
        self.check_addons_for_flavor(folders, order, GameFlavor::Retail)
    }

    pub fn check_addons_for_flavor(&self, folders: &[AddonFolder], order: &[String], flavor: GameFlavor) -> Vec<FolderCheck> {
        let mut cache: HashMap<(String, String), Result<Option<RemoteRelease>, ProviderError>> = HashMap::new();
        let mut blocked: HashMap<String, ProviderError> = HashMap::new();
        let mut checks = Vec::new();
        for folder in folders.iter().filter(|folder| !matches!(folder.status, FolderStatus::Missing)) {
            // Pause disabled matches without clearing their cached release or rematching.
            if folder.provider_ref.as_ref().is_some_and(|saved| !order.contains(&saved.provider)) {
                continue;
            }
            let mut reference = folder.provider_ref.clone();
            let mut attempted_provider = reference.as_ref().map(|saved| saved.provider.clone());
            let result = (|| {
                let candidates = if let Some(saved) = &reference {
                    if let Some(declared) = declared_project(folder, &saved.provider)? {
                        if declared != saved.project_id { return Err(ProviderError::ChangedReference); }
                    }
                    vec![(saved.provider.clone(), Some(saved.project_id.clone()))]
                } else {
                    order.iter().map(|provider| (provider.clone(), None)).collect()
                };
                for (provider, saved_project) in candidates {
                    attempted_provider = Some(provider.clone());
                    // Resolve hints lazily so lower-priority conflicts cannot invalidate an earlier match.
                    let project = match saved_project {
                        Some(project) => project,
                        None => match declared_project(folder, &provider)? {
                            Some(project) => project,
                            None => continue,
                        },
                    };
                    let key = (provider.clone(), project.clone());
                    let result = if let Some(result) = cache.get(&key) {
                        result.clone()
                    } else if let Some(error) = blocked.get(&provider) {
                        Err(error.clone())
                    } else {
                        let result = self.provider(&provider)?.latest_for_flavor(&project, flavor);
                        if let Err(error @ (ProviderError::RateLimited | ProviderError::Authentication
                            | ProviderError::MissingKey | ProviderError::CredentialStore
                            | ProviderError::Timeout | ProviderError::Network)) = &result {
                            blocked.insert(provider.clone(), error.clone());
                        }
                        cache.insert(key, result.clone());
                        result
                    };
                    match result? {
                        Some(release) => {
                            reference = Some(ProviderReference {
                                provider, project_id: project, latest_version: Some(release.display_name),
                                latest_release_version: release.github_version.or(release.curseforge_version),
                                last_checked_at: Some(crate::scanner::now()), last_error: None,
                            });
                            return Ok(());
                        }
                        None if reference.is_some() => return Err(ProviderError::ReleaseNotFound),
                        None => {}
                    }
                }
                Ok(())
            })();
            let error = result.err().map(|error| match &attempted_provider {
                Some(provider) => format!("{provider}: {error}"),
                None => error.to_string(),
            });
            if let Some(saved) = &mut reference { saved.last_error = error.clone(); }
            checks.push(FolderCheck { folder_id: folder.id.clone(), reference, error });
        }
        checks
    }

    pub fn download_update(&self, provider: &str, addon_id: &str, release_id: &str, asset_id: &str, flavor: GameFlavor, destination: &std::path::Path) -> Result<RemoteRelease, ProviderError> {
        self.provider(provider)?.download_update(addon_id, release_id, asset_id, flavor, destination)
    }

    pub fn releases(
        &self,
        provider: &str,
        addon_id: &str,
    ) -> Result<Vec<RemoteRelease>, ProviderError> {
        self.providers
            .iter()
            .find(|item| item.id() == provider)
            .ok_or(ProviderError::UnsupportedProvider)?
            .releases(addon_id)
    }
}

pub fn update_target(folder: &AddonFolder, provider: &str, game_flavor: GameFlavor) -> Option<crate::domain::UpdateTarget> {
    if matches!(folder.status, FolderStatus::Missing) || folder.modules.is_empty() { return None; }
    let declared = declared_project(folder, provider).ok()?;
    let saved = folder.provider_ref.as_ref().filter(|saved| saved.provider == provider);
    if declared.as_ref().zip(saved).is_some_and(|(project, saved)| project != &saved.project_id) { return None; }
    let inferred = declared.is_none();
    let project_id = declared.or_else(|| saved.map(|reference| reference.project_id.clone()));
    let local_name = folder.relative_path.to_ascii_lowercase();
    // X-Part-Of identifies an add-on bundle. Older inventories also have the
    // required dependencies we can use for a conventionally named companion.
    let explicit_parents: BTreeSet<_> = folder.modules.iter()
        .flat_map(|module| module.provider_hints.get("x-part-of").into_iter().flatten())
        .map(|name| name.trim().to_ascii_lowercase()).filter(|name| !name.is_empty() && name != &local_name)
        .collect();
    let dependency_parents: BTreeSet<_> = folder.modules.iter().flat_map(|module| &module.dependencies)
        .map(|name| name.to_ascii_lowercase()).filter(|name| {
            !name.is_empty() && local_name.strip_prefix(name).is_some_and(|suffix| suffix.starts_with(['_', '-']))
        }).collect();
    let parents = if explicit_parents.is_empty() { dependency_parents } else { explicit_parents };
    let part_of = if parents.len() == 1 { parents.into_iter().next() } else { None };
    // Conflicting bundle metadata cannot establish a name-only match.
    if inferred && project_id.is_none() && part_of.is_none() && folder.modules.iter()
        .any(|module| module.provider_hints.get("x-part-of").is_some_and(|values| values.iter().any(|name| !name.eq_ignore_ascii_case(&local_name)))) {
        return None;
    }
    let version = flavor::modules_for_flavor(&folder.modules, game_flavor).into_iter().map(|module| numeric_version(module.version.as_deref()?))
        .collect::<Option<Vec<_>>>().and_then(|versions| versions.into_iter().max());
    Some(crate::domain::UpdateTarget { project_id, version, local_name, part_of, inferred })
}

pub fn folder_update_target<'a>(folder: &'a AddonFolder, provider: &str) -> Option<&'a crate::domain::UpdateTarget> {
    match provider {
        "github" => folder.github_update.as_ref(),
        "curseforge" => folder.curseforge_update.as_ref(),
        _ => None,
    }
}

pub fn update_candidates<'a>(folders: &'a [AddonFolder], provider: &str, project_id: &str) -> Vec<&'a AddonFolder> {
    let mut matched: Vec<_> = folders.iter().filter(|folder| folder_update_target(folder, provider)
        .is_some_and(|target| target.project_id.as_deref() == Some(project_id))).collect();
    if provider == "github" && matched.is_empty() {
        let Some((_, repository)) = project_id.split_once('/') else { return Vec::new(); };
        matched.extend(folders.iter().filter(|folder| folder_update_target(folder, provider).is_some_and(|target| {
            target.project_id.is_none() && target.part_of.is_none() && target.local_name == repository
        })));
    }
    let roots: BTreeSet<_> = matched.iter().filter_map(|folder| folder_update_target(folder, provider))
        .map(|target| target.local_name.as_str()).collect();
    let companions: Vec<_> = folders.iter().filter(|folder| folder_update_target(folder, provider).is_some_and(|target| {
        target.project_id.is_none() && target.part_of.as_deref().is_some_and(|parent| roots.contains(parent))
    })).collect();
    matched.extend(companions);
    matched
}

fn declared_project(folder: &AddonFolder, provider: &str) -> Result<Option<String>, ProviderError> {
    let mut ids = BTreeSet::new();
    for module in &folder.modules {
        for (key, values) in &module.provider_hints {
            for value in values {
                let id = match (provider, key.as_str()) {
                    ("github", "x-github") => github::project_id(value),
                    ("github", "x-repository") => {
                        // Other hosts are legitimate references for other providers.
                        if reqwest::Url::parse(value).is_ok_and(|url| url.host_str() != Some("github.com")) {
                            continue;
                        }
                        if !value.starts_with("https://") { return Err(ProviderError::InvalidReference); }
                        github::project_id(value)
                    }
                    ("curseforge", "x-curse-project-id") => curseforge::valid_id(value).map(|id| id.to_string()),
                    _ => continue,
                }.map_err(|_| ProviderError::InvalidReference)?;
                ids.insert(id);
            }
        }
    }
    if ids.len() > 1 { return Err(ProviderError::AmbiguousReference); }
    Ok(ids.into_iter().next())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct FakeProvider {
        name: &'static str,
        calls: Arc<Mutex<Vec<&'static str>>>,
        result: Result<bool, ProviderError>,
    }
    impl Provider for FakeProvider {
        fn id(&self) -> &'static str {
            self.name
        }
        fn search(&self, _: &str) -> Result<Vec<RemoteAddon>, ProviderError> {
            self.calls.lock().unwrap().push(self.name);
            match &self.result {
                Ok(true) => Ok(vec![RemoteAddon {
                    provider: self.name.into(),
                    id: "1".into(),
                    name: "test".into(),
                    summary: "".into(),
                    website_url: None,
                }]),
                Ok(false) => Ok(vec![]),
                Err(error) => Err(error.clone()),
            }
        }
        fn releases(&self, _: &str) -> Result<Vec<RemoteRelease>, ProviderError> {
            Ok(vec![])
        }
    }

    struct NoStore;
    impl CredentialStore for NoStore {
        fn get(&self) -> Result<Option<String>, ProviderError> {
            Ok(None)
        }
        fn set(&self, _: &str) -> Result<(), ProviderError> {
            Ok(())
        }
    }
    fn registry(
        first: Result<bool, ProviderError>,
        calls: Arc<Mutex<Vec<&'static str>>>,
    ) -> Registry {
        Registry {
            providers: vec![
                Box::new(FakeProvider {
                    name: "first",
                    calls: calls.clone(),
                    result: first,
                }),
                Box::new(FakeProvider {
                    name: "second",
                    calls,
                    result: Ok(true),
                }),
            ],
            credentials: Arc::new(NoStore),
        }
    }
    #[test]
    fn sequential_fallback_only_for_empty_results() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        assert_eq!(
            registry(Ok(false), calls.clone()).search(" test ", &["first".into(), "second".into()]).unwrap()[0].provider,
            "second"
        );
        assert_eq!(*calls.lock().unwrap(), vec!["first", "second"]);
        calls.lock().unwrap().clear();
        assert_eq!(
            registry(Ok(true), calls.clone()).search("test", &["first".into(), "second".into()]).unwrap()[0].provider,
            "first"
        );
        assert_eq!(*calls.lock().unwrap(), vec!["first"]);
        calls.lock().unwrap().clear();
        assert!(matches!(
            registry(Err(ProviderError::RateLimited), calls.clone()).search("test", &["first".into(), "second".into()]),
            Err(ProviderError::RateLimited)
        ));
        assert_eq!(*calls.lock().unwrap(), vec!["first"]);
        for error in [
            ProviderError::MissingKey,
            ProviderError::Authentication,
            ProviderError::Timeout,
            ProviderError::Network,
            ProviderError::HttpStatus(500),
        ] {
            calls.lock().unwrap().clear();
            let expected = error.to_string();
            let actual = registry(Err(error), calls.clone())
                .search("test", &["first".into(), "second".into()])
                .unwrap_err();
            assert_eq!(actual.to_string(), expected);
            assert_eq!(*calls.lock().unwrap(), vec!["first"]);
        }
        assert!(matches!(
            registry(Ok(false), calls).releases("wago", "1"),
            Err(ProviderError::UnsupportedProvider)
        ));
    }

    struct MatchProvider {
        name: &'static str,
        calls: Arc<Mutex<Vec<String>>>,
        results: HashMap<String, Result<bool, ProviderError>>,
    }

    impl Provider for MatchProvider {
        fn id(&self) -> &'static str { self.name }
        fn search(&self, _: &str) -> Result<Vec<RemoteAddon>, ProviderError> { unreachable!() }
        fn releases(&self, _: &str) -> Result<Vec<RemoteRelease>, ProviderError> { unreachable!() }
        fn latest(&self, id: &str) -> Result<Option<RemoteRelease>, ProviderError> {
            self.calls.lock().unwrap().push(format!("{}:{id}", self.name));
            match self.results.get(id).expect("Unexpected provider lookup") {
                Ok(false) => Ok(None),
                Err(error) => Err(error.clone()),
                Ok(true) => Ok(Some(RemoteRelease {
                    id: "release-1".into(), display_name: "v2".into(), file_name: "addon.zip".into(),
                    release_type: "release".into(), game_versions: vec![], compatible_flavors: vec![], available: true, tag_name: None,
                    github_version: (self.name == "github").then(|| vec![2, 0, 0, 0]),
                    curseforge_version: (self.name == "curseforge").then(|| vec![2, 0, 0, 0]), update_assets: vec![],
                })),
            }
        }
    }

    fn matching_registry(
        github: &[(&str, Result<bool, ProviderError>)],
        curseforge: &[(&str, Result<bool, ProviderError>)],
        calls: Arc<Mutex<Vec<String>>>,
    ) -> Registry {
        Registry {
            providers: vec![
                Box::new(MatchProvider { name: "github", calls: calls.clone(),
                    results: github.iter().map(|(id, result)| (id.to_string(), result.clone())).collect() }),
                Box::new(MatchProvider { name: "curseforge", calls,
                    results: curseforge.iter().map(|(id, result)| (id.to_string(), result.clone())).collect() }),
            ],
            credentials: Arc::new(NoStore),
        }
    }

    fn folder(id: &str, headers: &str) -> AddonFolder {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("Addon.toc");
        std::fs::write(&path, headers).unwrap();
        AddonFolder {
            id: id.into(), relative_path: id.into(), status: FolderStatus::Unmanaged,
            modules: vec![crate::toc::parse_toc(&path).unwrap()],
            new_since_previous_scan: true, provider_ref: None, github_update: None, curseforge_update: None,
        }
    }

    #[test]
    fn each_addon_short_circuits_at_first_match_with_ordered_fallback() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let registry = matching_registry(
            &[("owner/x", Ok(true)), ("owner/y", Ok(false))],
            &[("1", Ok(true)), ("2", Ok(true))], calls.clone(),
        );
        let folders = [
            folder("X", "## X-GitHub: Owner/X\n## X-Curse-Project-ID: 1"),
            folder("Y", "## X-GitHub: Owner/Y\n## X-Curse-Project-ID: 2"),
        ];
        let checks = registry.check_addons(&folders, &["github".into(), "curseforge".into()]);
        assert_eq!(checks[0].reference.as_ref().unwrap().provider, "github");
        assert_eq!(checks[1].reference.as_ref().unwrap().provider, "curseforge");
        assert!(checks.iter().all(|check| check.reference.as_ref().unwrap().latest_release_version == Some(vec![2, 0, 0, 0])));
        assert_eq!(*calls.lock().unwrap(), ["github:owner/x", "github:owner/y", "curseforge:2"]);
        calls.lock().unwrap().clear();
        let checks = registry.check_addons(&folders, &["curseforge".into(), "github".into()]);
        assert!(checks.iter().all(|check| check.reference.as_ref().unwrap().provider == "curseforge"));
        assert_eq!(*calls.lock().unwrap(), ["curseforge:1", "curseforge:2"]);
    }

    #[test]
    fn assigned_addon_never_falls_back_and_retains_last_good_release_on_error() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut addon = folder("X", "## X-GitHub: owner/x\n## X-Curse-Project-ID: 1");
        addon.provider_ref = Some(ProviderReference {
            provider: "github".into(), project_id: "owner/x".into(), latest_version: Some("v1".into()), latest_release_version: Some(vec![1, 0, 0, 0]),
            last_checked_at: Some("previous".into()), last_error: None,
        });
        let registry = matching_registry(&[], &[("1", Ok(true))], calls.clone());
        assert!(registry.check_addons(&[addon.clone()], &["curseforge".into()]).is_empty());
        assert!(calls.lock().unwrap().is_empty());
        for result in [Err(ProviderError::RateLimited), Ok(false)] {
            calls.lock().unwrap().clear();
            let registry = matching_registry(&[("owner/x", result)], &[], calls.clone());
            let checks = registry.check_addons(&[addon.clone()], &["curseforge".into(), "github".into()]);
            let saved = checks[0].reference.as_ref().unwrap();
            assert_eq!(saved.provider, "github");
            assert_eq!(saved.latest_version.as_deref(), Some("v1"));
            assert_eq!(saved.latest_release_version, Some(vec![1, 0, 0, 0]));
            assert_eq!(saved.last_checked_at.as_deref(), Some("previous"));
            assert!(saved.last_error.is_some());
            assert_eq!(*calls.lock().unwrap(), ["github:owner/x"]);
        }
    }

    #[test]
    fn matching_skips_missing_evidence_and_rejects_ambiguous_or_malformed_claims() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let registry = matching_registry(&[], &[], calls.clone());
        let checks = registry.check_addons(&[
            folder("NoHint", "## Title: owner/x\n## X-Repository: https://gitlab.com/owner/x"),
            folder("Conflicting", "## X-GitHub: owner/x\n## X-GitHub: owner/y\n## X-Curse-Project-ID: 1"),
            folder("Invalid", "## X-GitHub: https://not-github.com/owner/x"),
        ], &["github".into(), "curseforge".into()]);
        assert!(checks[0].error.is_none() && checks[0].reference.is_none());
        assert!(checks[1].error.as_ref().unwrap().contains("Conflicting"));
        assert!(checks[2].error.as_ref().unwrap().contains("invalid"));
        assert!(calls.lock().unwrap().is_empty());
    }

    #[test]
    fn errors_do_not_fall_through_and_shared_projects_are_looked_up_once() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let registry = matching_registry(&[("owner/x", Ok(true))], &[], calls.clone());
        let mut addon = folder("X", "## X-GitHub: owner/x");
        addon.modules.push(addon.modules[0].clone());
        let second = folder("X_Config", "## X-GitHub: owner/x");
        let checks = registry.check_addons(&[addon, second], &["github".into(), "curseforge".into()]);
        assert!(checks.iter().all(|check| check.reference.is_some()));
        assert_eq!(*calls.lock().unwrap(), ["github:owner/x"]);

        for error in [ProviderError::MissingKey, ProviderError::Timeout, ProviderError::RateLimited,
            ProviderError::Authentication, ProviderError::Network, ProviderError::HttpStatus(500)] {
            calls.lock().unwrap().clear();
            let registry = matching_registry(&[("owner/x", Err(error))], &[], calls.clone());
            let checks = registry.check_addons(
                &[folder("X", "## X-GitHub: owner/x\n## X-Curse-Project-ID: 1")],
                &["github".into(), "curseforge".into()],
            );
            assert!(checks[0].error.is_some() && checks[0].reference.is_none());
            assert_eq!(*calls.lock().unwrap(), ["github:owner/x"]);
        }
    }

    #[test]
    fn changed_declared_reference_requires_explicit_reset_without_network() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let registry = matching_registry(&[], &[], calls.clone());
        let mut addon = folder("X", "## X-GitHub: new/project");
        addon.provider_ref = Some(ProviderReference {
            provider: "github".into(), project_id: "old/project".into(), latest_version: Some("v1".into()), latest_release_version: Some(vec![1, 0, 0, 0]),
            last_checked_at: None, last_error: None,
        });
        let checks = registry.check_addons(&[addon], &["github".into(), "curseforge".into()]);
        assert!(checks[0].error.as_ref().unwrap().contains("Clear the match"));
        assert_eq!(checks[0].reference.as_ref().unwrap().project_id, "old/project");
        assert!(calls.lock().unwrap().is_empty());
    }

    #[test]
    fn provider_only_scan_preserves_local_inventory_from_mutation() {
        let root = tempfile::tempdir().unwrap();
        let addons = root.path().join("AddOns");
        std::fs::create_dir_all(addons.join("X")).unwrap();
        std::fs::write(addons.join("X/X.toc"), "## X-GitHub: owner/x").unwrap();
        let mut database = crate::database::Database::open(&root.path().join("db.sqlite")).unwrap();
        let installation = database.add_installation("Test", &addons, None).unwrap();
        database.scan_installation(&installation.id).unwrap();
        let database = Mutex::new(database);
        let calls = Arc::new(Mutex::new(Vec::new()));
        let registry = matching_registry(&[("owner/x", Ok(true))], &[], calls);

        crate::provider_scan::scan(&database, &registry, &installation.id, false).unwrap();

        let folders = database.lock().unwrap().list_addons(&installation.id).unwrap();
        assert!(folders[0].new_since_previous_scan);
        assert_eq!(folders[0].provider_ref.as_ref().unwrap().project_id, "owner/x");
    }

    #[test]
    fn remote_scan_releases_database_lock_and_rejects_results_after_reset() {
        use std::sync::mpsc;
        struct BlockingProvider {
            started: mpsc::Sender<()>,
            resume: Mutex<mpsc::Receiver<()>>,
        }
        impl Provider for BlockingProvider {
            fn id(&self) -> &'static str { "github" }
            fn search(&self, _: &str) -> Result<Vec<RemoteAddon>, ProviderError> { unreachable!() }
            fn releases(&self, _: &str) -> Result<Vec<RemoteRelease>, ProviderError> { unreachable!() }
            fn latest(&self, _: &str) -> Result<Option<RemoteRelease>, ProviderError> {
                self.started.send(()).unwrap();
                self.resume.lock().unwrap().recv_timeout(std::time::Duration::from_secs(5)).unwrap();
                Ok(Some(RemoteRelease { id: "1".into(), display_name: "v2".into(),
                    file_name: "".into(), release_type: "release".into(), game_versions: vec![], compatible_flavors: vec![], available: false, tag_name: None, github_version: None, curseforge_version: None, update_assets: vec![] }))
            }
        }
        let root = tempfile::tempdir().unwrap();
        let addons = root.path().join("AddOns");
        std::fs::create_dir_all(addons.join("X")).unwrap();
        std::fs::write(addons.join("X/X.toc"), "## X-GitHub: owner/x").unwrap();
        let database = crate::database::Database::open(&root.path().join("db.sqlite")).unwrap();
        let installation = database.add_installation("Test", &addons, None).unwrap();
        let database = Arc::new(Mutex::new(database));
        let (started_tx, started_rx) = mpsc::channel();
        let (resume_tx, resume_rx) = mpsc::channel();
        let registry = Registry {
            providers: vec![Box::new(BlockingProvider { started: started_tx, resume: Mutex::new(resume_rx) })],
            credentials: Arc::new(NoStore),
        };
        let worker_database = database.clone();
        let id = installation.id.clone();
        let worker = std::thread::spawn(move || crate::provider_scan::scan(&worker_database, &registry, &id, true));
        started_rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        {
            let mut database = database.try_lock().expect("HTTP must not hold the database lock");
            let folders = database.list_addons(&installation.id).unwrap();
            database.clear_addon_provider(&folders[0].id).unwrap();
        }
        resume_tx.send(()).unwrap();
        assert!(worker.join().unwrap().unwrap_err().contains("changed during"));
        assert!(database.lock().unwrap().list_addons(&installation.id).unwrap()[0].provider_ref.is_none());
    }
}
