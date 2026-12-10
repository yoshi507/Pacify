# Pacify Rust rewrite

This branch reimplements Pacify (previously Python 3 standard library + Tk) in
Rust, keeping the same features, manager command lines, on-disk layout
(settings, caches, AppImage installs, Python venvs) and package formats.

## GUI choice: egui/eframe

- Pure Rust, one codebase for Linux/macOS/Windows, no system Tk/Python needed
  at runtime and no webview to ship.
- Immediate-mode rendering suits Pacify's card/list UI and light/dark theming,
  and it builds headlessly in CI for all six package formats.
- The exact Tk pixel layout is not reproduced; colours, page structure, card
  content, wording and flows are matched as closely as egui allows.

## Layout

- `src/main.rs` — entry point; GUI by default, plus new headless subcommands
  (`search`, `installed`, `updates`, `managers`) for scripting/CI.
- `src/ui.rs` — egui app: Discover / Installed / Updates / Settings, detail
  view, themes persisted to `~/.config/pacify/settings.json`.
- `src/managers.rs` — one `PackageManager` trait; adapters for APT, Pacman,
  DNF, Zypper, APK, XBPS, Flatpak, Snap, Nix, Homebrew, MacPorts, Chocolatey,
  Scoop, npm, AppImage and the catalogue-driven generic adapter.
- `src/winget.rs`, `src/python_manager.rs` — winget (incl. its text-table
  parser) and Python 3/PyPI (per-package venvs, entry-point links).
- `src/catalog.rs` — validated dynamic manager catalogue (same fixed HTTPS
  URL, same validation rules, same cache file).
- `src/appimage.rs` — feed discovery, GitHub-release download restrictions,
  ELF check, desktop registration, AppImageUpdate.
- `src/metadata.rs` — descriptions/homepage/license/icons/screenshots from
  AppStream and per-manager providers, with the same caching rules.
- `src/runner.rs` — argv-only subprocess execution, pkexec / macOS admin
  prompt / Windows UAC elevation, Flatpak host escaping, timeouts.
- `src/setup.rs`, `src/distro.rs`, `src/paths.rs`, `src/model.rs`.

## Speed changes

- Native binary startup instead of Python + Tk interpreter startup.
- Search, installed and update queries run across **all** ready managers in
  parallel (the Python version capped its pool at 4 workers).
- Search results **stream in per manager** as each source finishes, instead of
  waiting for the slowest source before showing anything.
- APT candidate-version lookups during search run in parallel (previously up
  to 50 sequential `apt-cache policy` calls).
- Python-manager installed/update checks query every venv in parallel
  (previously capped at 4).
- AppImage catalog feed is cached on disk for 24h with offline fallback
  (previously re-downloaded every launch).
- Icon cache is checked before downloading (previously every lookup
  downloaded first), and JPEG/WebP icons are accepted as well as PNG/GIF.
- Icons/screenshots are decoded once and cached as GPU textures; metadata
  enrichment keeps the same limits (first 40 search / 50 installed results,
  8 workers, 3s budget).
- Release profile: opt-level 3, thin LTO, single codegen unit, stripped.

## Behaviour fixes (deliberate, documented)

- npm installed listing used the package *description* as its name; fixed.
- Manager setup keyed its bootstrap table by command name, so APT
  (`apt-cache` vs table key `apt`) could never bootstrap Flatpak/Snap/Nix/npm/
  Python on Debian-family systems; fixed.

## Packaging / workflow changes

The adapted workflows live in `packaging/github-workflows/` on this branch
(`build-desktop.yml`, `tests.yml`): same six jobs and artifact names as
`main`, now shipping the Rust binary — Windows `.exe` and macOS `.dmg` (cargo
instead of PyInstaller), Linux `.deb`, `.flatpak`, `.rpm` and Arch
`.pkg.tar.zst`, triggering on pushes to `rust-rewrite` too.

They could not be written to `.github/workflows/` directly: the GitHub App
integration used for this rewrite does not have the `workflows` permission
(GitHub returned 403 for both workflow files, while every other file pushed
fine). To activate them, move the two files from `packaging/github-workflows/`
into `.github/workflows/` (web UI or a local clone), or grant the app the
workflows permission and re-push. Until then, the workflows inherited from
`main` still run the Python builds/tests and do not trigger on this branch.

- The publish job is gated to version tags or manual dispatch, so a branch
  push cannot overwrite the v1.0.0 release assets.
- Native packages are now architecture-specific: `pacify_1.0.0_amd64.deb`,
  `pacify-1.0.0-1.x86_64.rpm`, `pacify-1.0.0-1-x86_64.pkg.tar.zst`
  (previously `all`/`noarch`/`any`).
- Python/Tk runtime dependencies are gone; GUI runtime libraries are declared
  instead. `tests.yml` now runs `cargo test` on Linux/Windows/macOS.

## Known gaps and differences

- The old Python sources (`pacify/`, `tests/`, `packaging/launcher.py`, the
  launchers) are still present on this branch because the push tooling used
  for this rewrite cannot delete files. They are unused: nothing builds or
  packages them. Delete them before merging if you want a clean tree.
- Local AppStream metadata in `.xml.gz` form is skipped (plain `.xml` and
  `.metainfo.xml` are parsed); provider metadata still applies.
- Reviews are displayed if a source ever provides them, but no provider
  fetches reviews — same as the Python version.
- The Windows build keeps a console window so the headless subcommands can
  print output; the Python PyInstaller build was windowed-only.
- On Windows the Python manager locates an installed `python`/`python3`
  interpreter (the Python build could reuse its own interpreter).
- Exact Tk layout metrics (scroll behaviour, combobox widths, dialog styling)
  differ slightly under egui; wording and flows are preserved.
- No licence was declared in the Python repo (RPM spec said `Unknown`,
  PKGBUILD `custom`), so `Cargo.toml` deliberately declares none either.
