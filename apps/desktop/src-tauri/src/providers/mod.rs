mod credentials;
mod curseforge;

use serde::Serialize;
use std::sync::Arc;
use thiserror::Error;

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
    #[error("CurseForge authentication failed or access was denied.")]
    Authentication,
    #[error("CurseForge rate limit reached.")]
    RateLimited,
    #[error("CurseForge request timed out.")]
    Timeout,
    #[error("CurseForge request failed.")]
    Network,
    #[error("CurseForge returned HTTP {0}.")]
    HttpStatus(u16),
    #[error("CurseForge response is invalid or too large.")]
    InvalidResponse,
    #[error("CurseForge returned too many releases to list safely.")]
    TooManyReleases,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAddon {
    pub provider: String,
    pub id: String,
    pub name: String,
    pub summary: String,
    pub website_url: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteRelease {
    pub id: String,
    pub display_name: String,
    pub file_name: String,
    pub release_type: String,
    pub game_versions: Vec<String>,
    pub available: bool,
}

trait Provider: Send + Sync {
    fn id(&self) -> &'static str;
    fn search(&self, query: &str) -> Result<Vec<RemoteAddon>, ProviderError>;
    fn releases(&self, addon_id: &str) -> Result<Vec<RemoteRelease>, ProviderError>;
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
            // Wago must only be added here when a real implementation exists.
            providers: vec![Box::new(CurseForge::new(
                credentials.clone(),
                Box::new(transport),
            ))],
            credentials,
        }
    }

    pub fn search(&self, query: &str) -> Result<Vec<RemoteAddon>, ProviderError> {
        let query = query.trim();
        if query.is_empty() || query.chars().count() > 200 || query.chars().any(char::is_control) {
            return Err(ProviderError::InvalidQuery);
        }
        for provider in &self.providers {
            let results = provider.search(query)?;
            if !results.is_empty() {
                return Ok(results);
            }
        }
        Ok(Vec::new())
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
            registry(Ok(false), calls.clone()).search(" test ").unwrap()[0].provider,
            "second"
        );
        assert_eq!(*calls.lock().unwrap(), vec!["first", "second"]);
        calls.lock().unwrap().clear();
        assert_eq!(
            registry(Ok(true), calls.clone()).search("test").unwrap()[0].provider,
            "first"
        );
        assert_eq!(*calls.lock().unwrap(), vec!["first"]);
        calls.lock().unwrap().clear();
        assert!(matches!(
            registry(Err(ProviderError::RateLimited), calls.clone()).search("test"),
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
                .search("test")
                .unwrap_err();
            assert_eq!(actual.to_string(), expected);
            assert_eq!(*calls.lock().unwrap(), vec!["first"]);
        }
        assert!(matches!(
            registry(Ok(false), calls).releases("wago", "1"),
            Err(ProviderError::UnsupportedProvider)
        ));
    }
}
