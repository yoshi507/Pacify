import re

from ..model import Package, Update
from .base import PackageManager


def _split_apk_name_version(value):
    match = re.match(r"^(.+?)-(\\d[^\\s]*)$", value)
    return match.groups() if match else (value, "")


class ApkManager(PackageManager):
    name = "APK"
    command = "apk"
    families = ("alpine",)

    def search(self, query):
        result = self._run(["apk", "search", "-v", "--", query], check=False)
        packages = []
        for line in result.stdout.splitlines():
            fields = line.split(None, 1)
            if not fields or line.startswith("WARNING:"):
                continue
            name, version = _split_apk_name_version(fields[0])
            packages.append(Package(self.name, name, fields[1] if len(fields) > 1 else "", version))
        return packages[:50]

    def installed(self):
        result = self._run(["apk", "info", "-v"])
        packages = []
        for line in result.stdout.splitlines():
            if line.strip():
                name, version = _split_apk_name_version(line.strip())
                packages.append(Package(self.name, name, "", version, True))
        return packages

    def updates(self):
        result = self._run(["apk", "version", "-l", "<"], check=False)
        updates = []
        for line in result.stdout.splitlines():
            fields = line.split()
            if len(fields) >= 3:
                updates.append(Update(self.name, fields[0], fields[1], fields[-1]))
        return updates

    def _change(self, action, name):
        self._check_package_name(name)
        return self._run(
            ["apk", "add" if action == "install" else "del", "--", name],
            timeout=1800, privileged=True,
        )

    def update_all(self):
        self._run(["apk", "update"], timeout=1800, privileged=True)
        return self._run(["apk", "upgrade"], timeout=3600, privileged=True)

    def update_package(self, name):
        self._check_package_name(name)
        return self._run(["apk", "add", "--upgrade", "--", name],
                         timeout=1800, privileged=True)
