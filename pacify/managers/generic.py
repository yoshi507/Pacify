"""Adapter for safe, declarative package-manager definitions."""
from ..model import Package, Update
from .base import PackageManager


class GenericManager(PackageManager):
    def __init__(self, distribution, definition):
        self.definition = definition
        self.name = definition["name"]
        self.command = definition["command"]
        self.families = tuple(definition.get("families", ()))
        self.platforms = tuple(definition["platforms"])
        self.universal = bool(definition.get("universal", False))
        super().__init__(distribution)

    def _spec(self, operation):
        return self.definition.get("commands", {}).get(operation)

    def _execute(self, operation, value=None):
        spec = self._spec(operation)
        if not spec:
            return None
        placeholder = "{query}" if operation == "search" else "{name}"
        replacement = value or ""
        argv = [part.replace(placeholder, replacement) for part in spec["argv"]]
        return self._run(
            argv,
            timeout=int(spec.get("timeout", 180)),
            check=bool(spec.get("check", True)),
            privileged=bool(spec.get("privileged", False)),
        )

    @staticmethod
    def _records(output, columns):
        delimiter = columns.get("delimiter", "\\t")
        delimiter = "\\t" if delimiter == "\\t" else delimiter
        for line in output.splitlines():
            if not line.strip():
                continue
            fields = line.split(delimiter)
            def field(key):
                index = columns.get(key)
                return fields[index].strip() if isinstance(index, int) and index < len(fields) else ""
            name = field("name")
            if name:
                yield name, field("version"), field("description"), field("new_version")

    def search(self, query):
        result = self._execute("search", query)
        spec = self._spec("search")
        return [
            Package(self.name, name, description, version)
            for name, version, description, _new_version in self._records(result.stdout, spec["columns"])
        ][:50]

    def installed(self):
        result = self._execute("installed")
        spec = self._spec("installed")
        return [
            Package(self.name, name, description, version, True)
            for name, version, description, _new_version in self._records(result.stdout, spec["columns"])
        ]

    def updates(self):
        spec = self._spec("updates")
        if not spec:
            return []
        result = self._execute("updates")
        return [
            Update(self.name, name, version, new_version or version)
            for name, version, _description, new_version in self._records(result.stdout, spec["columns"])
        ]

    def _change(self, action, name):
        self._check_package_name(name)
        operation = "install" if action == "install" else "remove"
        if not self._spec(operation):
            raise NotImplementedError(f"{self.name} does not support {operation}.")
        return self._execute(operation, name)

    def update_package(self, name):
        self._check_package_name(name)
        if not self._spec("update"):
            raise NotImplementedError(f"{self.name} does not support individual upgrades.")
        return self._execute("update", name)

    def update_all(self):
        if not self._spec("update_all"):
            return super().update_all()
        return self._execute("update_all")
