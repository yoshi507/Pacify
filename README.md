# Pacify

Pacify is a lightweight desktop application for discovering, installing,
removing, and updating software through the package managers available on your
system. This branch is the Rust rewrite (egui/eframe GUI, native binary); see
[RUST_REWRITE.md](RUST_REWRITE.md) for the parity checklist, speed changes and
known gaps. Pacify never needs to run its desktop interface as root.

## Run from source

Install Rust (https://rustup.rs), then:

```sh
cargo run --release
```

On Debian, Ubuntu, and Linux Mint you also need the GUI build libraries and
`pkexec` at runtime:

```sh
sudo apt install pkg-config libxkbcommon-dev libwayland-dev libgl1-mesa-dev pkexec
```

There are also headless subcommands (new in the Rust version):

```sh
pacify search firefox
pacify installed
pacify updates
pacify managers
```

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
directory. Python package discovery looks up the exact project name on PyPI,
because PyPI does not offer a public text-search API.

System package changes use the operating system's authorization flow where
required (PolicyKit on Linux, an administrator prompt for MacPorts, and UAC for
Chocolatey). Pacify itself does not run elevated. AppImages are installed to
`~/.local/opt/pacify` and registered in the current user's desktop menu; they
do not require root. AppImage discovery uses the public `appimage.github.io`
feed. Downloads are resolved from GitHub release assets, restricted to HTTPS
GitHub hosts, and checked for an ELF header before saving. Review downloaded
software before running it.

## Build a Debian package

Requirements: Rust/cargo, `dpkg-deb`, and the GUI build libraries above.

```sh
./packaging/build_deb.sh
sudo apt install ./dist/pacify_*.deb
```

The `.deb` installs the native binary, a desktop launcher, and its icon. It is
an `amd64` or `arm64` package (the Python version was architecture-independent) and
declares `pkexec` plus the GUI runtime libraries as dependencies
(including `libxkbcommon-x11-0`, whose absence in v1.0.0 could stop the
window opening at all). Linux builds are pinned to an old glibc floor
(2.35) so they open on Linux Mint and older Ubuntu releases. If Pacify
does not open, run `pacify doctor` and check
`~/.local/state/pacify/startup.log`.

## Download installers

The GitHub release includes direct installer files for all supported desktop
platforms:

- Debian, Ubuntu, and Linux Mint (x86_64): `.deb` (install with `sudo apt install ./pacify_1.1.4_amd64.deb`)
- Raspberry Pi 3/4/5, 64-bit Raspberry Pi OS (arm64): `.deb` (`curl -LO https://github.com/yoshi507/Pacify/releases/download/v1.1.4/pacify_1.1.4_arm64.deb && sudo apt install ./pacify_1.1.4_arm64.deb`) or `Pacify-1.1.4-linux-aarch64.tar.gz` portable tarball
- Fedora and other RPM-based distributions: `.rpm` (install with `sudo dnf install ./pacify-1.1.4-1.x86_64.rpm`)
- Arch Linux and Arch-based distributions: `.pkg.tar.zst` (install with `sudo pacman -U ./pacify-1.1.4-1-x86_64.pkg.tar.zst`)
- Any Linux distribution with Flatpak: `.flatpak` (install with `flatpak install --user ./Pacify.flatpak`)
- Windows: `.exe`
- macOS: `.dmg`

Flatpak is a single-file bundle, not a Flathub listing. Flatpak users need the
Flathub remote configured so the GNOME runtime can be installed.

## Windows and macOS builds

The Windows executable and macOS disk image are built automatically through
GitHub Actions. Open the repository's **Actions** tab and select
**Build Pacify desktop releases**. The Rust workflow (in
`packaging/github-workflows/` on this branch until it is moved into
`.github/workflows/` — see RUST_REWRITE.md) runs on pushes to `main` and
`rust-rewrite`, version tags beginning with `v`, or manual dispatch. Branch
pushes only produce workflow artifacts; publishing installers to the v1.1.4
release happens only for version tags or a manual dispatch.

Each successful run publishes seven downloadable artifacts:
`Pacify-Windows-EXE`, `Pacify-macOS-DMG`, `Pacify-Linux-DEB`,
`Pacify-Linux-DEB-arm64`, `Pacify-Linux-Flatpak`, `Pacify-Linux-RPM`,
and `Pacify-Linux-Arch`. The
Windows build is a single-file executable; the macOS build is a compressed DMG
containing `Pacify.app`.

Flatpak builds use `make flatpak` and require `flatpak`, `flatpak-builder`,
Rust, and the GNOME runtime and SDK.

## Supported operations and limitations

APT, Pacman, DNF, Zypper, Flatpak, Snap, Nix, Homebrew, MacPorts, winget,
Chocolatey, Scoop, npm, and Python 3 have dedicated adapters. APK and XBPS are
supported on Alpine and Void. OPKG is supported through the dynamic catalogue
on OpenWrt. Manager support is shown only on compatible operating systems and
when its command is available. Search, installed-package listing,
installation/removal, and update checks use each manager's command-line
interface.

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
cargo test
```
