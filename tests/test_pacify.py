import json
import tempfile
import unittest
import sys
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, PropertyMock, patch

from pacify.appimage import AppImageCatalog, AppImageStore
from pacify.managers.apt import AptManager
from pacify.managers import create_managers
from pacify.managers.brew import BrewManager
from pacify.managers.chocolatey import ChocolateyManager
from pacify.managers.flatpak import FlatpakManager
from pacify.managers.macports import MacPortsManager
from pacify.managers.npm import NpmManager
from pacify.managers.pacman import PacmanManager
from pacify.managers.python import PythonPackageManager
from pacify.managers.scoop import ScoopManager
from pacify.managers.winget import WingetManager
from pacify.model import Package
from pacify.os_release import Distribution
from pacify.runner import CommandError


class DistributionTests(unittest.TestCase):
    def test_detects_quoted_linux_distribution_fields(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "os-release"
            path.write_text(
                'ID=linuxmint\nID_LIKE="ubuntu debian"\nPRETTY_NAME="Linux Mint 22"\n',
                encoding="utf-8",
            )
            result = Distribution.detect(path)

        self.assertEqual(result.identifier, "linuxmint")
        self.assertEqual(result.identifier_like, ("ubuntu", "debian"))
        self.assertEqual(result.name, "Linux Mint 22")
        self.assertTrue(result.matches("ubuntu"))

    @unittest.skipUnless(sys.platform.startswith("linux"), "APT availability is Linux-specific")
    def test_manager_availability_requires_compatible_distro_and_binary(self):
        mint = Distribution("linuxmint", ("ubuntu", "debian"), "Linux Mint")
        with patch("pacify.managers.base.executable", return_value="/usr/bin/mock"):
            managers = {manager.name: manager for manager in create_managers(mint)}

        self.assertTrue(managers["APT"].available)
        self.assertFalse(managers["DNF"].available)
        self.assertTrue(managers["AppImage"].available)

    def test_package_name_validation_rejects_option_and_command_payloads(self):
        manager = AptManager(Distribution("ubuntu", (), "Ubuntu"))

        for invalid in ("--help", "good;touch", "good/name", "line\nbreak"):
            with self.subTest(invalid=invalid):
                with self.assertRaises(ValueError):
                    manager._check_package_name(invalid)

        manager._check_package_name("browser:amd64")

    def test_pacman_update_output_is_parsed_as_old_and_new_versions(self):
        manager = PacmanManager(Distribution("arch", (), "Arch Linux"))
        manager._run = lambda *_args, **_kwargs: SimpleNamespace(
            stdout="browser 1.0-1 -> 2.0-1\n",
            stderr="",
            returncode=0,
        )

        updates = manager.updates()

        self.assertEqual(len(updates), 1)
        self.assertEqual((updates[0].name, updates[0].current_version, updates[0].new_version),
                         ("browser", "1.0-1", "2.0-1"))

    def test_flatpak_installs_the_selected_search_remote(self):
        manager = FlatpakManager(Distribution("ubuntu", (), "Ubuntu"))
        package = Package("Flatpak", "org.example.App", source="flathub")
        captured = {}
        manager._run = lambda argv, **_kwargs: captured.setdefault("argv", argv)

        manager.install_search_result(package)

        self.assertEqual(
            captured["argv"],
            ["flatpak", "install", "--noninteractive", "--", "flathub", "org.example.App"],
        )

    def test_manager_registry_includes_npm_and_python_package_managers(self):
        names = {manager.name for manager in create_managers(
            Distribution("linuxmint", ("ubuntu", "debian"), "Linux Mint")
        )}

        self.assertIn("npm", names)
        self.assertIn("Python 3", names)

    def test_manager_registry_is_filtered_to_each_desktop_platform(self):
        windows = Distribution("windows", (), "Windows", "windows")
        macos = Distribution("macos", (), "macOS", "macos")

        windows_names = {
            manager.name for manager in create_managers(windows) if manager.compatible
        }
        macos_names = {
            manager.name for manager in create_managers(macos) if manager.compatible
        }

        self.assertEqual(
            windows_names,
            {"winget", "Chocolatey", "Scoop", "npm", "Python 3"},
        )
        self.assertEqual(
            macos_names,
            {"Homebrew", "MacPorts", "Nix", "npm", "Python 3"},
        )
        self.assertFalse(MacPortsManager(windows).compatible)
        self.assertFalse(WingetManager(macos).compatible)
        self.assertFalse(ChocolateyManager(macos).compatible)
        self.assertFalse(ScoopManager(macos).compatible)

    def test_manager_registry_includes_homebrew(self):
        names = {
            manager.name
            for manager in create_managers(
                Distribution("linuxmint", ("ubuntu", "debian"), "Linux Mint")
            )
        }

        self.assertIn("Homebrew", names)

    def test_homebrew_is_universal_but_not_available_without_its_binary(self):
        manager = BrewManager(Distribution("linuxmint", ("ubuntu", "debian"), "Linux Mint"))
        with patch.object(BrewManager, "brew", new_callable=PropertyMock, return_value=None):
            self.assertTrue(manager.compatible)
            self.assertFalse(manager.available)


class HomebrewTests(unittest.TestCase):
    def test_search_parses_formula_and_cask_metadata(self):
        manager = BrewManager(Distribution("ubuntu", (), "Ubuntu"))
        manager._run = lambda *_args, **_kwargs: SimpleNamespace(
            stdout=json.dumps(
                {
                    "formulae": [
                        {
                            "full_name": "wget",
                            "desc": "Internet file retriever",
                            "versions": {"stable": "1.25.0"},
                        }
                    ],
                    "casks": [
                        {
                            "token": "sample-editor",
                            "desc": "A desktop editor",
                            "version": "2.0",
                        }
                    ],
                }
            ),
            stderr="",
            returncode=0,
        )

        with patch.object(
            BrewManager,
            "brew",
            new_callable=PropertyMock,
            return_value="/home/test/.linuxbrew/bin/brew",
        ):
            packages = manager.search("sample")

        self.assertEqual(
            [(item.name, item.version) for item in packages],
            [("wget", "1.25.0"), ("sample-editor", "2.0")],
        )


class WingetTests(unittest.TestCase):
    def test_search_reads_winget_source_json_and_keeps_package_id(self):
        manager = WingetManager(Distribution("windows", (), "Windows", "windows"))
        manager._run = lambda *_args, **_kwargs: SimpleNamespace(
            stdout=json.dumps(
                {
                    "Sources": [
                        {
                            "Packages": [
                                {
                                    "PackageIdentifier": "Vendor.Sample",
                                    "PackageName": "Sample App",
                                    "PackageVersion": "1.2",
                                    "Description": "A useful application",
                                }
                            ]
                        }
                    ]
                }
            ),
            stderr="",
            returncode=0,
        )

        packages = manager.search("sample")

        self.assertEqual(len(packages), 1)
        self.assertEqual(packages[0].name, "Sample App")
        self.assertEqual(packages[0].source, "Vendor.Sample")
        self.assertEqual(manager.package_identifier(packages[0]), "Vendor.Sample")

    def test_search_parses_normal_winget_table_output(self):
        manager = WingetManager(Distribution("windows", (), "Windows", "windows"))
        manager._run = lambda *_args, **_kwargs: SimpleNamespace(
            stdout=(
                "Name             Id             Version\n"
                "----------------------------------------\n"
                "Spotify          Spotify.Spotify 1.2.3\n"
            ),
            stderr="",
            returncode=0,
        )

        packages = manager.search("spotify")

        self.assertEqual(len(packages), 1)
        self.assertEqual(packages[0].name, "Spotify")
        self.assertEqual(packages[0].source, "Spotify.Spotify")


class HomebrewCommandTests(unittest.TestCase):
    def test_install_rejects_flags_and_preserves_package_argument(self):
        manager = BrewManager(Distribution("ubuntu", (), "Ubuntu"))
        captured = {}
        manager._run = lambda argv, **_kwargs: captured.setdefault("argv", argv)

        with patch.object(
            BrewManager,
            "brew",
            new_callable=PropertyMock,
            return_value="/usr/local/bin/brew",
        ):
            manager.install("editor@2")
            with self.assertRaises(ValueError):
                manager.install("--help")
            with self.assertRaises(ValueError):
                manager.install("formula/../outside")

        self.assertEqual(
            captured["argv"],
            ["/usr/local/bin/brew", "install", "editor@2"],
        )

    def test_outdated_packages_include_formula_version_details(self):
        manager = BrewManager(Distribution("ubuntu", (), "Ubuntu"))
        manager._run = lambda *_args, **_kwargs: SimpleNamespace(
            stdout=json.dumps(
                {
                    "formulae": [
                        {
                            "name": "wget",
                            "installed_versions": ["1.0"],
                            "current_version": "2.0",
                        }
                    ],
                    "casks": [],
                }
            ),
            stderr="",
            returncode=0,
        )

        with patch.object(
            BrewManager,
            "brew",
            new_callable=PropertyMock,
            return_value="/usr/local/bin/brew",
        ):
            updates = manager.updates()

        self.assertEqual(len(updates), 1)
        self.assertEqual(
            (updates[0].name, updates[0].current_version, updates[0].new_version),
            ("wget", "1.0", "2.0"),
        )


class JavaScriptAndPythonPackageTests(unittest.TestCase):
    def test_npm_uses_a_pacify_owned_user_prefix(self):
        manager = NpmManager(Distribution("ubuntu", (), "Ubuntu"))
        with tempfile.TemporaryDirectory() as directory:
            manager.prefix = Path(directory) / ".local"
            captured = {}
            manager._run = lambda argv, **_kwargs: captured.setdefault("argv", argv)

            manager.install("@example/cli-tool")

            self.assertEqual(captured["argv"][:3], ["npm", "--prefix", str(manager.prefix)])
            self.assertEqual(captured["argv"][-2:], ["--", "@example/cli-tool"])

    def test_npm_rejects_command_flags_as_package_names(self):
        manager = NpmManager(Distribution("ubuntu", (), "Ubuntu"))

        for invalid in ("--help", "x; touch /tmp/unsafe", "@scope/", "pkg/"):
            with self.subTest(invalid=invalid):
                with self.assertRaises(ValueError):
                    manager.install(invalid)

    def test_python_package_install_isolated_and_cleanly_removed(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory) / "python-packages"
            bin_directory = Path(directory) / "bin"
            manager = PythonPackageManager(Distribution("ubuntu", (), "Ubuntu"))
            manager.root = root
            manager.manifest = root / "installed.json"
            manager.bin_directory = bin_directory

            def fake_run(argv, **_kwargs):
                if len(argv) >= 4 and argv[1:4] == ["-m", "venv", str(argv[-1])]:
                    env = Path(argv[-1])
                    scripts = env / manager.scripts_directory
                    scripts.mkdir(parents=True, exist_ok=True)
                    python_file = scripts / manager.venv_python
                    python_file.touch()
                    python_file.chmod(0o755)
                    pip_file = scripts / ("pip.exe" if sys.platform.startswith("win") else "pip")
                    pip_file.touch()
                    pip_file.chmod(0o755)
                    entry_point = scripts / ("example-tool.exe" if sys.platform.startswith("win") else "example-tool")
                    entry_point.write_text("#!/bin/sh\\n", encoding="utf-8")
                    entry_point.chmod(0o755)
                    return SimpleNamespace(stdout="", stderr="", returncode=0)
                if argv[-2:] == ["list", "--format=json"]:
                    return SimpleNamespace(
                        stdout=json.dumps([{"name": "example-tool", "version": "2.0"}]),
                        stderr="",
                        returncode=0,
                    )
                return SimpleNamespace(stdout="", stderr="", returncode=0)

            with patch("pacify.managers.python.run", side_effect=fake_run):
                installed = manager.install("example-tool")
                env_path = root / "example-tool"
                link = bin_directory / ("example-tool.exe" if sys.platform.startswith("win") else "example-tool")
                self.assertEqual(installed.version, "2.0")
                self.assertTrue(env_path.is_dir())
                self.assertTrue(link.is_file())
                if not sys.platform.startswith("win"):
                    self.assertTrue(link.is_symlink())
                self.assertEqual(manager.installed()[0].name, "example-tool")

                manager.remove("example-tool")

            self.assertFalse(env_path.exists())
            self.assertFalse(link.exists())
            self.assertEqual(manager.installed(), [])

    def test_python_package_names_do_not_accept_options(self):
        manager = PythonPackageManager(Distribution("ubuntu", (), "Ubuntu"))

        for invalid in ("--help", "x; touch /tmp/unsafe", "bad/name"):
            with self.subTest(invalid=invalid):
                with self.assertRaises(ValueError):
                    manager.search(invalid)


class SetupPromptTests(unittest.TestCase):
    def test_declining_manager_setup_cancels_the_install(self):
        from pacify.ui import PacifyApp

        manager = SimpleNamespace(ready=False, name="npm")
        package = Package("npm", "sample")
        app = PacifyApp.__new__(PacifyApp)
        app.root = None
        app.distribution = Distribution("ubuntu", (), "Ubuntu")
        app._run_job = Mock()

        with (
            patch("pacify.ui.can_setup", return_value=True),
            patch("pacify.ui.messagebox.askyesno", return_value=False) as prompt,
            patch("pacify.ui.setup_manager") as setup,
        ):
            PacifyApp._install_item(app, manager, package)

        self.assertIn("Package manager not set up", prompt.call_args.args[0])
        app._run_job.assert_not_called()
        setup.assert_not_called()

    def test_approving_setup_sets_up_then_installs(self):
        from pacify.ui import PacifyApp

        manager = SimpleNamespace(ready=False, name="npm")
        package = Package("npm", "sample")
        app = PacifyApp.__new__(PacifyApp)
        app.root = None
        app.distribution = Distribution("ubuntu", (), "Ubuntu")
        app._run_job = lambda _message, work, _done: work()

        with (
            patch("pacify.ui.can_setup", return_value=True),
            patch("pacify.ui.messagebox.askyesno", return_value=True),
            patch("pacify.ui.setup_manager") as setup,
            patch.object(PacifyApp, "_install_package", return_value="installed") as install,
        ):
            PacifyApp._install_item(app, manager, package)

        setup.assert_called_once_with(manager, app.distribution)
        install.assert_called_once_with(manager, package)


class AppImageTests(unittest.TestCase):
    def test_catalog_search_filters_name_and_description(self):
        catalog = AppImageCatalog()
        catalog._items = [
            {
                "name": "Video Player",
                "description": "Plays local files",
                "links": [{"type": "Download", "url": "https://github.com/acme/player/releases"}],
            },
            {"name": "Text Editor", "description": "Writes notes", "links": []},
        ]

        results = catalog.search("video local")

        self.assertEqual(len(results), 1)
        self.assertEqual(results[0].name, "Video Player")
        self.assertEqual(results[0].download_url, "https://github.com/acme/player/releases")

    def test_catalog_accepts_only_github_repository_links(self):
        self.assertEqual(
            AppImageCatalog._repository_url("https://github.com/acme/player/releases"),
            "acme/player",
        )
        with self.assertRaises(CommandError):
            AppImageCatalog._repository_url("https://example.com/acme/player")

    @unittest.skipUnless(sys.platform.startswith("linux"), "AppImage integration is Linux-specific")
    def test_local_image_install_integrates_and_removal_preserves_source(self):
        with tempfile.TemporaryDirectory() as home:
            source = Path(home) / "source.AppImage"
            source.write_bytes(b"\x7fELF" + b"\x00" * 24)
            store = AppImageStore(home)

            installed = store.install_file(source, "Test application", "1.2")
            records = json.loads(store.manifest.read_text(encoding="utf-8"))
            installed_file = Path(records[0]["file"])
            desktop_file = Path(records[0]["desktop"])

            self.assertTrue(installed_file.exists())
            self.assertTrue(installed_file.stat().st_mode & 0o111)
            self.assertTrue(desktop_file.exists())
            self.assertIn(str(installed_file), desktop_file.read_text(encoding="utf-8"))
            self.assertEqual(store.list()[0].name, installed.name)

            store.remove(installed.name)

            self.assertFalse(installed_file.exists())
            self.assertFalse(desktop_file.exists())
            self.assertTrue(source.exists())
            self.assertEqual(store.list(), [])

    def test_non_elf_local_file_is_not_installed(self):
        with tempfile.TemporaryDirectory() as home:
            source = Path(home) / "not-an-image"
            source.write_text("not an appimage", encoding="utf-8")

            with self.assertRaises(CommandError):
                AppImageStore(home).install_file(source)


class GenericManagerTests(unittest.TestCase):
    def setUp(self):
        self.distribution = Distribution("ubuntu", ("debian",), "Ubuntu")
        self.definition = {
            "name": "ExamplePM",
            "command": "examplepm",
            "platforms": ["linux"],
            "families": ["debian"],
            "commands": {
                "search": {
                    "argv": ["examplepm", "search", "{query}"],
                    "columns": {"name": 0, "version": 1, "description": 2},
                },
                "installed": {
                    "argv": ["examplepm", "list"],
                    "columns": {"name": 0, "version": 1},
                },
                "install": {"argv": ["examplepm", "install", "{name}"], "privileged": True},
                "remove": {"argv": ["examplepm", "remove", "{name}"], "privileged": True},
                "updates": {
                    "argv": ["examplepm", "updates"],
                    "columns": {"name": 0, "version": 1, "description": 2},
                },
            },
        }

    def test_generic_manager_parses_search_and_installed_rows(self):
        from pacify.managers.generic import GenericManager

        manager = GenericManager(self.distribution, self.definition)
        manager._run = lambda argv, **_kwargs: SimpleNamespace(
            stdout=("editor\t2.0\tA text editor\n" if argv[1] == "search"
                    else "editor\t1.0\n"),
            stderr="",
            returncode=0,
        )
        found = manager.search("editor")
        installed = manager.installed()
        self.assertEqual((found[0].name, found[0].version, found[0].description),
                         ("editor", "2.0", "A text editor"))
        self.assertTrue(installed[0].installed)
        self.assertEqual(installed[0].version, "1.0")

    def test_generic_manager_uses_argument_arrays_and_privilege_metadata(self):
        from pacify.managers.generic import GenericManager

        manager = GenericManager(self.distribution, self.definition)
        captured = {}
        manager._run = lambda argv, **kwargs: captured.update(argv=argv, kwargs=kwargs)
        manager.install("safe-package")
        self.assertEqual(captured["argv"], ["examplepm", "install", "safe-package"])
        self.assertTrue(captured["kwargs"]["privileged"])
        with self.assertRaises(ValueError):
            manager.install("--help")

    def test_catalog_rejects_shell_syntax_and_unknown_placeholders(self):
        from pacify.manager_catalog import validate_catalog

        invalid = json.loads(json.dumps(self.definition))
        invalid["commands"]["install"]["argv"][-1] = "{name}; rm -rf /"
        with self.assertRaises(ValueError):
            validate_catalog({"schema": 1, "managers": [invalid]})

        invalid = json.loads(json.dumps(self.definition))
        invalid["commands"]["install"]["argv"][-1] = "{arbitrary}"
        with self.assertRaises(ValueError):
            validate_catalog({"schema": 1, "managers": [invalid]})

    def test_catalog_accepts_valid_definition_and_rejects_duplicate_names(self):
        from pacify.manager_catalog import validate_catalog

        self.assertEqual(
            len(validate_catalog({"schema": 1, "managers": [self.definition]})), 1
        )
        with self.assertRaises(ValueError):
            validate_catalog({"schema": 1, "managers": [self.definition, self.definition]})

    def test_generic_manager_parses_update_versions(self):
        from pacify.managers.generic import GenericManager

        manager = GenericManager(self.distribution, self.definition)
        manager.definition["commands"]["updates"]["columns"]["new_version"] = 2
        manager._run = lambda *_args, **_kwargs: SimpleNamespace(
            stdout="editor\t1.0\t2.0\n", stderr="", returncode=0
        )
        updates = manager.updates()
        self.assertEqual(
            (updates[0].name, updates[0].current_version, updates[0].new_version),
            ("editor", "1.0", "2.0"),
        )

    def test_builtin_catalogue_is_available_without_network(self):
        from pacify.manager_catalog import load_definitions

        names = {item["name"] for item in load_definitions(refresh=False)}
        self.assertIn("OPKG", names)


if __name__ == "__main__":
    unittest.main()
