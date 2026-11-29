from ..model import Package, Update
from .base import PackageManager


class ChocolateyManager(PackageManager):
    name = "Chocolatey"
    command = "choco"
    universal = True
    platforms = ("windows",)

    def search(self, query):
        result = self._run(
            ["choco", "search", query, "--limit-output", "--no-progress"],
            timeout=120,
        )
        packages = []
        for line in result.stdout.splitlines():
            fields = line.strip().split("|", 1)
            if len(fields) == 2 and self._valid_package_name(fields[0]):
                packages.append(Package(self.name, fields[0], "", fields[1]))
        return packages[:50]

    def installed(self):
        result = self._run(
            ["choco", "list", "--local-only", "--limit-output", "--no-progress"],
            timeout=120,
        )
        return [
            Package(self.name, fields[0], "", fields[1], True)
            for line in result.stdout.splitlines()
            if len(fields := line.strip().split("|", 1)) == 2
            and self._valid_package_name(fields[0])
        ]

    def updates(self):
        result = self._run(
            ["choco", "outdated", "--limit-output", "--no-progress"],
            timeout=180,
        )
        return [
            Update(self.name, fields[0], fields[1], fields[2])
            for line in result.stdout.splitlines()
            if len(fields := line.strip().split("|")) >= 3
            and self._valid_package_name(fields[0])
        ]

    def _change(self, action, name):
        self._check_package_name(name)
        operation = "install" if action == "install" else "uninstall"
        return self._run(
            ["choco", operation, name, "--yes", "--no-progress"],
            timeout=1800,
            privileged=True,
        )

    def update_package(self, name):
        self._check_package_name(name)
        return self._run(
            ["choco", "upgrade", name, "--yes", "--no-progress"],
            timeout=1800,
            privileged=True,
        )

    def update_all(self):
        return self._run(
            ["choco", "upgrade", "all", "--yes", "--no-progress"],
            timeout=3600,
            privileged=True,
        )

    def _valid_package_name(self, name):
        return bool(name) and all(
            char.isalnum() or char in "-_."
            for char in name
        )

    def _check_package_name(self, name):
        if not self._valid_package_name(name):
            raise ValueError(f"Invalid Chocolatey package name: {name!r}")
