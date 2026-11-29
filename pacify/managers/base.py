from abc import ABC, abstractmethod
import re

from ..model import Package, Update
from ..runner import executable, run


class PackageManager(ABC):
    name = ""
    command = ""
    families = ()
    universal = False
    platforms = ("linux",)

    def __init__(self, distribution):
        self.distribution = distribution

    @property
    def compatible(self):
        if self.distribution.platform not in self.platforms:
            return False
        return self.universal or self.distribution.matches(*self.families)

    @property
    def available(self):
        return bool(self.compatible and executable(self.command))

    @property
    def ready(self):
        return self.available

    @abstractmethod
    def search(self, query):
        raise NotImplementedError

    @abstractmethod
    def installed(self):
        raise NotImplementedError

    @abstractmethod
    def updates(self):
        raise NotImplementedError

    def install(self, name):
        return self._change("install", name)

    def install_search_result(self, package):
        return self.install(package.name)

    def package_identifier(self, package):
        return package.name

    def update_package(self, name):
        return self.install(name)

    def remove(self, name):
        return self._change("remove", name)

    @abstractmethod
    def _change(self, action, name):
        raise NotImplementedError

    def update_all(self):
        raise NotImplementedError(f"{self.name} does not support bulk upgrades")

    def _run(self, argv, **kwargs):
        return run(argv, **kwargs)

    def _valid_package_name(self, name):
        return bool(re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9+._:-]*", name))

    def _check_package_name(self, name):
        if not self._valid_package_name(name):
            raise ValueError(f"Invalid package name: {name!r}")

    def _packages(self, text):
        return [
            Package(self.name, name.strip(), description.strip())
            for name, description in (line.split(" - ", 1) for line in text.splitlines() if " - " in line)
            if name.strip()
        ]

    def _updates(self, text):
        return [
            Update(self.name, fields[0], fields[1], fields[2])
            for line in text.splitlines()
            if len(fields := line.split()) >= 3
        ]
