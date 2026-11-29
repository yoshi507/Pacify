import json
import re

from ..model import Package, Update
from ..runner import CommandError
from .base import PackageManager


class WingetManager(PackageManager):
    name = "winget"
    command = "winget"
    universal = True
    platforms = ("windows",)
    package_name = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._+-]*$")

    def search(self, query):
        data = self._json_command(
            "search",
            "--query",
            query,
            "--source",
            "winget",
            "--accept-source-agreements",
            "--disable-interactivity",
            "--output",
            "json",
        )
        packages = []
        for item in self._items(data):
            identifier = self._field(item, "PackageIdentifier", "Id", "id")
            if not identifier or not self.package_name.fullmatch(identifier):
                continue
            packages.append(
                Package(
                    self.name,
                    self._field(item, "PackageName", "Name", "name") or identifier,
                    item.get("Description") or item.get("description") or "",
                    self._field(item, "Version", "PackageVersion", "version"),
                    False,
                    None,
                    identifier,
                )
            )
        return packages[:50]

    def installed(self):
        data = self._json_command(
            "list",
            "--accept-source-agreements",
            "--disable-interactivity",
            "--output",
            "json",
        )
        packages = []
        for item in self._items(data):
            identifier = self._field(item, "PackageIdentifier", "Id", "id")
            if not identifier or not self.package_name.fullmatch(identifier):
                continue
            packages.append(
                Package(
                    self.name,
                    self._field(item, "PackageName", "Name", "name") or identifier,
                    item.get("Description") or item.get("description") or "",
                    self._field(item, "Version", "InstalledVersion", "version"),
                    True,
                    None,
                    identifier,
                )
            )
        return packages

    def updates(self):
        data = self._json_command(
            "upgrade",
            "--accept-source-agreements",
            "--disable-interactivity",
            "--output",
            "json",
        )
        return [
            Update(
                self.name,
                identifier,
                self._field(item, "InstalledVersion", "CurrentVersion"),
                self._field(item, "AvailableVersion", "Version"),
            )
            for item in self._items(data)
            if (identifier := self._field(item, "PackageIdentifier", "Id", "id"))
            and self.package_name.fullmatch(identifier)
        ]

    def _change(self, action, name):
        self._check_package_name(name)
        if action == "install":
            return self._run(
                [
                    "winget",
                    "install",
                    "--id",
                    name,
                    "--exact",
                    "--source",
                    "winget",
                    "--accept-source-agreements",
                    "--accept-package-agreements",
                    "--disable-interactivity",
                ],
                timeout=1800,
            )
        return self._run(
            ["winget", "uninstall", "--id", name, "--exact", "--disable-interactivity"],
            timeout=1800,
        )

    def install_search_result(self, package):
        return self.install(self.package_identifier(package))

    @staticmethod
    def package_identifier(package):
        return package.source or package.name

    def update_package(self, name):
        self._check_package_name(name)
        return self._run(
            [
                "winget",
                "upgrade",
                "--id",
                name,
                "--exact",
                "--accept-source-agreements",
                "--accept-package-agreements",
                "--disable-interactivity",
            ],
            timeout=1800,
        )

    def update_all(self):
        return self._run(
            [
                "winget",
                "upgrade",
                "--all",
                "--accept-source-agreements",
                "--accept-package-agreements",
                "--disable-interactivity",
            ],
            timeout=3600,
        )

    def _json_command(self, *args):
        result = self._run(["winget", *args], check=False, timeout=180)
        if result.returncode:
            raise CommandError(
                result.stderr.strip()
                or "Windows Package Manager failed; update App Installer/winget and retry.",
                result.returncode,
                result.stderr,
            )
        try:
            data = json.loads(result.stdout)
        except ValueError as error:
            raise CommandError(
                "winget did not return JSON. Update App Installer to a version "
                "that supports JSON output."
            ) from error
        if not isinstance(data, (dict, list)):
            raise CommandError("winget returned data in an unsupported format.")
        return data

    @staticmethod
    def _items(data):
        if isinstance(data, list):
            return [item for item in data if isinstance(item, dict)]
        for key in ("Data", "data", "Packages", "packages"):
            items = data.get(key)
            if isinstance(items, list):
                return [item for item in items if isinstance(item, dict)]
        sources = data.get("Sources") or data.get("sources")
        if isinstance(sources, list):
            return [
                item
                for source in sources
                if isinstance(source, dict)
                for item in source.get("Packages", source.get("packages", []))
                if isinstance(item, dict)
            ]
        return []

    @staticmethod
    def _field(item, *names):
        for name in names:
            value = item.get(name)
            if isinstance(value, str) and value:
                return value
        return ""

    def _check_package_name(self, name):
        if not isinstance(name, str) or not self.package_name.fullmatch(name):
            raise ValueError(f"Invalid winget package identifier: {name!r}")
