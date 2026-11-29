import re
from pathlib import Path

from ..model import Package, Update
from ..runner import CommandError, executable
from .base import PackageManager


class MacPortsManager(PackageManager):
    name = "MacPorts"
    command = "port"
    universal = True
    platforms = ("macos",)
    search_line = re.compile(
        r"^(\S+)\s+@([^\s]+)(?:\s+\(([^)]*)\))?:\s*(.*)$"
    )

    @property
    def port(self):
        return executable("port") or (
            "/opt/local/bin/port"
            if Path("/opt/local/bin/port").is_file()
            else None
        )

    @property
    def available(self):
        return self.compatible and bool(self.port)

    def _port(self, *args, **kwargs):
        if not self.port:
            raise CommandError("MacPorts is not installed or is not available in PATH.")
        return self._run([self.port, *args], **kwargs)

    def search(self, query):
        result = self._port("search", "--name", query, timeout=120)
        packages = []
        for line in result.stdout.splitlines():
            match = self.search_line.match(line.strip())
            if match:
                packages.append(
                    Package(self.name, match.group(1), match.group(4), match.group(2))
                )
        return packages[:50]

    def installed(self):
        result = self._port("installed")
        packages = []
        for line in result.stdout.splitlines():
            match = re.match(r"^\s*(\S+)\s+@([^\s]+)\s+\(active\)", line)
            if match:
                packages.append(
                    Package(self.name, match.group(1), "", match.group(2), True)
                )
        return packages

    def updates(self):
        result = self._port("outdated")
        updates = []
        for line in result.stdout.splitlines():
            match = re.match(r"^\s*(\S+)\s+(\S+)\s+<\s+(\S+)", line)
            if match:
                updates.append(
                    Update(self.name, match.group(1), match.group(2), match.group(3))
                )
        return updates

    def _change(self, action, name):
        self._check_package_name(name)
        operation = "install" if action == "install" else "uninstall"
        return self._port(operation, name, timeout=1800, privileged=True)

    def update_package(self, name):
        self._check_package_name(name)
        return self._port("upgrade", name, timeout=1800, privileged=True)

    def update_all(self):
        self._port("selfupdate", timeout=1800, privileged=True)
        return self._port(
            "upgrade", "outdated", timeout=3600, privileged=True
        )

    def _check_package_name(self, name):
        if not isinstance(name, str) or not re.fullmatch(
            r"[A-Za-z0-9][A-Za-z0-9+._-]*", name
        ):
            raise ValueError(f"Invalid MacPorts package name: {name!r}")
