use std::io::{self, Read};
use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use reqwest::blocking::Client;
use reqwest::header::{HeaderValue, ACCEPT};
use serde::Deserialize;

use super::credentials::{required_key, CredentialStore};
use super::{Provider, ProviderError, RemoteAddon, RemoteRelease, UpdateAsset, numeric_version};

const API_BASE: &str = "https://api.curseforge.com";
const WOW_GAME_ID: u32 = 1;
const MAX_RESPONSE_BYTES: u64 = 2 * 1024 * 1024;
const PAGE_SIZE: &str = "50";
const MAX_RELEASES: u32 = 500;
const MAX_DOWNLOAD_BYTES: u64 = 250 * 1024 * 1024;

trait Transport: Send + Sync {
    fn get(&self, path: &str, query: &[(&str, &str)], key: &str) -> Result<Vec<u8>, ProviderError>;
}

pub struct HttpTransport {
    client: OnceLock<Result<Client, ProviderError>>,
}

impl HttpTransport {
    pub fn new() -> Self {
        Self {
            client: OnceLock::new(),
        }
    }
}

pub(super) fn build_client(https_only: bool) -> Result<Client, ProviderError> {
    Client::builder()
        .https_only(https_only)
        // Never forward the API key to any redirect target, even on the same origin.
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|_| ProviderError::Network)
}

fn status_error(status: u16) -> ProviderError {
    match status {
        401 | 403 => ProviderError::Authentication,
        429 => ProviderError::RateLimited,
        _ => ProviderError::HttpStatus(status),
    }
}

pub(super) fn bounded_body(reader: impl Read) -> Result<Vec<u8>, ProviderError> {
    let mut body = Vec::new();
    reader
        .take(MAX_RESPONSE_BYTES + 1)
        .read_to_end(&mut body)
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::TimedOut
                || error
                    .get_ref()
                    .and_then(|inner| inner.downcast_ref::<reqwest::Error>())
                    .is_some_and(reqwest::Error::is_timeout)
            {
                ProviderError::Timeout
            } else {
                ProviderError::Network
            }
        })?;
    if body.len() as u64 > MAX_RESPONSE_BYTES {
        return Err(ProviderError::InvalidResponse);
    }
    Ok(body)
}

impl Transport for HttpTransport {
    fn get(&self, path: &str, query: &[(&str, &str)], key: &str) -> Result<Vec<u8>, ProviderError> {
        let client = self
            .client
            .get_or_init(|| build_client(true))
            .as_ref()
            .map_err(|_| ProviderError::Network)?;
        request_http(client, API_BASE, path, query, key)
    }
}

fn request_http(
    client: &Client,
    base: &str,
    path: &str,
    query: &[(&str, &str)],
    key: &str,
) -> Result<Vec<u8>, ProviderError> {
    let mut header = HeaderValue::from_str(key).map_err(|_| ProviderError::InvalidKey)?;
    header.set_sensitive(true);
    let response = client
        .get(format!("{base}{path}"))
        .header("x-api-key", header)
        .header(ACCEPT, "application/json")
        .query(query)
        .send()
        // reqwest errors may contain URLs; never return their contents.
        .map_err(|error| {
            if error.is_timeout() {
                ProviderError::Timeout
            } else {
                ProviderError::Network
            }
        })?;
    if !response.status().is_success() {
        return Err(status_error(response.status().as_u16()));
    }
    if response
        .content_length()
        .is_some_and(|length| length > MAX_RESPONSE_BYTES)
    {
        return Err(ProviderError::InvalidResponse);
    }
    bounded_body(response)
}

pub struct CurseForge {
    credentials: Arc<dyn CredentialStore>,
    transport: Box<dyn Transport>,
}

impl CurseForge {
    pub fn new(credentials: Arc<dyn CredentialStore>, transport: Box<HttpTransport>) -> Self {
        Self {
            credentials,
            transport,
        }
    }

    fn request<T: for<'de> Deserialize<'de>>(
        &self,
        path: &str,
        query: &[(&str, &str)],
        key: &str,
    ) -> Result<T, ProviderError> {
        let body = self.transport.get(path, query, key)?;
        serde_json::from_slice(&body).map_err(|_| ProviderError::InvalidResponse)
    }
}

#[derive(Deserialize)]
struct Envelope<T> {
    data: T,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pagination {
    index: u32,
    page_size: u32,
    result_count: u32,
    total_count: u32,
}

#[derive(Deserialize)]
struct Page<T> {
    data: Vec<T>,
    pagination: Pagination,
}

impl<T> Page<T> {
    fn validate(&self, expected_index: u32) -> Result<(), ProviderError> {
        let p = &self.pagination;
        if p.index != expected_index
            || p.page_size == 0
            || p.page_size > 50
            || p.result_count as usize != self.data.len()
            || p.result_count > p.page_size
            || p.index.saturating_add(p.result_count) > p.total_count
            || (p.result_count == 0 && p.index < p.total_count)
        {
            return Err(ProviderError::InvalidResponse);
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Mod {
    id: u32,
    game_id: u32,
    name: String,
    summary: String,
    links: Option<Links>,
    allow_mod_distribution: Option<bool>,
    is_available: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Links {
    website_url: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct File {
    id: u32,
    game_id: u32,
    mod_id: u32,
    is_available: Option<bool>,
    file_status: Option<u32>,
    is_early_access_content: Option<bool>,
    display_name: String,
    file_name: String,
    release_type: u32,
    game_versions: Vec<String>,
    download_url: Option<String>,
    file_length: Option<u64>,
}

fn https_url(value: &str) -> bool {
    reqwest::Url::parse(value).is_ok_and(|url| {
        url.scheme() == "https"
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
    })
}

fn download_url_allowed(url: &reqwest::Url) -> bool {
    https_url(url.as_str()) && url.port().is_none()
        && url.host_str().is_some_and(|host| host.ends_with(".forgecdn.net"))
}

fn release_version(name: &str, filename: &str) -> Option<Vec<u32>> {
    fn version_from_label(label: &str) -> Option<Vec<u32>> {
        let label = label.trim().to_ascii_lowercase();
        let label = label.strip_suffix(".zip").unwrap_or(&label);
        numeric_version(label).or_else(|| {
            let (_, version) = label.rsplit_once([' ', '-', '_'])?;
            // Require a dotted version when extracting it from a longer label.
            if !version.contains('.') { return None; }
            numeric_version(version)
        })
    }
    match (version_from_label(name), version_from_label(filename)) {
        (Some(display), Some(file)) if display != file => None,
        (Some(version), _) | (_, Some(version)) => Some(version),
        _ => None,
    }
}

impl File {
    fn into_remote(self, distribution_allowed: bool) -> RemoteRelease {
        let release_type = match self.release_type {
            1 => "release",
            2 => "beta",
            3 => "alpha",
            _ => "unknown",
        };
        let available = distribution_allowed
            && self.is_available == Some(true)
            && matches!(self.file_status, Some(4 | 10))
            && self.is_early_access_content != Some(true)
            && release_type != "unknown"
            && self.download_url.as_deref().is_some_and(https_url);
        let curseforge_version = if self.release_type == 1 && matches!(self.file_status, Some(4 | 10))
            && self.is_early_access_content != Some(true) {
            release_version(&self.display_name, &self.file_name)
        } else { None };
        let compatible_flavors = super::flavor::reported_flavors(&self.game_versions);
        let compatible_flavors = if compatible_flavors.is_empty() {
            super::flavor::named_flavors(&self.file_name)
        } else { compatible_flavors };
        let update_assets = if available && curseforge_version.is_some()
            && self.file_name.to_ascii_lowercase().ends_with(".zip")
            && self.file_length.is_some_and(|length| length > 0 && length <= MAX_DOWNLOAD_BYTES)
            && self.download_url.as_deref().and_then(|url| reqwest::Url::parse(url).ok()).as_ref().is_some_and(download_url_allowed) {
            vec![UpdateAsset { id: self.id.to_string(), name: self.file_name.clone(), compatible_flavors: compatible_flavors.clone() }]
        } else { Vec::new() };
        RemoteRelease {
            id: self.id.to_string(), display_name: self.display_name, file_name: self.file_name,
            release_type: release_type.into(), game_versions: self.game_versions, compatible_flavors, available,
            tag_name: None, github_version: None, curseforge_version, update_assets,
        }
    }
}

fn download_zip(url: &str, size: u64, destination: &Path) -> Result<(), ProviderError> {
    let client = Client::builder()
        .https_only(true)
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(180))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() < 5 && download_url_allowed(attempt.url()) {
                attempt.follow()
            } else {
                attempt.error("unexpected download redirect")
            }
        }))
        .build().map_err(|_| ProviderError::DownloadFailed)?;
    let response = client.get(url).send().map_err(|_| ProviderError::DownloadFailed)?;
    if !response.status().is_success() {
        return Err(ProviderError::HttpStatus(response.status().as_u16()));
    }
    if response.content_length().is_some_and(|length| length != size) {
        return Err(ProviderError::DownloadFailed);
    }
    let mut output = std::fs::OpenOptions::new().write(true).create_new(true).open(destination)
        .map_err(|_| ProviderError::DownloadFailed)?;
    let bytes = io::copy(&mut response.take(size + 1), &mut output)
        .map_err(|_| ProviderError::DownloadFailed)?;
    if bytes != size { return Err(ProviderError::DownloadFailed); }
    output.sync_all().map_err(|_| ProviderError::DownloadFailed)?;
    Ok(())
}

pub(super) fn valid_id(id: &str) -> Result<u32, ProviderError> {
    if id.is_empty() || id.len() > 10 || !id.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(ProviderError::InvalidId);
    }
    let number: u32 = id.parse().map_err(|_| ProviderError::InvalidId)?;
    if number == 0 || number.to_string() != id {
        return Err(ProviderError::InvalidId);
    }
    Ok(number)
}

impl CurseForge {
    fn latest_matching(&self, addon_id: &str, flavor: Option<super::GameFlavor>) -> Result<Option<RemoteRelease>, ProviderError> {
        let id = valid_id(addon_id)?;
        let key = required_key(self.credentials.as_ref())?;
        let project: Envelope<Mod> = match self.request(&format!("/v1/mods/{id}"), &[], &key) {
            Err(ProviderError::HttpStatus(404)) => return Ok(None),
            result => result?,
        };
        if project.data.id != id || project.data.game_id != WOW_GAME_ID {
            return Err(ProviderError::InvalidResponse);
        }
        let distribution_allowed = project.data.allow_mod_distribution == Some(true)
            && project.data.is_available == Some(true);
        let mut index = 0;
        let mut unknown = None;
        for _ in 0..10 {
            let index_text = index.to_string();
            let response: Page<File> = self.request(
                &format!("/v1/mods/{id}/files"),
                &[("pageSize", PAGE_SIZE), ("index", &index_text)],
                &key,
            )?;
            response.validate(index)?;
            for file in &response.data {
                if file.id == 0 || file.mod_id != id || file.game_id != WOW_GAME_ID {
                    return Err(ProviderError::InvalidResponse);
                }
            }
            index += response.pagination.result_count;
            let complete = index >= response.pagination.total_count;
            // Files are newest first; unpublished files and pre-releases cannot establish a match.
            for file in response.data.into_iter().filter(|file| {
                file.release_type == 1 && matches!(file.file_status, Some(4 | 10))
            }) {
                let release = file.into_remote(distribution_allowed);
                match flavor {
                    None => return Ok(Some(release)),
                    Some(target) if release.compatible_flavors.contains(&target) => return Ok(Some(release)),
                    Some(_) if release.compatible_flavors.is_empty() && unknown.is_none() => unknown = Some(release),
                    _ => {}
                }
            }
            if complete { return Ok(unknown); }
        }
        Err(ProviderError::TooManyReleases)
    }

}

impl Provider for CurseForge {
    fn id(&self) -> &'static str {
        "curseforge"
    }

    fn latest(&self, addon_id: &str) -> Result<Option<RemoteRelease>, ProviderError> {
        self.latest_matching(addon_id, None)
    }

    fn latest_for_flavor(&self, addon_id: &str, flavor: super::GameFlavor) -> Result<Option<RemoteRelease>, ProviderError> {
        self.latest_matching(addon_id, Some(flavor))
    }

    fn search(&self, query: &str) -> Result<Vec<RemoteAddon>, ProviderError> {
        let key = required_key(self.credentials.as_ref())?;
        let response: Page<Mod> = self.request(
            "/v1/mods/search",
            &[
                ("gameId", "1"),
                ("searchFilter", query),
                ("pageSize", PAGE_SIZE),
            ],
            &key,
        )?;
        response.validate(0)?;
        response
            .data
            .into_iter()
            .map(|item| {
                if item.id == 0 || item.game_id != WOW_GAME_ID {
                    return Err(ProviderError::InvalidResponse);
                }
                Ok(RemoteAddon {
                    provider: self.id().into(),
                    id: item.id.to_string(),
                    name: item.name,
                    summary: item.summary,
                    website_url: item
                        .links
                        .and_then(|links| links.website_url)
                        .filter(|url| https_url(url)),
                })
            })
            .collect()
    }

    fn download_update(&self, addon_id: &str, release_id: &str, asset_id: &str, flavor: super::GameFlavor, destination: &Path) -> Result<RemoteRelease, ProviderError> {
        let id = valid_id(addon_id)?;
        let file_id = valid_id(release_id)?;
        if valid_id(asset_id)? != file_id { return Err(ProviderError::InvalidUpdate); }
        let key = required_key(self.credentials.as_ref())?;
        let project: Envelope<Mod> = self.request(&format!("/v1/mods/{id}"), &[], &key)?;
        if project.data.id != id || project.data.game_id != WOW_GAME_ID {
            return Err(ProviderError::InvalidResponse);
        }
        let distribution_allowed = project.data.allow_mod_distribution == Some(true)
            && project.data.is_available == Some(true);
        let file: Envelope<File> = self.request(&format!("/v1/mods/{id}/files/{file_id}"), &[], &key)?;
        let file = file.data;
        if file.id != file_id || file.mod_id != id || file.game_id != WOW_GAME_ID {
            return Err(ProviderError::InvalidResponse);
        }
        let url = file.download_url.clone();
        let size = file.file_length;
        let release = file.into_remote(distribution_allowed);
        if release.update_assets.is_empty() { return Err(ProviderError::InvalidUpdate); }
        if !super::flavor::permits(&release.compatible_flavors, flavor) { return Err(ProviderError::IncompatibleFlavor); }
        download_zip(&url.ok_or(ProviderError::InvalidUpdate)?, size.ok_or(ProviderError::InvalidUpdate)?, destination)?;
        Ok(release)
    }

    fn releases(&self, addon_id: &str) -> Result<Vec<RemoteRelease>, ProviderError> {
        let id = valid_id(addon_id)?;
        let key = required_key(self.credentials.as_ref())?;
        let project: Envelope<Mod> = self.request(&format!("/v1/mods/{id}"), &[], &key)?;
        if project.data.id != id || project.data.game_id != WOW_GAME_ID {
            return Err(ProviderError::InvalidResponse);
        }
        let distribution_allowed = project.data.allow_mod_distribution == Some(true)
            && project.data.is_available == Some(true);
        let mut files = Vec::new();
        let mut index = 0;
        let mut pages = 0;
        loop {
            if pages == 10 {
                return Err(ProviderError::TooManyReleases);
            }
            pages += 1;
            let index_text = index.to_string();
            let response: Page<File> = self.request(
                &format!("/v1/mods/{id}/files"),
                &[("pageSize", PAGE_SIZE), ("index", &index_text)],
                &key,
            )?;
            response.validate(index)?;
            if response.pagination.total_count > MAX_RELEASES {
                return Err(ProviderError::TooManyReleases);
            }
            index += response.pagination.result_count;
            files.extend(response.data);
            if index >= response.pagination.total_count {
                break;
            }
        }
        files
            .into_iter()
            .map(|item| {
                if item.id == 0 || item.mod_id != id || item.game_id != WOW_GAME_ID {
                    return Err(ProviderError::InvalidResponse);
                }
                Ok(item.into_remote(distribution_allowed))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    struct Store(Option<&'static str>);
    impl CredentialStore for Store {
        fn get(&self) -> Result<Option<String>, ProviderError> {
            Ok(self.0.map(str::to_string))
        }
        fn set(&self, _: &str) -> Result<(), ProviderError> {
            unreachable!()
        }
    }
    struct Fake {
        responses: Mutex<VecDeque<Result<Vec<u8>, ProviderError>>>,
        calls: Arc<Mutex<Vec<String>>>,
    }
    impl Transport for Fake {
        fn get(
            &self,
            path: &str,
            query: &[(&str, &str)],
            key: &str,
        ) -> Result<Vec<u8>, ProviderError> {
            assert_eq!(key, "secret");
            self.calls.lock().unwrap().push(format!("{path}?{query:?}"));
            self.responses.lock().unwrap().pop_front().unwrap()
        }
    }
    fn provider(
        responses: Vec<Result<Vec<u8>, ProviderError>>,
    ) -> (CurseForge, Arc<Mutex<Vec<String>>>) {
        let calls = Arc::new(Mutex::new(Vec::new()));
        (
            CurseForge {
                credentials: Arc::new(Store(Some("secret"))),
                transport: Box::new(Fake {
                    responses: Mutex::new(responses.into()),
                    calls: calls.clone(),
                }),
            },
            calls,
        )
    }
    fn json(value: &str) -> Result<Vec<u8>, ProviderError> {
        Ok(value.as_bytes().to_vec())
    }
    const PROJECT: &str = r#"{"data":{"id":12,"gameId":1,"name":"Example","summary":"Summary","links":{"websiteUrl":"https://example.com/"},"allowModDistribution":true,"isAvailable":true}}"#;
    const FILES: &str = r#"{"data":[{"id":34,"gameId":1,"modId":12,"isAvailable":true,"fileStatus":4,"displayName":"Version","fileName":"addon.zip","releaseType":1,"gameVersions":["11.0"],"downloadUrl":"https://example.com/a.zip"},{"id":35,"gameId":1,"modId":12,"isAvailable":true,"fileStatus":4,"displayName":"Restricted","fileName":"restricted.zip","releaseType":2,"gameVersions":[],"downloadUrl":null}],"pagination":{"index":0,"pageSize":50,"resultCount":2,"totalCount":2}}"#;

    #[test]
    fn stable_comparable_curseforge_files_offer_updates_only_when_downloadable() {
        let version = numeric_version("1.10").unwrap();
        assert_eq!(release_version("Example v1.10", "Example-1.10.zip"), Some(version.clone()));
        assert_eq!(release_version("Example v1.10", "Example-1.9.zip"), None);
        let files = FILES.replace(r#""displayName":"Version""#, r#""displayName":"Example v1.10""#)
            .replace("addon.zip", "Example-1.10.zip")
            .replace("https://example.com/a.zip", "https://edge.forgecdn.net/files/1/2/Example-1.10.zip")
            .replace(r#""fileStatus":4"#, r#""fileStatus":4,"fileLength":100"#);
        let (p, _) = provider(vec![json(PROJECT), json(&files)]);
        let releases = p.releases("12").unwrap();
        assert_eq!(releases[0].curseforge_version.as_ref(), Some(&version));
        assert_eq!(releases[0].update_assets[0].id, "34");
        assert!(releases[1].curseforge_version.is_none());
        assert!(releases[1].update_assets.is_empty());
        let restricted = PROJECT.replace(r#""allowModDistribution":true"#, r#""allowModDistribution":false"#);
        let (p, _) = provider(vec![json(&restricted), json(&files)]);
        assert!(p.releases("12").unwrap()[0].update_assets.is_empty());
        assert!(!download_url_allowed(&reqwest::Url::parse("https://forgecdn.net.evil.example/a.zip").unwrap()));
    }

    #[test]
    fn curseforge_update_rechecks_project_and_file_before_downloading() {
        let file = r#"{"data":{"id":34,"gameId":1,"modId":12,"isAvailable":true,"fileStatus":4,"displayName":"Example 1.10","fileName":"Example-1.10.zip","fileLength":100,"releaseType":1,"gameVersions":[],"downloadUrl":"https://edge.forgecdn.net/files/1/2/Example-1.10.zip"}}"#;
        let root = tempfile::tempdir().unwrap();
        let destination = root.path().join("update.zip");
        let (p, calls) = provider(vec![]);
        assert!(matches!(p.download_update("12", "34", "35", super::super::GameFlavor::Retail, &destination), Err(ProviderError::InvalidUpdate)));
        assert!(calls.lock().unwrap().is_empty());

        let (p, _) = provider(vec![json(PROJECT), json(&file.replace(r#""modId":12"#, r#""modId":13"#))]);
        assert!(matches!(p.download_update("12", "34", "34", super::super::GameFlavor::Retail, &destination), Err(ProviderError::InvalidResponse)));

        let restricted = PROJECT.replace(r#""allowModDistribution":true"#, r#""allowModDistribution":false"#);
        let (p, calls) = provider(vec![json(&restricted), json(file)]);
        assert!(matches!(p.download_update("12", "34", "34", super::super::GameFlavor::Retail, &destination), Err(ProviderError::InvalidUpdate)));
        assert!(calls.lock().unwrap()[1].starts_with("/v1/mods/12/files/34?"));
        assert!(!destination.exists());
    }

    #[test]
    fn normalizes_search_and_releases() {
        let (p, calls) = provider(vec![
            json(
                r#"{"data":[{"id":12,"gameId":1,"name":"Example","summary":"Summary","links":{"websiteUrl":"https://example.com/"}}],"pagination":{"index":0,"pageSize":50,"resultCount":1,"totalCount":1}}"#,
            ),
            json(PROJECT),
            json(FILES),
        ]);
        let addons = p.search("dragon").unwrap();
        let value = serde_json::to_value(&addons[0]).unwrap();
        assert_eq!(value["provider"], "curseforge");
        assert_eq!(value["id"], "12");
        assert_eq!(value["websiteUrl"], "https://example.com/");
        let releases = p.releases("12").unwrap();
        let value = serde_json::to_value(&releases[0]).unwrap();
        assert_eq!(value["fileName"], "addon.zip");
        assert_eq!(value["releaseType"], "release");
        assert_eq!(value["gameVersions"][0], "11.0");
        assert!(releases[0].available);
        assert!(!releases[1].available);
        let calls = calls.lock().unwrap();
        assert!(calls[0].contains("searchFilter"));
        assert!(calls[0].contains("gameId"));
        assert!(calls[1].starts_with("/v1/mods/12?"));
        assert!(calls[2].starts_with("/v1/mods/12/files?"));
    }

    #[test]
    fn fails_closed_on_distribution_and_bad_metadata() {
        let restricted = PROJECT.replace(
            r#""allowModDistribution":true"#,
            r#""allowModDistribution":false"#,
        );
        let (p, _) = provider(vec![json(&restricted), json(FILES)]);
        assert!(p.releases("12").unwrap().iter().all(|r| !r.available));
        let unknown_distribution = PROJECT.replace(r#""allowModDistribution":true,"#, "");
        let (p, _) = provider(vec![json(&unknown_distribution), json(FILES)]);
        assert!(p.releases("12").unwrap().iter().all(|r| !r.available));
        let unapproved = FILES.replace(r#""fileStatus":4"#, r#""fileStatus":6"#);
        let (p, _) = provider(vec![json(PROJECT), json(&unapproved)]);
        assert!(p.releases("12").unwrap().iter().all(|r| !r.available));
        let early = FILES.replace(
            r#""fileStatus":4"#,
            r#""fileStatus":4,"isEarlyAccessContent":true"#,
        );
        let (p, _) = provider(vec![json(PROJECT), json(&early)]);
        assert!(p.releases("12").unwrap().iter().all(|r| !r.available));
        let invalid_url = FILES.replace("https://example.com/a.zip", "http://example.com/a.zip");
        let (p, _) = provider(vec![json(PROJECT), json(&invalid_url)]);
        assert!(p.releases("12").unwrap().iter().all(|r| !r.available));
        let (p, _) = provider(vec![
            json(PROJECT),
            json(&FILES.replace(r#""modId":12"#, r#""modId":13"#)),
        ]);
        assert!(matches!(
            p.releases("12"),
            Err(ProviderError::InvalidResponse)
        ));
        let (p, calls) = provider(vec![]);
        assert!(matches!(p.releases("../12"), Err(ProviderError::InvalidId)));
        assert!(calls.lock().unwrap().is_empty());
        assert!(!https_url("http://example.com/a"));
        assert!(!https_url("https://user:pass@example.com/"));
    }

    #[test]
    fn reports_errors_without_secret_or_false_empty_results() {
        let (p, _) = provider(vec![Err(ProviderError::RateLimited)]);
        assert!(matches!(p.search("test"), Err(ProviderError::RateLimited)));
        let (p, _) = provider(vec![json("not json")]);
        assert!(matches!(
            p.search("test"),
            Err(ProviderError::InvalidResponse)
        ));
        let p = CurseForge {
            credentials: Arc::new(Store(None)),
            transport: Box::new(Fake {
                responses: Mutex::new(VecDeque::new()),
                calls: Arc::new(Mutex::new(vec![])),
            }),
        };
        assert!(matches!(p.search("test"), Err(ProviderError::MissingKey)));
        assert!(matches!(status_error(401), ProviderError::Authentication));
        assert!(matches!(status_error(429), ProviderError::RateLimited));
        assert!(matches!(status_error(500), ProviderError::HttpStatus(500)));
        assert!(bounded_body(std::io::repeat(0).take(MAX_RESPONSE_BYTES + 1)).is_err());
        let (p, _) = provider(vec![json(
            r#"{"data":[],"pagination":{"index":0,"pageSize":50,"resultCount":0,"totalCount":10}}"#,
        )]);
        assert!(matches!(
            p.search("test"),
            Err(ProviderError::InvalidResponse)
        ));
        let (p, _) = provider(vec![json(
            r#"{"data":[],"pagination":{"index":0,"pageSize":50,"resultCount":0,"totalCount":0}}"#,
        )]);
        assert!(p.search("test").unwrap().is_empty());

        struct TimedOut;
        impl Read for TimedOut {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "secret"))
            }
        }
        let error = bounded_body(TimedOut).unwrap_err();
        assert!(matches!(error, ProviderError::Timeout));
        assert!(!error.to_string().contains("secret"));
    }

    #[test]
    fn release_pagination_is_bounded_and_errors_propagate() {
        let first = FILES.replace(r#""totalCount":2"#, r#""totalCount":3"#);
        let second = r#"{"data":[{"id":36,"gameId":1,"modId":12,"isAvailable":true,"fileStatus":10,"displayName":"Third","fileName":"a.zip","releaseType":3,"gameVersions":[],"downloadUrl":"https://example.com/a.zip"}],"pagination":{"index":2,"pageSize":50,"resultCount":1,"totalCount":3}}"#;
        let (p, calls) = provider(vec![json(PROJECT), json(&first), json(second)]);
        assert_eq!(p.releases("12").unwrap().len(), 3);
        assert!(calls.lock().unwrap()[2].contains(r#"("index", "2")"#));
        let (p, _) = provider(vec![
            json(PROJECT),
            json(&first),
            Err(ProviderError::Timeout),
        ]);
        assert!(matches!(p.releases("12"), Err(ProviderError::Timeout)));
        let too_many = FILES.replace(r#""totalCount":2"#, r#""totalCount":501"#);
        let (p, _) = provider(vec![json(PROJECT), json(&too_many)]);
        assert!(matches!(
            p.releases("12"),
            Err(ProviderError::TooManyReleases)
        ));
    }

    #[test]
    fn scan_checks_only_the_latest_page_even_for_large_projects() {
        let files = FILES.replace(r#""totalCount":2"#, r#""totalCount":501"#)
            .replace(r#""displayName":"Version""#, r#""displayName":"Example 1.10""#);
        let (p, calls) = provider(vec![json(PROJECT), json(&files)]);
        let latest = p.latest("12").unwrap().unwrap();
        assert_eq!(latest.display_name, "Example 1.10");
        assert_eq!(latest.curseforge_version, numeric_version("1.10"));
        assert_eq!(calls.lock().unwrap().len(), 2);
        let (p, _) = provider(vec![Err(ProviderError::HttpStatus(404))]);
        assert!(p.latest("12").unwrap().is_none());
    }

    #[test]
    fn flavor_check_pages_past_newer_incompatible_files() {
        let first = FILES.replace(r#""totalCount":2"#, r#""totalCount":3"#);
        let second = r#"{"data":[{"id":36,"gameId":1,"modId":12,"fileStatus":4,"displayName":"Example 1.9","fileName":"Example-1.9.zip","releaseType":1,"gameVersions":["1.15.7","Classic"]}],"pagination":{"index":2,"pageSize":50,"resultCount":1,"totalCount":3}}"#;
        let (p, calls) = provider(vec![json(PROJECT), json(&first), json(second)]);
        let release = p.latest_for_flavor("12", super::super::GameFlavor::ClassicEra).unwrap().unwrap();
        assert_eq!(release.id, "36");
        assert_eq!(release.compatible_flavors, vec![super::super::GameFlavor::ClassicEra]);
        assert_eq!(calls.lock().unwrap().len(), 3);
    }

    #[test]
    fn scan_continues_past_prereleases_but_never_matches_unpublished_files() {
        let first = FILES.replace(r#""releaseType":1"#, r#""releaseType":2"#)
            .replace(r#""totalCount":2"#, r#""totalCount":3"#);
        let second = r#"{"data":[{"id":36,"gameId":1,"modId":12,"fileStatus":10,"displayName":"Stable","fileName":"a.zip","releaseType":1,"gameVersions":[]}],"pagination":{"index":2,"pageSize":50,"resultCount":1,"totalCount":3}}"#;
        let (p, calls) = provider(vec![json(PROJECT), json(&first), json(second)]);
        assert_eq!(p.latest("12").unwrap().unwrap().display_name, "Stable");
        assert_eq!(calls.lock().unwrap().len(), 3);
        let (p, _) = provider(vec![json(PROJECT), json(&FILES.replace(r#""fileStatus":4"#, r#""fileStatus":6"#))]);
        assert!(p.latest("12").unwrap().is_none());
    }

    #[test]
    fn scan_safety_limit_is_an_error_not_an_absent_project() {
        let mut responses = vec![json(PROJECT)];
        for index in 0..10 {
            responses.push(json(&format!(
                r#"{{"data":[{{"id":34,"gameId":1,"modId":12,"fileStatus":4,"displayName":"Beta","fileName":"a.zip","releaseType":2,"gameVersions":[]}}],"pagination":{{"index":{index},"pageSize":50,"resultCount":1,"totalCount":501}}}}"#
            )));
        }
        let (p, calls) = provider(responses);
        assert!(matches!(p.latest("12"), Err(ProviderError::TooManyReleases)));
        assert_eq!(calls.lock().unwrap().len(), 11);
    }

    #[test]
    fn transport_does_not_follow_redirect_or_send_key_to_redirect_target() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::time::Instant;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let secure_client = build_client(true).unwrap();
        assert!(matches!(
            request_http(
                &secure_client,
                &format!("http://{address}"),
                "/v1/mods/search",
                &[],
                "test-secret"
            ),
            Err(ProviderError::Network)
        ));
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut request = Vec::new();
            let mut buffer = [0; 1024];
            while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                let count = stream.read(&mut buffer).unwrap();
                assert_ne!(count, 0);
                request.extend_from_slice(&buffer[..count]);
            }
            stream.write_all(format!("HTTP/1.1 302 Found\r\nLocation: http://{address}/target\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes()).unwrap();
            listener.set_nonblocking(true).unwrap();
            let until = Instant::now() + Duration::from_millis(250);
            while Instant::now() < until {
                if listener.accept().is_ok() {
                    return (request, true);
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            (request, false)
        });
        // HTTP is enabled only for this loopback test; production always passes true.
        let client = build_client(false).unwrap();
        let error = request_http(
            &client,
            &format!("http://{address}"),
            "/v1/mods/search",
            &[("searchFilter", "a & b")],
            "test-secret",
        )
        .unwrap_err();
        assert!(matches!(error, ProviderError::HttpStatus(302)));
        assert!(!error.to_string().contains("test-secret"));
        let (request, followed) = server.join().unwrap();
        let request = String::from_utf8(request).unwrap().to_ascii_lowercase();
        assert!(request.contains("x-api-key: test-secret"));
        assert!(request.contains("searchfilter=a+%26+b"));
        assert!(!followed);
    }
}
