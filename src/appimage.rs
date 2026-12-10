//! AppImage catalog search, safe download, and local installation.
//! Mirrors `pacify/appimage.py`, with one speed improvement: the catalog
//! feed is cached on disk (with the in-memory copy) so repeat searches do
//! not re-download it every launch.

use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use ureq::ResponseExt as _;

use crate::model::Package;
use crate::paths;
use crate::runner::{executable, run, CommandError, Result, RunOptions};

const FEED_URL: &str = "https://appimage.github.io/feed.json";
const MAX_FEED_BYTES: usize = 20 * 1024 * 1024;
const MAX_DOWNLOAD_BYTES: u64 = 2 * 1024 * 1024 * 1024;

#[derive(Default)]
pub struct AppImageCatalog {
    items: Mutex<Option<Vec<FeedItem>>>,
}

#[derive(Clone, Deserialize)]
struct FeedItem {
    #[serde(default)]
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    links: Vec<FeedLink>,
}

#[derive(Clone, Deserialize)]
struct FeedLink {
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(default)]
    url: String,
}

impl AppImageCatalog {
    pub fn new() -> Self {
        Self::default()
    }

    fn feed_items(&self) -> Result<Vec<FeedItem>> {
        let mut guard = self.items.lock().unwrap();
        if let Some(items) = &*guard {
            return Ok(items.clone());
        }
        let items = load_feed()
            .map_err(|e| CommandError::new(format!("Could not load the AppImage catalog: {e}")))?;
        *guard = Some(items.clone());
        Ok(items)
    }

    pub fn search(&self, query: &str) -> Result<Vec<Package>> {
        let terms: Vec<String> = query.split_whitespace().map(|t| t.to_lowercase()).collect();
        let mut results = Vec::new();
        for item in self.feed_items()? {
            let haystack = format!("{} {}", item.name, item.description).to_lowercase();
            if terms.iter().all(|term| haystack.contains(term)) {
                let download_url = item
                    .links
                    .iter()
                    .find(|link| link.kind == "Download" && !link.url.is_empty())
                    .map(|link| link.url.clone())
                    .unwrap_or_default();
                let mut package = Package::new("AppImage", item.name.clone())
                    .with_description(item.description.clone());
                package.download_url = Some(download_url);
                results.push(package);
                if results.len() >= 50 {
                    break;
                }
            }
        }
        Ok(results)
    }

    /// Resolve and download the latest GitHub release AppImage for a catalog
    /// item. Returns the temp file path; the caller deletes it after install.
    pub fn download(&self, package: &Package) -> Result<PathBuf> {
        let url = package.download_url.clone().unwrap_or_default();
        let (owner, repo) = parse_github_repo(&url).ok_or_else(|| {
            CommandError::new(format!("Unsupported AppImage download URL: {url}"))
        })?;
        let api = format!("https://api.github.com/repos/{owner}/{repo}/releases/latest");
        let body = paths::https_get_with_headers(
            &api,
            20,
            5 * 1024 * 1024,
            &[("Accept", "application/vnd.github+json")],
        )
        .ok_or_else(|| {
            CommandError::new(format!(
                "Could not query the latest release of {owner}/{repo}"
            ))
        })?;
        let release: serde_json::Value = serde_json::from_slice(&body)
            .map_err(|e| CommandError::new(format!("Invalid GitHub release data: {e}")))?;
        let asset_url = release
            .get("assets")
            .and_then(|a| a.as_array())
            .and_then(|assets| {
                assets.iter().find_map(|asset| {
                    let name = asset.get("name")?.as_str()?;
                    if name.to_lowercase().ends_with(".appimage") {
                        asset
                            .get("browser_download_url")?
                            .as_str()
                            .map(|s| s.to_string())
                    } else {
                        None
                    }
                })
            })
            .ok_or_else(|| {
                CommandError::new(format!(
                    "The latest release of {owner}/{repo} has no AppImage asset."
                ))
            })?;
        download_appimage(&asset_url)
    }
}

fn load_feed() -> std::result::Result<Vec<FeedItem>, String> {
    // Disk cache first (new in the Rust version): the feed changes slowly,
    // and a cached copy makes Discover instant on repeat launches.
    let cache_path = paths::cache_dir().join("appimage-feed.json");
    let fresh_enough = std::fs::metadata(&cache_path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|modified| modified.elapsed().ok())
        .map(|age| age < std::time::Duration::from_secs(24 * 60 * 60))
        .unwrap_or(false);
    if fresh_enough {
        if let Ok(text) = std::fs::read_to_string(&cache_path) {
            if let Ok(items) = parse_feed(&text) {
                return Ok(items);
            }
        }
    }
    match paths::https_get_with_headers(
        FEED_URL,
        20,
        MAX_FEED_BYTES,
        &[("Accept", "application/json")],
    ) {
        Some(body) => {
            let text = String::from_utf8_lossy(&body).into_owned();
            let items = parse_feed(&text)?;
            if let Some(parent) = cache_path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(&cache_path, &text);
            Ok(items)
        }
        None => {
            // Offline: fall back to any cached copy, however old.
            if let Ok(text) = std::fs::read_to_string(&cache_path) {
                if let Ok(items) = parse_feed(&text) {
                    return Ok(items);
                }
            }
            Err("network request failed".to_string())
        }
    }
}

fn parse_feed(text: &str) -> std::result::Result<Vec<FeedItem>, String> {
    #[derive(Deserialize)]
    struct Feed {
        #[serde(default)]
        items: Vec<FeedItem>,
    }
    serde_json::from_str::<Feed>(text)
        .map(|feed| feed.items)
        .map_err(|e| e.to_string())
}

fn parse_github_repo(url: &str) -> Option<(String, String)> {
    let rest = url.strip_prefix("https://github.com/")?;
    let mut parts = rest.split('/');
    let owner = parts.next()?;
    let repo = parts.next()?;
    let valid = |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || ['_', '.', '-'].contains(&c))
    };
    if valid(owner) && valid(repo) {
        Some((owner.to_string(), repo.to_string()))
    } else {
        None
    }
}

fn download_appimage(url: &str) -> Result<PathBuf> {
    if !is_allowed_download_url(url) {
        return Err(CommandError::new(format!(
            "Refusing AppImage download from untrusted URL: {url}"
        )));
    }
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(45)))
        .build();
    let agent: ureq::Agent = config.into();
    let mut response = agent
        .get(url)
        .header("User-Agent", "Pacify/1.0")
        .call()
        .map_err(|e| CommandError::new(format!("AppImage download failed: {e}")))?;
    let final_url = response.get_uri().to_string();
    if !is_allowed_download_url(&final_url) {
        return Err(CommandError::new(format!(
            "Refusing AppImage download redirected to untrusted URL: {final_url}"
        )));
    }
    if let Some(length) = response
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
    {
        if length > MAX_DOWNLOAD_BYTES {
            return Err(CommandError::new("AppImage download is too large."));
        }
    }
    let temp = std::env::temp_dir().join(format!("pacify-{}.AppImage", random_hex(8)));
    let write_result = (|| -> Result<()> {
        let mut file = std::fs::File::create(&temp)
            .map_err(|e| CommandError::new(format!("Could not create temp file: {e}")))?;
        let mut reader = response.body_mut().as_reader();
        let mut total: u64 = 0;
        let mut buffer = vec![0u8; 1024 * 1024];
        loop {
            let read = reader
                .read(&mut buffer)
                .map_err(|e| CommandError::new(format!("AppImage download failed: {e}")))?;
            if read == 0 {
                break;
            }
            total += read as u64;
            if total > MAX_DOWNLOAD_BYTES {
                return Err(CommandError::new("AppImage download is too large."));
            }
            use std::io::Write;
            file.write_all(&buffer[..read])
                .map_err(|e| CommandError::new(format!("Could not save AppImage: {e}")))?;
        }
        Ok(())
    })();
    if let Err(error) = write_result {
        let _ = std::fs::remove_file(&temp);
        return Err(error);
    }
    if !has_elf_magic(&temp) {
        let _ = std::fs::remove_file(&temp);
        return Err(CommandError::new(
            "Downloaded file is not an AppImage (missing ELF header).",
        ));
    }
    set_permissions(&temp, 0o700);
    Ok(temp)
}

fn is_allowed_download_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let host = rest.split('/').next().unwrap_or("");
    matches!(
        host,
        "github.com" | "objects.githubusercontent.com" | "release-assets.githubusercontent.com"
    )
}

pub fn has_elf_magic(path: &Path) -> bool {
    let mut header = [0u8; 4];
    std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut header))
        .map(|_| header == [0x7f, b'E', b'L', b'F'])
        .unwrap_or(false)
}

fn set_permissions(path: &Path, mode: u32) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode));
    }
    #[cfg(not(unix))]
    {
        let _ = (path, mode);
    }
}

pub fn random_hex(bytes: usize) -> String {
    // UUID-style randomness from time, pid and a counter; only used for
    // collision-avoiding file names, never for security decisions.
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let mut state = nanos
        ^ (std::process::id() as u64).rotate_left(32)
        ^ COUNTER.fetch_add(0x9e3779b97f4a7c15, Ordering::Relaxed);
    let mut out = String::new();
    while out.len() < bytes * 2 {
        // xorshift64*
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        let value = state.wrapping_mul(0x2545f4914f6cdd1d);
        out.push_str(&format!("{value:016x}"));
    }
    out.truncate(bytes * 2);
    out
}

#[derive(Clone, Serialize, Deserialize)]
struct ManifestRecord {
    id: String,
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    version: String,
    file: String,
    desktop: String,
}

pub struct AppImageStore {
    binaries: PathBuf,
    manifest: PathBuf,
    applications: PathBuf,
}

impl AppImageStore {
    pub fn new() -> Self {
        let home = paths::home_dir();
        Self {
            binaries: home.join(".local/opt/pacify/appimages"),
            manifest: paths::data_dir().join("appimages.json"),
            applications: home.join(".local/share/applications"),
        }
    }

    fn load_manifest(&self) -> Result<Vec<ManifestRecord>> {
        match std::fs::read_to_string(&self.manifest) {
            Ok(text) => {
                let value: serde_json::Value = serde_json::from_str(&text)
                    .map_err(|e| CommandError::new(format!("AppImage manifest is invalid: {e}")))?;
                let list = value.as_array().ok_or_else(|| {
                    CommandError::new("AppImage manifest is invalid: expected a list.")
                })?;
                Ok(list
                    .iter()
                    .filter_map(|item| serde_json::from_value(item.clone()).ok())
                    .collect())
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(CommandError::new(format!(
                "Could not read AppImage manifest: {e}"
            ))),
        }
    }

    fn save_manifest(&self, records: &[ManifestRecord]) -> Result<()> {
        if let Some(parent) = self.manifest.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| CommandError::new(format!("Could not create data directory: {e}")))?;
        }
        let temporary = self
            .manifest
            .with_file_name(format!("appimages.{}.tmp", random_hex(6)));
        let text = serde_json::to_string_pretty(records).unwrap_or_default() + "\n";
        std::fs::write(&temporary, text)
            .map_err(|e| CommandError::new(format!("Could not write AppImage manifest: {e}")))?;
        std::fs::rename(&temporary, &self.manifest)
            .map_err(|e| CommandError::new(format!("Could not save AppImage manifest: {e}")))?;
        Ok(())
    }

    pub fn install_file(&self, source: &Path, description: &str, version: &str) -> Result<Package> {
        let resolved = source
            .canonicalize()
            .map_err(|e| CommandError::new(format!("AppImage file not found: {e}")))?;
        if !resolved.is_file() || !has_elf_magic(&resolved) {
            return Err(CommandError::new(
                "That file is not an AppImage (missing ELF header).",
            ));
        }
        std::fs::create_dir_all(&self.binaries)
            .and_then(|_| std::fs::create_dir_all(&self.applications))
            .map_err(|e| CommandError::new(format!("Could not create directories: {e}")))?;

        let stem = resolved
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "appimage".to_string());
        let id = format!("{}-{}", slugify_id(&stem), &random_hex(4)[..8]);
        let destination = self.binaries.join(format!("{id}.AppImage"));
        let desktop = self.applications.join(format!("pacify-{id}.desktop"));

        let install = || -> Result<Package> {
            std::fs::copy(&resolved, &destination)
                .map_err(|e| CommandError::new(format!("Could not install AppImage: {e}")))?;
            set_permissions(&destination, 0o755);
            let comment = if description.is_empty() {
                stem.clone()
            } else {
                description.to_string()
            };
            let desktop_text = format!(
                "[Desktop Entry]\nType=Application\nName={}\nComment={}\nExec=\"{}\"\nIcon=application-x-executable\nTerminal=false\nCategories=Utility;\n",
                escape_desktop_value(&stem),
                escape_desktop_value(&comment),
                escape_desktop_exec(&destination.to_string_lossy()),
            );
            std::fs::write(&desktop, desktop_text).map_err(|e| {
                CommandError::new(format!("Could not register AppImage in the app menu: {e}"))
            })?;
            let mut records = self.load_manifest()?;
            records.retain(|record| record.id != id);
            records.push(ManifestRecord {
                id: id.clone(),
                name: stem.clone(),
                description: description.to_string(),
                version: version.to_string(),
                file: destination.to_string_lossy().into_owned(),
                desktop: desktop.to_string_lossy().into_owned(),
            });
            self.save_manifest(&records)?;
            Ok(Package::new("AppImage", id.clone())
                .with_description(description.to_string())
                .with_version(version.to_string())
                .installed(true))
        };
        match install() {
            Ok(package) => Ok(package),
            Err(error) => {
                let _ = std::fs::remove_file(&destination);
                let _ = std::fs::remove_file(&desktop);
                Err(error)
            }
        }
    }

    pub fn list(&self) -> Result<Vec<Package>> {
        let mut packages = Vec::new();
        for record in self.load_manifest()? {
            let file = PathBuf::from(&record.file);
            if let Ok(resolved) = file.canonicalize() {
                if resolved.is_file()
                    && resolved.parent() == self.binaries.canonicalize().ok().as_deref()
                {
                    packages.push(
                        Package::new("AppImage", record.id.clone())
                            .with_description(record.description.clone())
                            .with_version(record.version.clone())
                            .installed(true),
                    );
                }
            }
        }
        Ok(packages)
    }

    pub fn remove(&self, identifier: &str) -> Result<()> {
        let records = self.load_manifest()?;
        let Some(record) = records.iter().find(|r| r.id == identifier) else {
            return Err(CommandError::new(format!(
                "No installed AppImage with id {identifier}."
            )));
        };
        remove_if_inside(Path::new(&record.file), &self.binaries);
        remove_if_inside(Path::new(&record.desktop), &self.applications);
        let remaining: Vec<ManifestRecord> =
            records.into_iter().filter(|r| r.id != identifier).collect();
        self.save_manifest(&remaining)
    }

    pub fn update(&self, identifier: &str) -> Result<crate::runner::Output> {
        if executable("AppImageUpdate").is_none() {
            return Err(CommandError::new("AppImageUpdate is not installed."));
        }
        let records = self.load_manifest()?;
        let Some(record) = records.iter().find(|r| r.id == identifier) else {
            return Err(CommandError::new(format!(
                "No installed AppImage with id {identifier}."
            )));
        };
        let file = PathBuf::from(&record.file);
        let resolved = file
            .canonicalize()
            .map_err(|_| CommandError::new("Installed AppImage file is missing."))?;
        if !resolved.is_file() || resolved.parent() != self.binaries.canonicalize().ok().as_deref()
        {
            return Err(CommandError::new(
                "Installed AppImage file is missing or outside the Pacify folder.",
            ));
        }
        run(
            &[
                "AppImageUpdate".to_string(),
                resolved.to_string_lossy().into_owned(),
            ],
            &RunOptions::new().timeout(1800),
        )
    }

    pub fn updater_available(&self) -> bool {
        executable("AppImageUpdate").is_some()
    }
}

fn remove_if_inside(path: &Path, directory: &Path) {
    if let (Ok(resolved), Ok(dir)) = (path.canonicalize(), directory.canonicalize()) {
        if resolved.parent() == Some(dir.as_path()) {
            let _ = std::fs::remove_file(&resolved);
        }
    }
}

fn slugify_id(stem: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for c in stem.chars() {
        if c.is_ascii_alphanumeric() || ['.', '_', '-'].contains(&c) {
            out.push(c);
            last_dash = c == '-';
        } else if !last_dash {
            out.push('-');
            last_dash = true;
        }
    }
    let trimmed = out.trim_matches(|c| c == '-' || c == '.');
    let truncated: String = trimmed.chars().take(48).collect();
    if truncated.is_empty() {
        "appimage".to_string()
    } else {
        truncated
    }
}

fn escape_desktop_value(value: &str) -> String {
    value.replace(['\n', '\r'], " ").replace('%', "%%")
}

fn escape_desktop_exec(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_github_repos() {
        assert_eq!(
            parse_github_repo("https://github.com/owner/repo/releases"),
            Some(("owner".into(), "repo".into()))
        );
        assert_eq!(parse_github_repo("https://example.com/owner/repo"), None);
        assert_eq!(parse_github_repo("https://github.com/own er/repo"), None);
    }

    #[test]
    fn slugifies_ids() {
        assert_eq!(slugify_id("Firefox Browser"), "Firefox-Browser");
        assert_eq!(slugify_id("!!!"), "appimage");
    }

    #[test]
    fn download_hosts_are_restricted() {
        assert!(is_allowed_download_url("https://github.com/a/b"));
        assert!(!is_allowed_download_url("https://evil.example/a"));
        assert!(!is_allowed_download_url("http://github.com/a/b"));
    }
}
