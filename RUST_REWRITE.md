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
- APT candidate versions come from ONE batched `apt-cache policy` call
  (v1.0.0 spawned up to 50 parallel policy processes; Python was sequential).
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
  push cannot overwrite the current release assets.
- Native packages are now architecture-specific: `pacify_1.1.0_amd64.deb`,
  `pacify-1.1.0-1.x86_64.rpm`, `pacify-1.1.0-1-x86_64.pkg.tar.zst`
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

## v1.1.0: startup-hang fix + honest performance notes

Field report on v1.0.0 (Acer Aspire 5742Z, Linux Mint): the Rust build
"wasn't any faster" and on one launch never opened at all in an hour.
Diagnosis and fixes:

- **Missing dependency:** the .deb did not declare `libxkbcommon-x11-0`
  (rpm/arch equivalents also missing). Without it the GUI dies before any
  window appears, invisibly from a desktop menu. Now declared in all three
  package formats, alongside `libx11`.
- **Window first:** v1.0.0 ran sequential manager readiness probes inside
  the app constructor, before the first frame (Flatpak `remote-list` with a
  30s timeout, Python venv probe 10s, and every probe twice via setup
  checks). One slow/hung probe = no window. v1.1.0 does zero subprocess
  work before the first frame; detection runs in parallel in the
  background (Flatpak timeout 5s), each probe once, and the UI shows
  "Detecting package sources…" until it lands. Settings/action refreshes
  are async too.
- **Diagnostics:** every startup stage (launch, first frame, per-manager
  probe timings, panics, render failures) is logged to
  `~/.local/state/pacify/startup.log`; `pacify doctor` prints per-manager
  ready/installed timings. If hardware GL fails, the GUI retries once with
  software rendering.
- **Search:** v1.0.0 enriched metadata (3s network budget) after *every*
  manager chunk before displaying, ran `installed()` before `search()`
  sequentially per manager, and checked installed names with a linear
  scan — so first results could be slower than Python. v1.1.0 streams raw
  chunks immediately, enriches once at the end (like Python), runs
  installed+search concurrently with a HashSet, caches installed names
  for 60s, groups results in O(n), indexes AppStream metadata in a
  HashMap (no lock held during lookup), and no longer clones whole
  installed/updates/discover groups every frame.
- **Honest limits:** searches remain bound by the package managers
  themselves (apt-cache, npm, flatpak subprocesses and network metadata),
  so total search time on a given machine is mostly theirs, in any
  language. The wins are startup (window immediately), first results
  (streamed raw), and repeat searches (caches) — not magic. "Rewritten in
  Rust" is the claim; "faster" only where measured.

## v1.1.1: the glibc floor (why v1.1.0 still never opened)

Field report on v1.1.0 (same Acer): still never opened. Terminal
diagnosis from the machine itself:

```
pacify: /lib/x86_64-linux-gnu/libm.so.6: version `GLIBC_2.43' not found
```

The Linux release jobs ran on `ubuntu-latest`, which had drifted to a
release with glibc 2.43; Linux Mint (Ubuntu 24.04 base) ships glibc
2.39, so the dynamic loader killed the binary before `main()` — no
window, no startup log, nothing. Every other Oliver app already
pinned `ubuntu-24.04`; Pacify was the outlier. Fixes:

- **Pinned runners:** Linux deb/rpm/flatpak/test jobs build on
  `ubuntu-22.04` (glibc 2.35), never a floating `latest` label.
- **CI symbol gate:** `packaging/check_glibc.sh` fails the build if
  the binary requires a glibc newer than 2.35, so runner drift can
  never silently ship an unopenable binary again. The .deb declares
  `libc6 (>= 2.35)`; the .rpm declares `glibc >= 2.35`.
- **Baseline CPU:** Linux builds use `-C target-cpu=x86-64` (no AVX),
  safe on 2010-era Pentium laptops.
- **Launcher wrapper:** Linux packages install the real binary as
  `pacify-bin` behind a `pacify` shell wrapper that logs stderr/exit
  codes to the startup log, retries once with software rendering
  (`LIBGL_ALWAYS_SOFTWARE=1`) if the GUI fails or hangs before its
  first frame (old Intel GL), and shows an error dialog naming the
  log instead of dying invisibly. Headless subcommands pass through.
- **GL logging:** vendor/renderer/version are written to the startup
  log at window creation.

## v1.1.2: invisible window + CPU chug

Field report on v1.1.1 (same Acer): the loader fix worked and the log
showed llvmpipe GL with "first frame rendered" on every launch, yet no
window was seen and the system chugged. That log line is written before
paint/present, and there was no single-instance guard, so every extra
click stacked another software-rendered process on a 2-core Pentium.
Fixes:

- **Single instance:** the launcher holds an `flock`; a second launch
  focuses the existing window (wmctrl/xdotool) and exits.
- **Visible window:** explicit centred, opaque (clear alpha 1.0),
  decorated, resizable viewport with `app_id=pacify`,
  `persist_window: false`, `StartupWMClass=pacify`, and Visible/Focus
  commands on the first frames; viewport geometry is logged.
- **Idle CPU near zero:** repaint while busy/detecting is throttled to
  150ms (250ms in software rendering) instead of unconditional
  per-frame repaint; software mode drops shadows/animations and uses a
  smaller window.
- **Cheaper first frame:** local icon-theme filesystem scans are deferred
  ~1.5s (monograms first); manager probes are throttled to 2-3 at a
  time and detection results are cached for 30s.
- **Hardware first:** the watchdog accepts a per-launch GL/first-frame
  alive marker and waits 45s, so a slow-but-alive hardware launch is
  never killed into llvmpipe; software retry happens only if the window
  never came alive, after verifying the old process group is dead.

## v1.1.3: freeze after opening

Field report on v1.1.2 (same Acer, hardware Intel ILK OpenGL ES 2.0):
window opened instantly, manager detection finished in 663ms, then the
window froze with pacify-bin at 91.7% CPU. Cause: ~1.6s after opening,
the deferred local-icon lookups landed in one frame -- ~18 titles each
recursively scanning icon-theme roots and re-parsing every .desktop
file, on the UI thread. Fix: icon index built once on a background
thread (one walk, apps dirs only, one .desktop pass), icon() is a pure
hashmap lookup, image decode/resize off-thread capped and queued
(max 2), available()/updater_available() cached from detection,
manager probes serialised on <=2-core machines, and a frame watchdog
logs any frame over 250ms with page/stage to startup.log.


## v1.1.4: Linux arm64 (Raspberry Pi)

- Native arm64 `.deb` (`pacify_1.1.4_arm64.deb`) and portable tarball
  (`Pacify-1.1.4-linux-aarch64.tar.gz`) built on `ubuntu-22.04-arm`
  (glibc floor 2.35, ELF aarch64 verified in CI) for Raspberry Pi 3/4/5
  on 64-bit Raspberry Pi OS. `packaging/build_deb.sh` is now
  architecture-aware (amd64 keeps the x86-64 baseline CPU flags; arm64
  uses generic aarch64). CI unit tests also run on Linux arm64.
- arm64 assets publish independently of the Windows/macOS/Flatpak/RPM/
  Arch jobs. No feature changes; Python version remains on `main` and
  the Rust edition remains on `rust-edition` (no merge).
