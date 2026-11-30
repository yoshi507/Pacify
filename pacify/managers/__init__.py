from ..manager_catalog import load_definitions
from .apt import AptManager
from .apk import ApkManager
from .appimage import AppImageManager
from .brew import BrewManager
from .chocolatey import ChocolateyManager
from .dnf import DnfManager
from .flatpak import FlatpakManager
from .generic import GenericManager
from .nix import NixManager
from .npm import NpmManager
from .pacman import PacmanManager
from .xbps import XbpsManager
from .macports import MacPortsManager
from .python import PythonPackageManager
from .scoop import ScoopManager
from .snap import SnapManager
from .winget import WingetManager
from .zypper import ZypperManager


MANAGER_TYPES = (
    AptManager,
    ApkManager,
    PacmanManager,
    DnfManager,
    ZypperManager,
    XbpsManager,
    FlatpakManager,
    SnapManager,
    NixManager,
    BrewManager,
    MacPortsManager,
    WingetManager,
    ChocolateyManager,
    ScoopManager,
    NpmManager,
    PythonPackageManager,
    AppImageManager,
)


def create_managers(distribution, refresh_catalog=False):
    """Create built-in adapters and any compatible catalogue-defined managers."""
    managers = [manager(distribution) for manager in MANAGER_TYPES]
    known = {manager.name.casefold() for manager in managers}
    for definition in load_definitions(refresh=refresh_catalog):
        if definition["name"].casefold() in known:
            continue
        manager = GenericManager(distribution, definition)
        if manager.compatible:
            managers.append(manager)
            known.add(manager.name.casefold())
    return managers
