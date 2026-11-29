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

## Platform builds

The Windows, macOS, and Linux AppImage builds run automatically through
GitHub Actions. Open the repository's **Actions** tab and select
**Build Pacify desktop releases**. The workflow also runs on pushes to
`main` and version tags beginning with `v`.

Each completed workflow run publishes three downloadable artifacts:
`Pacify-Linux-AppImage`, `Pacify-Windows-EXE`, and
`Pacify-macOS-DMG`. The Windows build is a single-file executable; the
macOS build is a compressed DMG containing `Pacify.app`.

The Linux AppImage can also be built locally with `make appimage`. It
requires Python with Tk, PyInstaller, linuxdeploy with AppImage output
support, and appimagetool. The Debian package is built separately with
`make deb`. Flatpak builds use `make flatpak` and require
`flatpak`, `flatpak-builder`, and the GNOME 50 runtime and SDK (the SDK's
Python must include Tk).

## Supported operations and limitations

APT, Pacman, DNF, Zypper, Flatpak, Snap, Nix, Homebrew, MacPorts, winget,
Chocolatey, Scoop, npm, and Python 3 have dedicated adapters. Manager support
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

## Tests

```sh
python3 -m unittest discover -s tests -v
```
