import json
import os
import re
from pathlib import Path

from ..model import Package, Update
from ..runner import CommandError
from .base import PackageManager


class NpmManager(PackageManager):
    name = "npm"
    command = "npm"
    universal = True
    platforms = ("linux", "macos", "windows")
    package_name = re.compile(r"^(?:@[A-Za-z0-9._-]+/)?[A-Za-z0-9][A-Za-z0-9._-]*$")

    def __init__(self, distribution):
        super().__init__(distribution)
        if os.name == "nt":
            self.prefix = Path(
                os.environ.get("LOCALAPPDATA", Path.home() / "AppData" / "Local")
            ) / "Pacify" / "npm"
        else:
            self.prefix = Path.home() / ".local"

    @property
    def ready(self):
        return self.available

    def _check_package_name(self, name):
        if not isinstance(name, str) or not self.package_name.fullmatch(name):
            raise ValueError(f"Invalid npm package name: {name!r}")

    def _npm(self, *args, **kwargs):
        return self._run(
            ["npm", "--prefix", str(self.prefix), *args],
            **kwargs,
        )

    def search(self, query):
        result = self._run(
            ["npm", "search", "--json", "--long", "--", query],
            timeout=120,
        )
        try:
            packages = json.loads(result.stdout)
        except json.JSONDecodeError as error:
            raise CommandError(f"npm search returned invalid JSON: {error}") from error
        return [
            Package(
                self.name,
                item["name"],
                item.get("description", ""),
                item.get("version", ""),
            )
            for item in packages[:50]
            if isinstance(item, dict) and self.package_name.fullmatch(item.get("name", ""))
        ]

    def installed(self):
        if not self._node_modules.is_dir():
            return []
        result = self._npm("ls", "--global", "--depth=0", "--json", check=False)
        if result.returncode not in (0, 1):
            raise CommandError(
                result.stderr.strip() or "npm could not list user-installed packages.",
                result.returncode,
                result.stderr,
            )
        try:
            packages = json.loads(result.stdout or "{}").get("dependencies", {})
        except (json.JSONDecodeError, AttributeError) as error:
            raise CommandError(f"npm returned invalid installed-package data: {error}") from error
        return [
            Package(
                self.name,
                details.get("description", ""),
                details.get("version", ""),
                True,
            )
            for name, details in packages.items()
            if isinstance(details, dict)
        ]

    def updates(self):
        if not self._node_modules.is_dir():
            return []
        result = self._npm("outdated", "--global", "--json", check=False, timeout=180)
        if result.returncode not in (0, 1):
            raise CommandError(
                result.stderr.strip() or "npm could not check for package updates.",
                result.returncode,
                result.stderr,
            )
        try:
            packages = json.loads(result.stdout or "{}")
        except json.JSONDecodeError as error:
            raise CommandError(f"npm returned invalid update data: {error}") from error
        return [
            Update(self.name, name, item.get("current", ""), item.get("latest", ""))
            for name, item in packages.items()
            if isinstance(item, dict)
        ]

    def _change(self, action, name):
        self._check_package_name(name)
        if action == "install":
            self.prefix.mkdir(parents=True, exist_ok=True)
            return self._npm("install", "--global", "--", name, timeout=1800)
        return self._npm("uninstall", "--global", "--", name, timeout=1800)

    def update_package(self, name):
        self._check_package_name(name)
        self.prefix.mkdir(parents=True, exist_ok=True)
        return self._npm("install", "--global", "--", name, timeout=1800)

    def update_all(self):
        if not self._node_modules.is_dir():
            return None
        return self._npm("update", "--global", timeout=3600)

    @property
    def _node_modules(self):
        if os.name == "nt":
            return self.prefix / "node_modules"
        return self.prefix / "lib" / "node_modules"
