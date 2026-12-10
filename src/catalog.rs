//! Validated, remotely refreshed package-manager definitions.
//! Mirrors `pacify/manager_catalog.py`, including its safety validation:
//! definitions are JSON data, commands are argv arrays, shell-like syntax and
//! interpreter executables are rejected.

use serde::Deserialize;
use std::collections::HashMap;
use std::time::{Duration, SystemTime};

use crate::paths;

pub const CATALOG_URL: &str =
    "https://raw.githubusercontent.com/yoshi507/Pacify/main/pacify/manager-definitions.json";
pub const CATALOG_VERSION: u64 = 1;
const CACHE_MAX_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const MAX_CATALOG_BYTES: usize = 512 * 1024;
const DENIED_EXECUTABLES: &[&str] = &[
    "sh",
    "bash",
    "zsh",
    "dash",
    "cmd",
    "powershell",
    "pwsh",
    "python",
    "python3",
    "perl",
    "ruby",
    "node",
    "busybox",
    "env",
];

#[derive(Clone, Debug, Deserialize)]
pub struct Columns {
    #[serde(default = "default_delimiter")]
    pub delimiter: String,
    pub name: Option<usize>,
    pub version: Option<usize>,
    pub description: Option<usize>,
    pub new_version: Option<usize>,
}

fn default_delimiter() -> String {
    "\t".to_string()
}

impl Default for Columns {
    fn default() -> Self {
        Self {
            delimiter: default_delimiter(),
            name: None,
            version: None,
            description: None,
            new_version: None,
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct CommandSpec {
    pub argv: Vec<String>,
    #[serde(default)]
    pub columns: Columns,
    pub timeout: Option<u64>,
    pub check: Option<bool>,
    pub privileged: Option<bool>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Definition {
    pub name: String,
    pub command: String,
    pub platforms: Vec<String>,
    #[serde(default)]
    pub families: Vec<String>,
    #[serde(default)]
    pub universal: bool,
    pub commands: HashMap<String, CommandSpec>,
}

fn builtin_definitions() -> Vec<Definition> {
    // Kept in code so packaged builds retain essential definitions offline.
    let raw = r#"[{
        "name": "OPKG",
        "command": "opkg",
        "platforms": ["linux"],
        "families": ["openwrt"],
        "commands": {
            "search": {"argv": ["opkg", "list", "{query}"],
                "columns": {"delimiter": " - ", "name": 0, "version": 1, "description": 2},
                "timeout": 120},
            "installed": {"argv": ["opkg", "list-installed"],
                "columns": {"delimiter": " - ", "name": 0, "version": 1, "description": 2},
                "timeout": 120},
            "install": {"argv": ["opkg", "install", "{name}"], "privileged": true, "timeout": 1800},
            "remove": {"argv": ["opkg", "remove", "{name}"], "privileged": true, "timeout": 1800},
            "update": {"argv": ["opkg", "install", "{name}"], "privileged": true, "timeout": 1800},
            "update_all": {"argv": ["opkg", "upgrade"], "privileged": true, "timeout": 3600}
        }
    }]"#;
    serde_json::from_str(raw).expect("builtin definitions are valid")
}

fn validate_definition(definition: &Definition) -> Result<(), String> {
    if definition.name.trim().is_empty() || definition.name.len() > 60 {
        return Err("Invalid manager name.".into());
    }
    let command = &definition.command;
    if command.is_empty()
        || !command
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        || DENIED_EXECUTABLES.contains(&command.to_lowercase().as_str())
    {
        return Err(format!("Invalid executable for {}.", definition.name));
    }
    if definition.platforms.is_empty()
        || !definition
            .platforms
            .iter()
            .all(|p| ["linux", "macos", "windows"].contains(&p.as_str()))
    {
        return Err(format!("Invalid platforms for {}.", definition.name));
    }
    if definition.families.iter().any(|f| f.is_empty()) {
        return Err(format!(
            "Invalid distribution families for {}.",
            definition.name
        ));
    }
    for required in ["search", "installed", "install", "remove"] {
        if !definition.commands.contains_key(required) {
            return Err(format!("{} is missing required commands.", definition.name));
        }
    }
    for (operation, spec) in &definition.commands {
        if ![
            "search",
            "installed",
            "updates",
            "install",
            "remove",
            "update",
            "update_all",
        ]
        .contains(&operation.as_str())
        {
            return Err(format!("Unknown operation {operation:?}."));
        }
        if spec.argv.is_empty() || spec.argv.len() > 30 || spec.argv[0] != *command {
            return Err(format!(
                "{} commands must start with its declared executable.",
                definition.name
            ));
        }
        for argument in &spec.argv {
            if argument.len() > 300 {
                return Err(format!("Invalid argument in {} command.", definition.name));
            }
            if argument
                .chars()
                .any(|c| ['\n', '\r', ';', '|', '&', '`', '$', '>', '<'].contains(&c))
            {
                return Err(format!(
                    "Unsafe shell-like syntax in {} command.",
                    definition.name
                ));
            }
            let scrubbed = argument.replace("{query}", "").replace("{name}", "");
            if scrubbed.contains('{') || scrubbed.contains('}') {
                return Err(format!(
                    "Unsupported placeholder in {} command.",
                    definition.name
                ));
            }
        }
        if let Some(timeout) = spec.timeout {
            if !(1..=3600).contains(&timeout) {
                return Err(format!(
                    "Invalid timeout for {} {operation}.",
                    definition.name
                ));
            }
        }
        if ["search", "installed", "updates"].contains(&operation.as_str())
            && spec.columns.name.is_none()
        {
            return Err(format!(
                "{} {operation} needs a name column.",
                definition.name
            ));
        }
        if spec.columns.delimiter.is_empty() || spec.columns.delimiter.len() > 8 {
            return Err(format!(
                "Invalid delimiter for {} {operation}.",
                definition.name
            ));
        }
    }
    Ok(())
}

pub fn validate_catalog(payload: &serde_json::Value) -> Result<Vec<Definition>, String> {
    if payload.get("schema").and_then(|v| v.as_u64()) != Some(CATALOG_VERSION) {
        return Err("Unsupported manager catalogue schema.".into());
    }
    let managers = payload
        .get("managers")
        .and_then(|v| v.as_array())
        .ok_or("Invalid manager catalogue.")?;
    if managers.len() > 200 {
        return Err("Invalid manager catalogue.".into());
    }
    let mut validated = Vec::new();
    let mut seen = Vec::new();
    for item in managers {
        let definition: Definition =
            serde_json::from_value(item.clone()).map_err(|e| e.to_string())?;
        validate_definition(&definition)?;
        let key = definition.name.to_lowercase();
        if seen.contains(&key) {
            return Err(format!("Duplicate manager: {}", definition.name));
        }
        seen.push(key);
        validated.push(definition);
    }
    Ok(validated)
}

fn merge_definitions(base: Vec<Definition>, updates: Vec<Definition>) -> Vec<Definition> {
    let mut merged: Vec<Definition> = base;
    for update in updates {
        if let Some(existing) = merged
            .iter_mut()
            .find(|d| d.name.to_lowercase() == update.name.to_lowercase())
        {
            *existing = update;
        } else {
            merged.push(update);
        }
    }
    merged
}

/// Load built-ins and cached definitions, then refresh from the fixed HTTPS
/// URL when the cache is stale. Offline startup keeps working, as before.
pub fn load_definitions(refresh: bool) -> Vec<Definition> {
    let mut definitions = builtin_definitions();
    let cache_path = paths::cache_dir().join("manager-definitions.json");
    let mut cache_is_fresh = false;
    if let Ok(text) = std::fs::read_to_string(&cache_path) {
        if let Ok(payload) = serde_json::from_str::<serde_json::Value>(&text) {
            if let Ok(cached) = validate_catalog(&payload) {
                definitions = merge_definitions(definitions, cached);
                if let Ok(modified) = std::fs::metadata(&cache_path).and_then(|m| m.modified()) {
                    cache_is_fresh = SystemTime::now()
                        .duration_since(modified)
                        .map(|age| age < CACHE_MAX_AGE)
                        .unwrap_or(false);
                }
            }
        }
    }
    if refresh && !cache_is_fresh {
        // 2.5s in Python; ureq takes whole seconds here, so 3s.
        if let Some(body) = paths::https_get(CATALOG_URL, 3, MAX_CATALOG_BYTES) {
            if let Ok(payload) = serde_json::from_slice::<serde_json::Value>(&body) {
                if let Ok(remote) = validate_catalog(&payload) {
                    definitions = merge_definitions(definitions, remote);
                    if let Some(parent) = cache_path.parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    let temporary = cache_path.with_extension("tmp");
                    if std::fs::write(
                        &temporary,
                        serde_json::to_string_pretty(&payload).unwrap_or_default(),
                    )
                    .is_ok()
                    {
                        let _ = std::fs::rename(&temporary, &cache_path);
                    }
                }
            }
        }
    }
    definitions
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_opkg_is_valid() {
        for definition in builtin_definitions() {
            validate_definition(&definition).unwrap();
        }
    }

    #[test]
    fn shell_executables_are_rejected() {
        let payload = serde_json::json!({
            "schema": 1,
            "managers": [{
                "name": "Evil", "command": "bash", "platforms": ["linux"],
                "commands": {
                    "search": {"argv": ["bash", "-c", "x"], "columns": {"name": 0}},
                    "installed": {"argv": ["bash", "-c", "x"], "columns": {"name": 0}},
                    "install": {"argv": ["bash", "-c", "x"]},
                    "remove": {"argv": ["bash", "-c", "x"]}
                }
            }]
        });
        assert!(validate_catalog(&payload).is_err());
    }
}
