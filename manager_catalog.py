"""Catalogue of extra package-manager definitions."""
import json
from pathlib import Path

CATALOG_FILE = Path(__file__).with_name("manager_catalog.json")


def load_definitions(refresh=False):
    """Return a list of manager definition dicts (each has a "name").

    Reads manager_catalog.json next to this file if it exists.
    `refresh` is accepted for compatibility; there's no remote source yet.
    """
    try:
        data = json.loads(CATALOG_FILE.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return []
    if not isinstance(data, list):
        return []
    return [d for d in data if isinstance(d, dict) and d.get("name")]
