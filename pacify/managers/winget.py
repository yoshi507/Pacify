import re

from ..model import Package, Update
from ..runner import CommandError
from .base import PackageManager


class WingetManager(PackageManager):
    name = "winget"
    command = "winget"
    universal = True
    platforms = ("windows",)
    package_name = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._+-]*$")
    NO_RESULTS = {0x8A150014, 0x8A15002B}  # no matches / no upgrades

    def search(self, query):
        data = self._json_command(
            "search",
            "--query",
            query,
            "--source",
            "winget",
            "--accept-source-agreements",
            "--disable-interactivity",
        )
        packages = []
        for item in self._items(data):
            identifier = self._field(item, "PackageIdentifier", "Id", "id")
            if not identifier or not self.package_name.fullmatch(identifier):
                continue
            packages.append(
                Package(
                    self.name,
                    self._field(item, "PackageName", "Name", "name") or identifier,
                    item.get("Description") or item.get("description") or "",
                    self._field(item, "Version", "PackageVersion", "version"),
                    False,
                    None,
                    identifier,
                )
            )
        return packages[:50]

    def installed(self):
        data = self._json_command(
            "list",
            "--accept-source-agreements",
            "--disable-interactivity",
        )
        packages = []
        for item in self._items(data):
            identifier = self._field(item, "PackageIdentifier", "Id", "id")
            if not identifier or not self.package_name.fullmatch(identifier):
                continue
            packages.append(
                Package(
                    self.name,
                    self._field(item, "PackageName", "Name", "name") or identifier,
                    item.get("Description") or item.get("description") or "",
                    self._field(item, "Version", "InstalledVersion", "version"),
                    True,
                    None,
                    identifier,
                )
            )
        return packages

    def updates(self):
        data = self._json_command(
            "upgrade",
            "--accept-source-agreements",
            "--disable-interactivity",
        )
        return [
            Update(
                self.name,
                identifier,
                self._field(item, "Version", "InstalledVersion", "CurrentVersion"),
                self._field(item, "Available", "AvailableVersion"),
            )
            for item in self._items(data)
            if (identifier := self._field(item, "PackageIdentifier", "Id", "id"))
            and self.package_name.fullmatch(identifier)
        ]

    def _change(self, action, name):
        self._check_package_name(name)
        if action == "install":
            return self._run(
                [
                    "winget",
                    "install",
                    "--id",
                    name,
                    "--exact",
                    "--source",
                    "winget",
                    "--accept-source-agreements",
                    "--accept-package-agreements",
                    "--disable-interactivity",
                ],
                timeout=1800,
            )
        return self._run(
            ["winget", "uninstall", "--id", name, "--exact", "--disable-interactivity"],
            timeout=1800,
        )

    def install_search_result(self, package):
        return self.install(self.package_identifier(package))

    @staticmethod
    def package_identifier(package):
        return package.source or package.name

    def update_package(self, name):
        self._check_package_name(name)
        return self._run(
            [
                "winget",
                "upgrade",
                "--id",
                name,
                "--exact",
                "--accept-source-agreements",
                "--accept-package-agreements",
                "--disable-interactivity",
            ],
            timeout=1800,
        )

    def update_all(self):
        return self._run(
            [
                "winget",
                "upgrade",
                "--all",
                "--accept-source-agreements",
                "--accept-package-agreements",
                "--disable-interactivity",
            ],
            timeout=3600,
        )

    def _json_command(self, *args):
        # winget has no JSON output, so this parses its text table.
        # (Name kept so existing call sites don't change.)
        result = self._run(["winget", *args], check=False, timeout=180)
        output = result.stdout or ""
        rows = []
        # Prefer structured output when a WinGet version/source provides it;
        # otherwise parse the normal human-readable CLI table.
        try:
            import json
            payload = json.loads(output)
            rows = self._items(payload)
        except (ValueError, TypeError):
            rows = self._parse_table(output)
        code = (result.returncode or 0) & 0xFFFFFFFF
        if result.returncode and not rows and code not in self.NO_RESULTS:
            raise CommandError(
                self._tail(output, result.stderr), result.returncode, result.stderr
            )
        return rows

    @staticmethod
    def _tail(text, stderr):
        lines = [
            line.strip()
            for line in f"{stderr or ''}\n{text}".splitlines()
            if line.strip() and not set(line.strip()) <= set("-\\|/ ")
        ]
        return " ".join(lines[-3:]) or "Windows Package Manager failed."

    @staticmethod
    def _parse_table(text):
        # Strip ANSI colour/control sequences and keep the final progress redraw.
        text = re.sub(r"\x1b\[[0-?]*[ -/]*[@-~]", "", text)
        lines = [line.split("\r")[-1].rstrip() for line in text.splitlines()]
        for i in range(1, len(lines)):
            rule = lines[i].strip()
            if len(rule) >= 3 and set(rule) == {"-"} and lines[i - 1].strip():
                header = lines[i - 1]
                break
        else:
            return []
        cols = [(m.start(), m.group().strip()) for m in re.finditer(r"\S.*?(?=\s{2,}|$)", header)]
        rows = []
        for line in lines[i + 1:]:
            if not line.strip():
                break
            row = {}
            for n, (start, title) in enumerate(cols):
                end = cols[n + 1][0] if n + 1 < len(cols) else None
                row[title] = line[start:end].strip()
            rows.append(row)
        return rows

    @staticmethod
    def _items(data):
        if isinstance(data, list):
            return [item for item in data if isinstance(item, dict)]
        if not isinstance(data, dict):
            return []
        for key in ("Data", "data", "Packages", "packages"):
            items = data.get(key)
            if isinstance(items, list):
                return [item for item in items if isinstance(item, dict)]
        sources = data.get("Sources") or data.get("sources")
        if isinstance(sources, list):
            return [
                item
                for source in sources
                if isinstance(source, dict)
                for item in source.get("Packages", source.get("packages", []))
                if isinstance(item, dict)
            ]
        return []

    @staticmethod
    def _field(item, *names):
        for name in names:
            value = item.get(name)
            if isinstance(value, str) and value:
                return value
        return ""

    def _check_package_name(self, name):
        if not isinstance(name, str) or not self.package_name.fullmatch(name):
            raise ValueError(f"Invalid winget package identifier: {name!r}")
