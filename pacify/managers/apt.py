from ..model import Package, Update
from .base import PackageManager


class AptManager(PackageManager):
    name = "APT"
    command = "apt-cache"
    families = ("debian", "ubuntu", "linuxmint", "pop", "elementary", "kali")

    def search(self, query):
        result = self._run(["apt-cache", "search", "--", query])
        packages = self._packages(result.stdout)
        return [
            Package(
                package.manager,
                package.name,
                package.description,
                self._version(package.name),
            )
            for package in packages[:50]
        ]

    def _version(self, name):
        result = self._run(["apt-cache", "policy", name], check=False)
        for line in result.stdout.splitlines():
            if line.strip().startswith("Candidate:"):
                return line.split(":", 1)[1].strip()
        return ""

    def installed(self):
        result = self._run(
            ["dpkg-query", "-W", "-f=${binary:Package}\t${Version}\t${binary:Summary}\n"]
        )
        return [
            Package(
                self.name, fields[0], fields[2] if len(fields) > 2 else "",
                fields[1] if len(fields) > 1 else "", True,
            )
            for line in result.stdout.splitlines()
            if len(fields := line.split("\t")) >= 2
        ]

    def updates(self):
        result = self._run(["apt", "list", "--upgradable"])
        updates = []
        for line in result.stdout.splitlines():
            fields = line.split()
            if len(fields) >= 2 and "/" in fields[0]:
                updates.append(
                    Update(
                        self.name, fields[0].split("/", 1)[0], "", fields[1]
                    )
                )
        return updates

    def _change(self, action, name):
        self._check_package_name(name)
        operation = "install" if action == "install" else "remove"
        return self._run(
            ["apt-get", operation, "-y", "--", name],
            timeout=1800,
            privileged=True,
        )

    def update_package(self, name):
        self._check_package_name(name)
        return self._run(
            ["apt-get", "install", "--only-upgrade", "-y", "--", name],
            timeout=1800,
            privileged=True,
        )

    def update_all(self):
        self._run(["apt-get", "update"], timeout=1800, privileged=True)
        return self._run(["apt-get", "upgrade", "-y"], timeout=3600, privileged=True)
