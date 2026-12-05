import json
import os
import re
import shutil
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from ..model import Package, Update
from ..runner import CommandError, executable, run
from .base import PackageManager


class PythonPackageManager(PackageManager):
    name = "Python 3"
    command = "python3"
    universal = True
    platforms = ("linux", "macos", "windows")
    package_name = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
    excluded_scripts = {
        "activate",
        "activate.csh",
        "activate.fish",
        "pip",
        "pip3",
        "python",
        "python3",
    }

    def __init__(self, distribution):
        super().__init__(distribution)
        if os.name == "nt":
            data = Path(
                os.environ.get("LOCALAPPDATA", Path.home() / "AppData" / "Local")
            ) / "Pacify"
            self.root = data / "python-packages"
            self.bin_directory = data / "bin"
        elif distribution.platform == "macos":
            data = Path.home() / "Library" / "Application Support" / "Pacify"
            self.root = data / "python-packages"
            self.bin_directory = Path.home() / ".local" / "bin"
        else:
            self.root = Path.home() / ".local" / "share" / "pacify" / "python-packages"
            self.bin_directory = Path.home() / ".local" / "bin"
        self.manifest = self.root / "installed.json"

    @property
    def python_executable(self):
        if os.name == "nt":
            if getattr(sys, "frozen", False):
                return executable("python") or executable("python3")
            return sys.executable
        return "python3"

    @property
    def scripts_directory(self):
        return "Scripts" if os.name == "nt" else "bin"

    @property
    def venv_python(self):
        return "python.exe" if os.name == "nt" else "python"

    @property
    def available(self):
        if os.name == "nt":
            return self.compatible and bool(self.python_executable)
        return super().available

    READY_CACHE_SECONDS = 60.0

    @property
    def ready(self):
        if not self.available:
            return False
        # The UI reads this property many times per screen; only a positive
        # answer is cached so setup still sees changes immediately.
        if time.monotonic() < getattr(self, "_ready_until", 0.0):
            return True
        try:
            run(
                [self.python_executable, "-c", "import venv, ensurepip"],
                timeout=10,
            )
        except CommandError:
            self._ready_until = 0.0
            return False
        self._ready_until = time.monotonic() + self.READY_CACHE_SECONDS
        return True

    def _check_package_name(self, name):
        if not isinstance(name, str) or not self.package_name.fullmatch(name):
            raise ValueError(f"Invalid PyPI package name: {name!r}")

    def search(self, query):
        self._check_package_name(query)
        url = f"https://pypi.org/pypi/{urllib.parse.quote(query, safe='')}/json"
        request = urllib.request.Request(
            url,
            headers={"User-Agent": "Pacify/1.0", "Accept": "application/json"},
        )
        try:
            with urllib.request.urlopen(request, timeout=20) as response:
                payload = response.read(4 * 1024 * 1024 + 1)
                if len(payload) > 4 * 1024 * 1024:
                    raise CommandError("PyPI metadata exceeds the 4 MiB safety limit.")
                data = json.loads(payload)
        except urllib.error.HTTPError as error:
            if error.code == 404:
                return []
            raise CommandError(f"PyPI search failed: HTTP {error.code}") from error
        except (OSError, json.JSONDecodeError) as error:
            raise CommandError(f"PyPI search failed: {error}") from error
        info = data.get("info", {})
        return [
            Package(
                self.name,
                info.get("name", query),
                info.get("summary", ""),
                info.get("version", ""),
            )
        ]

    def _map_records(self, function):
        """Run per-environment pip calls concurrently, keeping record order."""
        records = self._records()
        if len(records) <= 1:
            return [function(record) for record in records]
        with ThreadPoolExecutor(max_workers=min(4, len(records))) as pool:
            return list(pool.map(function, records))

    def _installed_package(self, record):
        path = self._environment(record)
        if not path:
            return None
        result = run(
            [
                str(path / self.scripts_directory / self.venv_python),
                "-m",
                "pip",
                "list",
                "--format=json",
            ],
            timeout=60,
        )
        try:
            installed = json.loads(result.stdout)
        except json.JSONDecodeError as error:
            raise CommandError(
                f"Python environment returned invalid package data: {error}"
            ) from error
        root = self._normalized(record["name"])
        version = next(
            (
                item["version"]
                for item in installed
                if self._normalized(item.get("name", "")) == root
            ),
            "",
        )
        return Package(self.name, record["name"], "", version, True)

    def installed(self):
        return [
            package for package in self._map_records(self._installed_package)
            if package is not None
        ]

    def _environment_updates(self, record):
        path = self._environment(record)
        if not path:
            return []
        result = run(
            [
                str(path / self.scripts_directory / self.venv_python),
                "-m",
                "pip",
                "list",
                "--outdated",
                "--format=json",
            ],
            timeout=120,
        )
        try:
            packages = json.loads(result.stdout)
        except json.JSONDecodeError as error:
            raise CommandError(
                f"Python environment returned invalid update data: {error}"
            ) from error
        root = self._normalized(record["name"])
        return [
            Update(
                self.name,
                record["name"],
                item.get("version", ""),
                item.get("latest_version", ""),
            )
            for item in packages
            if self._normalized(item.get("name", "")) == root
        ]

    def updates(self):
        return [
            update
            for environment_updates in self._map_records(self._environment_updates)
            for update in environment_updates
        ]

    def _change(self, action, name):
        self._check_package_name(name)
        if action == "install":
            return self._install(name)
        return self.remove(name)

    def _install(self, name):
        normalized = self._normalized(name)
        self.root.mkdir(parents=True, exist_ok=True)
        temporary = Path(tempfile.mkdtemp(prefix=".install-", dir=self.root))
        links = []
        try:
            run([self.python_executable, "-m", "venv", str(temporary)], timeout=120)
            python = str(temporary / self.scripts_directory / self.venv_python)
            run(
                [
                    python,
                    "-m",
                    "pip",
                    "install",
                    "--disable-pip-version-check",
                    name,
                ],
                timeout=1800,
            )
            installed = json.loads(
                run(
                    [python, "-m", "pip", "list", "--format=json"],
                    timeout=60,
                ).stdout
            )
            version = next(
                (
                    item["version"]
                    for item in installed
                    if self._normalized(item.get("name", "")) == normalized
                ),
                "",
            )
            if not version:
                raise CommandError(f"pip installed {name} but did not report it as installed.")

            environment = self.root / normalized
            previous = next(
                (
                    record for record in self._records()
                    if self._normalized(record.get("name", "")) == normalized
                ),
                None,
            )
            if previous:
                self._remove_owned_links(previous)
                previous_environment = self._environment(previous)
                if previous_environment:
                    shutil.rmtree(previous_environment)
            temporary.rename(environment)
            temporary = environment
            links = self._link_entry_points(name, environment)

            records = [
                record for record in self._records()
                if self._normalized(record.get("name", "")) != normalized
            ]
            records.append({"name": name, "environment": str(environment), "links": links})
            self._write_records(records)
            temporary = None
            return Package(self.name, name, "", version, True)
        except Exception:
            self._remove_owned_links({"name": name, "links": links})
            raise
        finally:
            if temporary is not None and temporary.exists():
                shutil.rmtree(temporary)

    def remove(self, name):
        self._check_package_name(name)
        normalized = self._normalized(name)
        records = self._records()
        remaining = []
        found = False
        for record in records:
            if self._normalized(record.get("name", "")) != normalized:
                remaining.append(record)
                continue
            found = True
            environment = self._environment(record)
            self._remove_owned_links(record)
            if environment:
                shutil.rmtree(environment)
        if not found:
            raise CommandError(f"Python package {name!r} is not installed by Pacify.")
        self._write_records(remaining)

    def update_package(self, name):
        self._check_package_name(name)
        record = self._record(name)
        environment = self._environment(record) if record else None
        if not environment:
            raise CommandError(f"Python package {name!r} is not installed by Pacify.")
        run(
            [
                str(
                    environment
                    / self.scripts_directory
                    / self.venv_python
                ),
                "-m",
                "pip",
                "install",
                "--upgrade",
                "--disable-pip-version-check",
                record["name"],
            ],
            timeout=1800,
        )

    def update_all(self):
        for record in self._records():
            self.update_package(record["name"])

    def _link_entry_points(self, name, environment):
        self.bin_directory.mkdir(parents=True, exist_ok=True)
        links = []
        scripts = environment / self.scripts_directory
        # Packages are not required to expose console entry points. Some
        # Windows virtualenvs therefore have no Scripts directory at all.
        if not scripts.is_dir():
            return links
        for script in scripts.iterdir():
            if (
                script.name in self.excluded_scripts
                or script.name.startswith("python")
                or script.name.startswith("pip")
                or not re.fullmatch(r"[A-Za-z0-9._+-]+", script.name)
                or not script.is_file()
            ):
                continue
            destination = self.bin_directory / script.name
            if destination.exists() or destination.is_symlink():
                continue
            if os.name == "nt":
                shutil.copy2(script, destination)
                companion = script.with_name(script.stem + "-script.py")
                if companion.is_file():
                    shutil.copy2(
                        companion,
                        self.bin_directory / companion.name,
                    )
                    links.append(str(self.bin_directory / companion.name))
            else:
                destination.symlink_to(script)
            links.append(str(destination))
        return links

    def _remove_owned_links(self, record):
        try:
            bin_directory = self.bin_directory.resolve()
            package_root = self.root.resolve()
        except OSError:
            return
        for link in record.get("links", []):
            path = Path(link)
            if path.parent.resolve() != bin_directory:
                continue
            if os.name == "nt":
                if path.is_file() and not path.is_symlink():
                    path.unlink(missing_ok=True)
                continue
            if not path.is_symlink():
                continue
            try:
                target = path.resolve(strict=True)
            except OSError:
                target = path.resolve()
            expected_environment = package_root / self._normalized(record.get("name", ""))
            if (
                len(target.parents) >= 3
                and target.parent.name == "bin"
                and target.parents[1] == expected_environment
                and target.parents[2] == package_root
            ):
                path.unlink(missing_ok=True)

    def _records(self):
        try:
            records = json.loads(self.manifest.read_text(encoding="utf-8"))
        except FileNotFoundError:
            return []
        except (OSError, json.JSONDecodeError) as error:
            raise CommandError(f"Could not read Python package tracking data: {error}") from error
        if not isinstance(records, list):
            raise CommandError("Python package tracking data has an invalid format.")
        return [
            record for record in records
            if isinstance(record, dict)
            and isinstance(record.get("name"), str)
            and self.package_name.fullmatch(record["name"])
        ]

    def _record(self, name):
        normalized = self._normalized(name)
        return next(
            (
                record for record in self._records()
                if self._normalized(record["name"]) == normalized
            ),
            None,
        )

    def _environment(self, record):
        try:
            path = Path(record["environment"]).resolve(strict=True)
            if path.parent == self.root.resolve() and path.is_dir():
                return path
        except (KeyError, OSError):
            pass
        return None

    def _write_records(self, records):
        self.root.mkdir(parents=True, exist_ok=True)
        temporary = self.manifest.with_suffix(f".{uuid.uuid4().hex}.tmp")
        try:
            temporary.write_text(json.dumps(records, indent=2) + "\n", encoding="utf-8")
            temporary.replace(self.manifest)
        finally:
            temporary.unlink(missing_ok=True)

    @staticmethod
    def _normalized(name):
        return re.sub(r"[-_.]+", "-", name).lower()
