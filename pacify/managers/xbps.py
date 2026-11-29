from ..model import Package, Update
from .base import PackageManager


class XbpsManager(PackageManager):
    name = "XBPS"
    command = "xbps-query"
    families = ("void",)

    def search(self, query):
        result = self._run(["xbps-query", "-Rs", query], check=False, timeout=120)
        packages = []
        for line in result.stdout.splitlines():
            fields = line.split()
            if len(fields) >= 2:
                name_version = fields[1]
                name, _, version = name_version.rpartition("-")
                if name:
                    packages.append(Package(self.name, name, " ".join(fields[2:]), version))
        return packages[:50]

    def installed(self):
        result = self._run(["xbps-query", "-l"])
        packages = []
        for line in result.stdout.splitlines():
            fields = line.split()
            if len(fields) >= 2:
                name, _, version = fields[1].rpartition("-")
                packages.append(Package(self.name, name or fields[1], "", version, True))
        return packages

    def updates(self):
        result = self._run(["xbps-install", "-Mun"], check=False, timeout=180)
        updates = []
        for line in result.stdout.splitlines():
            fields = line.split()
            if len(fields) >= 2 and fields[0] in ("[*]", "[ ]"):
                name, _, version = fields[1].rpartition("-")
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
