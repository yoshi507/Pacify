from ..model import Package, Update
from ..runner import CommandError
from .base import PackageManager


class DnfManager(PackageManager):
    name = "DNF"
    command = "dnf"
    families = ("fedora", "rhel", "centos", "rocky", "almalinux", "ol")

    def search(self, query):
        result = self._run(
            ["dnf", "repoquery", "--available", "--qf", "%{name}\t%{summary}\t%{latest_evr}", "--", query],
            timeout=90,
        )
        return [
            Package(self.name, fields[0], fields[1] if len(fields) > 1 else "",
                    fields[2] if len(fields) > 2 else "")
            for line in result.stdout.splitlines()
            if len(fields := line.split("\t")) >= 1 and fields[0]
        ][:50]

    def installed(self):
        result = self._run(
            ["rpm", "-qa", "--qf", "%{NAME}\t%{VERSION}-%{RELEASE}\t%{SUMMARY}\n"],
        )
        return [
            Package(self.name, fields[0], fields[2] if len(fields) > 2 else "",
                    fields[1] if len(fields) > 1 else "", True)
            for line in result.stdout.splitlines()
            if len(fields := line.split("\t")) >= 2
        ]

    def updates(self):
        result = self._run(
            ["dnf", "check-update", "--quiet"], check=False, timeout=180
        )
        if result.returncode not in (0, 100):
            raise CommandError(
                result.stderr.strip() or f"dnf check-update failed with status {result.returncode}",
                result.returncode,
                result.stderr,
            )
        return [
            Update(self.name, fields[0], "", fields[1])
            for line in result.stdout.splitlines()
            if len(fields := line.split()) >= 2 and "." in fields[0]
        ]

    def _change(self, action, name):
        self._check_package_name(name)
        operation = "install" if action == "install" else "remove"
        return self._run(
            ["dnf", operation, "-y", "--", name],
            timeout=1800,
            privileged=True,
        )

    def update_all(self):
        return self._run(
            ["dnf", "upgrade", "-y"], timeout=3600, privileged=True
        )

    def update_package(self, name):
        self._check_package_name(name)
        return self._run(
            ["dnf", "upgrade", "-y", "--", name],
            timeout=1800,
            privileged=True,
        )
