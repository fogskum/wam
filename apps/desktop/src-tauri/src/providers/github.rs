use std::sync::OnceLock;
use std::io::{self, Read};
use std::path::Path;
use std::time::Duration;

use reqwest::blocking::Client;
use serde::Deserialize;

use super::curseforge::{bounded_body, build_client};
use super::{numeric_version, Provider, ProviderError, RemoteAddon, RemoteRelease, UpdateAsset};

const API_BASE: &str = "https://api.github.com";
const MAX_RESPONSE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_DOWNLOAD_BYTES: u64 = 250 * 1024 * 1024;

trait Transport: Send + Sync {
    fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Vec<u8>, ProviderError>;
}

struct HttpTransport {
    client: OnceLock<Result<Client, ProviderError>>,
}

fn request_http(
    client: &Client,
    base: &str,
    path: &str,
    query: &[(&str, &str)],
) -> Result<Vec<u8>, ProviderError> {
    let response = client
        .get(format!("{base}{path}"))
        .header("User-Agent", "WAM/0.1")
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .query(query)
        .send()
        .map_err(|error| {
            if error.is_timeout() {
                ProviderError::Timeout
            } else {
                ProviderError::Network
            }
        })?;
    let status = response.status().as_u16();
    if !response.status().is_success() {
        return Err(match status {
            429 => ProviderError::RateLimited,
            403 if response
                .headers()
                .get("x-ratelimit-remaining")
                .is_some_and(|value| value == "0")
                || response.headers().contains_key("retry-after") =>
            {
                ProviderError::RateLimited
            }
            401 | 403 => ProviderError::Authentication,
            _ => ProviderError::HttpStatus(status),
        });
    }
    if response
        .content_length()
        .is_some_and(|length| length > MAX_RESPONSE_BYTES)
    {
        return Err(ProviderError::InvalidResponse);
    }
    bounded_body(response)
}

impl Transport for HttpTransport {
    fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Vec<u8>, ProviderError> {
        let client = self
            .client
            .get_or_init(|| build_client(true))
            .as_ref()
            .map_err(|_| ProviderError::Network)?;
        request_http(client, API_BASE, path, query)
    }
}

pub struct GitHub {
    transport: Box<dyn Transport>,
}

impl GitHub {
    pub fn new() -> Self {
        Self {
            transport: Box::new(HttpTransport {
                client: OnceLock::new(),
            }),
        }
    }

    fn request<T: for<'de> Deserialize<'de>>(
        &self,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<T, ProviderError> {
        serde_json::from_slice(&self.transport.get(path, query)?)
            .map_err(|_| ProviderError::InvalidResponse)
    }
}

pub(crate) fn project_id(value: &str) -> Result<String, ProviderError> {
    let value = value.trim();
    let repository = if value.starts_with("https://") {
        let url = reqwest::Url::parse(value).map_err(|_| ProviderError::InvalidId)?;
        if url.host_str() != Some("github.com")
            || !url.username().is_empty()
            || url.password().is_some()
            || url.port().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(ProviderError::InvalidId);
        }
        url.path().trim_matches('/').to_string()
    } else {
        value.to_string()
    };
    let repository = repository.strip_suffix(".git").unwrap_or(&repository);
    let (owner, repo) = repository.split_once('/').ok_or(ProviderError::InvalidId)?;
    if owner.is_empty()
        || owner.len() > 39
        || owner.starts_with('-')
        || owner.ends_with('-')
        || !owner
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        || repo.is_empty()
        || repo.len() > 100
        || matches!(repo, "." | "..")
        || !repo
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    {
        return Err(ProviderError::InvalidId);
    }
    Ok(repository.to_ascii_lowercase())
}

#[derive(Deserialize)]
struct Search {
    items: Vec<Repository>,
    incomplete_results: bool,
}

#[derive(Deserialize)]
struct Repository {
    full_name: String,
    name: String,
    description: Option<String>,
    language: Option<String>,
    #[serde(default)]
    topics: Vec<String>,
}

impl Repository {
    fn relevance(&self) -> u8 {
        let topic = self.topics.iter().any(|topic| {
            matches!(
                topic.as_str(),
                "wow"
                    | "world-of-warcraft"
                    | "worldofwarcraft"
                    | "wow-addon"
                    | "wow-addons"
                    | "wowaddon"
                    | "wowaddons"
                    | "wow-classic"
                    | "wow-retail"
                    | "world-of-warcraft-addon"
            )
        });
        let description = self
            .description
            .as_deref()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let mentions_wow = description.contains("world of warcraft")
            || description
                .split(|c: char| !c.is_ascii_alphanumeric())
                .any(|word| word == "wow")
            || self.name.to_ascii_lowercase().starts_with("wow");
        4 * u8::from(topic)
            + 2 * u8::from(mentions_wow)
            + u8::from(self.language.as_deref() == Some("Lua"))
    }
}

#[derive(Deserialize)]
struct Tree {
    tree: Vec<TreeEntry>,
}

#[derive(Deserialize)]
struct TreeEntry {
    path: String,
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Deserialize)]
struct Release {
    id: u64,
    name: Option<String>,
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    #[serde(default)]
    id: u64,
    #[serde(default)]
    size: u64,
    name: String,
    state: String,
}

impl Asset {
    fn zip(&self) -> bool {
        self.state == "uploaded" && self.name.to_ascii_lowercase().ends_with(".zip")
    }

    fn downloadable(&self) -> bool {
        self.zip() && self.id > 0 && self.size > 0 && self.size <= MAX_DOWNLOAD_BYTES
    }
}

fn download_host_allowed(url: &reqwest::Url) -> bool {
    url.scheme() == "https" && url.username().is_empty() && url.password().is_none()
        && url.port().is_none() && matches!(url.host_str(), Some("api.github.com" | "github.com" | "release-assets.githubusercontent.com" | "objects.githubusercontent.com"))
}

fn asset_download_url(project: &str, tag: &str, asset: &str) -> Result<reqwest::Url, ProviderError> {
    let (owner, repo) = project.split_once('/').ok_or(ProviderError::InvalidId)?;
    let mut url = reqwest::Url::parse("https://github.com").map_err(|_| ProviderError::InvalidId)?;
    url.path_segments_mut().map_err(|_| ProviderError::InvalidId)?
        .extend([owner, repo, "releases", "download", tag, asset]);
    Ok(url)
}

fn download_zip(project: &str, tag: &str, asset: &Asset, destination: &Path) -> Result<(), ProviderError> {
    let client = Client::builder()
        .https_only(true)
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(180))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() < 5 && download_host_allowed(attempt.url()) {
                attempt.follow()
            } else {
                attempt.error("unexpected download redirect")
            }
        }))
        .build().map_err(|_| ProviderError::DownloadFailed)?;
    let response = client.get(asset_download_url(project, tag, &asset.name)?)
        .header("User-Agent", "WAM/0.1")
        .header("Accept", "application/octet-stream")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .send().map_err(|_| ProviderError::DownloadFailed)?;
    if !response.status().is_success() {
        return Err(ProviderError::HttpStatus(response.status().as_u16()));
    }
    if response.content_length().is_some_and(|length| length != asset.size) {
        return Err(ProviderError::DownloadFailed);
    }
    let mut output = std::fs::OpenOptions::new().write(true).create_new(true).open(destination)
        .map_err(|_| ProviderError::DownloadFailed)?;
    let bytes = io::copy(&mut response.take(asset.size + 1), &mut output)
        .map_err(|_| ProviderError::DownloadFailed)?;
    if bytes != asset.size { return Err(ProviderError::DownloadFailed); }
    output.sync_all().map_err(|_| ProviderError::DownloadFailed)?;
    Ok(())
}

impl Release {
    fn asset_flavors(&self, asset: &Asset) -> Vec<super::GameFlavor> {
        let flavors = super::flavor::named_flavors(&asset.name);
        if !flavors.is_empty() { return flavors; }
        self.name.as_deref().map(super::flavor::named_flavors).unwrap_or_default()
    }

    fn into_remote(self) -> Result<RemoteRelease, ProviderError> {
        if self.id == 0 || self.tag_name.trim().is_empty() || self.draft {
            return Err(ProviderError::InvalidResponse);
        }
        let archive = self.assets.iter().find(|asset| asset.zip());
        let asset_flavors: Vec<_> = self.assets.iter().filter(|asset| asset.zip())
            .map(|asset| self.asset_flavors(asset)).collect();
        let compatible_flavors = if asset_flavors.is_empty() {
            self.name.as_deref().map(super::flavor::named_flavors).unwrap_or_default()
        } else if asset_flavors.iter().any(Vec::is_empty) {
            Vec::new()
        } else {
            asset_flavors.into_iter().flatten().collect::<std::collections::BTreeSet<_>>().into_iter().collect()
        };
        let github_version = if self.prerelease { None } else { numeric_version(&self.tag_name) };
        let update_assets = if github_version.is_some() {
            self.assets.iter().filter(|asset| asset.downloadable()).map(|asset| UpdateAsset {
                id: asset.id.to_string(), name: asset.name.clone(), compatible_flavors: self.asset_flavors(asset),
            }).collect()
        } else { Vec::new() };
        Ok(RemoteRelease {
            id: self.id.to_string(),
            display_name: self
                .name
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| self.tag_name.clone()),
            file_name: archive.map(|asset| asset.name.clone()).unwrap_or_default(),
            release_type: if self.prerelease { "beta" } else { "release" }.into(),
            game_versions: Vec::new(),
            compatible_flavors,
            available: archive.is_some(),
            tag_name: Some(self.tag_name),
            github_version,
            curseforge_version: None,
            update_assets,
        })
    }
}

impl Provider for GitHub {
    fn id(&self) -> &'static str {
        "github"
    }

    fn search(&self, query: &str) -> Result<Vec<RemoteAddon>, ProviderError> {
        let mut candidates = Vec::new();
        let mut seen = std::collections::HashSet::new();
        // Keep the original query for non-Lua projects and explicit qualifiers.
        let mut queries = vec![query.to_owned()];
        if !query.to_ascii_lowercase().contains("language:") {
            queries.push(format!("{query} language:Lua"));
        }
        for q in queries {
            let response: Search =
                self.request("/search/repositories", &[("q", &q), ("per_page", "50")])?;
            if response.incomplete_results || response.items.len() > 50 {
                return Err(ProviderError::InvalidResponse);
            }
            for repo in response.items {
                let id = project_id(&repo.full_name).map_err(|_| ProviderError::InvalidResponse)?;
                if seen.insert(id.clone()) {
                    candidates.push((
                        repo.relevance(),
                        RemoteAddon {
                            provider: self.id().into(),
                            website_url: Some(format!("https://github.com/{id}")),
                            id,
                            name: repo.name,
                            summary: repo.description.unwrap_or_default(),
                        },
                    ));
                }
            }
        }
        // Stable sorts retain GitHub's ordering for equally strong matches.
        candidates.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        // Limit anonymous API usage to three trees and three release lists.
        for (score, addon) in candidates.iter_mut().take(3) {
            let tree = self.request::<Tree>(
                &format!("/repos/{}/git/trees/HEAD", addon.id),
                &[("recursive", "1")],
            );
            match tree {
                Ok(tree)
                    if tree.tree.iter().any(|entry| {
                        entry.kind == "blob" && entry.path.to_ascii_lowercase().ends_with(".toc")
                    }) =>
                {
                    *score += 16
                }
                Err(
                    ProviderError::RateLimited
                    | ProviderError::Network
                    | ProviderError::Timeout
                    | ProviderError::Authentication,
                ) => break,
                _ => {}
            }
            // A ZIP alone is not evidence that an unrelated project is a WoW add-on.
            if *score == 0 {
                continue;
            }
            match self.releases(&addon.id) {
                Ok(releases) if releases.iter().any(|release| release.available) => *score += 8,
                Err(
                    ProviderError::RateLimited
                    | ProviderError::Network
                    | ProviderError::Timeout
                    | ProviderError::Authentication,
                ) => break,
                _ => {}
            }
        }
        candidates.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        Ok(candidates
            .into_iter()
            .filter(|(score, _)| *score > 0)
            .take(50)
            .map(|(_, addon)| addon)
            .collect())
    }

    fn download_update(&self, addon_id: &str, release_id: &str, asset_id: &str, flavor: super::GameFlavor, destination: &Path) -> Result<RemoteRelease, ProviderError> {
        let project = project_id(addon_id)?;
        let release_id: u64 = release_id.parse().map_err(|_| ProviderError::InvalidId)?;
        let asset_id: u64 = asset_id.parse().map_err(|_| ProviderError::InvalidId)?;
        let release: Release = self.request(&format!("/repos/{project}/releases/{release_id}"), &[])?;
        if release.id != release_id || release.draft || release.prerelease || numeric_version(&release.tag_name).is_none() {
            return Err(ProviderError::InvalidUpdate);
        }
        let asset = release.assets.iter().find(|asset| asset.id == asset_id && asset.downloadable())
            .ok_or(ProviderError::InvalidUpdate)?;
        if !super::flavor::permits(&release.asset_flavors(asset), flavor) { return Err(ProviderError::IncompatibleFlavor); }
        download_zip(&project, &release.tag_name, asset, destination)?;
        release.into_remote()
    }

    fn latest(&self, addon_id: &str) -> Result<Option<RemoteRelease>, ProviderError> {
        let id = project_id(addon_id)?;
        let release: Release = match self.request(&format!("/repos/{id}/releases/latest"), &[]) {
            Err(ProviderError::HttpStatus(404)) => return Ok(None),
            result => result?,
        };
        if release.prerelease {
            return Err(ProviderError::InvalidResponse);
        }
        Ok(Some(release.into_remote()?))
    }

    fn releases(&self, addon_id: &str) -> Result<Vec<RemoteRelease>, ProviderError> {
        let id = project_id(addon_id)?;
        let releases: Vec<Release> =
            self.request(&format!("/repos/{id}/releases"), &[("per_page", "50")])?;
        if releases.len() > 50 {
            return Err(ProviderError::InvalidResponse);
        }
        releases
            .into_iter()
            .filter(|release| !release.draft)
            .map(Release::into_remote)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    struct Fake(Mutex<VecDeque<Result<Vec<u8>, ProviderError>>>);
    impl Transport for Fake {
        fn get(&self, _: &str, _: &[(&str, &str)]) -> Result<Vec<u8>, ProviderError> {
            self.0.lock().unwrap().pop_front().unwrap()
        }
    }
    fn provider(responses: Vec<Result<Vec<u8>, ProviderError>>) -> GitHub {
        GitHub {
            transport: Box::new(Fake(Mutex::new(responses.into()))),
        }
    }
    #[test]
    fn release_tags_and_uploaded_zip_assets_drive_update_metadata() {
        let release: Release = serde_json::from_str(r#"{"id":1,"name":"Raid release","tag_name":"v1.10","draft":false,"prerelease":false,"assets":[{"id":2,"size":100,"name":"retail.zip","state":"uploaded"},{"id":3,"size":100,"name":"classic.zip","state":"uploaded"},{"id":4,"size":100,"name":"source.tar.gz","state":"uploaded"},{"id":5,"size":100,"name":"draft.zip","state":"new"}]}"#).unwrap();
        let remote = release.into_remote().unwrap();
        assert_eq!(remote.tag_name.as_deref(), Some("v1.10"));
        assert!(remote.github_version.unwrap() > numeric_version("1.9.9").unwrap());
        assert_eq!(remote.update_assets.iter().map(|asset| asset.id.as_str()).collect::<Vec<_>>(), ["2", "3"]);
        assert_eq!(remote.update_assets[0].compatible_flavors, vec![super::super::GameFlavor::Retail]);
        assert!(remote.update_assets[1].compatible_flavors.contains(&super::super::GameFlavor::ClassicEra));
        assert!(!remote.update_assets[1].compatible_flavors.contains(&super::super::GameFlavor::Retail));
        assert_eq!(numeric_version("V1.0"), numeric_version("1.0.0"));
        assert!(numeric_version("v1.0-beta").is_none());
        let url = asset_download_url("owner/example", "v1.10", "release #1.zip").unwrap();
        assert_eq!(url.as_str(), "https://github.com/owner/example/releases/download/v1.10/release%20%231.zip");
        assert!(download_host_allowed(&url));
        assert!(!download_host_allowed(&reqwest::Url::parse("https://github.com.evil.example/a.zip").unwrap()));
        assert!(!download_host_allowed(&reqwest::Url::parse("http://release-assets.githubusercontent.com/a.zip").unwrap()));
    }

    #[test]
    fn validates_repository_references_without_accepting_other_hosts_or_paths() {
        for value in [
            "Owner/Repo",
            "https://github.com/Owner/Repo/",
            "https://github.com/Owner/Repo.git",
        ] {
            assert_eq!(project_id(value).unwrap(), "owner/repo");
        }
        for value in [
            "../repo",
            "a/../b",
            "https://evil.com/a/b",
            "http://github.com/a/b",
            "https://github.com@evil.com/a/b",
            "https://user@github.com/a/b",
            "https://github.com/a/b/issues",
            "https://github.com/a/b?q=x",
            "a/b%2fc",
            "a/.",
        ] {
            assert!(project_id(value).is_err(), "{value}");
        }
    }
    #[test]
    fn flavor_check_skips_newer_github_release_for_another_client() {
        let retail = r#"{"id":2,"name":null,"tag_name":"v2","draft":false,"prerelease":false,"assets":[{"id":2,"name":"addon-retail.zip","state":"uploaded","size":100}]}"#;
        let classic = r#"{"id":1,"name":null,"tag_name":"v1","draft":false,"prerelease":false,"assets":[{"id":1,"name":"addon-vanilla.zip","state":"uploaded","size":100}]}"#;
        let p = provider(vec![Ok(retail.as_bytes().to_vec()), Ok(format!("[{retail},{classic}]").into_bytes())]);
        let release = p.latest_for_flavor("owner/repo", super::super::GameFlavor::ClassicEra).unwrap().unwrap();
        assert_eq!(release.id, "1");
        assert_eq!(release.compatible_flavors, vec![super::super::GameFlavor::ClassicEra]);
    }

    #[test]
    fn normalizes_search_releases_and_distinguishes_absence_from_errors() {
        let release = br#"{"id":1,"name":null,"tag_name":"v2","draft":false,"prerelease":false,"assets":[{"name":"addon.zip","state":"uploaded"}]}"#.to_vec();
        let p = provider(vec![
            Ok(br#"{"items":[{"full_name":"Owner/Repo","name":"Repo","description":null}],"incomplete_results":false}"#.to_vec()),
            Ok(br#"{"items":[],"incomplete_results":false}"#.to_vec()),
            Ok(br#"{"tree":[{"type":"blob","path":"src/Repo.toc"}]}"#.to_vec()),
            Ok(b"[]".to_vec()),
            Ok(release),
            Err(ProviderError::HttpStatus(404)),
            Err(ProviderError::RateLimited),
            Ok(b"invalid".to_vec()),
        ]);
        assert_eq!(p.search("repo").unwrap()[0].id, "owner/repo");
        let latest = p.latest("owner/repo").unwrap().unwrap();
        assert_eq!(latest.display_name, "v2");
        assert!(latest.available);
        assert!(p.latest("owner/repo").unwrap().is_none());
        assert!(matches!(
            p.latest("owner/repo"),
            Err(ProviderError::RateLimited)
        ));
        assert!(matches!(
            p.latest("owner/repo"),
            Err(ProviderError::InvalidResponse)
        ));
    }

    #[test]
    fn ranks_addon_signals_deduplicates_and_limits_probes() {
        let p = provider(vec![
            Ok(br#"{"incomplete_results":false,"items":[
                {"full_name":"a/unrelated","name":"unrelated"},
                {"full_name":"a/topic","name":"topic","topics":["wow-addon"]},
                {"full_name":"a/plain","name":"plain","language":"Lua"}
            ]}"#.to_vec()),
            Ok(br#"{"incomplete_results":false,"items":[
                {"full_name":"A/PLAIN","name":"plain","language":"Lua"},
                {"full_name":"a/zip","name":"zip","language":"Lua"},
                {"full_name":"a/extra","name":"extra","language":"Lua"}
            ]}"#.to_vec()),
            Ok(br#"{"tree":[{"type":"tree","path":"folder.toc"}]}"#.to_vec()),
            Ok(b"[]".to_vec()),
            Ok(br#"{"tree":[{"type":"blob","path":"sub/Plain.TOC"}]}"#.to_vec()),
            Ok(b"[]".to_vec()),
            Ok(br#"{"tree":[{"type":"blob","path":"Zip.toc"}]}"#.to_vec()),
            Ok(br#"[{"id":1,"tag_name":"v1","draft":false,"prerelease":false,"assets":[{"state":"uploaded","name":"Addon.ZIP"}]}]"#.to_vec()),
        ]);
        let results = p.search("addon").unwrap();
        assert_eq!(
            results
                .iter()
                .map(|addon| addon.name.as_str())
                .collect::<Vec<_>>(),
            ["zip", "plain", "topic", "extra"]
        );
    }

    #[test]
    fn optional_probe_limit_preserves_metadata_matches() {
        let p = provider(vec![
            Ok(br#"{"incomplete_results":false,"items":[{"full_name":"a/b","name":"b","topics":["wow"]}]}"#.to_vec()),
            Err(ProviderError::RateLimited),
        ]);
        assert_eq!(p.search("b language:Lua").unwrap()[0].id, "a/b");
    }

    #[test]
    fn transport_sets_github_headers_and_reports_limits_without_following_redirects() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        for (status, headers, expected) in [
            ("302 Found", "Location: https://example.com/target\r\n", 302),
            ("403 Forbidden", "X-RateLimit-Remaining: 0\r\n", 429),
            ("403 Forbidden", "Retry-After: 60\r\n", 429),
            ("401 Unauthorized", "", 401),
            ("200 OK", "Content-Length: 2097153\r\n", 413),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let response = format!("HTTP/1.1 {status}\r\n{headers}Connection: close\r\n\r\n");
            let server = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                    .unwrap();
                let mut request = Vec::new();
                let mut buffer = [0; 1024];
                while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                    let count = stream.read(&mut buffer).unwrap();
                    assert_ne!(count, 0);
                    request.extend_from_slice(&buffer[..count]);
                }
                stream.write_all(response.as_bytes()).unwrap();
                String::from_utf8(request).unwrap().to_ascii_lowercase()
            });
            let client = build_client(false).unwrap();
            let error = request_http(
                &client,
                &format!("http://{address}"),
                "/search/repositories",
                &[("q", "a & b")],
            )
            .unwrap_err();
            match expected {
                429 => assert!(matches!(error, ProviderError::RateLimited)),
                401 => assert!(matches!(error, ProviderError::Authentication)),
                413 => assert!(matches!(error, ProviderError::InvalidResponse)),
                _ => assert!(matches!(error, ProviderError::HttpStatus(302))),
            }
            let request = server.join().unwrap();
            assert!(request.contains("user-agent: wam/0.1"));
            assert!(request.contains("accept: application/vnd.github+json"));
            assert!(request.contains("q=a+%26+b"));
            assert!(!request.contains("x-api-key"));
        }
    }
}
