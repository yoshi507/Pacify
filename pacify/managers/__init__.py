from .apt import AptManager
from .apk import ApkManager
from .appimage import AppImageManager
from .brew import BrewManager
from .chocolatey import ChocolateyManager
from .dnf import DnfManager
from .flatpak import FlatpakManager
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


def create_managers(distribution):
    return [manager(distribution) for manager in MANAGER_TYPES]
