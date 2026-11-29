from ..model import Package, Update
from .base import PackageManager


class FlatpakManager(PackageManager):
    name = "Flatpak"
    command = "flatpak"
    universal = True
    platforms = ("linux",)

    @property
    def ready(self):
        if not self.available:
            return False
        result = self._run(
            ["flatpak", "remote-list", "--columns=name"],
            check=False,
            timeout=30,
        )
        return result.returncode == 0 and bool(result.stdout.strip())

    def search(self, query):
        result = self._run(
            [
                "flatpak",
                "search",
                "--columns=application,name,description,version,remotes",
                "--",
                query,
            ],
            timeout=120,
        )
        return [
            Package(self.name, fields[0], fields[2] if len(fields) > 2 else "",
                    fields[3] if len(fields) > 3 else "", False, None,
                    fields[4].split(",")[0].strip() if len(fields) > 4 and fields[4] else None)
            for line in result.stdout.splitlines()
            if len(fields := line.split("\t")) >= 2 and fields[0].strip()
        ][:50]

    def install_search_result(self, package):
        self._check_package_name(package.name)
        if not package.source:
            return self.install(package.name)
        self._check_package_name(package.source)
        return self._run(
            ["flatpak", "install", "--noninteractive", "--", package.source, package.name],
            timeout=1800,
        )

    def installed(self):
        result = self._run(
            ["flatpak", "list", "--app", "--columns=application,name,version,description"],
        )
        return [
            Package(self.name, fields[0], fields[3] if len(fields) > 3 else "",
                    fields[2] if len(fields) > 2 else "", True)
            for line in result.stdout.splitlines()
            if len(fields := line.split("\t")) >= 1 and fields[0].strip()
        ]

    def updates(self):
        result = self._run(
            ["flatpak", "remote-ls", "--updates", "--columns=application"]
        )
        return [
            Update(self.name, line.strip())
            for line in result.stdout.splitlines()
            if line.strip()
        ]

    def _change(self, action, name):
        self._check_package_name(name)
        if action == "install":
            argv = ["flatpak", "install", "--noninteractive", "--", name]
        else:
            argv = ["flatpak", "uninstall", "--noninteractive", "--", name]
        return self._run(argv, timeout=1800)

    def update_all(self):
        return self._run(
            ["flatpak", "update", "--noninteractive"], timeout=3600
        )

    def update_package(self, name):
        self._check_package_name(name)
        return self._run(
            ["flatpak", "update", "--noninteractive", name], timeout=1800
        )
