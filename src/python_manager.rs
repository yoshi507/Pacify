//! Python 3 / PyPI adapter: each package gets its own virtual environment,
//! exactly as in `pacify/managers/python.py`. Entry points are linked into
//! the user's local bin directory (copied on Windows).

use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::distro::Distribution;
use crate::managers::PackageManager;
use crate::model::{Package, Update};
use crate::paths;
use crate::runner::{executable, run, CommandError, Output, Result, RunOptions};

const EXCLUDED_SCRIPTS: [&str; 7] = [
    "activate",
    "activate.csh",
    "activate.fish",
    "pip",
    "pip3",
    "python",
    "python3",
];

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Record {
    name: String,
    #[serde(default)]
    environment: String,
    #[serde(default)]
    links: Vec<String>,
}

pub struct PythonPackageManager {
    distribution: Distribution,
    root: PathBuf,
    bin_directory: PathBuf,
    manifest: PathBuf,
    ready_until: Mutex<Option<Instant>>,
}

impl PythonPackageManager {
    pub fn new(distribution: Distribution) -> Self {
        let (root, bin_directory) = if cfg!(windows) {
            let data = std::env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .unwrap_or_else(|| paths::home_dir().join("AppData").join("Local"))
                .join("Pacify");
            (data.join("python-packages"), data.join("bin"))
        } else if distribution.platform == "macos" {
            let data = paths::home_dir()
                .join("Library")
                .join("Application Support")
                .join("Pacify");
            (
                data.join("python-packages"),
                paths::home_dir().join(".local").join("bin"),
            )
        } else {
            (
                paths::home_dir()
                    .join(".local")
                    .join("share")
                    .join("pacify")
                    .join("python-packages"),
                paths::home_dir().join(".local").join("bin"),
            )
        };
        let manifest = root.join("installed.json");
        Self {
            distribution,
            root,
            bin_directory,
            manifest,
            ready_until: Mutex::new(None),
        }
    }

    fn python_executable(&self) -> Option<String> {
        if cfg!(windows) {
            // The Python build used sys.executable when not frozen; the Rust
            // binary is not Python, so locate an installed interpreter.
            executable("python").or_else(|| executable("python3"))
        } else {
            Some("python3".to_string())
        }
    }

    fn scripts_directory(&self) -> &'static str {
        if cfg!(windows) {
            "Scripts"
        } else {
            "bin"
        }
    }

    fn venv_python(&self) -> &'static str {
        if cfg!(windows) {
            "python.exe"
        } else {
            "python"
        }
    }

    fn records(&self) -> Result<Vec<Record>> {
        let text = match std::fs::read_to_string(&self.manifest) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => {
                return Err(CommandError::new(format!(
                    "Could not read Python package tracking data: {error}"
                )))
            }
        };
        let value: serde_json::Value = serde_json::from_str(&text).map_err(|error| {
            CommandError::new(format!(
                "Could not read Python package tracking data: {error}"
            ))
        })?;
        let Some(list) = value.as_array() else {
            return Err(CommandError::new(
                "Python package tracking data has an invalid format.",
            ));
        };
        Ok(list
            .iter()
            .filter_map(|item| serde_json::from_value::<Record>(item.clone()).ok())
            .filter(|record| valid_pypi_name(&record.name))
            .collect())
    }

    fn record(&self, name: &str) -> Result<Option<Record>> {
        let normalized = normalized(name);
        Ok(self
            .records()?
            .into_iter()
            .find(|record| normalized_name(&record.name) == normalized))
    }

    fn environment(&self, record: &Record) -> Option<PathBuf> {
        let path = std::fs::canonicalize(&record.environment).ok()?;
        let root = std::fs::canonicalize(&self.root).ok()?;
        if path.parent() == Some(root.as_path()) && path.is_dir() {
            Some(path)
        } else {
            None
        }
    }

    fn write_records(&self, records: &[Record]) -> Result<()> {
        std::fs::create_dir_all(&self.root).map_err(|e| {
            CommandError::new(format!("Could not create Python package directory: {e}"))
        })?;
        let temporary = self.root.join(format!("installed.{}.tmp", unique_suffix()));
        let result = (|| -> Result<()> {
            let text = serde_json::to_string_pretty(records)
                .map_err(|e| CommandError::new(e.to_string()))?;
            std::fs::write(&temporary, format!("{text}\n")).map_err(|e| {
                CommandError::new(format!("Could not write Python package tracking data: {e}"))
            })?;
            std::fs::rename(&temporary, &self.manifest).map_err(|e| {
                CommandError::new(format!("Could not write Python package tracking data: {e}"))
            })?;
            Ok(())
        })();
        let _ = std::fs::remove_file(&temporary);
        result
    }

    fn pip_list(&self, environment: &Path, outdated: bool) -> Result<Vec<serde_json::Value>> {
        let python = environment
            .join(self.scripts_directory())
            .join(self.venv_python());
        let mut argv: Vec<String> = vec![
            python.to_string_lossy().into_owned(),
            "-m".into(),
            "pip".into(),
            "list".into(),
        ];
        if outdated {
            argv.push("--outdated".into());
        }
        argv.push("--format=json".into());
        let result = run(
            &argv,
            &RunOptions::new().timeout(if outdated { 120 } else { 60 }),
        )?;
        serde_json::from_str::<Vec<serde_json::Value>>(&result.stdout).map_err(|error| {
            CommandError::new(format!(
                "Python environment returned invalid {} data: {error}",
                if outdated { "update" } else { "package" }
            ))
        })
    }

    fn installed_package(&self, record: &Record) -> Result<Option<Package>> {
        let Some(environment) = self.environment(record) else {
            return Ok(None);
        };
        let installed = self.pip_list(&environment, false)?;
        let root = normalized_name(&record.name);
        let version = installed
            .iter()
            .find(|item| {
                item.get("name")
                    .and_then(|n| n.as_str())
                    .map(|n| normalized_name(n) == root)
                    .unwrap_or(false)
            })
            .and_then(|item| item.get("version"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        Ok(Some(
            Package::new(self.name(), record.name.clone())
                .with_version(version)
                .installed(true),
        ))
    }

    fn environment_updates(&self, record: &Record) -> Result<Vec<Update>> {
        let Some(environment) = self.environment(record) else {
            return Ok(Vec::new());
        };
        let packages = self.pip_list(&environment, true)?;
        let root = normalized_name(&record.name);
        Ok(packages
            .iter()
            .filter(|item| {
                item.get("name")
                    .and_then(|n| n.as_str())
                    .map(|n| normalized_name(n) == root)
                    .unwrap_or(false)
            })
            .map(|item| {
                Update::new(
                    self.name(),
                    record.name.clone(),
                    item.get("version").and_then(|v| v.as_str()).unwrap_or(""),
                    item.get("latest_version")
                        .and_then(|v| v.as_str())
                        .unwrap_or(""),
                )
            })
            .collect())
    }

    fn map_records<T, F>(&self, work: F) -> Result<Vec<T>>
    where
        T: Send,
        F: Fn(&Self, &Record) -> Result<T> + Sync,
    {
        let records = self.records()?;
        // All environments in parallel (Python capped this at 4 workers),
        // results kept in record order.
        let results: Vec<Result<T>> = std::thread::scope(|scope| {
            let handles: Vec<_> = records
                .iter()
                .map(|record| {
                    let work = &work;
                    scope.spawn(move || work(self, record))
                })
                .collect();
            handles
                .into_iter()
                .map(|handle| handle.join().expect("python worker panicked"))
                .collect()
        });
        results.into_iter().collect()
    }

    fn install_package(&self, name: &str) -> Result<Output> {
        let normalized = normalized_name(name);
        std::fs::create_dir_all(&self.root).map_err(|e| {
            CommandError::new(format!("Could not create Python package directory: {e}"))
        })?;
        let temporary = self.root.join(format!(".install-{}", unique_suffix()));
        std::fs::create_dir_all(&temporary).map_err(|e| {
            CommandError::new(format!("Could not create temporary environment: {e}"))
        })?;
        let mut cleanup: Option<PathBuf> = Some(temporary.clone());
        let mut links: Vec<String> = Vec::new();

        let attempt = (|| -> Result<String> {
            let python_executable = self
                .python_executable()
                .ok_or_else(|| CommandError::new("Python 3 is not installed."))?;
            run(
                &[
                    python_executable,
                    "-m".into(),
                    "venv".into(),
                    temporary.to_string_lossy().into_owned(),
                ],
                &RunOptions::new().timeout(120),
            )?;
            let python = temporary
                .join(self.scripts_directory())
                .join(self.venv_python());
            run(
                &[
                    python.to_string_lossy().into_owned(),
                    "-m".into(),
                    "pip".into(),
                    "install".into(),
                    "--disable-pip-version-check".into(),
                    name.to_string(),
                ],
                &RunOptions::new().timeout(1800),
            )?;
            let installed = self.pip_list(&temporary, false)?;
            let version = installed
                .iter()
                .find(|item| {
                    item.get("name")
                        .and_then(|n| n.as_str())
                        .map(|n| normalized_name(n) == normalized)
                        .unwrap_or(false)
                })
                .and_then(|item| item.get("version"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if version.is_empty() {
                return Err(CommandError::new(format!(
                    "pip installed {name} but did not report it as installed."
                )));
            }

            let environment = self.root.join(&normalized);
            if let Some(previous) = self.record(name)? {
                self.remove_owned_links(&previous);
                if let Some(previous_environment) = self.environment(&previous) {
                    std::fs::remove_dir_all(&previous_environment).map_err(|e| {
                        CommandError::new(format!(
                            "Could not remove previous Python environment: {e}"
                        ))
                    })?;
                }
            }
            std::fs::rename(&temporary, &environment).map_err(|e| {
                CommandError::new(format!("Could not install Python environment: {e}"))
            })?;
            cleanup = Some(environment.clone());
            links = self.link_entry_points(&environment)?;

            let mut records: Vec<Record> = self
                .records()?
                .into_iter()
                .filter(|record| normalized_name(&record.name) != normalized)
                .collect();
            records.push(Record {
                name: name.to_string(),
                environment: environment.to_string_lossy().into_owned(),
                links: links.clone(),
            });
            self.write_records(&records)?;
            cleanup = None;
            Ok(version)
        })();

        match attempt {
            Ok(version) => Ok(Output {
                stdout: format!("Installed {name} {version}"),
                stderr: String::new(),
                returncode: 0,
            }),
            Err(error) => {
                self.remove_owned_links(&Record {
                    name: name.to_string(),
                    environment: String::new(),
                    links,
                });
                if let Some(path) = cleanup {
                    if path.exists() {
                        let _ = std::fs::remove_dir_all(path);
                    }
                }
                Err(error)
            }
        }
    }

    fn link_entry_points(&self, environment: &Path) -> Result<Vec<String>> {
        std::fs::create_dir_all(&self.bin_directory)
            .map_err(|e| CommandError::new(format!("Could not create local bin directory: {e}")))?;
        let scripts = environment.join(self.scripts_directory());
        if !scripts.is_dir() {
            return Ok(Vec::new());
        }
        let mut entries: Vec<PathBuf> = std::fs::read_dir(&scripts)
            .map_err(|e| CommandError::new(format!("Could not read entry points: {e}")))?
            .flatten()
            .map(|entry| entry.path())
            .collect();
        entries.sort();
        let mut links = Vec::new();
        for script in entries {
            let Some(file_name) = script.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if EXCLUDED_SCRIPTS.contains(&file_name)
                || file_name.starts_with("python")
                || file_name.starts_with("pip")
                || !file_name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || ['.', '_', '+', '-'].contains(&c))
                || !script.is_file()
            {
                continue;
            }
            let destination = self.bin_directory.join(file_name);
            if destination.exists() || destination.symlink_metadata().is_ok() {
                continue;
            }
            if cfg!(windows) {
                std::fs::copy(&script, &destination)
                    .map_err(|e| CommandError::new(format!("Could not link entry point: {e}")))?;
                let stem = script
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let companion = script.with_file_name(format!("{stem}-script.py"));
                if companion.is_file() {
                    let companion_destination =
                        self.bin_directory.join(companion.file_name().unwrap());
                    std::fs::copy(&companion, &companion_destination).map_err(|e| {
                        CommandError::new(format!("Could not link entry point: {e}"))
                    })?;
                    links.push(companion_destination.to_string_lossy().into_owned());
                }
            } else {
                #[cfg(unix)]
                std::os::unix::fs::symlink(&script, &destination)
                    .map_err(|e| CommandError::new(format!("Could not link entry point: {e}")))?;
            }
            links.push(destination.to_string_lossy().into_owned());
        }
        Ok(links)
    }

    fn remove_owned_links(&self, record: &Record) {
        let Ok(bin_directory) = std::fs::canonicalize(&self.bin_directory) else {
            return;
        };
        let Ok(package_root) = std::fs::canonicalize(&self.root) else {
            return;
        };
        for link in &record.links {
            let path = PathBuf::from(link);
            let Some(parent) = path.parent() else {
                continue;
            };
            if std::fs::canonicalize(parent).ok().as_deref() != Some(bin_directory.as_path()) {
                continue;
            }
            if cfg!(windows) {
                if path.is_file()
                    && path
                        .symlink_metadata()
                        .map(|m| !m.file_type().is_symlink())
                        .unwrap_or(false)
                {
                    let _ = std::fs::remove_file(&path);
                }
                continue;
            }
            if !path
                .symlink_metadata()
                .map(|m| m.file_type().is_symlink())
                .unwrap_or(false)
            {
                continue;
            }
            let target = std::fs::canonicalize(&path).unwrap_or_else(|_| {
                // Broken symlink: resolve the stored target lexically.
                let raw = std::fs::read_link(&path).unwrap_or_default();
                let joined = if raw.is_absolute() {
                    raw
                } else {
                    parent.join(raw)
                };
                normalize_path(&joined)
            });
            let expected_environment = package_root.join(normalized_name(&record.name));
            let parent_is_bin = target
                .parent()
                .and_then(|p| p.file_name())
                .map(|n| n == "bin")
                .unwrap_or(false);
            let grandparent = target.parent().and_then(|p| p.parent());
            let great_grandparent = grandparent.and_then(|p| p.parent());
            if parent_is_bin
                && grandparent == Some(expected_environment.as_path())
                && great_grandparent == Some(package_root.as_path())
            {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
}

fn normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn unique_suffix() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!(
        "{}-{}-{}",
        std::process::id(),
        nanos,
        COUNTER.fetch_add(1, Ordering::Relaxed)
    )
}

pub fn valid_pypi_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphanumeric() => {}
        _ => return false,
    }
    name.chars()
        .all(|c| c.is_ascii_alphanumeric() || ['.', '_', '-'].contains(&c))
}

fn check_name(name: &str) -> Result<()> {
    if valid_pypi_name(name) {
        Ok(())
    } else {
        Err(CommandError::new(format!(
            "Invalid PyPI package name: {name:?}"
        )))
    }
}

pub fn normalized_name(name: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for c in name.to_lowercase().chars() {
        if ['-', '_', '.'].contains(&c) {
            if !last_dash {
                out.push('-');
                last_dash = true;
            }
        } else {
            out.push(c);
            last_dash = false;
        }
    }
    out
}

fn normalized(name: &str) -> String {
    normalized_name(name)
}

impl PackageManager for PythonPackageManager {
    fn name(&self) -> &str {
        "Python 3"
    }
    fn command(&self) -> &str {
        "python3"
    }
    fn compatible(&self) -> bool {
        ["linux", "macos", "windows"].contains(&self.distribution.platform.as_str())
    }
    fn available(&self) -> bool {
        if cfg!(windows) {
            self.compatible() && self.python_executable().is_some()
        } else {
            self.compatible() && executable("python3").is_some()
        }
    }
    fn ready(&self) -> bool {
        if !self.available() {
            return false;
        }
        // Only a positive answer is cached (60s), like the Python version.
        if let Ok(guard) = self.ready_until.lock() {
            if guard.map(|until| Instant::now() < until).unwrap_or(false) {
                return true;
            }
        }
        let Some(python) = self.python_executable() else {
            return false;
        };
        match run(
            &[python, "-c".into(), "import venv, ensurepip".into()],
            &RunOptions::new().timeout(10),
        ) {
            Ok(_) => {
                if let Ok(mut guard) = self.ready_until.lock() {
                    *guard = Some(Instant::now() + Duration::from_secs(60));
                }
                true
            }
            Err(_) => {
                if let Ok(mut guard) = self.ready_until.lock() {
                    *guard = None;
                }
                false
            }
        }
    }

    fn search(&self, query: &str) -> Result<Vec<Package>> {
        check_name(query)?;
        // PyPI has no public text-search API: exact-name lookup only.
        let url = format!(
            "https://pypi.org/pypi/{}/json",
            paths::url_escape_segment(query)
        );
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(20)))
            .http_status_as_error(false)
            .build();
        let agent: ureq::Agent = config.into();
        let mut response = agent
            .get(&url)
            .header("User-Agent", "Pacify/1.0")
            .header("Accept", "application/json")
            .call()
            .map_err(|error| CommandError::new(format!("PyPI search failed: {error}")))?;
        let status = response.status().as_u16();
        if status == 404 {
            return Ok(Vec::new());
        }
        if status != 200 {
            return Err(CommandError::new(format!(
                "PyPI search failed: HTTP {status}"
            )));
        }
        use std::io::Read;
        let mut body = Vec::new();
        response
            .body_mut()
            .as_reader()
            .take(4 * 1024 * 1024 + 1)
            .read_to_end(&mut body)
            .map_err(|error| CommandError::new(format!("PyPI search failed: {error}")))?;
        if body.len() > 4 * 1024 * 1024 {
            return Err(CommandError::new(
                "PyPI metadata exceeds the 4 MiB safety limit.",
            ));
        }
        let data: serde_json::Value = serde_json::from_slice(&body)
            .map_err(|error| CommandError::new(format!("PyPI search failed: {error}")))?;
        let info = data.get("info").cloned().unwrap_or_default();
        let text = |key: &str| {
            info.get(key)
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string()
        };
        let name = text("name");
        Ok(vec![Package::new(
            self.name(),
            if name.is_empty() {
                query.to_string()
            } else {
                name
            },
        )
        .with_description(text("summary"))
        .with_version(text("version"))])
    }

    fn installed(&self) -> Result<Vec<Package>> {
        Ok(self
            .map_records(|manager, record| manager.installed_package(record))?
            .into_iter()
            .flatten()
            .collect())
    }

    fn updates(&self) -> Result<Vec<Update>> {
        Ok(self
            .map_records(|manager, record| manager.environment_updates(record))?
            .into_iter()
            .flatten()
            .collect())
    }

    fn change(&self, action: &str, name: &str) -> Result<Output> {
        check_name(name)?;
        if action == "install" {
            self.install_package(name)
        } else {
            self.remove(name)
        }
    }

    fn remove(&self, name: &str) -> Result<Output> {
        check_name(name)?;
        let normalized = normalized_name(name);
        let mut remaining = Vec::new();
        let mut found = false;
        for record in self.records()? {
            if normalized_name(&record.name) != normalized {
                remaining.push(record);
                continue;
            }
            found = true;
            let environment = self.environment(&record);
            self.remove_owned_links(&record);
            if let Some(environment) = environment {
                std::fs::remove_dir_all(&environment).map_err(|e| {
                    CommandError::new(format!("Could not remove Python environment: {e}"))
                })?;
            }
        }
        if !found {
            return Err(CommandError::new(format!(
                "Python package {name:?} is not installed by Pacify."
            )));
        }
        self.write_records(&remaining)?;
        Ok(Output {
            stdout: String::new(),
            stderr: String::new(),
            returncode: 0,
        })
    }

    fn update_package(&self, name: &str) -> Result<Output> {
        check_name(name)?;
        let record = self.record(name)?;
        let environment = record.as_ref().and_then(|r| self.environment(r));
        let (Some(record), Some(environment)) = (record, environment) else {
            return Err(CommandError::new(format!(
                "Python package {name:?} is not installed by Pacify."
            )));
        };
        let python = environment
            .join(self.scripts_directory())
            .join(self.venv_python());
        run(
            &[
                python.to_string_lossy().into_owned(),
                "-m".into(),
                "pip".into(),
                "install".into(),
                "--upgrade".into(),
                "--disable-pip-version-check".into(),
                record.name.clone(),
            ],
            &RunOptions::new().timeout(1800),
        )
    }

    fn update_all(&self) -> Result<Output> {
        for record in self.records()? {
            self.update_package(&record.name)?;
        }
        Ok(Output {
            stdout: String::new(),
            stderr: String::new(),
            returncode: 0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_names() {
        assert_eq!(normalized_name("Foo_Bar.Baz"), "foo-bar-baz");
        assert_eq!(normalized_name("a--b__c"), "a-b-c");
    }

    #[test]
    fn validates_names() {
        assert!(valid_pypi_name("requests"));
        assert!(!valid_pypi_name("-requests"));
        assert!(!valid_pypi_name("a/b"));
    }
}
