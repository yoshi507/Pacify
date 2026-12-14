//! Package-manager adapters. One trait, argv-only command execution, the
//! same manager set and command lines as the Python version
//! (`pacify/managers/*`), plus the catalogue-driven generic adapter.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use crate::appimage::{AppImageCatalog, AppImageStore};
use crate::catalog::{self, Definition};
use crate::distro::Distribution;
use crate::model::{Package, Update};
use crate::paths;
use crate::runner::{executable, run, CommandError, Output, Result, RunOptions};

pub trait PackageManager: Send + Sync {
    fn name(&self) -> &str;
    fn command(&self) -> &str;
    fn compatible(&self) -> bool;
    fn available(&self) -> bool {
        self.compatible() && executable(self.command()).is_some()
    }
    fn ready(&self) -> bool {
        self.available()
    }
    fn search(&self, query: &str) -> Result<Vec<Package>>;
    fn installed(&self) -> Result<Vec<Package>>;
    fn updates(&self) -> Result<Vec<Update>>;
    fn install(&self, name: &str) -> Result<Output> {
        self.change("install", name)
    }
    fn install_search_result(&self, package: &Package) -> Result<Output> {
        self.install(&package.name)
    }
    fn package_identifier(&self, package: &Package) -> String {
        package.name.clone()
    }
    fn update_package(&self, name: &str) -> Result<Output> {
        self.install(name)
    }
    fn remove(&self, name: &str) -> Result<Output> {
        self.change("remove", name)
    }
    fn change(&self, action: &str, name: &str) -> Result<Output>;
    fn update_all(&self) -> Result<Output> {
        Err(CommandError::new(format!(
            "{} does not support bulk upgrades",
            self.name()
        )))
    }
    /// AppImage only: whether AppImageUpdate is present.
    fn updater_available(&self) -> bool {
        false
    }
    /// AppImage only: install a catalog search result.
    fn install_catalog_item(&self, package: &Package) -> Result<Output> {
        self.install_search_result(package)
    }
}

pub type Manager = Arc<dyn PackageManager>;

pub struct Base {
    pub name: &'static str,
    pub command: &'static str,
    pub families: &'static [&'static str],
    pub universal: bool,
    pub platforms: &'static [&'static str],
    pub distribution: Distribution,
}

impl Base {
    fn compatible(&self) -> bool {
        if !self
            .platforms
            .contains(&self.distribution.platform.as_str())
        {
            return false;
        }
        self.universal || self.distribution.matches(self.families)
    }
}

pub fn valid_package_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphanumeric() => {}
        _ => return false,
    }
    name.chars()
        .all(|c| c.is_ascii_alphanumeric() || ['+', '.', '_', ':', '-'].contains(&c))
}

pub fn check_package_name(name: &str) -> Result<()> {
    if valid_package_name(name) {
        Ok(())
    } else {
        Err(CommandError::new(format!("Invalid package name: {name:?}")))
    }
}

fn argv(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|s| s.to_string()).collect()
}

fn dash_packages(manager: &str, text: &str) -> Vec<Package> {
    text.lines()
        .filter_map(|line| line.split_once(" - "))
        .filter(|(name, _)| !name.trim().is_empty())
        .map(|(name, description)| {
            Package::new(manager, name.trim()).with_description(description.trim())
        })
        .collect()
}

fn split_name_version(value: &str) -> (String, String) {
    // name-version where version starts with a digit (apk/xbps style).
    let bytes = value.as_bytes();
    for i in 1..bytes.len() {
        if bytes[i] == b'-'
            && bytes
                .get(i + 1)
                .map(|b| b.is_ascii_digit())
                .unwrap_or(false)
        {
            // Python regex is non-greedy: first such split wins.
            return (value[..i].to_string(), value[i + 1..].to_string());
        }
    }
    (value.to_string(), String::new())
}

macro_rules! simple_manager {
    ($struct_name:ident, $name:expr, $command:expr, $families:expr, $universal:expr, $platforms:expr) => {
        pub struct $struct_name {
            base: Base,
        }
        impl $struct_name {
            pub fn new(distribution: Distribution) -> Self {
                Self {
                    base: Base {
                        name: $name,
                        command: $command,
                        families: $families,
                        universal: $universal,
                        platforms: $platforms,
                        distribution,
                    },
                }
            }
        }
    };
}

macro_rules! base_methods {
    () => {
        fn name(&self) -> &str {
            self.base.name
        }
        fn command(&self) -> &str {
            self.base.command
        }
        fn compatible(&self) -> bool {
            self.base.compatible()
        }
    };
}

// ---- APT -------------------------------------------------------------------

simple_manager!(
    AptManager,
    "APT",
    "apt-cache",
    &["debian", "ubuntu", "linuxmint", "pop", "elementary", "kali"],
    false,
    &["linux"]
);

impl AptManager {
    /// One batched `apt-cache policy pkg1 pkg2 ...` call for every search
    /// result (v1.0.0 spawned up to 50 parallel policy processes).
    fn versions(&self, names: &[String]) -> HashMap<String, String> {
        let mut command = argv(&["apt-cache", "policy", "--"]);
        command.extend(names.iter().cloned());
        let Ok(result) = run(&command, &RunOptions::new().check(false)) else {
            return HashMap::new();
        };
        parse_apt_policy(&result.stdout)
    }
}

/// Parse multi-package `apt-cache policy` output:
/// ```text
/// firefox:
///   Installed: (none)
///   Candidate: 140.0
/// ```
pub fn parse_apt_policy(text: &str) -> HashMap<String, String> {
    let mut versions = HashMap::new();
    let mut current: Option<String> = None;
    for line in text.lines() {
        if !line.starts_with(char::is_whitespace) {
            current = line.trim().strip_suffix(':').map(|s| s.trim().to_string());
        } else if let (Some(name), Some((_, value))) =
            (&current, line.trim().split_once("Candidate:"))
        {
            let value = value.trim();
            if value != "(none)" && !value.is_empty() {
                versions.insert(name.clone(), value.to_string());
            }
        }
    }
    versions
}

impl PackageManager for AptManager {
    base_methods!();

    fn search(&self, query: &str) -> Result<Vec<Package>> {
        let result = run(
            &argv(&["apt-cache", "search", "--", query]),
            &RunOptions::new(),
        )?;
        let mut packages = dash_packages(self.name(), &result.stdout);
        packages.truncate(50);
        let names: Vec<String> = packages.iter().map(|p| p.name.clone()).collect();
        let versions = self.versions(&names);
        for package in packages.iter_mut() {
            if let Some(version) = versions.get(&package.name) {
                package.version = version.clone();
            }
        }
        Ok(packages)
    }

    fn installed(&self) -> Result<Vec<Package>> {
        let result = run(
            &argv(&[
                "dpkg-query",
                "-W",
                "-f=${binary:Package}\\t${Version}\\t${binary:Summary}\\n",
            ]),
            &RunOptions::new(),
        )?;
        Ok(result
            .stdout
            .lines()
            .filter_map(|line| {
                let fields: Vec<&str> = line.split('\t').collect();
                if fields.len() >= 2 {
                    Some(
                        Package::new(self.name(), fields[0])
                            .with_description(fields.get(2).copied().unwrap_or(""))
                            .with_version(fields[1])
                            .installed(true),
                    )
                } else {
                    None
                }
            })
            .collect())
    }

    fn updates(&self) -> Result<Vec<Update>> {
        let result = run(&argv(&["apt", "list", "--upgradable"]), &RunOptions::new())?;
        Ok(result
            .stdout
            .lines()
            .filter_map(|line| {
                let fields: Vec<&str> = line.split_whitespace().collect();
                if fields.len() >= 2 && fields[0].contains('/') {
                    Some(Update::new(
                        self.name(),
                        fields[0].split('/').next().unwrap_or(""),
                        "",
                        fields[1],
                    ))
                } else {
                    None
                }
            })
            .collect())
    }

    fn change(&self, action: &str, name: &str) -> Result<Output> {
        check_package_name(name)?;
        let operation = if action == "install" {
            "install"
        } else {
            "remove"
        };
        run(
            &argv(&["apt-get", operation, "-y", "--", name]),
            &RunOptions::new().timeout(1800).privileged(),
        )
    }

    fn update_package(&self, name: &str) -> Result<Output> {
        check_package_name(name)?;
        run(
            &argv(&["apt-get", "install", "--only-upgrade", "-y", "--", name]),
            &RunOptions::new().timeout(1800).privileged(),
        )
    }

    fn update_all(&self) -> Result<Output> {
        run(
            &argv(&["apt-get", "update"]),
            &RunOptions::new().timeout(1800).privileged(),
        )?;
        run(
            &argv(&["apt-get", "upgrade", "-y"]),
            &RunOptions::new().timeout(3600).privileged(),
        )
    }
}

// ---- Pacman ----------------------------------------------------------------

simple_manager!(
    PacmanManager,
    "Pacman",
    "pacman",
    &["arch", "manjaro", "endeavouros", "garuda"],
    false,
    &["linux"]
);

impl PackageManager for PacmanManager {
    base_methods!();

    fn search(&self, query: &str) -> Result<Vec<Package>> {
        let result = run(
            &argv(&["pacman", "-Ss", "--", query]),
            &RunOptions::new().check(false),
        )?;
        if !matches!(result.returncode, 0 | 1) {
            return Err(CommandError::new(if result.stderr.trim().is_empty() {
                "pacman search failed".to_string()
            } else {
                result.stderr.trim().to_string()
            }));
        }
        if result.returncode == 1 && !result.stderr.trim().is_empty() {
            return Err(CommandError::new(result.stderr.trim().to_string()));
        }
        let mut packages: Vec<Package> = Vec::new();
        let mut awaiting_description = false;
        for line in result.stdout.lines() {
            let fields: Vec<&str> = line.split_whitespace().collect();
            if fields.len() >= 2
                && fields[0].contains('/')
                && !line.starts_with(char::is_whitespace)
            {
                let name = fields[0].split_once('/').map(|(_, n)| n).unwrap_or("");
                if !name.is_empty() {
                    packages.push(Package::new(self.name(), name).with_version(fields[1]));
                    awaiting_description = true;
                    continue;
                }
            }
            if awaiting_description && line.starts_with(char::is_whitespace) {
                if let Some(last) = packages.last_mut() {
                    last.description = line.trim().to_string();
                }
                awaiting_description = false;
            }
        }
        packages.truncate(50);
        Ok(packages)
    }

    fn installed(&self) -> Result<Vec<Package>> {
        let result = run(&argv(&["pacman", "-Q"]), &RunOptions::new())?;
        Ok(result
            .stdout
            .lines()
            .filter_map(|line| {
                let parts: Vec<&str> = line.split_whitespace().collect();
                if parts.len() >= 2 {
                    Some(
                        Package::new(self.name(), parts[0])
                            .with_version(parts[1])
                            .installed(true),
                    )
                } else {
                    None
                }
            })
            .collect())
    }

    fn updates(&self) -> Result<Vec<Update>> {
        let result = run(&argv(&["pacman", "-Qu"]), &RunOptions::new())?;
        Ok(result
            .stdout
            .lines()
            .filter_map(|line| {
                let parts: Vec<&str> = line.split_whitespace().collect();
                if parts.len() >= 4 && parts[2] == "->" {
                    Some(Update::new(self.name(), parts[0], parts[1], parts[3]))
                } else {
                    None
                }
            })
            .collect())
    }

    fn change(&self, action: &str, name: &str) -> Result<Output> {
        check_package_name(name)?;
        let operation = if action == "install" { "-S" } else { "-R" };
        run(
            &argv(&["pacman", operation, "--noconfirm", "--", name]),
            &RunOptions::new().timeout(1800).privileged(),
        )
    }

    fn update_package(&self, name: &str) -> Result<Output> {
        check_package_name(name)?;
        run(
            &argv(&["pacman", "-S", "--noconfirm", "--", name]),
            &RunOptions::new().timeout(1800).privileged(),
        )
    }

    fn update_all(&self) -> Result<Output> {
        run(
            &argv(&["pacman", "-Syu", "--noconfirm"]),
            &RunOptions::new().timeout(3600).privileged(),
        )
    }
}

// ---- DNF -------------------------------------------------------------------

simple_manager!(
    DnfManager,
    "DNF",
    "dnf",
    &["fedora", "rhel", "centos", "rocky", "almalinux", "ol"],
    false,
    &["linux"]
);

fn rpm_installed(manager: &str, check: bool) -> Result<Vec<Package>> {
    let result = run(
        &argv(&[
            "rpm",
            "-qa",
            "--qf",
            "%{NAME}\\t%{VERSION}-%{RELEASE}\\t%{SUMMARY}\\n",
        ]),
        &RunOptions::new().check(check),
    )?;
    Ok(result
        .stdout
        .lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split('\t').collect();
            if fields.len() >= 2 {
                Some(
                    Package::new(manager, fields[0])
                        .with_description(fields.get(2).copied().unwrap_or(""))
                        .with_version(fields[1])
                        .installed(true),
                )
            } else {
                None
            }
        })
        .collect())
}

impl PackageManager for DnfManager {
    base_methods!();

    fn search(&self, query: &str) -> Result<Vec<Package>> {
        let result = run(
            &argv(&[
                "dnf",
                "repoquery",
                "--available",
                "--qf",
                "%{name}\\t%{summary}\\t%{latest_evr}",
                "--",
                query,
            ]),
            &RunOptions::new().timeout(90),
        )?;
        let mut packages: Vec<Package> = result
            .stdout
            .lines()
            .filter_map(|line| {
                let fields: Vec<&str> = line.split('\t').collect();
                if !fields.is_empty() && !fields[0].is_empty() {
                    Some(
                        Package::new(self.name(), fields[0])
                            .with_description(fields.get(1).copied().unwrap_or(""))
                            .with_version(fields.get(2).copied().unwrap_or("")),
                    )
                } else {
                    None
                }
            })
            .collect();
        packages.truncate(50);
        Ok(packages)
    }

    fn installed(&self) -> Result<Vec<Package>> {
        rpm_installed(self.name(), true)
    }

    fn updates(&self) -> Result<Vec<Update>> {
        let result = run(
            &argv(&["dnf", "check-update", "--quiet"]),
            &RunOptions::new().check(false).timeout(180),
        )?;
        if !matches!(result.returncode, 0 | 100) {
            return Err(CommandError {
                message: if result.stderr.trim().is_empty() {
                    format!("dnf check-update failed with status {}", result.returncode)
                } else {
                    result.stderr.trim().to_string()
                },
                returncode: Some(result.returncode),
                output: result.stderr.clone(),
            });
        }
        Ok(result
            .stdout
            .lines()
            .filter_map(|line| {
                let fields: Vec<&str> = line.split_whitespace().collect();
                if fields.len() >= 2 && fields[0].contains('.') {
                    Some(Update::new(self.name(), fields[0], "", fields[1]))
                } else {
                    None
                }
            })
            .collect())
    }

    fn change(&self, action: &str, name: &str) -> Result<Output> {
        check_package_name(name)?;
        let operation = if action == "install" {
            "install"
        } else {
            "remove"
        };
        run(
            &argv(&["dnf", operation, "-y", "--", name]),
            &RunOptions::new().timeout(1800).privileged(),
        )
    }

    fn update_package(&self, name: &str) -> Result<Output> {
        check_package_name(name)?;
        run(
            &argv(&["dnf", "upgrade", "-y", "--", name]),
            &RunOptions::new().timeout(1800).privileged(),
        )
    }

    fn update_all(&self) -> Result<Output> {
        run(
            &argv(&["dnf", "upgrade", "-y"]),
            &RunOptions::new().timeout(3600).privileged(),
        )
    }
}

// ---- Zypper ----------------------------------------------------------------

simple_manager!(
    ZypperManager,
    "Zypper",
    "zypper",
    &["opensuse", "opensuse-leap", "opensuse-tumbleweed", "suse"],
    false,
    &["linux"]
);

fn zypper_solvables(xml: &str) -> Result<Vec<HashMap<String, String>>> {
    // Minimal extraction of <solvable .../> attributes, mirroring the
    // ElementTree findall(".//solvable-list/solvable") behaviour.
    if !xml.contains('<') {
        return Err(CommandError::new(
            "zypper search returned invalid XML: no markup",
        ));
    }
    let mut solvables = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find("<solvable") {
        let after = &rest[start..];
        // Skip the <solvable-list> container itself.
        if after.starts_with("<solvable-list") {
            rest = &after[1..];
            continue;
        }
        let Some(end) = after.find('>') else { break };
        let tag = &after[..end];
        let mut attrs = HashMap::new();
        for attr in ["name", "summary", "edition", "edition-old"] {
            if let Some(value) = xml_attr(tag, attr) {
                attrs.insert(attr.to_string(), value);
            }
        }
        solvables.push(attrs);
        rest = &after[end + 1..];
    }
    Ok(solvables)
}

fn xml_attr(tag: &str, attr: &str) -> Option<String> {
    let needle = format!("{attr}=\"");
    let start = tag.find(&needle)? + needle.len();
    let end = tag[start..].find('"')?;
    Some(crate::metadata::unescape_xml(&tag[start..start + end]))
}

impl PackageManager for ZypperManager {
    base_methods!();

    fn search(&self, query: &str) -> Result<Vec<Package>> {
        let result = run(
            &argv(&[
                "zypper",
                "--xmlout",
                "search",
                "--details",
                "--type",
                "package",
                query,
            ]),
            &RunOptions::new().check(false),
        )?;
        let mut packages: Vec<Package> = zypper_solvables(&result.stdout)?
            .into_iter()
            .filter(|item| item.get("name").map(|n| !n.is_empty()).unwrap_or(false))
            .map(|item| {
                Package::new(self.name(), item["name"].clone())
                    .with_description(item.get("summary").cloned().unwrap_or_default())
                    .with_version(item.get("edition").cloned().unwrap_or_default())
            })
            .collect();
        packages.truncate(50);
        Ok(packages)
    }

    fn installed(&self) -> Result<Vec<Package>> {
        rpm_installed(self.name(), false)
    }

    fn updates(&self) -> Result<Vec<Update>> {
        let result = run(
            &argv(&["zypper", "--xmlout", "list-updates", "--type", "package"]),
            &RunOptions::new().check(false),
        )?;
        Ok(zypper_solvables(&result.stdout)
            .map_err(|_| CommandError::new("zypper update check returned invalid XML"))?
            .into_iter()
            .filter(|item| item.get("name").map(|n| !n.is_empty()).unwrap_or(false))
            .map(|item| {
                Update::new(
                    self.name(),
                    item["name"].clone(),
                    item.get("edition-old").cloned().unwrap_or_default(),
                    item.get("edition").cloned().unwrap_or_default(),
                )
            })
            .collect())
    }

    fn change(&self, action: &str, name: &str) -> Result<Output> {
        check_package_name(name)?;
        let operation = if action == "install" {
            "install"
        } else {
            "remove"
        };
        run(
            &argv(&["zypper", "--non-interactive", operation, "--", name]),
            &RunOptions::new().timeout(1800).privileged(),
        )
    }

    fn update_package(&self, name: &str) -> Result<Output> {
        check_package_name(name)?;
        run(
            &argv(&["zypper", "--non-interactive", "update", "--", name]),
            &RunOptions::new().timeout(1800).privileged(),
        )
    }

    fn update_all(&self) -> Result<Output> {
        run(
            &argv(&["zypper", "--non-interactive", "update"]),
            &RunOptions::new().timeout(3600).privileged(),
        )
    }
}

// ---- APK -------------------------------------------------------------------

simple_manager!(ApkManager, "APK", "apk", &["alpine"], false, &["linux"]);

impl PackageManager for ApkManager {
    base_methods!();

    fn search(&self, query: &str) -> Result<Vec<Package>> {
        let result = run(
            &argv(&["apk", "search", "-v", "--", query]),
            &RunOptions::new().check(false),
        )?;
        let mut packages = Vec::new();
        for line in result.stdout.lines() {
            if line.starts_with("WARNING:") {
                continue;
            }
            let mut fields = line.splitn(2, char::is_whitespace);
            let Some(first) = fields.next().filter(|f| !f.is_empty()) else {
                continue;
            };
            let (name, version) = split_name_version(first);
            packages.push(
                Package::new(self.name(), name)
                    .with_description(fields.next().unwrap_or("").trim())
                    .with_version(version),
            );
        }
        packages.truncate(50);
        Ok(packages)
    }

    fn installed(&self) -> Result<Vec<Package>> {
        let result = run(&argv(&["apk", "info", "-v"]), &RunOptions::new())?;
        Ok(result
            .stdout
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| {
                let (name, version) = split_name_version(line.trim());
                Package::new(self.name(), name)
                    .with_version(version)
                    .installed(true)
            })
            .collect())
    }

    fn updates(&self) -> Result<Vec<Update>> {
        let result = run(
            &argv(&["apk", "version", "-l", "<"]),
            &RunOptions::new().check(false),
        )?;
        Ok(result
            .stdout
            .lines()
            .filter_map(|line| {
                let fields: Vec<&str> = line.split_whitespace().collect();
                if fields.len() >= 3 {
                    Some(Update::new(
                        self.name(),
                        fields[0],
                        fields[1],
                        fields[fields.len() - 1],
                    ))
                } else {
                    None
                }
            })
            .collect())
    }

    fn change(&self, action: &str, name: &str) -> Result<Output> {
        check_package_name(name)?;
        run(
            &argv(&[
                "apk",
                if action == "install" { "add" } else { "del" },
                "--",
                name,
            ]),
            &RunOptions::new().timeout(1800).privileged(),
        )
    }

    fn update_package(&self, name: &str) -> Result<Output> {
        check_package_name(name)?;
        run(
            &argv(&["apk", "add", "--upgrade", "--", name]),
            &RunOptions::new().timeout(1800).privileged(),
        )
    }

    fn update_all(&self) -> Result<Output> {
        run(
            &argv(&["apk", "update"]),
            &RunOptions::new().timeout(1800).privileged(),
        )?;
        run(
            &argv(&["apk", "upgrade"]),
            &RunOptions::new().timeout(3600).privileged(),
        )
    }
}

// ---- XBPS ------------------------------------------------------------------

simple_manager!(
    XbpsManager,
    "XBPS",
    "xbps-query",
    &["void"],
    false,
    &["linux"]
);

impl PackageManager for XbpsManager {
    base_methods!();

    fn search(&self, query: &str) -> Result<Vec<Package>> {
        let result = run(
            &argv(&["xbps-query", "-Rs", query]),
            &RunOptions::new().check(false).timeout(120),
        )?;
        let mut packages = Vec::new();
        for line in result.stdout.lines() {
            let fields: Vec<&str> = line.splitn(3, char::is_whitespace).collect();
            // splitn on whitespace keeps empties; normalise like Python split(None, 2).
            let fields: Vec<&str> = fields.into_iter().filter(|f| !f.is_empty()).collect();
            if fields.len() >= 2 {
                let (name, version) = split_name_version(fields[1]);
                packages.push(
                    Package::new(self.name(), name)
                        .with_description(fields.get(2).copied().unwrap_or(""))
                        .with_version(version),
                );
            }
        }
        packages.truncate(50);
        Ok(packages)
    }

    fn installed(&self) -> Result<Vec<Package>> {
        let result = run(&argv(&["xbps-query", "-l"]), &RunOptions::new())?;
        Ok(result
            .stdout
            .lines()
            .filter_map(|line| {
                let fields: Vec<&str> = line.split_whitespace().collect();
                if fields.len() >= 2 {
                    let (name, version) = split_name_version(fields[1]);
                    Some(
                        Package::new(self.name(), name)
                            .with_version(version)
                            .installed(true),
                    )
                } else {
                    None
                }
            })
            .collect())
    }

    fn updates(&self) -> Result<Vec<Update>> {
        let result = run(
            &argv(&["xbps-install", "-Mun"]),
            &RunOptions::new().check(false).timeout(180),
        )?;
        Ok(result
            .stdout
            .lines()
            .filter_map(|line| {
                let fields: Vec<&str> = line.split_whitespace().collect();
                if fields.len() >= 2 && (fields[0] == "[*]" || fields[0] == "[") {
                    // Python checks fields[0] in ("[*]", "[ ]") after split(None, 2),
                    // which keeps "[ ]" together; whitespace splitting breaks it,
                    // so accept the "[" + "]" pair too.
                    let token = if fields[0] == "[" {
                        fields.get(2).copied().unwrap_or("")
                    } else {
                        fields[1]
                    };
                    let (name, version) = split_name_version(token);
                    if !name.is_empty() {
                        return Some(Update::new(self.name(), name, "", version));
                    }
                }
                None
            })
            .collect())
    }

    fn change(&self, action: &str, name: &str) -> Result<Output> {
        check_package_name(name)?;
        let command = if action == "install" {
            argv(&["xbps-install", "-y", "--", name])
        } else {
            argv(&["xbps-remove", "-Ry", "--", name])
        };
        run(&command, &RunOptions::new().timeout(1800).privileged())
    }

    fn update_package(&self, name: &str) -> Result<Output> {
        check_package_name(name)?;
        run(
            &argv(&["xbps-install", "-y", "--", name]),
            &RunOptions::new().timeout(1800).privileged(),
        )
    }

    fn update_all(&self) -> Result<Output> {
        run(
            &argv(&["xbps-install", "-Syu"]),
            &RunOptions::new().timeout(3600).privileged(),
        )
    }
}

// ---- Flatpak ---------------------------------------------------------------

simple_manager!(FlatpakManager, "Flatpak", "flatpak", &[], true, &["linux"]);

impl PackageManager for FlatpakManager {
    base_methods!();

    fn ready(&self) -> bool {
        if !self.available() {
            return false;
        }
        run(
            &argv(&["flatpak", "remote-list", "--columns=name"]),
            &RunOptions::new().check(false).timeout(5),
        )
        .map(|result| result.returncode == 0 && !result.stdout.trim().is_empty())
        .unwrap_or(false)
    }

    fn search(&self, query: &str) -> Result<Vec<Package>> {
        let result = run(
            &argv(&[
                "flatpak",
                "search",
                "--columns=application,name,description,version,remotes",
                "--",
                query,
            ]),
            &RunOptions::new().timeout(120),
        )?;
        let mut packages: Vec<Package> = result
            .stdout
            .lines()
            .filter_map(|line| {
                let fields: Vec<&str> = line.split('\t').collect();
                if fields.len() >= 2 && !fields[0].trim().is_empty() {
                    let mut package = Package::new(self.name(), fields[0])
                        .with_description(fields.get(2).copied().unwrap_or(""))
                        .with_version(fields.get(3).copied().unwrap_or(""));
                    if let Some(remotes) = fields.get(4).filter(|r| !r.is_empty()) {
                        package.source =
                            Some(remotes.split(',').next().unwrap_or("").trim().to_string());
                    }
                    Some(package)
                } else {
                    None
                }
            })
            .collect();
        packages.truncate(50);
        Ok(packages)
    }

    fn install_search_result(&self, package: &Package) -> Result<Output> {
        check_package_name(&package.name)?;
        match &package.source {
            None => self.install(&package.name),
            Some(source) => {
                check_package_name(source)?;
                run(
                    &argv(&[
                        "flatpak",
                        "install",
                        "--noninteractive",
                        "--",
                        source,
                        &package.name,
                    ]),
                    &RunOptions::new().timeout(1800),
                )
            }
        }
    }

    fn installed(&self) -> Result<Vec<Package>> {
        let result = run(
            &argv(&[
                "flatpak",
                "list",
                "--app",
                "--columns=application,name,version,description",
            ]),
            &RunOptions::new(),
        )?;
        Ok(result
            .stdout
            .lines()
            .filter_map(|line| {
                let fields: Vec<&str> = line.split('\t').collect();
                if !fields.is_empty() && !fields[0].trim().is_empty() {
                    Some(
                        Package::new(self.name(), fields[0])
                            .with_description(fields.get(3).copied().unwrap_or(""))
                            .with_version(fields.get(2).copied().unwrap_or(""))
                            .installed(true),
                    )
                } else {
                    None
                }
            })
            .collect())
    }

    fn updates(&self) -> Result<Vec<Update>> {
        let result = run(
            &argv(&["flatpak", "remote-ls", "--updates", "--columns=application"]),
            &RunOptions::new(),
        )?;
        Ok(result
            .stdout
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| Update::new(self.name(), line.trim(), "", ""))
            .collect())
    }

    fn change(&self, action: &str, name: &str) -> Result<Output> {
        check_package_name(name)?;
        let operation = if action == "install" {
            "install"
        } else {
            "uninstall"
        };
        run(
            &argv(&["flatpak", operation, "--noninteractive", "--", name]),
            &RunOptions::new().timeout(1800),
        )
    }

    fn update_package(&self, name: &str) -> Result<Output> {
        check_package_name(name)?;
        run(
            &argv(&["flatpak", "update", "--noninteractive", name]),
            &RunOptions::new().timeout(1800),
        )
    }

    fn update_all(&self) -> Result<Output> {
        run(
            &argv(&["flatpak", "update", "--noninteractive"]),
            &RunOptions::new().timeout(3600),
        )
    }
}

// ---- Snap ------------------------------------------------------------------

simple_manager!(SnapManager, "Snap", "snap", &[], true, &["linux"]);

impl PackageManager for SnapManager {
    base_methods!();

    fn search(&self, query: &str) -> Result<Vec<Package>> {
        let result = run(
            &argv(&["snap", "find", query]),
            &RunOptions::new().check(false).timeout(120),
        )?;
        if result.returncode != 0 && !result.stderr.trim().is_empty() {
            return Err(CommandError {
                message: result.stderr.trim().to_string(),
                returncode: Some(result.returncode),
                output: result.stderr.clone(),
            });
        }
        let mut packages: Vec<Package> = result
            .stdout
            .lines()
            .skip(1)
            .filter_map(|line| {
                let fields: Vec<&str> = line.splitn(5, char::is_whitespace).collect();
                let fields: Vec<&str> = fields.into_iter().filter(|f| !f.is_empty()).collect();
                if fields.len() >= 2 {
                    Some(
                        Package::new(self.name(), fields[0])
                            .with_description(fields.get(4).copied().unwrap_or(""))
                            .with_version(fields[1]),
                    )
                } else {
                    None
                }
            })
            .collect();
        packages.truncate(50);
        Ok(packages)
    }

    fn installed(&self) -> Result<Vec<Package>> {
        let result = run(&argv(&["snap", "list"]), &RunOptions::new())?;
        Ok(result
            .stdout
            .lines()
            .skip(1)
            .filter_map(|line| {
                let fields: Vec<&str> = line.split_whitespace().collect();
                if fields.len() >= 2 {
                    Some(
                        Package::new(self.name(), fields[0])
                            .with_version(fields[1])
                            .installed(true),
                    )
                } else {
                    None
                }
            })
            .collect())
    }

    fn updates(&self) -> Result<Vec<Update>> {
        let result = run(&argv(&["snap", "refresh", "--list"]), &RunOptions::new())?;
        Ok(result
            .stdout
            .lines()
            .skip(1)
            .filter_map(|line| {
                let fields: Vec<&str> = line.split_whitespace().collect();
                if fields.len() >= 2 {
                    Some(Update::new(self.name(), fields[0], "", fields[1]))
                } else {
                    None
                }
            })
            .collect())
    }

    fn change(&self, action: &str, name: &str) -> Result<Output> {
        check_package_name(name)?;
        let operation = if action == "install" {
            "install"
        } else {
            "remove"
        };
        run(
            &argv(&["snap", operation, name]),
            &RunOptions::new().timeout(1800).privileged(),
        )
    }

    fn update_package(&self, name: &str) -> Result<Output> {
        check_package_name(name)?;
        run(
            &argv(&["snap", "refresh", name]),
            &RunOptions::new().timeout(1800).privileged(),
        )
    }

    fn update_all(&self) -> Result<Output> {
        run(
            &argv(&["snap", "refresh"]),
            &RunOptions::new().timeout(3600).privileged(),
        )
    }
}

// ---- Nix -------------------------------------------------------------------

simple_manager!(NixManager, "Nix", "nix", &[], true, &["linux", "macos"]);

impl NixManager {
    fn store_names(&self) -> Result<HashMap<String, String>> {
        let result = run(
            &argv(&["nix", "profile", "list", "--json"]),
            &RunOptions::new(),
        )?;
        let data: serde_json::Value = serde_json::from_str(&result.stdout).map_err(|e| {
            CommandError::new(format!("nix profile list returned invalid JSON: {e}"))
        })?;
        let mut map = HashMap::new();
        if let Some(elements) = data.get("elements").and_then(|e| e.as_object()) {
            for (name, element) in elements {
                if let Some(stores) = element.get("storePaths").and_then(|s| s.as_array()) {
                    for store in stores.iter().filter_map(|s| s.as_str()) {
                        map.insert(store.to_string(), name.clone());
                    }
                }
            }
        }
        Ok(map)
    }
}

impl PackageManager for NixManager {
    base_methods!();

    fn search(&self, query: &str) -> Result<Vec<Package>> {
        let result = run(
            &argv(&["nix", "search", "nixpkgs", query, "--json"]),
            &RunOptions::new().timeout(180),
        )?;
        let data: serde_json::Value = serde_json::from_str(&result.stdout)
            .map_err(|e| CommandError::new(format!("nix search returned invalid JSON: {e}")))?;
        let mut packages = Vec::new();
        if let Some(object) = data.as_object() {
            for (key, value) in object.iter().take(50) {
                let name = if key.starts_with("legacyPackages.") {
                    key.splitn(3, '.').nth(2).unwrap_or(key).to_string()
                } else {
                    key.clone()
                };
                packages.push(
                    Package::new(self.name(), name)
                        .with_description(
                            value
                                .get("description")
                                .and_then(|v| v.as_str())
                                .unwrap_or(""),
                        )
                        .with_version(value.get("version").and_then(|v| v.as_str()).unwrap_or("")),
                );
            }
        }
        Ok(packages)
    }

    fn installed(&self) -> Result<Vec<Package>> {
        let result = run(
            &argv(&["nix", "profile", "list", "--json"]),
            &RunOptions::new(),
        )?;
        let data: serde_json::Value = serde_json::from_str(&result.stdout).map_err(|e| {
            CommandError::new(format!("nix profile list returned invalid JSON: {e}"))
        })?;
        let mut packages = Vec::new();
        if let Some(elements) = data.get("elements").and_then(|e| e.as_object()) {
            for (name, element) in elements {
                packages.push(
                    Package::new(self.name(), name.clone())
                        .with_version(
                            element
                                .get("version")
                                .and_then(|v| v.as_str())
                                .unwrap_or(""),
                        )
                        .installed(true),
                );
            }
        }
        Ok(packages)
    }

    fn updates(&self) -> Result<Vec<Update>> {
        let result = run(
            &argv(&["nix", "profile", "upgrade", "--dry-run"]),
            &RunOptions::new(),
        )?;
        Ok(result
            .stdout
            .lines()
            .filter(|line| line.to_lowercase().contains("upgrading"))
            .filter_map(|line| line.split_whitespace().next())
            .map(|name| Update::new(self.name(), name, "", ""))
            .collect())
    }

    fn change(&self, action: &str, name: &str) -> Result<Output> {
        check_package_name(name)?;
        if action == "install" {
            if name.contains('#') {
                return Err(CommandError::new(
                    "Nix package names must be an attribute, not a flake reference",
                ));
            }
            return run(
                &argv(&["nix", "profile", "install", &format!("nixpkgs#{name}")]),
                &RunOptions::new().timeout(1800),
            );
        }
        let stores = self.store_names()?;
        let path = stores
            .iter()
            .find(|(_, package)| package.as_str() == name)
            .map(|(store, _)| store.clone());
        let Some(path) = path.filter(|p| valid_nix_store_path(p)) else {
            return Err(CommandError::new(format!(
                "Could not safely identify the installed Nix profile entry: {name}"
            )));
        };
        run(
            &argv(&["nix", "profile", "remove", &path]),
            &RunOptions::new().timeout(1800),
        )
    }

    fn update_package(&self, name: &str) -> Result<Output> {
        check_package_name(name)?;
        run(
            &argv(&["nix", "profile", "upgrade", &regex_escape(name)]),
            &RunOptions::new().timeout(1800),
        )
    }

    fn update_all(&self) -> Result<Output> {
        run(
            &argv(&["nix", "profile", "upgrade", ".*"]),
            &RunOptions::new().timeout(3600),
        )
    }
}

fn valid_nix_store_path(path: &str) -> bool {
    path.strip_prefix("/nix/store/")
        .map(|rest| {
            !rest.is_empty()
                && rest.chars().all(|c| {
                    c.is_ascii_alphanumeric() || ['+', '.', '_', '?', '=', '-'].contains(&c)
                })
        })
        .unwrap_or(false)
}

fn regex_escape(value: &str) -> String {
    let mut out = String::new();
    for c in value.chars() {
        if "\\.+*?()|[]{}^$#&-~".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

// ---- Homebrew --------------------------------------------------------------

simple_manager!(
    BrewManager,
    "Homebrew",
    "brew",
    &[],
    true,
    &["linux", "macos"]
);

fn valid_brew_name(name: &str) -> bool {
    !name.is_empty()
        && name.split('/').all(|part| {
            part.chars()
                .next()
                .map(|c| c.is_ascii_alphanumeric())
                .unwrap_or(false)
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || ['@', '+', '.', '_', '-'].contains(&c))
        })
}

impl BrewManager {
    fn brew(&self) -> Option<String> {
        if let Some(found) = executable("brew") {
            return Some(found);
        }
        let home = paths::home_dir();
        [
            home.join(".linuxbrew/bin/brew"),
            PathBuf::from("/home/linuxbrew/.linuxbrew/bin/brew"),
            PathBuf::from("/opt/homebrew/bin/brew"),
            PathBuf::from("/usr/local/bin/brew"),
        ]
        .into_iter()
        .find(|path| path.is_file())
        .map(|path| path.to_string_lossy().into_owned())
    }

    fn run_brew(&self, args: &[&str], options: &RunOptions) -> Result<Output> {
        let Some(command) = self.brew() else {
            return Err(CommandError::new(
                "Homebrew is not installed or is not available in PATH.",
            ));
        };
        let mut full = vec![command];
        full.extend(args.iter().map(|s| s.to_string()));
        run(&full, options)
    }

    fn check_name(&self, name: &str) -> Result<()> {
        if valid_brew_name(name) {
            Ok(())
        } else {
            Err(CommandError::new(format!(
                "Invalid Homebrew package name: {name:?}"
            )))
        }
    }
}

impl PackageManager for BrewManager {
    base_methods!();

    fn available(&self) -> bool {
        self.compatible() && self.brew().is_some()
    }

    fn search(&self, query: &str) -> Result<Vec<Package>> {
        let result = self.run_brew(
            &["search", "--json=v2", "--", query],
            &RunOptions::new().timeout(120),
        )?;
        let data: serde_json::Value = serde_json::from_str(&result.stdout).map_err(|e| {
            CommandError::new(format!("Homebrew search returned invalid JSON: {e}"))
        })?;
        if !data.is_object() {
            return Err(CommandError::new(
                "Homebrew search returned data in an unsupported format.",
            ));
        }
        let mut packages = Vec::new();
        if let Some(formulae) = data.get("formulae").and_then(|f| f.as_array()) {
            for formula in formulae {
                let name = formula
                    .get("full_name")
                    .and_then(|v| v.as_str())
                    .or_else(|| formula.get("name").and_then(|v| v.as_str()))
                    .unwrap_or("");
                if valid_brew_name(name) {
                    packages.push(
                        Package::new(self.name(), name)
                            .with_description(
                                formula.get("desc").and_then(|v| v.as_str()).unwrap_or(""),
                            )
                            .with_version(
                                formula
                                    .get("versions")
                                    .and_then(|v| v.get("stable"))
                                    .and_then(|v| v.as_str())
                                    .unwrap_or(""),
                            ),
                    );
                }
            }
        }
        if let Some(casks) = data.get("casks").and_then(|c| c.as_array()) {
            for cask in casks {
                let name = cask.get("token").and_then(|v| v.as_str()).unwrap_or("");
                if valid_brew_name(name) {
                    packages.push(
                        Package::new(self.name(), name)
                            .with_description(
                                cask.get("desc").and_then(|v| v.as_str()).unwrap_or(""),
                            )
                            .with_version(
                                cask.get("version").and_then(|v| v.as_str()).unwrap_or(""),
                            ),
                    );
                }
            }
        }
        packages.truncate(50);
        Ok(packages)
    }

    fn installed(&self) -> Result<Vec<Package>> {
        let mut packages = Vec::new();
        for kind in ["--formula", "--cask"] {
            let result = self.run_brew(&["list", kind, "--versions"], &RunOptions::new())?;
            for line in result.stdout.lines() {
                let fields: Vec<&str> = line.split_whitespace().collect();
                if !fields.is_empty() && valid_brew_name(fields[0]) {
                    packages.push(
                        Package::new(self.name(), fields[0])
                            .with_version(fields[1..].join(" "))
                            .installed(true),
                    );
                }
            }
        }
        Ok(packages)
    }

    fn updates(&self) -> Result<Vec<Update>> {
        let result = self.run_brew(&["outdated", "--json=v2"], &RunOptions::new())?;
        let data: serde_json::Value = serde_json::from_str(&result.stdout).map_err(|e| {
            CommandError::new(format!("Homebrew update check returned invalid JSON: {e}"))
        })?;
        if !data.is_object() {
            return Err(CommandError::new(
                "Homebrew update check returned data in an unsupported format.",
            ));
        }
        let mut updates = Vec::new();
        for kind in ["formulae", "casks"] {
            if let Some(items) = data.get(kind).and_then(|i| i.as_array()) {
                for item in items {
                    let name = item
                        .get("name")
                        .and_then(|v| v.as_str())
                        .or_else(|| item.get("full_name").and_then(|v| v.as_str()))
                        .or_else(|| item.get("token").and_then(|v| v.as_str()))
                        .unwrap_or("");
                    if valid_brew_name(name) {
                        let current = match item.get("installed_versions") {
                            Some(serde_json::Value::Array(versions)) => versions
                                .iter()
                                .filter_map(|v| v.as_str())
                                .collect::<Vec<_>>()
                                .join(", "),
                            Some(other) => other.to_string(),
                            None => String::new(),
                        };
                        updates.push(Update::new(
                            self.name(),
                            name,
                            current,
                            item.get("current_version")
                                .and_then(|v| v.as_str())
                                .unwrap_or(""),
                        ));
                    }
                }
            }
        }
        Ok(updates)
    }

    fn change(&self, action: &str, name: &str) -> Result<Output> {
        self.check_name(name)?;
        let command = if action == "install" {
            "install"
        } else {
            "uninstall"
        };
        self.run_brew(&[command, name], &RunOptions::new().timeout(1800))
    }

    fn update_package(&self, name: &str) -> Result<Output> {
        self.check_name(name)?;
        self.run_brew(&["upgrade", name], &RunOptions::new().timeout(1800))
    }

    fn update_all(&self) -> Result<Output> {
        self.run_brew(&["update"], &RunOptions::new().timeout(1800))?;
        self.run_brew(&["upgrade"], &RunOptions::new().timeout(3600))
    }
}

// ---- MacPorts --------------------------------------------------------------

simple_manager!(MacPortsManager, "MacPorts", "port", &[], true, &["macos"]);

impl MacPortsManager {
    fn port(&self) -> Option<String> {
        executable("port").or_else(|| {
            let candidate = PathBuf::from("/opt/local/bin/port");
            if candidate.is_file() {
                Some(candidate.to_string_lossy().into_owned())
            } else {
                None
            }
        })
    }

    fn run_port(&self, args: &[&str], options: &RunOptions) -> Result<Output> {
        let Some(command) = self.port() else {
            return Err(CommandError::new(
                "MacPorts is not installed or is not available in PATH.",
            ));
        };
        let mut full = vec![command];
        full.extend(args.iter().map(|s| s.to_string()));
        run(&full, options)
    }

    fn check_name(&self, name: &str) -> Result<()> {
        let valid = name
            .chars()
            .next()
            .map(|c| c.is_ascii_alphanumeric())
            .unwrap_or(false)
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || ['+', '.', '_', '-'].contains(&c));
        if valid {
            Ok(())
        } else {
            Err(CommandError::new(format!(
                "Invalid MacPorts package name: {name:?}"
            )))
        }
    }
}

impl PackageManager for MacPortsManager {
    base_methods!();

    fn available(&self) -> bool {
        self.compatible() && self.port().is_some()
    }

    fn search(&self, query: &str) -> Result<Vec<Package>> {
        let result = self.run_port(
            &["search", "--name", query],
            &RunOptions::new().timeout(120),
        )?;
        let mut packages = Vec::new();
        for line in result.stdout.lines() {
            // name @version (category): description
            let line = line.trim();
            let Some((name, rest)) = line.split_once(char::is_whitespace) else {
                continue;
            };
            let rest = rest.trim_start();
            let Some(rest) = rest.strip_prefix('@') else {
                continue;
            };
            let Some((version, tail)) = rest.split_once(char::is_whitespace) else {
                continue;
            };
            let description = tail
                .split_once(':')
                .map(|(_, d)| d.trim().to_string())
                .unwrap_or_default();
            packages.push(
                Package::new(self.name(), name)
                    .with_description(description)
                    .with_version(version),
            );
        }
        packages.truncate(50);
        Ok(packages)
    }

    fn installed(&self) -> Result<Vec<Package>> {
        let result = self.run_port(&["installed"], &RunOptions::new())?;
        Ok(result
            .stdout
            .lines()
            .filter_map(|line| {
                let fields: Vec<&str> = line.split_whitespace().collect();
                if fields.len() >= 3 && fields[1].starts_with('@') && fields[2] == "(active)" {
                    Some(
                        Package::new(self.name(), fields[0])
                            .with_version(fields[1].trim_start_matches('@'))
                            .installed(true),
                    )
                } else {
                    None
                }
            })
            .collect())
    }

    fn updates(&self) -> Result<Vec<Update>> {
        let result = self.run_port(&["outdated"], &RunOptions::new())?;
        Ok(result
            .stdout
            .lines()
            .filter_map(|line| {
                let fields: Vec<&str> = line.split_whitespace().collect();
                if fields.len() >= 4 && fields[2] == "<" {
                    Some(Update::new(self.name(), fields[0], fields[1], fields[3]))
                } else {
                    None
                }
            })
            .collect())
    }

    fn change(&self, action: &str, name: &str) -> Result<Output> {
        self.check_name(name)?;
        let operation = if action == "install" {
            "install"
        } else {
            "uninstall"
        };
        self.run_port(
            &[operation, name],
            &RunOptions::new().timeout(1800).privileged(),
        )
    }

    fn update_package(&self, name: &str) -> Result<Output> {
        self.check_name(name)?;
        self.run_port(
            &["upgrade", name],
            &RunOptions::new().timeout(1800).privileged(),
        )
    }

    fn update_all(&self) -> Result<Output> {
        self.run_port(
            &["selfupdate"],
            &RunOptions::new().timeout(1800).privileged(),
        )?;
        self.run_port(
            &["upgrade", "outdated"],
            &RunOptions::new().timeout(3600).privileged(),
        )
    }
}

// ---- Chocolatey ------------------------------------------------------------

simple_manager!(
    ChocolateyManager,
    "Chocolatey",
    "choco",
    &[],
    true,
    &["windows"]
);

fn valid_choco_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ['-', '_', '.'].contains(&c))
}

impl ChocolateyManager {
    fn check_name(&self, name: &str) -> Result<()> {
        if valid_choco_name(name) {
            Ok(())
        } else {
            Err(CommandError::new(format!(
                "Invalid Chocolatey package name: {name:?}"
            )))
        }
    }
}

impl PackageManager for ChocolateyManager {
    base_methods!();

    fn search(&self, query: &str) -> Result<Vec<Package>> {
        let result = run(
            &argv(&["choco", "search", query, "--limit-output", "--no-progress"]),
            &RunOptions::new().timeout(120),
        )?;
        let mut packages: Vec<Package> = result
            .stdout
            .lines()
            .filter_map(|line| {
                let (name, version) = line.trim().split_once('|')?;
                if valid_choco_name(name) {
                    Some(Package::new(self.name(), name).with_version(version))
                } else {
                    None
                }
            })
            .collect();
        packages.truncate(50);
        Ok(packages)
    }

    fn installed(&self) -> Result<Vec<Package>> {
        let result = run(
            &argv(&[
                "choco",
                "list",
                "--local-only",
                "--limit-output",
                "--no-progress",
            ]),
            &RunOptions::new().timeout(120),
        )?;
        Ok(result
            .stdout
            .lines()
            .filter_map(|line| {
                let (name, version) = line.trim().split_once('|')?;
                if valid_choco_name(name) {
                    Some(
                        Package::new(self.name(), name)
                            .with_version(version)
                            .installed(true),
                    )
                } else {
                    None
                }
            })
            .collect())
    }

    fn updates(&self) -> Result<Vec<Update>> {
        let result = run(
            &argv(&["choco", "outdated", "--limit-output", "--no-progress"]),
            &RunOptions::new().timeout(180),
        )?;
        Ok(result
            .stdout
            .lines()
            .filter_map(|line| {
                let fields: Vec<&str> = line.trim().split('|').collect();
                if fields.len() >= 3 && valid_choco_name(fields[0]) {
                    Some(Update::new(self.name(), fields[0], fields[1], fields[2]))
                } else {
                    None
                }
            })
            .collect())
    }

    fn change(&self, action: &str, name: &str) -> Result<Output> {
        self.check_name(name)?;
        let operation = if action == "install" {
            "install"
        } else {
            "uninstall"
        };
        run(
            &argv(&["choco", operation, name, "--yes", "--no-progress"]),
            &RunOptions::new().timeout(1800).privileged(),
        )
    }

    fn update_package(&self, name: &str) -> Result<Output> {
        self.check_name(name)?;
        run(
            &argv(&["choco", "upgrade", name, "--yes", "--no-progress"]),
            &RunOptions::new().timeout(1800).privileged(),
        )
    }

    fn update_all(&self) -> Result<Output> {
        run(
            &argv(&["choco", "upgrade", "all", "--yes", "--no-progress"]),
            &RunOptions::new().timeout(3600).privileged(),
        )
    }
}

// ---- Scoop -----------------------------------------------------------------

simple_manager!(ScoopManager, "Scoop", "scoop", &[], true, &["windows"]);

impl ScoopManager {
    fn check_name(&self, name: &str) -> Result<()> {
        if valid_brew_name(name) {
            Ok(())
        } else {
            Err(CommandError::new(format!(
                "Invalid Scoop package name: {name:?}"
            )))
        }
    }
}

fn scoop_rows(text: &str) -> Vec<Vec<&str>> {
    text.lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            if fields.len() >= 2
                && fields[0].to_lowercase() != "name"
                && fields[1]
                    .chars()
                    .next()
                    .map(|c| c.is_ascii_digit())
                    .unwrap_or(false)
                && valid_brew_name(fields[0])
            {
                Some(fields)
            } else {
                None
            }
        })
        .collect()
}

impl PackageManager for ScoopManager {
    base_methods!();

    fn search(&self, query: &str) -> Result<Vec<Package>> {
        let result = run(
            &argv(&["scoop", "search", query]),
            &RunOptions::new().timeout(120),
        )?;
        let mut packages: Vec<Package> = scoop_rows(&result.stdout)
            .into_iter()
            .map(|fields| Package::new(self.name(), fields[0]))
            .collect();
        packages.truncate(50);
        Ok(packages)
    }

    fn installed(&self) -> Result<Vec<Package>> {
        let result = run(&argv(&["scoop", "list"]), &RunOptions::new().timeout(120))?;
        Ok(scoop_rows(&result.stdout)
            .into_iter()
            .map(|fields| {
                Package::new(self.name(), fields[0])
                    .with_version(fields[1])
                    .installed(true)
            })
            .collect())
    }

    fn updates(&self) -> Result<Vec<Update>> {
        let result = run(&argv(&["scoop", "status"]), &RunOptions::new().timeout(180))?;
        Ok(scoop_rows(&result.stdout)
            .into_iter()
            .filter(|fields| {
                fields.len() >= 3
                    && fields[2]
                        .chars()
                        .next()
                        .map(|c| c.is_ascii_digit())
                        .unwrap_or(false)
            })
            .map(|fields| Update::new(self.name(), fields[0], fields[1], fields[2]))
            .collect())
    }

    fn change(&self, action: &str, name: &str) -> Result<Output> {
        self.check_name(name)?;
        let operation = if action == "install" {
            "install"
        } else {
            "uninstall"
        };
        run(
            &argv(&["scoop", operation, name]),
            &RunOptions::new().timeout(1800),
        )
    }

    fn update_package(&self, name: &str) -> Result<Output> {
        self.check_name(name)?;
        run(
            &argv(&["scoop", "update", name]),
            &RunOptions::new().timeout(1800),
        )
    }

    fn update_all(&self) -> Result<Output> {
        run(
            &argv(&["scoop", "update"]),
            &RunOptions::new().timeout(1800),
        )?;
        run(
            &argv(&["scoop", "update", "*"]),
            &RunOptions::new().timeout(3600),
        )
    }
}

// ---- npm -------------------------------------------------------------------

pub struct NpmManager {
    base: Base,
    prefix: PathBuf,
}

impl NpmManager {
    pub fn new(distribution: Distribution) -> Self {
        let prefix = if cfg!(windows) {
            paths::data_dir().join("npm")
        } else {
            paths::home_dir().join(".local")
        };
        Self {
            base: Base {
                name: "npm",
                command: "npm",
                families: &[],
                universal: true,
                platforms: &["linux", "macos", "windows"],
                distribution,
            },
            prefix,
        }
    }

    fn node_modules(&self) -> PathBuf {
        if cfg!(windows) {
            self.prefix.join("node_modules")
        } else {
            self.prefix.join("lib").join("node_modules")
        }
    }

    fn run_npm(&self, args: &[&str], options: &RunOptions) -> Result<Output> {
        let mut full = vec![
            "npm".to_string(),
            "--prefix".to_string(),
            self.prefix.to_string_lossy().into_owned(),
        ];
        full.extend(args.iter().map(|s| s.to_string()));
        run(&full, options)
    }

    fn check_name(&self, name: &str) -> Result<()> {
        if valid_npm_name(name) {
            Ok(())
        } else {
            Err(CommandError::new(format!(
                "Invalid npm package name: {name:?}"
            )))
        }
    }
}

pub fn valid_npm_name(name: &str) -> bool {
    let valid_part = |part: &str, first_alnum: bool| {
        !part.is_empty()
            && (!first_alnum
                || part
                    .chars()
                    .next()
                    .map(|c| c.is_ascii_alphanumeric())
                    .unwrap_or(false))
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || ['.', '_', '-'].contains(&c))
    };
    if let Some(rest) = name.strip_prefix('@') {
        match rest.split_once('/') {
            Some((scope, package)) => valid_part(scope, false) && valid_part(package, true),
            None => false,
        }
    } else {
        valid_part(name, true)
    }
}

impl PackageManager for NpmManager {
    base_methods!();

    fn search(&self, query: &str) -> Result<Vec<Package>> {
        let result = run(
            &argv(&["npm", "search", "--json", "--long", "--", query]),
            &RunOptions::new().timeout(120),
        )?;
        let data: serde_json::Value = serde_json::from_str(&result.stdout)
            .map_err(|e| CommandError::new(format!("npm search returned invalid JSON: {e}")))?;
        let mut packages = Vec::new();
        if let Some(items) = data.as_array() {
            for item in items.iter().take(50) {
                let name = item.get("name").and_then(|v| v.as_str()).unwrap_or("");
                if valid_npm_name(name) {
                    packages.push(
                        Package::new(self.name(), name)
                            .with_description(
                                item.get("description")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or(""),
                            )
                            .with_version(
                                item.get("version").and_then(|v| v.as_str()).unwrap_or(""),
                            ),
                    );
                }
            }
        }
        Ok(packages)
    }

    fn installed(&self) -> Result<Vec<Package>> {
        if !self.node_modules().is_dir() {
            return Ok(Vec::new());
        }
        let result = self.run_npm(
            &["ls", "--global", "--depth=0", "--json"],
            &RunOptions::new().check(false),
        )?;
        if !matches!(result.returncode, 0 | 1) {
            return Err(CommandError {
                message: if result.stderr.trim().is_empty() {
                    "npm could not list user-installed packages.".into()
                } else {
                    result.stderr.trim().to_string()
                },
                returncode: Some(result.returncode),
                output: result.stderr.clone(),
            });
        }
        let data: serde_json::Value = serde_json::from_str(if result.stdout.trim().is_empty() {
            "{}"
        } else {
            &result.stdout
        })
        .map_err(|e| {
            CommandError::new(format!("npm returned invalid installed-package data: {e}"))
        })?;
        let mut packages = Vec::new();
        if let Some(dependencies) = data.get("dependencies").and_then(|d| d.as_object()) {
            for (name, details) in dependencies {
                if details.is_object() {
                    // Note: the Python version accidentally used the
                    // description as the package name here; fixed in Rust.
                    packages.push(
                        Package::new(self.name(), name.clone())
                            .with_description(
                                details
                                    .get("description")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or(""),
                            )
                            .with_version(
                                details
                                    .get("version")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or(""),
                            )
                            .installed(true),
                    );
                }
            }
        }
        Ok(packages)
    }

    fn updates(&self) -> Result<Vec<Update>> {
        if !self.node_modules().is_dir() {
            return Ok(Vec::new());
        }
        let result = self.run_npm(
            &["outdated", "--global", "--json"],
            &RunOptions::new().check(false).timeout(180),
        )?;
        if !matches!(result.returncode, 0 | 1) {
            return Err(CommandError {
                message: if result.stderr.trim().is_empty() {
                    "npm could not check for package updates.".into()
                } else {
                    result.stderr.trim().to_string()
                },
                returncode: Some(result.returncode),
                output: result.stderr.clone(),
            });
        }
        let data: serde_json::Value = serde_json::from_str(if result.stdout.trim().is_empty() {
            "{}"
        } else {
            &result.stdout
        })
        .map_err(|e| CommandError::new(format!("npm returned invalid update data: {e}")))?;
        let mut updates = Vec::new();
        if let Some(object) = data.as_object() {
            for (name, item) in object {
                if item.is_object() {
                    updates.push(Update::new(
                        self.name(),
                        name.clone(),
                        item.get("current").and_then(|v| v.as_str()).unwrap_or(""),
                        item.get("latest").and_then(|v| v.as_str()).unwrap_or(""),
                    ));
                }
            }
        }
        Ok(updates)
    }

    fn change(&self, action: &str, name: &str) -> Result<Output> {
        self.check_name(name)?;
        if action == "install" {
            let _ = std::fs::create_dir_all(&self.prefix);
            self.run_npm(
                &["install", "--global", "--", name],
                &RunOptions::new().timeout(1800),
            )
        } else {
            self.run_npm(
                &["uninstall", "--global", "--", name],
                &RunOptions::new().timeout(1800),
            )
        }
    }

    fn update_package(&self, name: &str) -> Result<Output> {
        self.check_name(name)?;
        let _ = std::fs::create_dir_all(&self.prefix);
        self.run_npm(
            &["install", "--global", "--", name],
            &RunOptions::new().timeout(1800),
        )
    }

    fn update_all(&self) -> Result<Output> {
        if !self.node_modules().is_dir() {
            return Ok(Output {
                stdout: String::new(),
                stderr: String::new(),
                returncode: 0,
            });
        }
        self.run_npm(&["update", "--global"], &RunOptions::new().timeout(3600))
    }
}

// ---- AppImage --------------------------------------------------------------

pub struct AppImageManager {
    base: Base,
    catalog: AppImageCatalog,
    store: AppImageStore,
}

impl AppImageManager {
    pub fn new(distribution: Distribution) -> Self {
        Self {
            base: Base {
                name: "AppImage",
                command: "",
                families: &[],
                universal: true,
                platforms: &["linux"],
                distribution,
            },
            catalog: AppImageCatalog::new(),
            store: AppImageStore::new(),
        }
    }
}

impl PackageManager for AppImageManager {
    base_methods!();

    fn available(&self) -> bool {
        true
    }

    fn search(&self, query: &str) -> Result<Vec<Package>> {
        self.catalog.search(query)
    }

    fn installed(&self) -> Result<Vec<Package>> {
        self.store.list()
    }

    fn updates(&self) -> Result<Vec<Update>> {
        Ok(Vec::new())
    }

    fn install(&self, name: &str) -> Result<Output> {
        self.store
            .install_file(std::path::Path::new(name), "", "")
            .map(|_| Output {
                stdout: String::new(),
                stderr: String::new(),
                returncode: 0,
            })
    }

    fn install_catalog_item(&self, package: &Package) -> Result<Output> {
        let downloaded = self.catalog.download(package)?;
        let result = self
            .store
            .install_file(&downloaded, &package.description, &package.version)
            .map(|_| Output {
                stdout: String::new(),
                stderr: String::new(),
                returncode: 0,
            });
        let _ = std::fs::remove_file(&downloaded);
        result
    }

    fn remove(&self, name: &str) -> Result<Output> {
        self.store.remove(name).map(|_| Output {
            stdout: String::new(),
            stderr: String::new(),
            returncode: 0,
        })
    }

    fn update_package(&self, name: &str) -> Result<Output> {
        self.store.update(name)
    }

    fn change(&self, _action: &str, _name: &str) -> Result<Output> {
        Err(CommandError::new(
            "AppImage does not support this operation.",
        ))
    }

    fn update_all(&self) -> Result<Output> {
        Err(CommandError::new(
            "AppImages can only be updated individually when AppImageUpdate is installed.",
        ))
    }

    fn updater_available(&self) -> bool {
        self.store.updater_available()
    }
}

// ---- Generic catalogue adapter ----------------------------------------------

pub struct GenericManager {
    distribution: Distribution,
    definition: Definition,
}

impl GenericManager {
    pub fn new(distribution: Distribution, definition: Definition) -> Self {
        Self {
            distribution,
            definition,
        }
    }

    fn execute(&self, operation: &str, value: Option<&str>) -> Result<Option<Output>> {
        let Some(spec) = self.definition.commands.get(operation) else {
            return Ok(None);
        };
        let placeholder = if operation == "search" {
            "{query}"
        } else {
            "{name}"
        };
        let replacement = value.unwrap_or("");
        let argv: Vec<String> = spec
            .argv
            .iter()
            .map(|part| part.replace(placeholder, replacement))
            .collect();
        let mut options = RunOptions::new()
            .timeout(spec.timeout.unwrap_or(180))
            .check(spec.check.unwrap_or(true));
        if spec.privileged.unwrap_or(false) {
            options = options.privileged();
        }
        run(&argv, &options).map(Some)
    }

    fn records(&self, operation: &str, output: &str) -> Vec<(String, String, String, String)> {
        let Some(spec) = self.definition.commands.get(operation) else {
            return Vec::new();
        };
        let columns = &spec.columns;
        let mut records = Vec::new();
        for line in output.lines() {
            if line.trim().is_empty() {
                continue;
            }
            let fields: Vec<&str> = line.split(&columns.delimiter).collect();
            let field = |index: Option<usize>| -> String {
                index
                    .and_then(|i| fields.get(i))
                    .map(|f| f.trim().to_string())
                    .unwrap_or_default()
            };
            let name = field(columns.name);
            if !name.is_empty() {
                records.push((
                    name,
                    field(columns.version),
                    field(columns.description),
                    field(columns.new_version),
                ));
            }
        }
        records
    }
}

impl PackageManager for GenericManager {
    fn name(&self) -> &str {
        &self.definition.name
    }
    fn command(&self) -> &str {
        &self.definition.command
    }
    fn compatible(&self) -> bool {
        if !self
            .definition
            .platforms
            .contains(&self.distribution.platform)
        {
            return false;
        }
        self.definition.universal
            || self.distribution.matches(
                &self
                    .definition
                    .families
                    .iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>(),
            )
    }

    fn search(&self, query: &str) -> Result<Vec<Package>> {
        let result = self.execute("search", Some(query))?.unwrap_or(Output {
            stdout: String::new(),
            stderr: String::new(),
            returncode: 0,
        });
        let mut packages: Vec<Package> = self
            .records("search", &result.stdout)
            .into_iter()
            .map(|(name, version, description, _)| {
                Package::new(self.name(), name)
                    .with_description(description)
                    .with_version(version)
            })
            .collect();
        packages.truncate(50);
        Ok(packages)
    }

    fn installed(&self) -> Result<Vec<Package>> {
        let result = self.execute("installed", None)?.unwrap_or(Output {
            stdout: String::new(),
            stderr: String::new(),
            returncode: 0,
        });
        Ok(self
            .records("installed", &result.stdout)
            .into_iter()
            .map(|(name, version, description, _)| {
                Package::new(self.name(), name)
                    .with_description(description)
                    .with_version(version)
                    .installed(true)
            })
            .collect())
    }

    fn updates(&self) -> Result<Vec<Update>> {
        if !self.definition.commands.contains_key("updates") {
            return Ok(Vec::new());
        }
        let result = self.execute("updates", None)?.unwrap_or(Output {
            stdout: String::new(),
            stderr: String::new(),
            returncode: 0,
        });
        Ok(self
            .records("updates", &result.stdout)
            .into_iter()
            .map(|(name, version, _, new_version)| {
                let new_version = if new_version.is_empty() {
                    version.clone()
                } else {
                    new_version
                };
                Update::new(self.name(), name, version, new_version)
            })
            .collect())
    }

    fn change(&self, action: &str, name: &str) -> Result<Output> {
        check_package_name(name)?;
        let operation = if action == "install" {
            "install"
        } else {
            "remove"
        };
        if !self.definition.commands.contains_key(operation) {
            return Err(CommandError::new(format!(
                "{} does not support {operation}.",
                self.name()
            )));
        }
        Ok(self.execute(operation, Some(name))?.unwrap_or(Output {
            stdout: String::new(),
            stderr: String::new(),
            returncode: 0,
        }))
    }

    fn update_package(&self, name: &str) -> Result<Output> {
        check_package_name(name)?;
        if !self.definition.commands.contains_key("update") {
            return Err(CommandError::new(format!(
                "{} does not support individual upgrades.",
                self.name()
            )));
        }
        Ok(self.execute("update", Some(name))?.unwrap_or(Output {
            stdout: String::new(),
            stderr: String::new(),
            returncode: 0,
        }))
    }

    fn update_all(&self) -> Result<Output> {
        if !self.definition.commands.contains_key("update_all") {
            return Err(CommandError::new(format!(
                "{} does not support bulk upgrades",
                self.name()
            )));
        }
        Ok(self.execute("update_all", None)?.unwrap_or(Output {
            stdout: String::new(),
            stderr: String::new(),
            returncode: 0,
        }))
    }
}

// ---- Registry ---------------------------------------------------------------

/// Create built-in adapters and any compatible catalogue-defined managers.
pub fn create_managers(distribution: &Distribution, refresh_catalog: bool) -> Vec<Manager> {
    let d = || distribution.clone();
    let mut managers: Vec<Manager> = vec![
        Arc::new(AptManager::new(d())),
        Arc::new(ApkManager::new(d())),
        Arc::new(PacmanManager::new(d())),
        Arc::new(DnfManager::new(d())),
        Arc::new(ZypperManager::new(d())),
        Arc::new(XbpsManager::new(d())),
        Arc::new(FlatpakManager::new(d())),
        Arc::new(SnapManager::new(d())),
        Arc::new(NixManager::new(d())),
        Arc::new(BrewManager::new(d())),
        Arc::new(MacPortsManager::new(d())),
        Arc::new(crate::winget::WingetManager::new(d())),
        Arc::new(ChocolateyManager::new(d())),
        Arc::new(ScoopManager::new(d())),
        Arc::new(NpmManager::new(d())),
        Arc::new(crate::python_manager::PythonPackageManager::new(d())),
        Arc::new(AppImageManager::new(d())),
    ];
    let mut known: Vec<String> = managers.iter().map(|m| m.name().to_lowercase()).collect();
    for definition in catalog::load_definitions(refresh_catalog) {
        if known.contains(&definition.name.to_lowercase()) {
            continue;
        }
        let manager = GenericManager::new(distribution.clone(), definition);
        if manager.compatible() {
            known.push(manager.name().to_lowercase());
            managers.push(Arc::new(manager));
        }
    }
    managers
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_names_are_validated() {
        assert!(valid_package_name("firefox"));
        assert!(valid_package_name("libstdc++6"));
        assert!(!valid_package_name("-rf"));
        assert!(!valid_package_name("a b"));
        assert!(!valid_package_name("a;rm"));
    }

    #[test]
    fn parses_batched_apt_policy() {
        let text = "firefox:\n  Installed: (none)\n  Candidate: 140.0.1\n  Version table:\n     140.0.1 500\nvlc:\n  Installed: 3.0.20\n  Candidate: (none)\n";
        let versions = parse_apt_policy(text);
        assert_eq!(versions.get("firefox").map(|s| s.as_str()), Some("140.0.1"));
        assert!(!versions.contains_key("vlc"));
    }

    #[test]
    fn splits_name_and_version() {
        assert_eq!(
            split_name_version("musl-1.2.5-r0"),
            ("musl".into(), "1.2.5-r0".into())
        );
        assert_eq!(split_name_version("bash"), ("bash".into(), String::new()));
    }

    #[test]
    fn npm_names() {
        assert!(valid_npm_name("typescript"));
        assert!(valid_npm_name("@types/node"));
        assert!(!valid_npm_name("@types"));
        assert!(!valid_npm_name("a/b/c"));
    }
}
