"""Validated, remotely refreshed package-manager definitions."""
import json
import os
import time
import urllib.error
import urllib.request
from pathlib import Path

CATALOG_URL = (
    "https://raw.githubusercontent.com/yoshi507/Pacify/main/"
    "pacify/manager-definitions.json"
)
CATALOG_VERSION = 1
CACHE_MAX_AGE = 7 * 24 * 60 * 60
MAX_CATALOG_BYTES = 512 * 1024
ALLOWED_PLATFORMS = {"linux", "macos", "windows"}
DENIED_EXECUTABLES = {"sh", "bash", "zsh", "dash", "cmd", "powershell", "pwsh", "python", "python3", "perl", "ruby", "node", "busybox", "env"}

# Kept in Python so frozen installers retain essential definitions offline.
BUILTIN_DEFINITIONS = [
    {
        "name": "OPKG",
        "command": "opkg",
        "platforms": ["linux"],
        "families": ["openwrt"],
        "commands": {
            "search": {
                "argv": ["opkg", "list", "{query}"],
                "columns": {"delimiter": " - ", "name": 0, "version": 1, "description": 2},
                "timeout": 120,
            },
            "installed": {
                "argv": ["opkg", "list-installed"],
                "columns": {"delimiter": " - ", "name": 0, "version": 1, "description": 2},
                "timeout": 120,
            },
            "install": {"argv": ["opkg", "install", "{name}"], "privileged": True, "timeout": 1800},
            "remove": {"argv": ["opkg", "remove", "{name}"], "privileged": True, "timeout": 1800},
            "update": {"argv": ["opkg", "install", "{name}"], "privileged": True, "timeout": 1800},
            "update_all": {"argv": ["opkg", "upgrade"], "privileged": True, "timeout": 3600},
        },
    }
]


def _cache_path():
    if os.name == "nt":
        root = Path(os.environ.get("LOCALAPPDATA", Path.home() / "AppData/Local"))
    else:
        root = Path(os.environ.get("XDG_CACHE_HOME", Path.home() / ".cache"))
    return root / "pacify" / "manager-definitions.json"


def validate_definition(item):
    if not isinstance(item, dict):
        raise ValueError("Each manager definition must be an object.")
    name = item.get("name")
    command = item.get("command")
    platforms = item.get("platforms")
    families = item.get("families", [])
    commands = item.get("commands")
    if not isinstance(name, str) or not name.strip() or len(name) > 60:
        raise ValueError("Invalid manager name.")
    if (not isinstance(command, str) or not command or not command.replace("-", "").replace("_", "").isalnum()\n            or command.casefold() in DENIED_EXECUTABLES):
        raise ValueError(f"Invalid executable for {name}.")
    if not isinstance(platforms, list) or not platforms or not all(isinstance(x, str) for x in platforms) or not set(platforms) <= ALLOWED_PLATFORMS:
        raise ValueError(f"Invalid platforms for {name}.")
    if not isinstance(families, list) or not all(isinstance(x, str) and x for x in families):
        raise ValueError(f"Invalid distribution families for {name}.")
    if not isinstance(commands, dict):
        raise ValueError(f"Missing commands for {name}.")
    required = {"search", "installed", "install", "remove"}
    if not required <= set(commands):
        raise ValueError(f"{name} is missing required commands.")
    allowed_placeholders = {"{query}", "{name}"}
    for operation, spec in commands.items():
        if operation not in {"search", "installed", "updates", "install", "remove", "update", "update_all"}:
            raise ValueError(f"Unknown operation {operation!r}.")
        if not isinstance(spec, dict):
            raise ValueError(f"Invalid {operation} command for {name}.")
        argv = spec.get("argv")
        if not isinstance(argv, list) or not argv or len(argv) > 30 or argv[0] != command:
            raise ValueError(f"{name} commands must start with its declared executable.")
        for argument in argv:
            if not isinstance(argument, str) or len(argument) > 300:
                raise ValueError(f"Invalid argument in {name} command.")
            if any(char in argument for char in ("\n", "\r", ";", "|", "&", "`", "$", ">", "<")):
                raise ValueError(f"Unsafe shell-like syntax in {name} command.")
            scrubbed = argument
            for placeholder in allowed_placeholders:
                scrubbed = scrubbed.replace(placeholder, "")
            if "{" in scrubbed or "}" in scrubbed:
                raise ValueError(f"Unsupported placeholder in {name} command.")
        for flag in ("privileged", "check"):
            if flag in spec and not isinstance(spec[flag], bool):
                raise ValueError(f"Invalid {flag} setting for {name} {operation}.")
        if "timeout" in spec and (
            not isinstance(spec["timeout"], int) or isinstance(spec["timeout"], bool) or not 1 <= spec["timeout"] <= 3600
        ):
            raise ValueError(f"Invalid timeout for {name} {operation}.")
        if operation in {"search", "installed", "updates"}:
            columns = spec.get("columns", {})
            if not isinstance(columns, dict) or not all(
                key in columns and isinstance(columns[key], int) and not isinstance(columns[key], bool) and columns[key] >= 0
                for key in ("name",)
            ):
                raise ValueError(f"{name} {operation} needs a name column.")
            if "delimiter" in columns and (not isinstance(columns["delimiter"], str) or not columns["delimiter"] or len(columns["delimiter"]) > 8):
                raise ValueError(f"Invalid delimiter for {name} {operation}.")
    return item


def validate_catalog(payload):
    if not isinstance(payload, dict) or payload.get("schema") != CATALOG_VERSION:
        raise ValueError("Unsupported manager catalogue schema.")
    definitions = payload.get("managers")
    if not isinstance(definitions, list) or len(definitions) > 200:
        raise ValueError("Invalid manager catalogue.")
    validated = []
    seen = set()
    for item in definitions:
        definition = validate_definition(item)
        key = definition["name"].casefold()
        if key in seen:
            raise ValueError(f"Duplicate manager: {definition['name']}")
        seen.add(key)
        validated.append(definition)
    return validated


def _merge_definitions(base, updates):
    merged = {item["name"].casefold(): item for item in base}
    merged.update({item["name"].casefold(): item for item in updates})
    return list(merged.values())


def load_definitions(refresh=True):
    """Load built-ins and cached definitions, then refresh from fixed HTTPS URL."""
    definitions = validate_catalog(
        {"schema": CATALOG_VERSION, "managers": BUILTIN_DEFINITIONS}
    )
    path = _cache_path()
    cache_is_fresh = False
    try:
        cached = validate_catalog(json.loads(path.read_text(encoding="utf-8")))
        definitions = _merge_definitions(definitions, cached)
        cache_is_fresh = time.time() - path.stat().st_mtime < CACHE_MAX_AGE
    except (OSError, ValueError, TypeError, json.JSONDecodeError):
        pass

    if refresh and not cache_is_fresh:
        request = urllib.request.Request(
            CATALOG_URL, headers={"User-Agent": "Pacify/1.0 manager-catalog"}
        )
        try:
            with urllib.request.urlopen(request, timeout=2.5) as response:
                raw = response.read(MAX_CATALOG_BYTES + 1)
            if len(raw) > MAX_CATALOG_BYTES:
                raise ValueError("Manager catalogue is too large.")
            payload = json.loads(raw.decode("utf-8"))
            remote = validate_catalog(payload)
            definitions = _merge_definitions(definitions, remote)
            path.parent.mkdir(parents=True, exist_ok=True)
            temporary = path.with_suffix(".tmp")
            temporary.write_text(json.dumps(payload, indent=2), encoding="utf-8")
            temporary.replace(path)
        except (OSError, ValueError, TypeError, UnicodeError, json.JSONDecodeError, urllib.error.URLError):
            # Offline startup continues with built-in and cached definitions.
            pass
    return definitions
