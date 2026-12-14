//! Bootstrapping universal managers through the native package manager.
//! Mirrors `pacify/setup.py`.

use crate::distro::Distribution;
use crate::managers::{
    ApkManager, AptManager, DnfManager, Manager, PacmanManager, XbpsManager, ZypperManager,
};
use crate::runner::{run, CommandError, Result, RunOptions};
use std::sync::Arc;

fn bootstrap_package(native_command: &str, manager_name: &str) -> Option<&'static str> {
    // (native command, manager name) -> package that provides the manager.
    let table: &[(&str, &str, &str)] = &[
        ("apt", "Flatpak", "flatpak"),
        ("apt", "Snap", "snapd"),
        ("apt", "Nix", "nix-bin"),
        ("apt", "npm", "npm"),
        ("apt", "Python 3", "python3-venv"),
        ("apk", "Flatpak", "flatpak"),
        ("apk", "Nix", "nix"),
        ("apk", "npm", "npm"),
        ("apk", "Python 3", "python3"),
        ("pacman", "Flatpak", "flatpak"),
        ("pacman", "Nix", "nix"),
        ("pacman", "npm", "npm"),
        ("pacman", "Python 3", "python"),
        ("dnf", "Flatpak", "flatpak"),
        ("dnf", "Nix", "nix"),
        ("dnf", "npm", "npm"),
        ("dnf", "Python 3", "python3-pip"),
        ("zypper", "Flatpak", "flatpak"),
        ("zypper", "Nix", "nix"),
        ("zypper", "npm", "npm"),
        ("zypper", "Python 3", "python3-pip"),
        ("xbps-query", "Flatpak", "flatpak"),
        ("xbps-query", "Nix", "nix"),
        ("xbps-query", "npm", "npm"),
        ("xbps-query", "Python 3", "python3"),
    ];
    table
        .iter()
        .find(|(native, manager, _)| *native == native_command && *manager == manager_name)
        .map(|(_, _, package)| *package)
}

fn native_manager(distribution: &Distribution) -> Option<Manager> {
    let candidates: Vec<(&[&str], Manager)> = vec![
        (
            &["debian", "ubuntu", "linuxmint", "pop", "elementary", "kali"],
            Arc::new(AptManager::new(distribution.clone())),
        ),
        (&["alpine"], Arc::new(ApkManager::new(distribution.clone()))),
        (
            &["arch", "manjaro", "endeavouros", "garuda"],
            Arc::new(PacmanManager::new(distribution.clone())),
        ),
        (
            &["fedora", "rhel", "centos", "rocky", "almalinux", "ol"],
            Arc::new(DnfManager::new(distribution.clone())),
        ),
        (
            &["opensuse", "opensuse-leap", "opensuse-tumbleweed", "suse"],
            Arc::new(ZypperManager::new(distribution.clone())),
        ),
        (&["void"], Arc::new(XbpsManager::new(distribution.clone()))),
    ];
    // Note: setup.py keys the bootstrap table by the manager's `command`
    // attribute, which for APT is "apt-cache" while the table key is "apt",
    // so APT bootstrapping could never match. native_command_key below
    // fixes that mismatch.
    candidates
        .into_iter()
        .find(|(families, manager)| distribution.matches(families) && manager.available())
        .map(|(_, manager)| manager)
}

fn native_command_key(manager: &Manager) -> &str {
    match manager.name() {
        "APT" => "apt",
        "APK" => "apk",
        "Pacman" => "pacman",
        "DNF" => "dnf",
        "Zypper" => "zypper",
        "XBPS" => "xbps-query",
        _ => manager.command(),
    }
}

#[allow(dead_code)] // kept as the simple entry point; startup uses can_setup_known
pub fn can_setup(manager: &Manager, distribution: &Distribution) -> bool {
    can_setup_known(manager, distribution, manager.ready())
}

/// Like `can_setup`, but takes an already-computed readiness result so
/// startup detection does not run each manager's probe twice.
pub fn can_setup_known(manager: &Manager, distribution: &Distribution, ready: bool) -> bool {
    if !manager.compatible() {
        return false;
    }
    if ready && manager.name() != "Flatpak" {
        return false;
    }
    if manager.name() == "Flatpak" && manager.available() {
        return true;
    }
    let Some(bootstrapper) = native_manager(distribution) else {
        return false;
    };
    match bootstrap_package(native_command_key(&bootstrapper), manager.name()) {
        Some(package) => package != bootstrapper.command() || manager.name() == "Python 3",
        None => false,
    }
}

pub fn setup_manager(manager: &Manager, distribution: &Distribution) -> Result<()> {
    if !manager.compatible() {
        return Err(CommandError::new(format!(
            "{} is not compatible with {}.",
            manager.name(),
            distribution.name
        )));
    }

    if !manager.ready() && !(manager.name() == "Flatpak" && manager.available()) {
        let bootstrapper = native_manager(distribution).ok_or_else(|| {
            CommandError::new(
                "Pacify could not find an available native package manager to set up this source.",
            )
        })?;
        let package = bootstrap_package(native_command_key(&bootstrapper), manager.name())
            .filter(|package| *package != bootstrapper.command() || manager.name() == "Python 3")
            .ok_or_else(|| {
                CommandError::new(format!(
                    "Pacify cannot safely set up {} on {}.",
                    manager.name(),
                    distribution.name
                ))
            })?;
        bootstrapper.install(package)?;
        if !manager.available() {
            return Err(CommandError::new(format!(
                "{} was installed, but its command is not available yet. \
                 Restart Pacify and try again.",
                manager.name()
            )));
        }
        if manager.name() == "Python 3" && !manager.ready() {
            return Err(CommandError::new(
                "Python's virtual-environment support is still unavailable after setup.",
            ));
        }
    }

    if manager.name() == "Flatpak" {
        if !manager.available() {
            return Err(CommandError::new(
                "Flatpak was installed, but its command is not available in this session. \
                 Restart Pacify and try again.",
            ));
        }
        let result = run(
            &[
                "flatpak".to_string(),
                "remote-list".to_string(),
                "--columns=name".to_string(),
            ],
            &RunOptions::new().timeout(30),
        )?;
        if result.stdout.trim().is_empty() {
            run(
                &[
                    "flatpak".to_string(),
                    "remote-add".to_string(),
                    "--user".to_string(),
                    "--if-not-exists".to_string(),
                    "flathub".to_string(),
                    "https://dl.flathub.org/repo/flathub.flatpakrepo".to_string(),
                ],
                &RunOptions::new().timeout(120),
            )?;
        }
    }

    if manager.name() == "Snap" && !manager.available() {
        return Err(CommandError::new(
            "Snap was installed, but its command is not available yet. Restart Pacify and try again.",
        ));
    }
    if manager.name() == "Nix" && !manager.available() {
        return Err(CommandError::new(
            "Nix was installed, but its command is not available yet. Restart Pacify and try again.",
        ));
    }
    Ok(())
}
