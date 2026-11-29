import os
import shlex
import sys
from dataclasses import dataclass


@dataclass(frozen=True)
class Distribution:
    identifier: str
    identifier_like: tuple
    name: str
    platform: str = "linux"

    @classmethod
    def detect(cls, path="/etc/os-release"):
        values = {}
        try:
            with open(path, encoding="utf-8") as release_file:
                for line in release_file:
                    line = line.strip()
                    if not line or line.startswith("#") or "=" not in line:
                        continue
                    key, value = line.split("=", 1)
                    if key.replace("_", "").isalnum():
                        parsed = shlex.split(value, comments=False, posix=True)
                        values[key] = parsed[0] if parsed else ""
        except OSError:
            pass

        return cls(
            identifier=values.get("ID", "").lower(),
            identifier_like=tuple(
                item.lower() for item in values.get("ID_LIKE", "").split()
            ),
            name=values.get("PRETTY_NAME") or values.get("NAME", "Linux"),
            platform="linux",
        )

    def matches(self, *families):
        return bool(set((self.identifier, *self.identifier_like)) & set(families))


def current_distribution():
    if sys.platform == "darwin":
        return Distribution("macos", (), "macOS", "macos")
    if sys.platform in ("win32", "cygwin"):
        return Distribution("windows", (), "Windows", "windows")
    if sys.platform.startswith("linux"):
        return Distribution.detect(os.environ.get("PACIFY_OS_RELEASE", "/etc/os-release"))
    return Distribution(sys.platform, (), sys.platform, "unsupported")
