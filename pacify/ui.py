import json
import re
from dataclasses import replace
import queue
import threading
from concurrent.futures import ThreadPoolExecutor, as_completed
import tkinter as tk
from pathlib import Path
import urllib.parse
from tkinter import filedialog, messagebox, ttk

from . import __version__
from .managers import create_managers
from .model import Package
from .metadata import lookup_metadata
from .os_release import current_distribution
from .setup import can_setup, setup_manager


class PacifyApp:
    NAVIGATION = ("Discover", "Installed", "Updates", "Settings")
    THEMES = {
        "light": {
            "background": "#f4f6f9",
            "surface": "#ffffff",
            "foreground": "#182230",
            "muted": "#667085",
            "accent": "#4569e8",
            "border": "#e1e6ed",
        },
        "dark": {
            "background": "#171b23",
            "surface": "#222834",
            "foreground": "#eff2f8",
            "muted": "#a5afbf",
            "accent": "#88a0ff",
            "border": "#384152",
        },
    }

    def __init__(self, root):
        self.root = root
        self.distribution = current_distribution()
        # Never perform network I/O while constructing the window. Use the local
        # built-in definitions and any previously cached catalogue on startup.
        self.managers = [
            manager
            for manager in create_managers(self.distribution, refresh_catalog=False)
            if manager.compatible
        ]
        self.manager_by_name = {manager.name: manager for manager in self.managers}
        self.results = queue.Queue()
        self.busy = False
        self._icon_images = {}
        self._screenshot_images = {}
        self.selected_page = "Discover"
        self.colors = self._load_theme()
        self._configure_root()
        self._build_shell()
        self.show_page("Discover")
        self.root.after(100, self._poll_job)

    def _load_theme(self):
        path = Path.home() / ".config" / "pacify" / "settings.json"
        try:
            theme = json.loads(path.read_text(encoding="utf-8")).get("theme", "light")
        except (OSError, json.JSONDecodeError, AttributeError):
            theme = "light"
        return self.THEMES["dark" if theme == "dark" else "light"]

    def _configure_root(self):
        self.root.title("Pacify")
        self.root.geometry("1080x730")
        self.root.minsize(760, 540)
        self.root.configure(bg=self.colors["background"])
        style = ttk.Style(self.root)
        style.theme_use("clam")
        style.configure(
            "TFrame",
            background=self.colors["background"],
        )
        style.configure(
            "TLabel",
            background=self.colors["background"],
            foreground=self.colors["foreground"],
            font=("TkDefaultFont", 10),
        )
        style.configure(
            "Muted.TLabel",
            background=self.colors["background"],
            foreground=self.colors["muted"],
        )
        style.configure(
            "Title.TLabel",
            background=self.colors["background"],
            foreground=self.colors["foreground"],
            font=("TkDefaultFont", 22, "bold"),
        )
        style.configure(
            "TButton",
            padding=(12, 8),
            background=self.colors["surface"],
            foreground=self.colors["foreground"],
            bordercolor=self.colors["border"],
        )
        style.map(
            "TButton",
            background=[("active", self.colors["border"]), ("disabled", self.colors["background"])],
        )
        style.configure(
            "Accent.TButton",
            padding=(12, 8),
            background=self.colors["accent"],
            foreground="#ffffff" if self.colors is self.THEMES["light"] else "#171b23",
        )
        style.map("Accent.TButton", background=[("active", self.colors["accent"])])
        style.configure(
            "TEntry",
            fieldbackground=self.colors["surface"],
            foreground=self.colors["foreground"],
            bordercolor=self.colors["border"],
            padding=8,
        )
        style.configure(
            "TCombobox",
            fieldbackground=self.colors["surface"],
            foreground=self.colors["foreground"],
            padding=7,
        )
        style.configure(
            "Horizontal.TProgressbar",
            background=self.colors["accent"],
            troughcolor=self.colors["border"],
        )

    def _build_shell(self):
        self.shell = tk.Frame(self.root, bg=self.colors["background"])
        self.shell.pack(fill="both", expand=True)
        self.sidebar = tk.Frame(
            self.shell,
            bg=self.colors["surface"],
            width=205,
            highlightthickness=1,
            highlightbackground=self.colors["border"],
        )
        self.sidebar.pack(side="left", fill="y")
        self.sidebar.pack_propagate(False)
        tk.Label(
            self.sidebar,
            text="Pacify",
            bg=self.colors["surface"],
            fg=self.colors["accent"],
            font=("TkDefaultFont", 22, "bold"),
            anchor="w",
        ).pack(fill="x", padx=22, pady=(27, 4))
        tk.Label(
            self.sidebar,
            text="Software, all in one place",
            bg=self.colors["surface"],
            fg=self.colors["muted"],
            font=("TkDefaultFont", 9),
            anchor="w",
        ).pack(fill="x", padx=22, pady=(0, 27))
        self.nav_buttons = {}
        for page in self.NAVIGATION:
            button = tk.Button(
                self.sidebar,
                text=f"   {page}",
                anchor="w",
                relief="flat",
                borderwidth=0,
                padx=10,
                pady=11,
                font=("TkDefaultFont", 10),
                command=lambda selected=page: self.show_page(selected),
            )
            button.pack(fill="x", padx=12, pady=2)
            self.nav_buttons[page] = button
        tk.Label(
            self.sidebar,
            text=f"Version {__version__}",
            bg=self.colors["surface"],
            fg=self.colors["muted"],
            font=("TkDefaultFont", 9),
            anchor="w",
        ).pack(side="bottom", fill="x", padx=22, pady=20)

        self.content = tk.Frame(self.shell, bg=self.colors["background"])
        self.content.pack(side="left", fill="both", expand=True)
        header = tk.Frame(self.content, bg=self.colors["background"])
        header.pack(fill="x", padx=30, pady=(24, 10))
        self.page_title = ttk.Label(header, text="", style="Title.TLabel")
        self.page_title.pack(side="left")
        self.progress = ttk.Progressbar(
            header, mode="indeterminate", length=145, style="Horizontal.TProgressbar"
        )
        self.progress.pack(side="right", padx=(12, 0))
        self.status = ttk.Label(self.content, text="Ready", style="Muted.TLabel")
        self.status.pack(side="bottom", fill="x", padx=30, pady=(7, 17))
        self.page = tk.Frame(self.content, bg=self.colors["background"])
        self.page.pack(fill="both", expand=True, padx=30, pady=(5, 0))

    def show_page(self, page):
        self.selected_page = page
        for name, button in self.nav_buttons.items():
            active = name == page
            button.configure(
                bg=self.colors["accent"] if active else self.colors["surface"],
                fg="#ffffff" if active else self.colors["foreground"],
                activebackground=self.colors["accent"],
                activeforeground="#ffffff",
            )
        for child in self.page.winfo_children():
            child.destroy()
        self.page_title.configure(text=page)
        if page == "Discover":
            self._discover_page()
        elif page == "Installed":
            self._installed_page()
        elif page == "Updates":
            self._updates_page()
        else:
            self._settings_page()

    def _discover_page(self):
        controls = tk.Frame(self.page, bg=self.colors["background"])
        controls.pack(fill="x", pady=(8, 18))
        self.search_text = tk.StringVar()
        entry = ttk.Entry(controls, textvariable=self.search_text)
        entry.pack(side="left", fill="x", expand=True)
        entry.bind("<Return>", lambda _event: self.search())
        sources = ["All available sources"] + [
            manager.name for manager in self.managers if manager.ready
        ]
        self.source_text = tk.StringVar(value=sources[0])
        chooser = ttk.Combobox(
            controls,
            textvariable=self.source_text,
            values=sources,
            state="readonly",
            width=23,
        )
        chooser.pack(side="left", padx=(10, 0))
        ttk.Button(controls, text="Search", style="Accent.TButton", command=self.search).pack(
            side="left", padx=(10, 0)
        )
        if "AppImage" in self.manager_by_name:
            ttk.Button(
                controls, text="Add local AppImage…", command=self.choose_appimage
            ).pack(side="left", padx=(10, 0))
        tk.Label(
            self.page,
            text="Search package names and descriptions in the enabled sources.",
            bg=self.colors["background"],
            fg=self.colors["muted"],
            anchor="w",
        ).pack(fill="x", pady=(0, 10))
        self._scrollable_cards(self.page)
        self._show_discover_home()

    RECOMMENDED_APPS = {
        "Popular": ["Firefox", "Spotify", "VLC", "Discord", "Visual Studio Code"],
        "Productivity": ["LibreOffice", "Obsidian", "Thunderbird", "GIMP"],
        "Development": ["Visual Studio Code", "Git", "Docker", "Node.js"],
        "Media": ["VLC", "Spotify", "Audacity", "OBS Studio"],
        "Utilities": ["7-Zip", "KeePassXC", "LocalSend", "qBittorrent"],
    }

    def _show_discover_home(self):
        self._clear_cards()
        self._add_section("Recommended apps", 0)
        for category, names in self.RECOMMENDED_APPS.items():
            self._add_section(category, 0)
            for name in names:
                self._add_card(
                    name,
                    "Recommended",
                    "Search enabled package sources for this application.",
                    "Find",
                    lambda app=name: self._search_recommended(app),
                )
        self._add_empty(
            "Browse by category above, or search for any package. Recommendations are "
            "shortcuts to live package-manager search results, not a claim that every app "
            "is available on every system."
        )

    def _search_recommended(self, name):
        self.search_text.set(name)
        self.search()

    def search(self):
        query = self.search_text.get().strip()
        if not query:
            self._notify("Enter an application name to search.")
            return
        source = self.source_text.get()
        managers = (
            [manager for manager in self.managers if manager.ready]
            if source == "All available sources"
            else [self.manager_by_name[source]]
        )

        def find_packages():
            found = []
            errors = []
            installed_by_manager = {}
            # Search and installed-state checks run concurrently per source.
            # This lets Discover show the correct action without slowing the UI.
            with ThreadPoolExecutor(max_workers=min(4, len(managers) or 1)) as pool:
                pending = {}
                for manager in managers:
                    pending[pool.submit(manager.search, query)] = (manager, "search")
                    pending[pool.submit(manager.installed)] = (manager, "installed")
                for future in as_completed(pending):
                    manager, operation = pending[future]
                    try:
                        packages_for_source = future.result()
                        if operation == "search":
                            found.extend(packages_for_source)
                        else:
                            installed_by_manager[manager.name] = packages_for_source
                    except Exception as error:
                        if operation == "search":
                            errors.append(f"{manager.name}: {error}")
                        # An installed-list failure must not hide valid search
                        # results; those results simply retain the Install action.
            # Enrich a bounded number of results in parallel so icons and useful
        # metadata are ready in the result cards without blocking Tk's UI loop.
        enriched = []
        with ThreadPoolExecutor(max_workers=8) as pool:
            pending = {
                pool.submit(lookup_metadata, package, self.manager_by_name.get(package.manager)): package
                for package in found[:40]
            }
            for future in as_completed(pending):
                package = pending[future]
                try:
                    enriched.append(replace(package, **future.result()))
                except Exception:
                    enriched.append(package)
        enriched_by_key = {
            (item.manager, item.name, item.source): item for item in enriched
        }
        found = [
            enriched_by_key.get((item.manager, item.name, item.source), item)
            for item in found
        ]
        return found, errors, installed_by_manager

        self._run_job(
            "Searching available sources…",
            find_packages,
            lambda result: self._show_search_results(*result),
        )

    def _show_search_results(self, packages, errors, installed_by_manager=None):
        self._clear_cards()
        if not packages:
            self._add_empty("No matching applications were found.")
        grouped = {}
        for package in packages:
            grouped.setdefault(package.name.casefold(), []).append(package)
        installed_by_manager = installed_by_manager or {}
        for candidates in grouped.values():
            marked = []
            for candidate in candidates:
                manager = self.manager_by_name.get(candidate.manager)
                installed_packages = installed_by_manager.get(candidate.manager, [])
                installed_ids = set()
                if manager:
                    installed_ids = {
                        str(identifier).casefold()
                        for item in installed_packages
                        for identifier in (item.name, manager.package_identifier(item))
                        if identifier
                    }
                    candidate_ids = {
                        candidate.name.casefold(),
                        str(manager.package_identifier(candidate)).casefold(),
                    }
                    candidate = replace(
                        candidate, installed=bool(candidate_ids & installed_ids)
                    )
                marked.append(candidate)
            self._add_package_card(marked)
        if errors:
            self._notify(
                "Some sources could not be searched: " + "; ".join(errors),
                error=True,
            )
        else:
            self._notify(f"Found {len(packages)} package result(s).")

    def _add_package_card(self, candidates):
        card = tk.Frame(
            self.card_container,
            bg=self.colors["surface"],
            highlightthickness=1,
            highlightbackground=self.colors["border"],
        )
        card.pack(fill="x", pady=5)
        icon = tk.Label(
            card,
            text=(candidates[0].name[:1].upper() or "◇"),
            bg=self.colors["accent"],
            fg="#ffffff" if self.colors is self.THEMES["light"] else "#171b23",
            font=("TkDefaultFont", 17, "bold"),
            width=2,
            height=1,
        )
        icon.pack(side="left", padx=(14, 0), pady=12)
        self._apply_package_icon(icon, candidates[0].name, candidates[0].icon_url)
        details = tk.Frame(card, bg=self.colors["surface"])
        details.pack(side="left", fill="both", expand=True, padx=15, pady=12)
        package = candidates[0]
        name_link = tk.Label(
            details,
            text=package.name,
            bg=self.colors["surface"],
            fg=self.colors["accent"],
            font=("TkDefaultFont", 11, "bold", "underline"),
            anchor="w",
            cursor="hand2",
        )
        name_link.pack(fill="x")
        name_link.bind(
            "<Button-1>",
            lambda _event, item=package, source=self.manager_by_name.get(package.manager):
                self._show_package_details(item, source),
        )
        source_text = tk.StringVar()
        subtitle = tk.Label(
            details,
            textvariable=source_text,
            bg=self.colors["surface"],
            fg=self.colors["accent"],
            font=("TkDefaultFont", 9),
            anchor="w",
        )
        subtitle.pack(fill="x", pady=(3, 0))
        description = tk.Label(
            details,
            text=package.description or "No description provided by this source.",
            bg=self.colors["surface"],
            fg=self.colors["muted"],
            font=("TkDefaultFont", 9),
            anchor="w",
            justify="left",
            wraplength=500,
        )
        description.pack(fill="x", pady=(4, 0))
        choices = {}
        for candidate in candidates:
            manager = self.manager_by_name[candidate.manager]
            label = manager.name
            if candidate.source and manager.name == "Flatpak":
                label += f" · {candidate.source}"
            choices.setdefault(label, (manager, candidate))
        options = list(choices)

        def display_selected(*_args):
            manager, selected = choices[source_text.get()]
            version = f"  ·  {selected.version}" if selected.version else ""
            subtitle.configure(text=manager.name + version)
            description.configure(
                text=selected.description or "No description provided by this source."
            )
            action_button.configure(text="Remove" if selected.installed else "Install")

        def act_on_selected():
            manager, selected = choices[source_text.get()]
            if selected.installed:
                self._remove_item(manager, selected)
            else:
                self._install_item(manager, selected)

        source_text.set(options[0])
        action_button = ttk.Button(
            card,
            text="Install",
            style="Accent.TButton",
            command=act_on_selected,
        )
        action_button.pack(side="right", padx=(4, 12), pady=12)
        ttk.Combobox(
            card,
            textvariable=source_text,
            values=options,
            state="readonly",
            width=19,
        ).pack(side="right", padx=(4, 0), pady=12)
        source_text.trace_add("write", display_selected)
        display_selected()

    def _apply_package_icon(self, label, name, icon_url=None):
        """Use an installed desktop icon when one is available; keep a monogram fallback."""
        if icon_url and icon_url.startswith("file://"):
            try:
                local_path = Path(urllib.parse.unquote(urllib.parse.urlparse(icon_url).path))
                image = tk.PhotoImage(file=str(local_path))
                if image.width() and image.height():
                    self._icon_images[str(local_path)] = image
                    label.configure(image=image, text="", width=48, height=48)
                    return
            except (tk.TclError, OSError, ValueError):
                pass
        slug = re.sub(r"[^a-z0-9]+", "-", name.casefold()).strip("-")
        icon_names = {slug, slug.replace("-", ""), name.casefold()}
        roots = [
            Path.home() / ".local/share/icons",
            Path.home() / ".local/share/pixmaps",
            Path("/usr/share/icons"),
            Path("/usr/share/pixmaps"),
            Path("/var/lib/flatpak/exports/share/icons"),
        ]
        candidates = []
        for root in roots:
            if not root.exists():
                continue
            for icon_name in icon_names:
                candidates.extend(root.glob(f"**/apps/{icon_name}.png"))
                candidates.extend(root.glob(f"{icon_name}.png"))
        # Desktop launchers often use a vendor-specific icon name rather than
        # the package name, so resolve matching installed launchers as well.
        desktop_roots = [
            Path.home() / ".local/share/applications",
            Path("/usr/share/applications"),
            Path("/var/lib/flatpak/exports/share/applications"),
        ]
        for root in desktop_roots:
            if not root.exists():
                continue
            for desktop in root.glob("*.desktop"):
                try:
                    content = desktop.read_text(encoding="utf-8", errors="ignore")
                except OSError:
                    continue
                if any(
                    line.startswith("Name=")
                    and re.sub(r"[^a-z0-9]+", "-", line[5:].strip().casefold()).strip("-") == slug
                    for line in content.splitlines()
                ):
                    icon_name = next(
                        (line[5:].strip() for line in content.splitlines()
                         if line.startswith("Icon=")),
                        "",
                    )
                    if icon_name:
                        for icon_root in roots:
                            candidates.extend(icon_root.glob(f"**/{icon_name}.png"))
        for path in candidates:
            try:
                image = tk.PhotoImage(file=str(path))
                if image.width() and image.height():
                    self._icon_images[str(path)] = image
                    label.configure(image=image, text="", width=48, height=48)
                    return
            except (tk.TclError, OSError):
                continue

    def _show_package_details(self, package, manager=None):
        # Metadata lookup runs off the Tk thread and is best-effort. Installing
        # and removing packages never waits for an external metadata provider.
        self._run_job(
            f"Loading details for {package.name}…",
            lambda: lookup_metadata(package, manager),
            lambda metadata: self._render_package_details(
                replace(package, **metadata), manager
            ),
        )

    def _render_package_details(self, package, manager=None):
        return_page = self.selected_page
        for child in self.page.winfo_children():
            child.destroy()
        self.page_title.configure(text=package.name)
        ttk.Button(
            self.page, text="← Back",
            command=lambda: self.show_page(return_page),
        ).pack(anchor="w", pady=(4, 12))
        self._scrollable_cards(self.page)
        self._add_section(package.name, 0)
        self._add_card(
            package.name,
            f"{package.manager}  ·  {package.version or 'Version not provided'}",
            package.description or "No description was provided by this package source.",
            "Remove" if package.installed else "Install",
            lambda: self._remove_item(manager, package)
            if package.installed and manager
            else self._install_item(manager, package) if manager else None,
        )
        if package.homepage:
            self._add_card("Website", package.homepage, "Project homepage")
        if package.license:
            self._add_card("License", package.license, "License reported by the source")
        if package.screenshots:
            self._add_section("Screenshots", len(package.screenshots))
            for index, screenshot in enumerate(package.screenshots):
                if screenshot.startswith("file://"):
                    try:
                        image_path = Path(urllib.parse.unquote(urllib.parse.urlparse(screenshot).path))
                        image = tk.PhotoImage(file=str(image_path))
                        scale = max(1, (image.width() + 699) // 700)
                        if scale > 1:
                            image = image.subsample(scale, scale)
                        self._screenshot_images[f"{package.name}-{index}"] = image
                        tk.Label(
                            self.card_container,
                            image=image,
                            bg=self.colors["surface"],
                            anchor="w",
                        ).pack(fill="x", pady=6)
                    except (tk.TclError, OSError, ValueError):
                        self._add_card("Screenshot", screenshot, "Screenshot supplied by the package source")
                else:
                    self._add_card("Screenshot", screenshot, "Screenshot supplied by the package source")
        else:
            self._add_empty("No screenshots are provided by this package source.")
        if package.reviews:
            self._add_section("Reviews", len(package.reviews))
            for review in package.reviews:
                self._add_card("Review", str(review), "Review supplied by the package source")
        else:
            self._add_empty("No review data is provided by this package source.")
        self._add_empty(
            "Details are limited to information exposed by the selected package source. "
            "Pacify does not invent ratings, reviews or screenshots."
        )

    def _install_item(self, manager, package):
        if not manager.ready:
            if not can_setup(manager, self.distribution):
                messagebox.showerror(
                    "Package manager not set up",
                    f"{manager.name} is not set up, and Pacify cannot safely set it up "
                    f"automatically on {self.distribution.name}.",
                    parent=self.root,
                )
                return
            if not messagebox.askyesno(
                "Package manager not set up",
                f"{manager.name} is not set up yet. Would you like to set it up now "
                f"and then install {package.name}?",
                parent=self.root,
            ):
                return

            def setup_and_install():
                setup_manager(manager, self.distribution)
                return self._install_package(manager, package)

            work = setup_and_install
        else:
            work = lambda: self._install_package(manager, package)
        self._run_job(
            f"Installing {package.name}…",
            work,
            lambda _result: self._after_change(f"Installed {package.name}."),
        )

    @staticmethod
    def _install_package(manager, package):
        if manager.name == "AppImage":
            return manager.install_catalog_item(package)
        return manager.install_search_result(package)

    def choose_appimage(self):
        source = filedialog.askopenfilename(
            title="Choose an AppImage",
            filetypes=[("AppImage files", "*.AppImage *.appimage"), ("All files", "*")],
        )
        if not source:
            return
        manager = self.manager_by_name["AppImage"]
        self._run_job(
            "Installing local AppImage…",
            lambda: manager.install(source),
            lambda _result: self._after_change("AppImage installed and added to your app menu."),
        )

    def _installed_page(self):
        active = [manager for manager in self.managers if manager.ready]
        self._run_job(
            "Loading installed applications…",
            lambda: self._collect_by_manager(active, "installed"),
            self._show_installed,
        )
        self._scrollable_cards(self.page)

    def _remove_item(self, manager, package):
        if not messagebox.askyesno(
            "Remove application",
            f"Remove {package.name} from {manager.name}?\n\n"
            "The package manager will preserve user configuration where possible.",
            parent=self.root,
        ):
            return
        self._run_job(
            f"Removing {package.name}…",
            lambda: manager.remove(manager.package_identifier(package)),
            lambda _result: self._after_change(f"Removed {package.name}."),
        )

    def _updates_page(self):
        active = [manager for manager in self.managers if manager.ready]
        ttk.Button(
            self.page,
            text="Update all",
            style="Accent.TButton",
            command=lambda: self._update_all(active),
        ).pack(anchor="e", pady=(4, 12))
        self._scrollable_cards(self.page)
        self._run_job(
            "Checking for updates…",
            lambda: self._collect_by_manager(active, "updates"),
            self._show_updates,
        )

    def _update_item(self, manager, package_or_update):
        name = package_or_update.name
        self._run_job(
            f"Updating {name}…",
            lambda: manager.update_package(name),
            lambda _result: self._after_change(f"Updated {name}."),
        )

    def _update_all(self, managers):
        def update():
            completed = []
            errors = []
            for manager in managers:
                if manager.name == "AppImage":
                    continue
                try:
                    manager.update_all()
                    completed.append(manager.name)
                except Exception as error:
                    errors.append(f"{manager.name}: {error}")
            return completed, errors

        self._run_job(
            "Updating all enabled package sources…",
            update,
            lambda result: self._after_change(
                "Updated: " + (", ".join(result[0]) or "none")
                + (". Errors: " + "; ".join(result[1]) if result[1] else "."),
                error=bool(result[1]),
            ),
        )

    def _settings_page(self):
        self._scrollable_cards(self.page)
        self._add_section("System", 0)
        self._add_card(
            "Distribution",
            self.distribution.name,
            f"Detected from /etc/os-release  ·  ID: {self.distribution.identifier or 'unknown'}",
        )
        self._add_section("Package managers", 0)
        for manager in self.managers:
            if not manager.compatible:
                status, detail = "Not compatible", "Disabled for this Linux distribution"
            elif manager.name == "AppImage":
                status = "Available"
                updater = self.manager_by_name["AppImage"].updater_available
                detail = (
                    "Built-in installer · AppImageUpdate detected"
                    if updater
                    else "Built-in installer · AppImageUpdate not installed"
                )
            elif manager.ready:
                status, detail = "Available", "Ready to search and manage packages"
            else:
                status, detail = "Not set up", (
                    "Install or configure this package manager to enable this source."
                )
            can_configure = can_setup(manager, self.distribution) and not manager.ready
            self._add_card(
                manager.name,
                status,
                detail,
                "Set up" if can_configure else None,
                lambda source=manager: self._setup_manager(source) if can_configure else None,
            )
        self._add_section("Appearance", 0)
        theme = "Dark" if self.colors is self.THEMES["dark"] else "Light"
        self._add_card(
            "Theme",
            f"Currently using {theme.lower()} mode",
            "Change the application appearance.",
            "Toggle theme",
            self.toggle_theme,
        )
        self._add_empty(
            "System package changes use PolicyKit authorization. Pacify itself never runs as root."
        )

    def _setup_manager(self, manager):
        if not messagebox.askyesno(
            "Set up package manager",
            f"Set up {manager.name} for this user?",
            parent=self.root,
        ):
            return
        self._run_job(
            f"Setting up {manager.name}…",
            lambda: setup_manager(manager, self.distribution),
            lambda _result: self._after_change(f"{manager.name} is set up."),
        )

    def toggle_theme(self):
        current = "dark" if self.colors is self.THEMES["dark"] else "light"
        selected = "light" if current == "dark" else "dark"
        path = Path.home() / ".config" / "pacify" / "settings.json"
        try:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(json.dumps({"theme": selected}) + "\n", encoding="utf-8")
        except OSError as error:
            messagebox.showerror("Could not save setting", str(error), parent=self.root)
            return
        self.colors = self.THEMES[selected]
        self._configure_root()
        for child in self.root.winfo_children():
            child.destroy()
        self._build_shell()
        self.show_page("Settings")

    def _collect_by_manager(self, managers, operation):
        results, errors = [], []
        if not managers:
            return results, errors
        with ThreadPoolExecutor(max_workers=min(4, len(managers))) as pool:
            pending = {
                pool.submit(getattr(manager, operation)): manager
                for manager in managers
            }
            for future in as_completed(pending):
                manager = pending[future]
                try:
                    results.append((manager, future.result()))
                except Exception as error:
                    errors.append(f"{manager.name}: {error}")
        # Keep display order stable regardless of which source finishes first.
        order = {manager.name: index for index, manager in enumerate(managers)}
        results.sort(key=lambda item: order[item[0].name])
        if operation == "installed":
            # Add real metadata icons to installed app cards too. Bound the
            # enrichment work so large package lists remain responsive.
            targets = [
                (manager, package)
                for manager, packages in results
                for package in packages
            ][:50]
            with ThreadPoolExecutor(max_workers=8) as pool:
                pending = {
                    pool.submit(lookup_metadata, package, manager): (manager, package)
                    for manager, package in targets
                }
                enriched = {}
                for future in as_completed(pending):
                    manager, package = pending[future]
                    try:
                        metadata = future.result()
                        if metadata:
                            enriched[(manager.name, package.name)] = replace(package, **metadata)
                    except Exception:
                        pass
            results = [
                (manager, [
                    enriched.get((manager.name, package.name), package)
                    for package in packages
                ])
                for manager, packages in results
            ]
        return results, errors

    def _show_installed(self, result):
        grouped, errors = result
        self.installed_groups = grouped
        self.installed_visible = {
            manager.name: min(len(packages), 100)
            for manager, packages in grouped
        }
        self._render_installed()
        if errors:
            self._notify("Some installed-package lists failed: " + "; ".join(errors), error=True)

    def _render_installed(self):
        self._clear_cards()
        if not any(packages for _manager, packages in self.installed_groups):
            self._add_empty("No installed applications were reported by the available sources.")
        for manager, packages in self.installed_groups:
            if packages:
                self._add_section(manager.name, len(packages))
            visible = self.installed_visible[manager.name]
            for package in packages[:visible]:
                is_appimage = manager.name == "AppImage"
                self._add_card(
                    package.name,
                    package.version or manager.name,
                    package.description or "Installed application",
                    "Update" if is_appimage else "Remove",
                    (
                        lambda item=package, source=manager: self._update_item(source, item)
                        if is_appimage
                        else self._remove_item(source, item)
                    ),
                    secondary=(
                        (lambda item=package, source=manager: self._remove_item(source, item))
                        if is_appimage
                        else None
                    ),
                    package=package,
                    manager=manager,
                )
            if visible < len(packages):
                self._add_card(
                    f"Showing {visible} of {len(packages)}",
                    manager.name,
                    "Load the next group of installed packages.",
                    "Show more",
                    lambda source=manager, count=len(packages): self._show_more_installed(
                        source.name, count
                    ),
                )

    def _show_more_installed(self, manager_name, total):
        self.installed_visible[manager_name] = min(
            self.installed_visible[manager_name] + 100, total
        )
        self._render_installed()

    def _show_updates(self, result):
        grouped, errors = result
        self._clear_cards()
        total = sum(len(items) for _manager, items in grouped)
        if total == 0 and not errors:
            self._add_empty("Your installed packages are up to date.")
        for manager, updates in grouped:
            if updates:
                self._add_section(manager.name, len(updates))
            for update in updates:
                version = (
                    f"{update.current_version}  →  {update.new_version}"
                    if update.current_version or update.new_version
                    else manager.name
                )
                self._add_card(
                    update.name,
                    version,
                    "Update available",
                    "Update",
                    lambda item=update, source=manager: self._update_item(source, item),
                    package=Package(manager.name, update.name, version=update.current_version, installed=True),
                    manager=manager,
                )
        if (
            "AppImage" in self.manager_by_name
            and self.manager_by_name["AppImage"].available
        ):
            self._add_empty(
                "AppImage updates can only be checked for images with update information. "
                "Use Update beside an installed image; AppImageUpdate must be installed."
            )
        if errors:
            self._notify("Some update checks failed: " + "; ".join(errors), error=True)

    def _scrollable_cards(self, parent):
        holder = tk.Frame(parent, bg=self.colors["background"])
        holder.pack(fill="both", expand=True)
        canvas = tk.Canvas(
            holder,
            bg=self.colors["background"],
            highlightthickness=0,
            borderwidth=0,
        )
        scrollbar = ttk.Scrollbar(holder, orient="vertical", command=canvas.yview)
        self.card_container = tk.Frame(canvas, bg=self.colors["background"])
        self.card_container.bind(
            "<Configure>",
            lambda _event: canvas.configure(scrollregion=canvas.bbox("all")),
        )
        window = canvas.create_window((0, 0), window=self.card_container, anchor="nw")
        canvas.configure(yscrollcommand=scrollbar.set)
        canvas.bind(
            "<Configure>",
            lambda event: canvas.itemconfigure(window, width=event.width),
        )
        canvas.pack(side="left", fill="both", expand=True)
        scrollbar.pack(side="right", fill="y")

    def _clear_cards(self):
        if hasattr(self, "card_container") and self.card_container.winfo_exists():
            for child in self.card_container.winfo_children():
                child.destroy()

    def _add_section(self, title, count):
        text = f"{title}  ·  {count}" if count else title
        tk.Label(
            self.card_container,
            text=text,
            bg=self.colors["background"],
            fg=self.colors["muted"],
            font=("TkDefaultFont", 10, "bold"),
            anchor="w",
        ).pack(fill="x", pady=(10, 7))

    def _add_empty(self, text):
        tk.Label(
            self.card_container,
            text=text,
            bg=self.colors["background"],
            fg=self.colors["muted"],
            font=("TkDefaultFont", 10),
            anchor="w",
            justify="left",
            wraplength=750,
        ).pack(fill="x", pady=(12, 8))

    def _add_card(
        self, title, subtitle, description, action=None, callback=None, secondary=None,
        package=None, manager=None,
    ):
        card = tk.Frame(
            self.card_container,
            bg=self.colors["surface"],
            highlightthickness=1,
            highlightbackground=self.colors["border"],
        )
        card.pack(fill="x", pady=5)
        icon = tk.Label(
            card,
            text=(title[:1].upper() or "◇"),
            bg=self.colors["accent"],
            fg="#ffffff" if self.colors is self.THEMES["light"] else "#171b23",
            font=("TkDefaultFont", 17, "bold"),
            width=2,
            height=1,
        )
        icon.pack(side="left", padx=(14, 0), pady=12)
        if package is not None:
            self._apply_package_icon(icon, package.name, package.icon_url)
        else:
            self._apply_package_icon(icon, title)
        details = tk.Frame(card, bg=self.colors["surface"])
        details.pack(side="left", fill="both", expand=True, padx=15, pady=12)
        name_link = tk.Label(
            details,
            text=title,
            bg=self.colors["surface"],
            fg=self.colors["accent"],
            font=("TkDefaultFont", 11, "bold", "underline"),
            anchor="w",
            cursor="hand2",
        )
        name_link.pack(fill="x")
        if package is not None:
            name_link.bind(
                "<Button-1>",
                lambda _event, item=package, source=manager:
                    self._show_package_details(item, source),
            )
        tk.Label(
            details,
            text=subtitle,
            bg=self.colors["surface"],
            fg=self.colors["accent"],
            font=("TkDefaultFont", 9),
            anchor="w",
        ).pack(fill="x", pady=(3, 0))
        tk.Label(
            details,
            text=description,
            bg=self.colors["surface"],
            fg=self.colors["muted"],
            font=("TkDefaultFont", 9),
            anchor="w",
            justify="left",
            wraplength=590,
        ).pack(fill="x", pady=(4, 0))
        if action and callback:
            ttk.Button(card, text=action, command=callback).pack(
                side="right", padx=(4, 12), pady=12
            )
        if secondary:
            ttk.Button(
                card,
                text="Remove",
                command=secondary,
            ).pack(side="right", padx=(4, 0), pady=12)

    def _after_change(self, message, error=False):
        self._notify(message, error=error)
        self.show_page(self.selected_page)

    def _run_job(self, message, work, done=None):
        if self.busy:
            return
        self.busy = True
        for button in self.nav_buttons.values():
            button.configure(state="disabled")
        self.status.configure(text=message)
        self.progress.start(12)

        def worker():
            try:
                self.results.put((True, work(), done))
            except Exception as error:
                self.results.put((False, error, done))

        threading.Thread(target=worker, daemon=True).start()

    def _poll_job(self):
        try:
            succeeded, result, done = self.results.get_nowait()
        except queue.Empty:
            self.root.after(100, self._poll_job)
            return
        self.busy = False
        self.progress.stop()
        for button in self.nav_buttons.values():
            button.configure(state="normal")
        if succeeded:
            self.status.configure(text="Ready")
            if done:
                done(result)
        else:
            self.status.configure(text="The operation failed.")
            detail = str(result)
            output = getattr(result, "output", "")
            if output and output not in detail:
                detail += "\n\n" + output
            if len(detail) > 5000:
                detail = "…\n" + detail[-4999:]
            messagebox.showerror("Pacify operation failed", detail, parent=self.root)
        self.root.after(100, self._poll_job)

    def _notify(self, text, error=False):
        self.status.configure(text=text)
        if error:
            messagebox.showwarning("Pacify", text, parent=self.root)


def main():
    import os

    if os.name != "nt" and hasattr(os, "geteuid") and os.geteuid() == 0:
        raise SystemExit(
            "Pacify must not be run as root. Start it as your desktop user; "
            "system package changes will request authorization when needed."
        )
    root = tk.Tk()
    PacifyApp(root)
    root.mainloop()
