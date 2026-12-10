//! Operating-system / distribution detection.
//! Mirrors `pacify/os_release.py` from the Python version.

use std::collections::HashMap;
use std::path::Path;

#[derive(Clone, Debug)]
pub struct Distribution {
    pub identifier: String,
    pub identifier_like: Vec<String>,
    pub name: String,
    /// "linux", "macos", "windows", or the raw platform name.
    pub platform: String,
}

impl Distribution {
    pub fn detect(path: &Path) -> Self {
        let mut values: HashMap<String, String> = HashMap::new();
        if let Ok(text) = std::fs::read_to_string(path) {
            for line in text.lines() {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                let Some((key, value)) = line.split_once('=') else {
                    continue;
                };
                if !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                    continue;
                }
                values.insert(key.to_string(), unquote(value.trim()));
            }
        }
        Self {
            identifier: values
                .get("ID")
                .map(|v| v.to_lowercase())
                .unwrap_or_default(),
            identifier_like: values
                .get("ID_LIKE")
                .map(|v| v.split_whitespace().map(|s| s.to_lowercase()).collect())
                .unwrap_or_default(),
            name: values
                .get("PRETTY_NAME")
                .or_else(|| values.get("NAME"))
                .cloned()
                .unwrap_or_else(|| "Linux".to_string()),
            platform: "linux".to_string(),
        }
    }

    pub fn matches(&self, families: &[&str]) -> bool {
        families.iter().any(|family| {
            *family == self.identifier || self.identifier_like.iter().any(|like| like == family)
        })
    }
}

/// Minimal shell-style unquoting for os-release values.
fn unquote(value: &str) -> String {
    let mut out = String::new();
    let mut chars = value.chars().peekable();
    let mut quote: Option<char> = None;
    while let Some(c) = chars.next() {
        match quote {
            Some('"') => {
                if c == '"' {
                    quote = None;
                } else if c == '\\' {
                    if let Some(next) = chars.next() {
                        out.push(next);
                    }
                } else {
                    out.push(c);
                }
            }
            Some('\'') => {
                if c == '\'' {
                    quote = None;
                } else {
                    out.push(c);
                }
            }
            _ => {
                if c == '"' || c == '\'' {
                    quote = Some(c);
                } else if c == ' ' || c == '\t' {
                    // Unquoted values end at the first word, like shlex.split.
                    if !out.is_empty() {
                        break;
                    }
                } else {
                    out.push(c);
                }
            }
        }
    }
    out
}

pub fn current_distribution() -> Distribution {
    if cfg!(target_os = "macos") {
        Distribution {
            identifier: "macos".into(),
            identifier_like: Vec::new(),
            name: "macOS".into(),
            platform: "macos".into(),
        }
    } else if cfg!(windows) {
        Distribution {
            identifier: "windows".into(),
            identifier_like: Vec::new(),
            name: "Windows".into(),
            platform: "windows".into(),
        }
    } else if cfg!(target_os = "linux") {
        let path =
            std::env::var("PACIFY_OS_RELEASE").unwrap_or_else(|_| "/etc/os-release".to_string());
        Distribution::detect(Path::new(&path))
    } else {
        Distribution {
            identifier: std::env::consts::OS.into(),
            identifier_like: Vec::new(),
            name: std::env::consts::OS.into(),
            platform: "unsupported".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unquotes_os_release_values() {
        assert_eq!(unquote("\"Linux Mint 22\""), "Linux Mint 22");
        assert_eq!(unquote("ubuntu"), "ubuntu");
        assert_eq!(unquote("'Arch Linux'"), "Arch Linux");
    }

    #[test]
    fn matches_families() {
        let distro = Distribution {
            identifier: "linuxmint".into(),
            identifier_like: vec!["ubuntu".into(), "debian".into()],
            name: "Linux Mint".into(),
            platform: "linux".into(),
        };
        assert!(distro.matches(&["debian"]));
        assert!(distro.matches(&["arch", "ubuntu"]));
        assert!(!distro.matches(&["arch"]));
    }
}
