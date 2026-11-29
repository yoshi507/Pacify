import re

from ..model import Package, Update
from .base import PackageManager


def _split_xbps_name_version(value):
    match = re.match(r"^(.+?)-(\\d[^\\s]*)$", value)
    return match.groups() if match else (value, "")


class XbpsManager(PackageManager):
    name = "XBPS"
    command = "xbps-query"
    families = ("void",)

    def search(self, query):
        result = self._run(["xbps-query", "-Rs", query], check=False, timeout=120)
        packages = []
        for line in result.stdout.splitlines():
            fields = line.split(None, 2)
            if len(fields) >= 2:
                name, version = _split_xbps_name_version(fields[1])
                packages.append(Package(self.name, name, fields[2] if len(fields) > 2 else "", version))
        return packages[:50]

    def installed(self):
        result = self._run(["xbps-query", "-l"])
        packages = []
        for line in result.stdout.splitlines():
            fields = line.split(None, 2)
            if len(fields) >= 2:
                name, version = _split_xbps_name_version(fields[1])
                packages.append(Package(self.name, name, "", version, True))
        return packages

    def updates(self):
        result = self._run(["xbps-install", "-Mun"], check=False, timeout=180)
        updates = []
        for line in result.stdout.splitlines():
            fields = line.split(None, 2)
            if len(fields) >= 2 and fields[0] in ("[*]", "[ ]"):
                name, version = _split_xbps_name_version(fields[1])
                if name:
                    updates.append(Update(self.name, name, "", version))
        return updates

    def _change(self, action, name):
        self._check_package_name(name)
        if action == "install":
            argv = ["xbps-install", "-y", "--", name]
        else:
            argv = ["xbps-remove", "-Ry", "--", name]
        return self._run(argv, timeout=1800, privileged=True)

    def update_all(self):
        return self._run(["xbps-install", "-Syu"], timeout=3600, privileged=True)

    def update_package(self, name):
        self._check_package_name(name)
        return self._run(["xbps-install", "-y", "--", name],
                         timeout=1800, privileged=True)
