import json
import re
from pathlib import Path

from ..model import Package, Update
from ..runner import CommandError, executable
from .base import PackageManager


class BrewManager(PackageManager):
    name = "Homebrew"
    command = "brew"
    universal = True
    platforms = ("linux", "macos")
    package_name = re.compile(
        r"^[A-Za-z0-9][A-Za-z0-9@+._-]*(?:/[A-Za-z0-9][A-Za-z0-9@+._-]*)*$"
    )

    @property
    def brew(self):
        found = executable("brew")
        if found:
            return found
        candidates = (
            Path.home() / ".linuxbrew" / "bin" / "brew",
            Path("/home/linuxbrew/.linuxbrew/bin/brew"),
            Path("/opt/homebrew/bin/brew"),
            Path("/usr/local/bin/brew"),
        )
        return next((str(path) for path in candidates if path.is_file()), None)

    @property
    def available(self):
        return bool(self.compatible and self.brew)

    def _brew(self, *args, **kwargs):
        command = self.brew
        if not command:
            raise CommandError("Homebrew is not installed or is not available in PATH.")
        return self._run([command, *args], **kwargs)

    def search(self, query):
        result = self._brew(
            "search",
            "--json=v2",
            "--",
            query,
            timeout=120,
        )
        try:
            data = json.loads(result.stdout)
        except json.JSONDecodeError as error:
            raise CommandError(f"Homebrew search returned invalid JSON: {error}") from error
        if not isinstance(data, dict):
            raise CommandError("Homebrew search returned data in an unsupported format.")

        packages = []
        for formula in data.get("formulae", []):
            name = formula.get("full_name") or formula.get("name", "")
            version = formula.get("versions", {}).get("stable", "")
            if isinstance(name, str) and self.package_name.fullmatch(name):
                packages.append(
                    Package(self.name, name, formula.get("desc", ""), version)
                )
        for cask in data.get("casks", []):
            name = cask.get("token", "")
            version = cask.get("version", "")
            if isinstance(name, str) and self.package_name.fullmatch(name):
                description = cask.get("desc") or ""
                packages.append(Package(self.name, name, description, version))
        return packages[:50]

    def installed(self):
        packages = []
        for kind in ("--formula", "--cask"):
            result = self._brew("list", kind, "--versions")
            for line in result.stdout.splitlines():
                fields = line.split()
                if fields and self.package_name.fullmatch(fields[0]):
                    packages.append(
                        Package(
                            self.name,
                            fields[0],
                            "",
                            " ".join(fields[1:]),
                            True,
                        )
                    )
        return packages

    def updates(self):
        result = self._brew("outdated", "--json=v2")
        try:
            data = json.loads(result.stdout)
        except json.JSONDecodeError as error:
            raise CommandError(
                f"Homebrew update check returned invalid JSON: {error}"
            ) from error
        if not isinstance(data, dict):
            raise CommandError(
                "Homebrew update check returned data in an unsupported format."
            )
        updates = []
        for kind in ("formulae", "casks"):
            for item in data.get(kind, []):
                name = item.get("name") or item.get("full_name") or item.get("token", "")
                if isinstance(name, str) and self.package_name.fullmatch(name):
                    installed = item.get("installed_versions", [])
                    current = ", ".join(installed) if isinstance(installed, list) else str(installed)
                    updates.append(
                        Update(
                            self.name,
                            name,
                            current,
                            item.get("current_version", ""),
                        )
                    )
        return updates

    def _change(self, action, name):
        self._check_package_name(name)
        command = "install" if action == "install" else "uninstall"
        return self._brew(command, name, timeout=1800)

    def update_package(self, name):
        self._check_package_name(name)
        return self._brew("upgrade", name, timeout=1800)

    def update_all(self):
        self._brew("update", timeout=1800)
        return self._brew("upgrade", timeout=3600)

    def _check_package_name(self, name):
        if not isinstance(name, str) or not self.package_name.fullmatch(name):
            raise ValueError(f"Invalid Homebrew package name: {name!r}")
