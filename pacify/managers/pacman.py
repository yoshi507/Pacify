import re

from ..model import Package, Update
from ..runner import CommandError
from .base import PackageManager


class PacmanManager(PackageManager):
    name = "Pacman"
    command = "pacman"
    families = ("arch", "manjaro", "endeavouros", "garuda")

    def search(self, query):
        result = self._run(["pacman", "-Ss", "--", query], check=False)
        if result.returncode not in (0, 1):
            raise CommandError(result.stderr.strip() or "pacman search failed")
        if result.returncode == 1 and result.stderr.strip():
            raise CommandError(result.stderr.strip())
        packages = []
        current_index = None
        for line in result.stdout.splitlines():
            match = re.match(r"^(\S+)/(\S+)\s+(\S+)", line)
            if match:
                packages.append(Package(self.name, match.group(2), "", match.group(3)))
                current_index = len(packages) - 1
            elif current_index is not None and line[:1].isspace():
                current = packages[current_index]
                packages[current_index] = Package(
                    current.manager, current.name, line.strip(), current.version
                )
                current_index = None
        return packages[:50]

    def installed(self):
        result = self._run(["pacman", "-Q"])
        return [
            Package(self.name, parts[0], "", parts[1] if len(parts) > 1 else "", True)
            for line in result.stdout.splitlines()
            if len(parts := line.split()) >= 2
        ]

    def updates(self):
        result = self._run(["pacman", "-Qu"])
        return [
            Update(self.name, parts[0], parts[1], parts[3])
            for line in result.stdout.splitlines()
            if len(parts := line.split()) >= 4 and parts[2] == "->"
        ]

    def _change(self, action, name):
        self._check_package_name(name)
        operation = "-S" if action == "install" else "-R"
        return self._run(
            ["pacman", operation, "--noconfirm", "--", name],
            timeout=1800,
            privileged=True,
        )

    def update_all(self):
        return self._run(
            ["pacman", "-Syu", "--noconfirm"], timeout=3600, privileged=True
        )

    def update_package(self, name):
        self._check_package_name(name)
        return self._run(
            ["pacman", "-S", "--noconfirm", "--", name],
            timeout=1800,
            privileged=True,
        )
