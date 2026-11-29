import re

from ..model import Package, Update
from .base import PackageManager


class ScoopManager(PackageManager):
    name = "Scoop"
    command = "scoop"
    universal = True
    platforms = ("windows",)
    package_name = re.compile(
        r"^[A-Za-z0-9][A-Za-z0-9+._-]*(?:/[A-Za-z0-9][A-Za-z0-9+._-]*)*$"
    )

    def search(self, query):
        result = self._run(["scoop", "search", query], timeout=120)
        packages = []
        for line in result.stdout.splitlines():
            fields = line.strip().split()
            if (
                len(fields) >= 2
                and fields[0].lower() != "name"
                and fields[1][:1].isdigit()
                and self.package_name.fullmatch(fields[0])
            ):
                packages.append(Package(self.name, fields[0]))
        return packages[:50]

    def installed(self):
        result = self._run(["scoop", "list"], timeout=120)
        packages = []
        for line in result.stdout.splitlines():
            fields = line.split()
            if (
                len(fields) >= 2
                and fields[0].lower() != "name"
                and fields[1][:1].isdigit()
                and self.package_name.fullmatch(fields[0])
            ):
                packages.append(
                    Package(self.name, fields[0], "", fields[1], True)
                )
        return packages

    def updates(self):
        result = self._run(["scoop", "status"], timeout=180)
        updates = []
        for line in result.stdout.splitlines():
            fields = line.split()
            if (
                len(fields) >= 3
                and fields[0].lower() != "name"
                and fields[1][:1].isdigit()
                and fields[2][:1].isdigit()
                and self.package_name.fullmatch(fields[0])
            ):
                updates.append(
                    Update(self.name, fields[0], fields[1], fields[2])
                )
        return updates

    def _change(self, action, name):
        self._check_package_name(name)
        operation = "install" if action == "install" else "uninstall"
        return self._run(["scoop", operation, name], timeout=1800)

    def update_package(self, name):
        self._check_package_name(name)
        return self._run(["scoop", "update", name], timeout=1800)

    def update_all(self):
        self._run(["scoop", "update"], timeout=1800)
        return self._run(["scoop", "update", "*"], timeout=3600)

    def _check_package_name(self, name):
        if not isinstance(name, str) or not self.package_name.fullmatch(name):
            raise ValueError(f"Invalid Scoop package name: {name!r}")
