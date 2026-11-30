import json
import unittest
from unittest.mock import patch

from pacify.metadata import _brew, _chocolatey, _flatpak, _npm, _pypi, _scoop, _snap
from pacify.model import Package


class MetadataProviderTests(unittest.TestCase):
    def test_npm_metadata_comes_from_registry(self):
        payload = {
            "dist-tags": {"latest": "2.0"},
            "versions": {"2.0": {
                "description": "A useful command line tool",
                "homepage": "https://example.org",
                "license": "MIT",
            }},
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
            "description": "<p>A browser</p>",
            "urls": {"homepage": "https://example.org"},
            "project_license": "MPL-2.0",
            "screenshots": [{"624x351": "https://example.org/screen.png"}],
        }
        with patch("pacify.metadata._get", return_value=json.dumps(payload).encode()):
            result = _flatpak(Package("Flatpak", "org.example.Browser"))
        self.assertEqual(result["description"], "A browser")
        self.assertEqual(result["homepage"], "https://example.org")
        self.assertEqual(result["screenshots"], ("https://example.org/screen.png",))

    def test_brew_metadata_uses_formula_api(self):
        payload = {"desc": "A package", "homepage": "https://example.org", "license": "MIT", "icon": {}}
        with patch("pacify.metadata._get", return_value=json.dumps(payload).encode()):
            result = _brew(Package("Homebrew", "sample"))
        self.assertEqual(result["description"], "A package")
        self.assertEqual(result["license"], "MIT")

    def test_scoop_metadata_uses_bucket_manifest(self):
        payload = {"description": "A Windows utility", "homepage": "https://example.org", "license": "MIT"}
        with patch("pacify.metadata._get", return_value=json.dumps(payload).encode()):
            result = _scoop(Package("Scoop", "sample"))
        self.assertEqual(result["description"], "A Windows utility")
        self.assertEqual(result["homepage"], "https://example.org")

    def test_snap_metadata_uses_store_api(self):
        payload = {"snap": {
            "description": "A Linux app",
            "website": "https://example.org",
            "license": "MIT",
            "media": [{"type": "screenshot", "url": "https://example.org/screen.png"}],
        }}
        with patch("pacify.metadata._get", return_value=json.dumps(payload).encode()):
            result = _snap(Package("Snap", "sample"))
        self.assertEqual(result["description"], "A Linux app")
        self.assertEqual(result["screenshots"], ("https://example.org/screen.png",))

    def test_chocolatey_metadata_reads_odata_xml(self):
        payload = b"""<feed xmlns='http://www.w3.org/2005/Atom'><entry><content><properties xmlns='http://schemas.microsoft.com/ado/2007/08/dataservices/metadata'><Description>A Windows app</Description><ProjectUrl>https://example.org</ProjectUrl></properties></content></entry></feed>"""
        with patch("pacify.metadata._get", return_value=payload):
            result = _chocolatey(Package("Chocolatey", "sample"))
        self.assertEqual(result["description"], "A Windows app")
        self.assertEqual(result["homepage"], "https://example.org")

    def test_metadata_failure_is_non_fatal(self):
        with patch("pacify.metadata._get", return_value=None):
            self.assertEqual(_npm(Package("npm", "missing")), {})


if __name__ == "__main__":
    unittest.main()
