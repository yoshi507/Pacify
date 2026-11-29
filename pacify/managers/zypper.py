import xml.etree.ElementTree as ET

from ..model import Package, Update
from ..runner import CommandError
from .base import PackageManager


class ZypperManager(PackageManager):
    name = "Zypper"
    command = "zypper"
    families = ("opensuse", "opensuse-leap", "opensuse-tumbleweed", "suse")

    def search(self, query):
        result = self._run(
            ["zypper", "--xmlout", "search", "--details", "--type", "package", query],
            check=False,
        )
        packages = []
        try:
            root = ET.fromstring(result.stdout)
        except ET.ParseError as error:
            raise CommandError(f"zypper search returned invalid XML: {error}") from error
        for item in root.findall(".//solvable-list/solvable"):
            packages.append(
                Package(
                    self.name,
                    item.get("name", ""),
                    item.get("summary", ""),
                    item.get("edition", ""),
                )
            )
        return [package for package in packages if package.name][:50]

    def installed(self):
        result = self._run(
            ["rpm", "-qa", "--qf", "%{NAME}\t%{VERSION}-%{RELEASE}\t%{SUMMARY}\n"],
            check=False,
        )
        return [
            Package(self.name, fields[0], fields[2] if len(fields) > 2 else "",
                    fields[1] if len(fields) > 1 else "", True)
            for line in result.stdout.splitlines()
            if len(fields := line.split("\t")) >= 2
        ]

    def updates(self):
        result = self._run(
            ["zypper", "--xmlout", "list-updates", "--type", "package"],
            check=False,
        )
        try:
            root = ET.fromstring(result.stdout)
        except ET.ParseError as error:
            raise CommandError(f"zypper update check returned invalid XML: {error}") from error
        updates = []
        for item in root.findall(".//solvable-list/solvable"):
            updates.append(
                Update(
                    self.name,
                    item.get("name", ""),
                    item.get("edition-old", ""),
                    item.get("edition", ""),
                )
            )
        return [item for item in updates if item.name]

    def _change(self, action, name):
        self._check_package_name(name)
        operation = "install" if action == "install" else "remove"
        return self._run(
            ["zypper", "--non-interactive", operation, "--", name],
            timeout=1800,
            privileged=True,
        )

    def update_all(self):
        return self._run(
            ["zypper", "--non-interactive", "update"],
            timeout=3600,
            privileged=True,
        )

    def update_package(self, name):
        self._check_package_name(name)
        return self._run(
            ["zypper", "--non-interactive", "update", "--", name],
            timeout=1800,
            privileged=True,
        )
