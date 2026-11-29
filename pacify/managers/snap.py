from ..model import Package, Update
from ..runner import CommandError
from .base import PackageManager


class SnapManager(PackageManager):
    name = "Snap"
    command = "snap"
    universal = True
    platforms = ("linux",)

    def search(self, query):
        result = self._run(["snap", "find", query], check=False, timeout=120)
        if result.returncode and result.stderr.strip():
            raise CommandError(result.stderr.strip(), result.returncode, result.stderr)
        return [
            Package(
                self.name,
                fields[0],
                fields[4] if len(fields) > 4 else "",
                fields[1],
            )
            for line in result.stdout.splitlines()[1:]
            if len(fields := line.split(None, 4)) >= 2
        ][:50]

    def installed(self):
        result = self._run(["snap", "list"])
        return [
            Package(self.name, fields[0], "", fields[1] if len(fields) > 1 else "", True)
            for line in result.stdout.splitlines()[1:]
            if len(fields := line.split()) >= 2
        ]

    def updates(self):
        result = self._run(["snap", "refresh", "--list"])
        updates = []
        for line in result.stdout.splitlines()[1:]:
            fields = line.split()
            if len(fields) >= 2:
                updates.append(Update(self.name, fields[0], "", fields[1]))
        return updates

    def _change(self, action, name):
        self._check_package_name(name)
        argv = ["snap", "install" if action == "install" else "remove", name]
        return self._run(argv, timeout=1800, privileged=True)

    def update_all(self):
        return self._run(["snap", "refresh"], timeout=3600, privileged=True)

    def update_package(self, name):
        self._check_package_name(name)
        return self._run(
            ["snap", "refresh", name], timeout=1800, privileged=True
        )
