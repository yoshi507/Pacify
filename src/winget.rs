//! Windows Package Manager (winget) adapter.
//! Mirrors `pacify/managers/winget.py`, including its text-table parser
//! (winget has no JSON output mode).

use std::collections::HashMap;

use crate::distro::Distribution;
use crate::managers::PackageManager;
use crate::model::{Package, Update};
use crate::runner::{run, CommandError, Output, Result, RunOptions};

pub struct WingetManager {
    distribution: Distribution,
}

impl WingetManager {
    pub fn new(distribution: Distribution) -> Self {
        Self { distribution }
    }

    fn rows(&self, args: &[&str]) -> Result<Vec<HashMap<String, String>>> {
        let mut argv: Vec<String> = vec!["winget".to_string()];
        argv.extend(args.iter().map(|s| s.to_string()));
        let result = run(&argv, &RunOptions::new().check(false).timeout(180))?;
        let output = result.stdout.clone();
        let rows = match serde_json::from_str::<serde_json::Value>(&output) {
            Ok(payload) => items(&payload),
            Err(_) => parse_table(&output),
        };
        // winget exit codes are HRESULT-style; compare as unsigned.
        let code = result.returncode as u32;
        const NO_RESULTS: [u32; 2] = [0x8A15_0014, 0x8A15_002B];
        if result.returncode != 0 && rows.is_empty() && !NO_RESULTS.contains(&code) {
            return Err(CommandError {
                message: tail(&output, &result.stderr),
                returncode: Some(result.returncode),
                output: result.stderr.clone(),
            });
        }
        Ok(rows)
    }
}

fn field<'a>(item: &'a HashMap<String, String>, names: &[&str]) -> &'a str {
    for name in names {
        if let Some(value) = item.get(*name) {
            if !value.is_empty() {
                return value;
            }
        }
    }
    ""
}

pub fn valid_winget_id(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphanumeric() => {}
        _ => return false,
    }
    name.chars()
        .all(|c| c.is_ascii_alphanumeric() || ['.', '_', '+', '-'].contains(&c))
}

fn check_name(name: &str) -> Result<()> {
    if valid_winget_id(name) {
        Ok(())
    } else {
        Err(CommandError::new(format!(
            "Invalid winget package identifier: {name:?}"
        )))
    }
}

fn items(data: &serde_json::Value) -> Vec<HashMap<String, String>> {
    fn to_row(value: &serde_json::Value) -> Option<HashMap<String, String>> {
        let object = value.as_object()?;
        Some(
            object
                .iter()
                .filter_map(|(key, value)| value.as_str().map(|s| (key.clone(), s.to_string())))
                .collect(),
        )
    }
    if let Some(list) = data.as_array() {
        return list.iter().filter_map(to_row).collect();
    }
    let Some(object) = data.as_object() else {
        return Vec::new();
    };
    for key in ["Data", "data", "Packages", "packages"] {
        if let Some(list) = object.get(key).and_then(|v| v.as_array()) {
            return list.iter().filter_map(to_row).collect();
        }
    }
    if let Some(sources) = object
        .get("Sources")
        .or_else(|| object.get("sources"))
        .and_then(|v| v.as_array())
    {
        let mut rows = Vec::new();
        for source in sources {
            if let Some(packages) = source
                .get("Packages")
                .or_else(|| source.get("packages"))
                .and_then(|v| v.as_array())
            {
                rows.extend(packages.iter().filter_map(to_row));
            }
        }
        return rows;
    }
    Vec::new()
}

fn tail(text: &str, stderr: &str) -> String {
    let combined = format!("{stderr}\n{text}");
    let lines: Vec<&str> = combined
        .lines()
        .map(|line| line.trim())
        .filter(|line| {
            !line.is_empty()
                && !line
                    .chars()
                    .all(|c| ['-', '\\', '|', '/', ' '].contains(&c))
        })
        .collect();
    let start = lines.len().saturating_sub(3);
    let joined = lines[start..].join(" ");
    if joined.is_empty() {
        "Windows Package Manager failed.".to_string()
    } else {
        joined
    }
}

fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' && chars.peek() == Some(&'[') {
            chars.next();
            // Parameter/intermediate bytes, then one final byte @-~.
            for next in chars.by_ref() {
                if ('@'..='~').contains(&next) {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

pub fn parse_table(text: &str) -> Vec<HashMap<String, String>> {
    let text = strip_ansi(text);
    let lines: Vec<String> = text
        .split('\n')
        .map(|line| line.split('\r').last().unwrap_or("").trim_end().to_string())
        .collect();
    let mut header_index = None;
    for i in 1..lines.len() {
        let rule = lines[i].trim();
        if rule.len() >= 3 && rule.chars().all(|c| c == '-') && !lines[i - 1].trim().is_empty() {
            header_index = Some(i - 1);
            break;
        }
    }
    let Some(header_index) = header_index else {
        return Vec::new();
    };
    let header: Vec<char> = lines[header_index].chars().collect();
    // Columns are separated by runs of 2+ spaces (same rule as the Python
    // regex); single spaces stay inside a column title.
    let mut columns: Vec<(usize, String)> = Vec::new();
    let mut i = 0;
    while i < header.len() {
        while i < header.len() && header[i].is_whitespace() {
            i += 1;
        }
        if i >= header.len() {
            break;
        }
        let start = i;
        while i < header.len() {
            if header[i].is_whitespace()
                && header.get(i + 1).map(|c| c.is_whitespace()).unwrap_or(true)
            {
                break;
            }
            i += 1;
        }
        let title: String = header[start..i]
            .iter()
            .collect::<String>()
            .trim()
            .to_string();
        if !title.is_empty() {
            columns.push((start, title));
        }
        while i < header.len() && header[i].is_whitespace() {
            i += 1;
        }
    }

    let mut rows = Vec::new();
    for line in &lines[header_index + 2..] {
        if line.trim().is_empty() {
            break;
        }
        let chars: Vec<char> = line.chars().collect();
        let mut row = HashMap::new();
        for (n, (start, title)) in columns.iter().enumerate() {
            let end = columns
                .get(n + 1)
                .map(|(next_start, _)| *next_start)
                .unwrap_or(chars.len());
            let value: String = if *start < chars.len() {
                chars[*start..end.min(chars.len())].iter().collect()
            } else {
                String::new()
            };
            row.insert(title.clone(), value.trim().to_string());
        }
        rows.push(row);
    }
    rows
}

impl PackageManager for WingetManager {
    fn name(&self) -> &str {
        "winget"
    }
    fn command(&self) -> &str {
        "winget"
    }
    fn compatible(&self) -> bool {
        self.distribution.platform == "windows"
    }

    fn search(&self, query: &str) -> Result<Vec<Package>> {
        let rows = self.rows(&[
            "search",
            "--query",
            query,
            "--source",
            "winget",
            "--accept-source-agreements",
            "--disable-interactivity",
        ])?;
        let mut packages = Vec::new();
        for item in &rows {
            let identifier = field(item, &["PackageIdentifier", "Id", "id"]);
            if identifier.is_empty() || !valid_winget_id(identifier) {
                continue;
            }
            let name = field(item, &["PackageName", "Name", "name"]);
            let mut package =
                Package::new(self.name(), if name.is_empty() { identifier } else { name })
                    .with_description(field(item, &["Description", "description"]))
                    .with_version(field(item, &["Version", "PackageVersion", "version"]));
            package.source = Some(identifier.to_string());
            packages.push(package);
        }
        packages.truncate(50);
        Ok(packages)
    }

    fn installed(&self) -> Result<Vec<Package>> {
        let rows = self.rows(&[
            "list",
            "--accept-source-agreements",
            "--disable-interactivity",
        ])?;
        let mut packages = Vec::new();
        for item in &rows {
            let identifier = field(item, &["PackageIdentifier", "Id", "id"]);
            if identifier.is_empty() || !valid_winget_id(identifier) {
                continue;
            }
            let name = field(item, &["PackageName", "Name", "name"]);
            let mut package =
                Package::new(self.name(), if name.is_empty() { identifier } else { name })
                    .with_description(field(item, &["Description", "description"]))
                    .with_version(field(item, &["Version", "InstalledVersion", "version"]))
                    .installed(true);
            package.source = Some(identifier.to_string());
            packages.push(package);
        }
        Ok(packages)
    }

    fn updates(&self) -> Result<Vec<Update>> {
        let rows = self.rows(&[
            "upgrade",
            "--accept-source-agreements",
            "--disable-interactivity",
        ])?;
        Ok(rows
            .iter()
            .filter_map(|item| {
                let identifier = field(item, &["PackageIdentifier", "Id", "id"]);
                if identifier.is_empty() || !valid_winget_id(identifier) {
                    return None;
                }
                Some(Update::new(
                    self.name(),
                    identifier,
                    field(item, &["Version", "InstalledVersion", "CurrentVersion"]),
                    field(item, &["Available", "AvailableVersion"]),
                ))
            })
            .collect())
    }

    fn change(&self, action: &str, name: &str) -> Result<Output> {
        check_name(name)?;
        let argv: Vec<String> = if action == "install" {
            [
                "winget",
                "install",
                "--id",
                name,
                "--exact",
                "--source",
                "winget",
                "--accept-source-agreements",
                "--accept-package-agreements",
                "--disable-interactivity",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect()
        } else {
            [
                "winget",
                "uninstall",
                "--id",
                name,
                "--exact",
                "--disable-interactivity",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect()
        };
        run(&argv, &RunOptions::new().timeout(1800))
    }

    fn install_search_result(&self, package: &Package) -> Result<Output> {
        self.install(&self.package_identifier(package))
    }

    fn package_identifier(&self, package: &Package) -> String {
        package
            .source
            .clone()
            .unwrap_or_else(|| package.name.clone())
    }

    fn update_package(&self, name: &str) -> Result<Output> {
        check_name(name)?;
        let argv: Vec<String> = [
            "winget",
            "upgrade",
            "--id",
            name,
            "--exact",
            "--accept-source-agreements",
            "--accept-package-agreements",
            "--disable-interactivity",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        run(&argv, &RunOptions::new().timeout(1800))
    }

    fn update_all(&self) -> Result<Output> {
        let argv: Vec<String> = [
            "winget",
            "upgrade",
            "--all",
            "--accept-source-agreements",
            "--accept-package-agreements",
            "--disable-interactivity",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        run(&argv, &RunOptions::new().timeout(3600))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_winget_table() {
        let text = "Name        Id              Version  Source\n\
                    ------------------------------------------------\n\
                    Firefox     Mozilla.Firefox 128.0    winget\n\
                    VLC         VideoLAN.VLC    3.0.21   winget\n\n";
        let rows = parse_table(text);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["Id"], "Mozilla.Firefox");
        assert_eq!(rows[1]["Version"], "3.0.21");
    }

    #[test]
    fn validates_ids() {
        assert!(valid_winget_id("Mozilla.Firefox"));
        assert!(!valid_winget_id("-Mozilla"));
        assert!(!valid_winget_id("a b"));
    }
}
