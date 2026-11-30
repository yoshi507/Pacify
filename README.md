# Pacify

Pacify is a lightweight Linux desktop application for discovering, installing,
removing, and updating software through the package managers available on your
system. It uses Python's standard library and Tk, and never needs to run its
desktop interface as root.

## Run from source

On Debian, Ubuntu, and Linux Mint:

```sh
sudo apt install python3 python3-tk pkexec
python3 -m pacify
```

On macOS, install Python 3 with Tk and run `python3 -m pacify`. On Windows,
install Python 3 from python.org with Tcl/Tk and run `py -3 -m pacify`.

Pacify detects the operating system and lists only its compatible package
managers. Linux shows compatible native managers plus installed universal
managers; macOS supports Homebrew and MacPorts; Windows supports winget,
Chocolatey, and Scoop. npm and Python 3 are cross-platform managers and are
shown when installed. Pacify does not run remote manager-install scripts.

npm packages go to Pacify's user-owned prefix, while Python packages are
isolated in individual virtual environments under
`~/.local/share/pacify/python-packages`; generated command-line entry points are
linked into the user's local bin directory. On Windows, npm and Python package
data and generated command launchers are stored under the user's Local AppData
directory. Python package
discovery looks up the exact project name on PyPI, because PyPI does not offer
a public text-search API.

System package changes use the operating system's authorization flow where
required (PolicyKit on Linux, an administrator prompt for MacPorts, and UAC for
Chocolatey). Pacify itself does not run elevated. AppImages are installed to
`~/.local/opt/pacify` and registered in the current user's desktop menu; they
do not require root. AppImage discovery uses the public
`appimage.github.io` feed. Downloads are resolved from GitHub release assets,
restricted to HTTPS GitHub hosts, and checked for an ELF header before saving.
Review downloaded software before running it.

## Build a Debian package

Requirements: `dpkg-deb`, Python 3, `python3-tk`, and `pkexec` on the target
system.

```sh
./packaging/build_deb.sh
sudo apt install ./dist/pacify_*.deb
```

The `.deb` installs the application, a desktop launcher, and its icon. It
declares `python3-tk` and `pkexec` as runtime dependencies.

## Download installers

The GitHub release includes direct installer files for all supported desktop
platforms:

- Debian, Ubuntu, and Linux Mint: `.deb` (install with `sudo apt install ./pacify_1.0.0_all.deb`)
- Fedora and other RPM-based distributions: `.rpm` (install with `sudo dnf install ./pacify-1.0.0-1.noarch.rpm`)
- Arch Linux and Arch-based distributions: `.pkg.tar.zst` (install with `sudo pacman -U ./pacify-1.0.0-1-any.pkg.tar.zst`)
- Any Linux distribution with Flatpak: `.flatpak` (install with `flatpak install --user ./Pacify.flatpak`)
- Windows: `.exe`
- macOS: `.dmg`

Flatpak is a single-file bundle, not a Flathub listing. Flatpak users need the
Flathub remote configured so the GNOME runtime can be installed.

## Windows and macOS builds

The Windows executable and macOS disk image are built automatically through
GitHub Actions. Open the repository's **Actions** tab and select
**Build Pacify desktop releases**. The workflow runs on pushes to `main`,
version tags beginning with `v`, or manual dispatch.

Each successful run publishes two downloadable artifacts:
`Pacify-Windows-EXE` and `Pacify-macOS-DMG`. The Windows build is a
single-file executable; the macOS build is a compressed DMG containing
`Pacify.app`.

Flatpak builds use `make flatpak` and require `flatpak`,
`flatpak-builder`, and the GNOME 50 runtime and SDK (the SDK's Python must
include Tk).

## Supported operations and limitations

APT, Pacman, DNF, Zypper, Flatpak, Snap, Nix, Homebrew, MacPorts, winget,
Chocolatey, Scoop, npm, and Python 3 have dedicated adapters. OPKG is supported
through the dynamic catalogue on OpenWrt. Manager support
is shown only on compatible operating systems and when its command is
available. Search, installed-package listing, installation/removal, and update
checks use each manager's command-line interface.

Some managers do not expose consistent descriptions or update progress, so
Pacify displays the metadata and command output they provide. DNF/Yum package
change commands require an available authorization agent. Snap store searches
and Flatpak searches require network access and configured sources.

AppImage catalog search and GitHub release downloads are supported. Local
AppImages are tracked and integrated into the desktop menu. Pacify cannot
passively determine whether an AppImage has an update: clicking its Update
button runs `AppImageUpdate`, which can update it only when that tool is
installed and the image provides update information. Other AppImages cannot be
updated automatically. Package cards use monogram icons when a source does not
provide a standardized application icon.

## Dynamic package-manager support

Pacify combines dedicated adapters with a declarative manager catalogue. At
startup it checks which catalogue-listed executables are present and only
loads definitions compatible with the detected operating system and Linux
distribution family. The generic adapter supports search, installed-package
listing, install, remove, update checks, individual upgrades, and bulk upgrades
when those operations are defined.

Manager definitions live in `pacify/manager-definitions.json` in this
repository. Pacify checks this fixed HTTPS URL at startup, validates the
catalogue, and caches the last valid copy under the user's cache directory.
If the network is unavailable, the cached definitions continue to work. New
definitions can therefore reach existing Pacify installations without a
desktop-app release.

Definitions are JSON, not executable plugins. Commands are argument arrays
passed directly to subprocesses (never through a shell), package names are
validated, command names must match the declared executable, and unsupported
operations are not advertised as working. The catalogue is maintained in the
Pacify repository; adding support for a manager still requires a tested
definition or a dedicated adapter when its output is too unusual for the
generic tab-separated parser.

The catalogue currently includes OPKG for OpenWrt. Existing built-in managers
continue to use their dedicated, tested adapters. More managers can be added
centrally as their command formats are verified; this does not magically infer
an unknown manager's command syntax or guarantee support for every package manager.

## Tests

```sh
python3 -m unittest discover -s tests -v
```
