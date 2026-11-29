import json
import re

from ..model import Package, Update
from ..runner import CommandError
from .base import PackageManager


class NixManager(PackageManager):
    name = "Nix"
    command = "nix"
    universal = True
    platforms = ("linux", "macos")
    store_path = re.compile(r"^/nix/store/[A-Za-z0-9+._?=-]+$")

    def __init__(self, distribution):
        super().__init__(distribution)
        self._store_names = {}

    def search(self, query):
        result = self._run(["nix", "search", "nixpkgs", query, "--json"], timeout=180)
        try:
            data = json.loads(result.stdout)
        except json.JSONDecodeError as error:
            raise CommandError(f"nix search returned invalid JSON: {error}") from error
        return [
            Package(
                self.name,
                key.split(".", 2)[-1] if key.startswith("legacyPackages.") else key,
                str(value.get("description", "")),
                str(value.get("version", "")),
            )
            for key, value in list(data.items())[:50]
        ]

    def installed(self):
        result = self._run(["nix", "profile", "list", "--json"])
        try:
            elements = json.loads(result.stdout).get("elements", {})
        except (json.JSONDecodeError, AttributeError) as error:
            raise CommandError(f"nix profile list returned invalid JSON: {error}") from error
        packages = []
        for name, element in elements.items():
            attribute = name
            version = element.get("version", "")
            stores = element.get("storePaths", [])
            packages.append(Package(self.name, attribute, "", version or "", True))
            for store in stores:
                self._store_names[store] = attribute
        return packages

    def updates(self):
        result = self._run(["nix", "profile", "upgrade", "--dry-run"])
        return [
            Update(self.name, line.split()[0])
            for line in result.stdout.splitlines()
            if "upgrading" in line.lower() and line.split()
        ]

    def _change(self, action, name):
        self._check_package_name(name)
        if action == "install":
            if "#" in name:
                raise ValueError("Nix package names must be an attribute, not a flake reference")
            return self._run(["nix", "profile", "install", f"nixpkgs#{name}"], timeout=1800)
        self.installed()
        path = next(
            (store for store, package in self._store_names.items() if package == name),
            None,
        )
        if not path or not self.store_path.fullmatch(path):
            raise ValueError(f"Could not safely identify the installed Nix profile entry: {name}")
        return self._run(["nix", "profile", "remove", path], timeout=1800)

    def update_all(self):
        return self._run(["nix", "profile", "upgrade", ".*"], timeout=3600)

    def update_package(self, name):
        self._check_package_name(name)
        return self._run(
            ["nix", "profile", "upgrade", re.escape(name)], timeout=1800
        )
