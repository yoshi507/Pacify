from .managers.apt import AptManager
from .managers.dnf import DnfManager
from .managers.flatpak import FlatpakManager
from .managers.nix import NixManager
from .managers.npm import NpmManager
from .managers.pacman import PacmanManager
from .managers.python import PythonPackageManager
from .managers.snap import SnapManager
from .managers.zypper import ZypperManager
from .runner import CommandError, run


BOOTSTRAP_PACKAGES = {
    "apt": {
        "Flatpak": "flatpak",
        "Snap": "snapd",
        "Nix": "nix-bin",
        "npm": "npm",
        "Python 3": "python3-venv",
    },
    "pacman": {
        "Flatpak": "flatpak",
        "Nix": "nix",
        "npm": "npm",
        "Python 3": "python",
    },
    "dnf": {
        "Flatpak": "flatpak",
        "Nix": "nix",
        "npm": "npm",
        "Python 3": "python3-pip",
    },
    "zypper": {
        "Flatpak": "flatpak",
        "Nix": "nix",
        "npm": "npm",
        "Python 3": "python3-pip",
    },
}


def _native_manager(distribution):
    candidates = (
        (("debian", "ubuntu", "linuxmint", "pop", "elementary", "kali"), AptManager),
        (("arch", "manjaro", "endeavouros", "garuda"), PacmanManager),
        (("fedora", "rhel", "centos", "rocky", "almalinux", "ol"), DnfManager),
        (("opensuse", "opensuse-leap", "opensuse-tumbleweed", "suse"), ZypperManager),
    )
    for families, manager_type in candidates:
        if distribution.matches(*families):
            manager = manager_type(distribution)
            if manager.available:
                return manager
    raise CommandError(
        "Pacify could not find an available native package manager to set up this source."
    )


def can_setup(manager, distribution):
    if not manager.compatible:
        return False
    if manager.ready and not isinstance(manager, FlatpakManager):
        return False
    if isinstance(manager, FlatpakManager) and manager.available:
        return True
    bootstrapper = _native_manager_or_none(distribution)
    if bootstrapper is None:
        return False
    package = BOOTSTRAP_PACKAGES.get(bootstrapper.command, {}).get(manager.name)
    return bool(
        package
        and (package != bootstrapper.command or manager.name == "Python 3")
    )


def setup_manager(manager, distribution):
    if not manager.compatible:
        raise CommandError(f"{manager.name} is not compatible with {distribution.name}.")

    bootstrapper = None
    package = None
    if not manager.ready and not (
        isinstance(manager, FlatpakManager) and manager.available
    ):
        bootstrapper = _native_manager(distribution)
        package = BOOTSTRAP_PACKAGES.get(bootstrapper.command, {}).get(manager.name)
        if not package or (
            package == bootstrapper.command and manager.name != "Python 3"
        ):
            raise CommandError(
                f"Pacify cannot safely set up {manager.name} on {distribution.name}."
            )
        bootstrapper.install(package)
        if not manager.available:
            raise CommandError(
                f"{manager.name} was installed, but its command is not available yet. "
                "Restart Pacify and try again."
            )
        if isinstance(manager, PythonPackageManager) and not manager.ready:
            raise CommandError(
                "Python's virtual-environment support is still unavailable after setup."
            )

    if isinstance(manager, FlatpakManager):
        if not manager.available:
            raise CommandError(
                "Flatpak was installed, but its command is not available in this session. "
                "Restart Pacify and try again."
            )
        result = run(["flatpak", "remote-list", "--columns=name"], timeout=30)
        if not result.stdout.strip():
            run(
                [
                    "flatpak",
                    "remote-add",
                    "--user",
                    "--if-not-exists",
                    "flathub",
                    "https://dl.flathub.org/repo/flathub.flatpakrepo",
                ],
                timeout=120,
            )

    if isinstance(manager, SnapManager) and not manager.available:
        raise CommandError(
            "Snap was installed, but its command is not available yet. "
            "Restart Pacify and try again."
        )

    if isinstance(manager, NixManager) and not manager.available:
        raise CommandError(
            "Nix was installed, but its command is not available yet. "
            "Restart Pacify and try again."
        )


def _native_manager_or_none(distribution):
    try:
        return _native_manager(distribution)
    except CommandError:
        return None

