from ..model import Package, Update
from .base import PackageManager


class ApkManager(PackageManager):
    name = "APK"
    command = "apk"
    families = ("alpine",)

    def search(self, query):
        result = self._run(["apk", "search", "-v", "--", query], check=False)
        return [
            Package(self.name, line.split("-", 1)[0], "", line.rsplit("-", 1)[-1])
            for line in result.stdout.splitlines()
            if line.strip() and not line.startswith("WARNING:")
        ][:50]

    def installed(self):
        result = self._run(["apk", "info", "-v"])
        return [
            Package(self.name, line.rsplit("-", 1)[0], "", line.rsplit("-", 1)[-1], True)
            for line in result.stdout.splitlines() if line.strip()
        ]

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
