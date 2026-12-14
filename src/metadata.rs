//! Best-effort package metadata enrichment (descriptions, homepages,
//! licences, icons, screenshots). Mirrors `pacify/metadata.py`: failures
//! return empty/partial data and never block package operations.
//!
//! Speed improvements over the Python version: icon/screenshot cache hits
//! are checked on disk *before* downloading (Python re-downloaded every
//! time), and JPEG/WebP icons are accepted as well as PNG/GIF.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::model::Package;
use crate::paths;

#[derive(Clone, Debug, Default)]
pub struct Metadata {
    pub description: Option<String>,
    pub homepage: Option<String>,
    pub license: Option<String>,
    pub icon_url: Option<String>,
    pub screenshots: Vec<String>,
}

impl Metadata {
    pub fn is_empty(&self) -> bool {
        self.description.is_none()
            && self.homepage.is_none()
            && self.license.is_none()
            && self.icon_url.is_none()
            && self.screenshots.is_empty()
    }

    fn overlay(&mut self, other: Metadata) {
        if other.description.is_some() {
            self.description = other.description;
        }
        if other.homepage.is_some() {
            self.homepage = other.homepage;
        }
        if other.license.is_some() {
            self.license = other.license;
        }
        if other.icon_url.is_some() {
            self.icon_url = other.icon_url;
        }
        if !other.screenshots.is_empty() {
            self.screenshots = other.screenshots;
        }
    }

    pub fn apply_to(&self, package: &mut Package) {
        if let Some(description) = &self.description {
            if !description.is_empty() {
                package.description = description.clone();
            }
        }
        if self.homepage.is_some() {
            package.homepage = self.homepage.clone();
        }
        if self.license.is_some() {
            package.license = self.license.clone();
        }
        if self.icon_url.is_some() {
            package.icon_url = self.icon_url.clone();
        }
        if !self.screenshots.is_empty() {
            package.screenshots = self.screenshots.clone();
        }
    }
}

struct CacheEntry {
    metadata: Metadata,
    expires: Instant,
}

static CACHE: Mutex<Option<HashMap<String, CacheEntry>>> = Mutex::new(None);

pub fn clear_metadata_cache() {
    if let Ok(mut guard) = CACHE.lock() {
        *guard = None;
    }
}

/// Look up metadata for one package. `platform` is the distribution platform
/// ("linux" enables the local AppStream index, as in Python).
pub fn lookup_metadata(package: &Package, platform: &str) -> Metadata {
    let key = format!(
        "{}\u{0}{}\u{0}{}",
        package.manager.to_lowercase(),
        package.name,
        package.source.clone().unwrap_or_default()
    );
    {
        let mut guard = CACHE.lock().unwrap();
        let cache = guard.get_or_insert_with(HashMap::new);
        if let Some(entry) = cache.get(&key) {
            if entry.expires > Instant::now() {
                return entry.metadata.clone();
            }
        }
    }

    let mut metadata = Metadata::default();
    if platform == "linux" {
        if let Some(local) = appstream_lookup(package) {
            metadata.overlay(local);
        }
    }
    let provider = provider_lookup(package);
    let provider_found = provider.as_ref().map(|m| !m.is_empty()).unwrap_or(false);
    let has_provider = provider.is_some();
    if let Some(remote) = provider {
        metadata.overlay(remote);
    }

    let ttl = if provider_found || (!has_provider && !metadata.is_empty()) {
        Duration::from_secs(24 * 60 * 60)
    } else {
        Duration::from_secs(10 * 60)
    };
    {
        let mut guard = CACHE.lock().unwrap();
        let cache = guard.get_or_insert_with(HashMap::new);
        if cache.len() >= 2000 {
            cache.clear();
        }
        cache.insert(
            key,
            CacheEntry {
                metadata: metadata.clone(),
                expires: Instant::now() + ttl,
            },
        );
    }
    metadata
}

/// Concurrent lookups with a wait budget, like Python's `lookup_many`.
/// Returns metadata by original index for lookups finishing in time.
pub fn lookup_many(packages: &[Package], platform: &str) -> HashMap<usize, Metadata> {
    let deadline = Instant::now() + Duration::from_secs(3);
    let (sender, receiver) = std::sync::mpsc::channel::<(usize, Metadata)>();
    let workers = 8usize;
    let chunks: Vec<Vec<(usize, Package)>> = {
        let mut buckets: Vec<Vec<(usize, Package)>> = (0..workers).map(|_| Vec::new()).collect();
        for (index, package) in packages.iter().enumerate() {
            buckets[index % workers].push((index, package.clone()));
        }
        buckets
    };
    for chunk in chunks {
        if chunk.is_empty() {
            continue;
        }
        let sender = sender.clone();
        let platform = platform.to_string();
        std::thread::spawn(move || {
            for (index, package) in chunk {
                let metadata = lookup_metadata(&package, &platform);
                if sender.send((index, metadata)).is_err() {
                    break;
                }
            }
        });
    }
    drop(sender);
    let mut results = HashMap::new();
    while results.len() < packages.len() {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        match receiver.recv_timeout(remaining) {
            Ok((index, metadata)) => {
                results.insert(index, metadata);
            }
            Err(_) => break,
        }
    }
    results
}

fn identifier(package: &Package) -> &str {
    package.source.as_deref().unwrap_or(&package.name)
}

fn valid_chars(value: &str, extra: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || extra.contains(c))
}

fn provider_lookup(package: &Package) -> Option<Metadata> {
    match package.manager.to_lowercase().as_str() {
        "homebrew" => Some(homebrew(package)),
        "flatpak" => Some(flathub(package)),
        "snap" => Some(snap(package)),
        "chocolatey" => Some(chocolatey(package)),
        "scoop" => Some(scoop(package)),
        "npm" => Some(npm(package)),
        "python 3" | "pypi" => Some(pypi(package)),
        "winget" => Some(winget(package)),
        _ => None,
    }
}

fn json_field<'a>(value: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    value
        .get(key)
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
}

fn homebrew(package: &Package) -> Metadata {
    let token = identifier(package).rsplit('/').next().unwrap_or("");
    if !valid_chars(token, "@+._-") {
        return Metadata::default();
    }
    for kind in ["cask", "formula"] {
        let url = format!(
            "https://formulae.brew.sh/api/{kind}/{}.json",
            paths::url_escape_segment(token)
        );
        if let Some(data) = paths::https_get_json(&url, 2, 2 * 1024 * 1024) {
            return Metadata {
                description: json_field(&data, "desc")
                    .or_else(|| json_field(&data, "name"))
                    .map(|s| s.to_string()),
                homepage: json_field(&data, "homepage").map(|s| s.to_string()),
                license: json_field(&data, "license").map(|s| s.to_string()),
                icon_url: data
                    .get("icon")
                    .and_then(|icon| json_field(icon, "url"))
                    .and_then(cache_icon),
                screenshots: Vec::new(),
            };
        }
    }
    Metadata::default()
}

fn flathub(package: &Package) -> Metadata {
    let app_id = identifier(package);
    if !valid_chars(app_id, "._-") {
        return Metadata::default();
    }
    let url = format!(
        "https://flathub.org/api/v2/appstream/{}",
        paths::url_escape_segment(app_id)
    );
    let Some(data) = paths::https_get_json(&url, 2, 2 * 1024 * 1024) else {
        return Metadata::default();
    };
    let mut screenshots = Vec::new();
    collect_screenshot_urls(data.get("screenshots"), &mut screenshots);
    Metadata {
        description: json_field(&data, "description")
            .or_else(|| json_field(&data, "summary"))
            .map(|s| strip_html(s)),
        homepage: json_field(&data, "homepage")
            .or_else(|| data.get("urls").and_then(|u| json_field(u, "homepage")))
            .map(|s| s.to_string()),
        license: json_field(&data, "project_license")
            .or_else(|| json_field(&data, "license"))
            .map(|s| s.to_string()),
        icon_url: json_field(&data, "icon").and_then(cache_icon),
        screenshots: cache_screenshots(screenshots),
    }
}

fn collect_screenshot_urls(value: Option<&serde_json::Value>, out: &mut Vec<String>) {
    match value {
        Some(serde_json::Value::String(s)) => {
            if s.starts_with("https://") && !out.contains(s) {
                out.push(s.clone());
            }
        }
        Some(serde_json::Value::Array(items)) => {
            for item in items {
                collect_screenshot_urls(Some(item), out);
            }
        }
        Some(serde_json::Value::Object(map)) => {
            for (key, item) in map {
                if key == "url" || key == "image" || key == "images" || key == "sizes" {
                    collect_screenshot_urls(Some(item), out);
                }
            }
        }
        _ => {}
    }
}

fn snap(package: &Package) -> Metadata {
    let name = identifier(package);
    if !valid_chars(name, "+.-") || !name.chars().next().unwrap().is_ascii_alphanumeric() {
        return Metadata::default();
    }
    let url = format!(
        "https://api.snapcraft.io/v2/snaps/info/{}",
        paths::url_escape_segment(name)
    );
    let Some(body) =
        paths::https_get_with_headers(&url, 2, 2 * 1024 * 1024, &[("Snap-Device-Series", "16")])
    else {
        return Metadata::default();
    };
    let Ok(payload) = serde_json::from_slice::<serde_json::Value>(&body) else {
        return Metadata::default();
    };
    let data = payload.get("snap").cloned().unwrap_or(payload);
    let mut icon_url = None;
    let mut screenshots = Vec::new();
    if let Some(media) = data.get("media").and_then(|m| m.as_array()) {
        for item in media {
            match (
                item.get("type").and_then(|t| t.as_str()),
                item.get("url").and_then(|u| u.as_str()),
            ) {
                (Some("icon"), Some(url)) if icon_url.is_none() => {
                    icon_url = cache_icon(url);
                }
                (Some("screenshot"), Some(url)) if url.starts_with("https://") => {
                    screenshots.push(url.to_string());
                }
                _ => {}
            }
        }
    }
    screenshots.truncate(8);
    Metadata {
        description: json_field(&data, "description")
            .or_else(|| json_field(&data, "summary"))
            .map(|s| s.to_string()),
        homepage: json_field(&data, "website").map(|s| s.to_string()),
        license: json_field(&data, "license").map(|s| s.to_string()),
        icon_url,
        screenshots,
    }
}

fn npm(package: &Package) -> Metadata {
    let name = identifier(package);
    let valid = {
        let base = name.strip_prefix('@').map(|rest| {
            rest.split_once('/')
                .map(|(scope, pkg)| valid_chars(scope, "._~-") && valid_chars(pkg, "._~-"))
                .unwrap_or(false)
        });
        base.unwrap_or_else(|| valid_chars(name, "._~-"))
    };
    if !valid {
        return Metadata::default();
    }
    // Scoped names keep @ and / in the registry URL, as in Python.
    let url = format!("https://registry.npmjs.org/{name}");
    let Some(data) = paths::https_get_json(&url, 2, 2 * 1024 * 1024) else {
        return Metadata::default();
    };
    let latest = data
        .get("dist-tags")
        .and_then(|tags| json_field(tags, "latest"))
        .unwrap_or("");
    let version = data
        .get("versions")
        .and_then(|versions| versions.get(latest))
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    Metadata {
        description: json_field(&version, "description")
            .or_else(|| json_field(&data, "description"))
            .map(|s| s.to_string()),
        homepage: json_field(&version, "homepage")
            .or_else(|| json_field(&data, "homepage"))
            .map(|s| s.to_string()),
        license: json_field(&version, "license").map(|s| s.to_string()),
        icon_url: None,
        screenshots: Vec::new(),
    }
}

fn pypi(package: &Package) -> Metadata {
    let name = identifier(package);
    if !valid_chars(name, "._-") {
        return Metadata::default();
    }
    let url = format!(
        "https://pypi.org/pypi/{}/json",
        paths::url_escape_segment(name)
    );
    let Some(data) = paths::https_get_json(&url, 2, 2 * 1024 * 1024) else {
        return Metadata::default();
    };
    let info = data.get("info").cloned().unwrap_or(serde_json::Value::Null);
    let homepage = json_field(&info, "home_page")
        .map(|s| s.to_string())
        .or_else(|| {
            info.get("project_urls")
                .and_then(|urls| urls.as_object())
                .and_then(|urls| urls.values().find_map(|v| v.as_str()))
                .map(|s| s.to_string())
        });
    Metadata {
        description: json_field(&info, "summary").map(|s| s.to_string()),
        homepage,
        license: json_field(&info, "license").map(|s| s.to_string()),
        icon_url: None,
        screenshots: Vec::new(),
    }
}

fn winget(package: &Package) -> Metadata {
    let id = identifier(package);
    if !valid_chars(id, "._+-") || !id.chars().next().unwrap().is_ascii_alphanumeric() {
        return Metadata::default();
    }
    let publisher = id.split('.').next().unwrap_or("");
    let initial = publisher
        .chars()
        .next()
        .map(|c| c.to_lowercase().to_string())
        .unwrap_or_default();
    let listing_url = format!(
        "https://api.github.com/repos/microsoft/winget-pkgs/contents/manifests/{initial}/{publisher}/{id}"
    );
    let Some(body) = paths::https_get_with_headers(
        &listing_url,
        2,
        2 * 1024 * 1024,
        &[("Accept", "application/vnd.github+json")],
    ) else {
        return Metadata::default();
    };
    let Ok(entries) = serde_json::from_slice::<serde_json::Value>(&body) else {
        return Metadata::default();
    };
    let mut versions: Vec<String> = entries
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.get("name").and_then(|n| n.as_str()))
                .filter(|name| {
                    name.chars()
                        .next()
                        .map(|c| c.is_ascii_digit())
                        .unwrap_or(false)
                        && valid_chars(name, ".+_-")
                })
                .map(|s| s.to_string())
                .collect()
        })
        .unwrap_or_default();
    versions.sort();
    let Some(version) = versions.last() else {
        return Metadata::default();
    };
    let base = format!(
        "https://raw.githubusercontent.com/microsoft/winget-pkgs/master/manifests/{initial}/{publisher}/{id}/{version}"
    );
    let mut metadata = Metadata::default();
    if let Some(text) = fetch_text(&format!("{base}/Package.yaml")) {
        metadata.homepage = yaml_field(&text, "PackageUrl");
        metadata.license = yaml_field(&text, "License");
    }
    if let Some(text) = fetch_text(&format!("{base}/locale.en-US.yaml")) {
        metadata.description = yaml_field(&text, "ShortDescription");
    }
    metadata
}

fn fetch_text(url: &str) -> Option<String> {
    paths::https_get(url, 2, 2 * 1024 * 1024)
        .map(|body| String::from_utf8_lossy(&body).into_owned())
}

fn yaml_field(text: &str, key: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim();
        if let Some(value) = line.strip_prefix(&format!("{key}:")) {
            let value = value.trim().trim_matches('"').trim_matches('\'');
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}

fn chocolatey(package: &Package) -> Metadata {
    let name = identifier(package);
    if !valid_chars(name, "._-") || !name.chars().next().unwrap().is_ascii_alphanumeric() {
        return Metadata::default();
    }
    let escaped = name.replace('\'', "''");
    let url = format!(
        "https://community.chocolatey.org/api/v2/Packages()?$filter=Id%20eq%20'{escaped}'&$top=1"
    );
    let Some(text) = fetch_text(&url) else {
        return Metadata::default();
    };
    let capture = |tag: &str| -> Option<String> {
        // Later occurrences overwrite earlier ones, as in Python.
        let mut found = None;
        let mut rest = text.as_str();
        let open = format!("<d:{tag}>");
        let close = format!("</d:{tag}>");
        while let Some(start) = rest.find(&open) {
            let after = &rest[start + open.len()..];
            if let Some(end) = after.find(&close) {
                found = Some(unescape_xml(&after[..end]));
                rest = &after[end + close.len()..];
            } else {
                break;
            }
        }
        found.filter(|s| !s.is_empty())
    };
    Metadata {
        description: capture("Description").or_else(|| capture("Summary")),
        homepage: capture("ProjectUrl"),
        license: None, // LicenseUrl is captured by Python but never returned.
        icon_url: capture("IconUrl").and_then(|url| cache_icon(&url)),
        screenshots: Vec::new(),
    }
}

fn scoop(package: &Package) -> Metadata {
    let id = identifier(package);
    let (bucket, token) = match id.split_once('/') {
        Some((bucket, token)) => (bucket, token),
        None => ("Main", id),
    };
    if !valid_chars(bucket, "._-") || !valid_chars(token, "._-") {
        return Metadata::default();
    }
    let url = format!(
        "https://raw.githubusercontent.com/ScoopInstaller/{bucket}/master/bucket/{token}.json"
    );
    let Some(data) = paths::https_get_json(&url, 2, 2 * 1024 * 1024) else {
        return Metadata::default();
    };
    let license = json_field(&data, "license")
        .map(|s| s.to_string())
        .or_else(|| {
            data.get("license")
                .and_then(|license| json_field(license, "identifier"))
                .map(|s| s.to_string())
        });
    Metadata {
        description: json_field(&data, "description").map(|s| s.to_string()),
        homepage: json_field(&data, "homepage").map(|s| s.to_string()),
        license,
        icon_url: None,
        screenshots: Vec::new(),
    }
}

/// Cache an icon/screenshot image on disk and return a file:// URI.
/// Cache hits skip the network entirely (Python re-downloaded first).
pub fn cache_icon(url: &str) -> Option<String> {
    if !url.starts_with("https://") {
        return None;
    }
    let dir = paths::cache_dir().join("icons");
    let digest = paths::sha256_hex(url.as_bytes());
    for extension in ["png", "gif", "jpg", "webp"] {
        let candidate = dir.join(format!("{digest}.{extension}"));
        if candidate.is_file() {
            return Some(format!("file://{}", candidate.display()));
        }
    }
    let body = paths::https_get(url, 2, 2 * 1024 * 1024)?;
    let extension = image_extension(&body)?;
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(format!("{digest}.{extension}"));
    if !path.exists() {
        std::fs::write(&path, &body).ok()?;
    }
    Some(format!("file://{}", path.display()))
}

fn image_extension(body: &[u8]) -> Option<&'static str> {
    if body.starts_with(&[0x89, b'P', b'N', b'G']) {
        Some("png")
    } else if body.starts_with(b"GIF8") {
        Some("gif")
    } else if body.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("jpg")
    } else if body.len() > 12 && &body[0..4] == b"RIFF" && &body[8..12] == b"WEBP" {
        Some("webp")
    } else {
        None
    }
}

fn cache_screenshots(urls: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    for url in urls {
        if out.len() >= 8 {
            break;
        }
        out.push(cache_icon(&url).unwrap_or(url));
    }
    out
}

pub fn strip_html(text: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in text.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    unescape_xml(out.trim())
}

pub fn unescape_xml(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

// ---- Local AppStream index -------------------------------------------------

struct AppStreamEntry {
    ids: Vec<String>,
    name: String,
    metadata: Metadata,
}

/// O(1) index by lowercased id/pkgname/name. v1.0.0 linearly scanned every
/// entry (allocating a lowercase copy per id) while holding the global
/// lock, serialising all metadata workers behind each lookup.
static APPSTREAM: Mutex<Option<std::sync::Arc<HashMap<String, Metadata>>>> = Mutex::new(None);

fn appstream_index() -> std::sync::Arc<HashMap<String, Metadata>> {
    let mut guard = APPSTREAM.lock().unwrap();
    guard
        .get_or_insert_with(|| {
            let mut map: HashMap<String, Metadata> = HashMap::new();
            for entry in build_appstream_index() {
                for id in &entry.ids {
                    map.entry(id.to_lowercase())
                        .or_insert_with(|| entry.metadata.clone());
                }
                if !entry.name.is_empty() {
                    map.entry(entry.name.to_lowercase())
                        .or_insert_with(|| entry.metadata.clone());
                }
            }
            std::sync::Arc::new(map)
        })
        .clone()
}

fn appstream_lookup(package: &Package) -> Option<Metadata> {
    let index = appstream_index();
    for wanted in [
        package.name.to_lowercase(),
        package.source.clone().unwrap_or_default().to_lowercase(),
        package.name.rsplit('.').next().unwrap_or("").to_lowercase(),
    ] {
        if !wanted.is_empty() {
            if let Some(metadata) = index.get(&wanted) {
                return Some(metadata.clone());
            }
        }
    }
    None
}

fn build_appstream_index() -> Vec<AppStreamEntry> {
    let home = paths::home_dir();
    let roots = [
        PathBuf::from("/usr/share/metainfo"),
        PathBuf::from("/usr/local/share/metainfo"),
        home.join(".local/share/metainfo"),
        PathBuf::from("/var/lib/flatpak/app"),
        PathBuf::from("/var/cache/swcatalog/xml"),
        PathBuf::from("/var/lib/app-info/xmls"),
    ];
    let mut entries = Vec::new();
    let mut checked = 0usize;
    for root in roots {
        let mut stack = vec![root];
        while let Some(dir) = stack.pop() {
            let Ok(read) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in read.flatten() {
                if checked >= 600 {
                    return entries;
                }
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().to_lowercase())
                    .unwrap_or_default();
                if !(name.ends_with(".metainfo.xml")
                    || name.ends_with(".xml")
                    || name.ends_with(".xml.gz"))
                {
                    continue;
                }
                checked += 1;
                if std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0) > 2 * 1024 * 1024 {
                    continue;
                }
                let Ok(text) = std::fs::read_to_string(&path) else {
                    continue; // .xml.gz is skipped in Rust; documented gap.
                };
                entries.extend(parse_appstream(&text));
            }
        }
    }
    entries
}

/// Small AppStream component parser: enough for id/pkgname/name/summary/
/// description/homepage/license/icon/screenshots without a full XML DOM.
fn parse_appstream(text: &str) -> Vec<AppStreamEntry> {
    let media_base = extract_attr(text, "media_baseurl").unwrap_or_default();
    let mut entries = Vec::new();
    for component in split_components(text) {
        let mut ids = Vec::new();
        for tag in ["id", "pkgname"] {
            if let Some(value) = extract_tag(&component, tag) {
                ids.push(value);
            }
        }
        let name = extract_tag(&component, "name").unwrap_or_default();
        if ids.is_empty() && name.is_empty() {
            continue;
        }
        let description = extract_tag(&component, "description")
            .map(|d| strip_html(&d))
            .filter(|d| !d.is_empty())
            .or_else(|| extract_tag(&component, "summary"));
        let homepage = extract_url(&component);
        let license = extract_attr(&component, "license")
            .or_else(|| extract_tag(&component, "project_license"));
        let icon_url = extract_icon(&component, &media_base);
        let mut screenshots = Vec::new();
        for image in extract_all_tags(&component, "image") {
            let url = resolve_media_url(&image, &media_base);
            if url.starts_with("https://") && screenshots.len() < 8 {
                screenshots.push(cache_icon(&url).unwrap_or(url));
            }
        }
        entries.push(AppStreamEntry {
            ids,
            name,
            metadata: Metadata {
                description,
                homepage,
                license,
                icon_url,
                screenshots,
            },
        });
    }
    entries
}

fn split_components(text: &str) -> Vec<String> {
    let mut components = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("<component") {
        let after = &rest[start..];
        if let Some(end) = after.find("</component>") {
            components.push(after[..end + "</component>".len()].to_string());
            rest = &after[end + "</component>".len()..];
        } else {
            break;
        }
    }
    if components.is_empty() && text.contains("<id>") {
        components.push(text.to_string());
    }
    components
}

fn extract_tag(text: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}");
    let start = text.find(&open)?;
    let after_open = &text[start..];
    let content_start = after_open.find('>')? + 1;
    let close = format!("</{tag}>");
    let end = after_open[content_start..].find(&close)?;
    let value = unescape_xml(after_open[content_start..content_start + end].trim());
    if value.is_empty() {
        None
    } else {
        Some(value)
    }
}

fn extract_all_tags(text: &str, tag: &str) -> Vec<String> {
    let mut values = Vec::new();
    let mut rest = text;
    while let Some(value) = extract_tag(rest, tag) {
        values.push(value.clone());
        let close = format!("</{tag}>");
        match rest.find(&close) {
            Some(pos) => rest = &rest[pos + close.len()..],
            None => break,
        }
    }
    values
}

fn extract_attr(text: &str, attr: &str) -> Option<String> {
    let needle = format!("{attr}=\"");
    let start = text.find(&needle)? + needle.len();
    let end = text[start..].find('"')?;
    let value = &text[start..start + end];
    if value.is_empty() {
        None
    } else {
        Some(unescape_xml(value))
    }
}

fn extract_url(component: &str) -> Option<String> {
    let mut rest = component;
    while let Some(start) = rest.find("<url") {
        let after = &rest[start..];
        let Some(tag_end) = after.find('>') else {
            break;
        };
        let tag = &after[..tag_end];
        if tag.contains("type=\"homepage\"") || !tag.contains("type=") {
            if let Some(value) = extract_tag(after, "url") {
                return Some(value);
            }
        }
        rest = &after[tag_end + 1..];
    }
    None
}

fn extract_icon(component: &str, media_base: &str) -> Option<String> {
    let icon = extract_tag(component, "icon")?;
    let path = PathBuf::from(&icon);
    if path.is_file() {
        return Some(format!("file://{}", path.display()));
    }
    let url = resolve_media_url(&icon, media_base);
    if url.starts_with("https://") {
        cache_icon(&url)
    } else {
        None
    }
}

fn resolve_media_url(value: &str, media_base: &str) -> String {
    if value.starts_with("https://") || value.starts_with("http://") {
        value.to_string()
    } else if media_base.is_empty() {
        value.to_string()
    } else {
        format!(
            "{}/{}",
            media_base.trim_end_matches('/'),
            value.trim_start_matches('/')
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_html() {
        assert_eq!(strip_html("<p>Hello &amp; welcome</p>"), "Hello & welcome");
    }

    #[test]
    fn parses_appstream_component() {
        let xml = r#"<components media_baseurl="https://example.com/media">
          <component type="desktop-application">
            <id>org.example.App</id><name>Example</name>
            <summary>An example app</summary>
            <url type="homepage">https://example.com</url>
            <project_license>MIT</project_license>
          </component></components>"#;
        let entries = parse_appstream(xml);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].ids, vec!["org.example.App"]);
        assert_eq!(
            entries[0].metadata.homepage.as_deref(),
            Some("https://example.com")
        );
        assert_eq!(entries[0].metadata.license.as_deref(), Some("MIT"));
    }
}
