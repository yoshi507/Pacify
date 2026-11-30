import json
import unittest
from types import SimpleNamespace
from unittest.mock import patch

from pacify.metadata import _brew, _flatpak, _npm, _pypi, lookup_metadata
from pacify.model import Package
from pacify.os_release import Distribution


class MetadataProviderTests(unittest.TestCase):
    def test_npm_metadata_comes_from_registry(self):
        payload = {
            "dist-tags": {"latest": "2.0"},
            "versions": {
                "2.0": {
                    "description": "A useful command line tool",
                    "homepage": "https://example.org",
                    "license": "MIT",
                }
            },
        }
        with patch("pacify.metadata._get", return_value=json.dumps(payload).encode()):
            result = _npm(Package("npm", "sample-tool"))
        self.assertEqual(result["description"], "A useful command line tool")
        self.assertEqual(result["homepage"], "https://example.org")
        self.assertEqual(result["license"], "MIT")

    def test_pypi_metadata_comes_from_public_json_api(self):
        payload = {"info": {
            "summary": "A Python library",
            "home_page": "https://example.org",
            "license": "BSD-3-Clause",
            "project_urls": {},
        }}
        with patch("pacify.metadata._get", return_value=json.dumps(payload).encode()):
            result = _pypi(Package("Python 3", "sample-library"))
        self.assertEqual(result["description"], "A Python library")
        self.assertEqual(result["homepage"], "https://example.org")

    def test_flatpak_metadata_returns_screenshots_and_description(self):
        payload = {
            "description": "A browser",
            "homepage": "https://example.org",
            "project_license": "MPL-2.0",
            "screenshots": [{"images": ["https://example.org/screen.png"]}],
        }
        with patch("pacify.metadata._get", return_value=json.dumps(payload).encode()):
            result = _flatpak(Package("Flatpak", "org.example.Browser"))
        self.assertEqual(result["description"], "A browser")
        self.assertEqual(result["screenshots"], ("https://example.org/screen.png",))

    def test_brew_metadata_uses_formula_api(self):
        payload = {
            "desc": "A package",
            "homepage": "https://example.org",
            "license": "MIT",
            "icon": {},
        }
        with patch("pacify.metadata._get", return_value=json.dumps(payload).encode()):
            result = _brew(Package("Homebrew", "sample"))
        self.assertEqual(result["description"], "A package")
        self.assertEqual(result["license"], "MIT")

    def test_metadata_failure_is_non_fatal(self):
        manager = SimpleNamespace(
            name="npm",
            distribution=Distribution("ubuntu", (), "Ubuntu", "linux"),
        )
        with patch("pacify.metadata._get", return_value=None):
            self.assertEqual(lookup_metadata(Package("npm", "missing"), manager), {})


if __name__ == "__main__":
    unittest.main()
