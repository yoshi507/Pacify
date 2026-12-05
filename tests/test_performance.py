import ast
import tempfile
import time
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import PropertyMock, patch

from pacify import metadata
from pacify.managers.python import PythonPackageManager
from pacify.model import Package
from pacify.runner import CommandError


class MetadataCacheTests(unittest.TestCase):
    def setUp(self):
        metadata.clear_metadata_cache()

    def tearDown(self):
        metadata.clear_metadata_cache()

    def test_successful_lookup_is_cached(self):
        package = Package("Python 3", "requests")
        with patch("pacify.metadata._pypi", return_value={"description": "HTTP"}) as provider:
            first = metadata.lookup_metadata(package)
            second = metadata.lookup_metadata(package)
        self.assertEqual(first, {"description": "HTTP"})
        self.assertEqual(second, first)
        self.assertEqual(provider.call_count, 1)

    def test_failed_lookup_is_not_retried_immediately(self):
        package = Package("Python 3", "offline-pkg")
        with patch("pacify.metadata._pypi", return_value={}) as provider:
            metadata.lookup_metadata(package)
            metadata.lookup_metadata(package)
        self.assertEqual(provider.call_count, 1)

    def test_cached_result_cannot_be_mutated_by_callers(self):
        package = Package("Python 3", "requests")
        with patch("pacify.metadata._pypi", return_value={"description": "HTTP"}):
            metadata.lookup_metadata(package)["description"] = "changed"
            self.assertEqual(metadata.lookup_metadata(package)["description"], "HTTP")


class LookupManyTests(unittest.TestCase):
    def test_slow_lookups_are_skipped_instead_of_blocking(self):
        def fake_lookup(package, manager=None):
            if package.name == "slow":
                time.sleep(1.0)
            return {"description": package.name}

        pairs = [(Package("npm", "fast"), None), (Package("npm", "slow"), None)]
        started = time.monotonic()
        with patch("pacify.metadata.lookup_metadata", side_effect=fake_lookup):
            results = metadata.lookup_many(pairs, timeout=0.2)
        elapsed = time.monotonic() - started
        self.assertEqual(results, {0: {"description": "fast"}})
        self.assertLess(elapsed, 0.8)

    def test_empty_input(self):
        self.assertEqual(metadata.lookup_many([]), {})


class AppStreamIndexTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.root = Path(self.directory.name)
        metadata._APPSTREAM_INDEX = None

    def tearDown(self):
        metadata._APPSTREAM_INDEX = None
        self.directory.cleanup()

    def _write(self, name, body):
        (self.root / name).write_text(body, encoding="utf-8")

    def test_matches_by_id_and_parses_files_only_once(self):
        self._write(
            "app.metainfo.xml",
            "<component><id>org.example.App</id><name>Example</name>"
            "<summary>An example app</summary>"
            "<url type=\"homepage\">https://example.org</url></component>",
        )
        package = Package("Flatpak", "org.example.App")
        with patch("pacify.metadata._appstream_roots", return_value=[self.root]):
            found = metadata._appstream_local(package)
            (self.root / "app.metainfo.xml").unlink()
            again = metadata._appstream_local(package)
        self.assertEqual(found["description"], "An example app")
        self.assertEqual(found["homepage"], "https://example.org")
        self.assertEqual(again["description"], "An example app")

    def test_package_without_source_does_not_match_component_without_pkgname(self):
        self._write(
            "other.metainfo.xml",
            "<component><id>org.other.Thing</id><name>Thing</name>"
            "<summary>Unrelated</summary></component>",
        )
        package = Package("npm", "left-pad")
        with patch("pacify.metadata._appstream_roots", return_value=[self.root]):
            self.assertEqual(metadata._appstream_local(package), {})


class ReadyCacheTests(unittest.TestCase):
    def _manager(self):
        return PythonPackageManager(SimpleNamespace(platform="linux"))

    def test_positive_ready_result_is_cached(self):
        manager = self._manager()
        with patch.object(PythonPackageManager, "available", new_callable=PropertyMock, return_value=True), \
                patch("pacify.managers.python.run") as run:
            self.assertTrue(manager.ready)
            self.assertTrue(manager.ready)
            self.assertTrue(manager.ready)
        self.assertEqual(run.call_count, 1)

    def test_failure_is_rechecked_every_time(self):
        manager = self._manager()
        with patch.object(PythonPackageManager, "available", new_callable=PropertyMock, return_value=True), \
                patch("pacify.managers.python.run", side_effect=CommandError("no venv")) as run:
            self.assertFalse(manager.ready)
            self.assertFalse(manager.ready)
        self.assertEqual(run.call_count, 2)

    def test_unavailable_manager_never_runs_a_command(self):
        manager = self._manager()
        with patch.object(PythonPackageManager, "available", new_callable=PropertyMock, return_value=False), \
                patch("pacify.managers.python.run") as run:
            self.assertFalse(manager.ready)
        run.assert_not_called()


class UiStructureTests(unittest.TestCase):
    def test_search_worker_returns_results(self):
        """Regression: enrichment and the return value must live inside find_packages."""
        source = (Path(__file__).resolve().parents[1] / "pacify" / "ui.py").read_text(encoding="utf-8")
        tree = ast.parse(source)
        search = next(
            node for node in ast.walk(tree)
            if isinstance(node, ast.FunctionDef) and node.name == "search"
        )
        worker = next(
            node for node in search.body
            if isinstance(node, ast.FunctionDef) and node.name == "find_packages"
        )
        self.assertTrue(any(isinstance(node, ast.Return) for node in ast.walk(worker)))
        top_level_returns = [node for node in search.body if isinstance(node, ast.Return)]
        self.assertEqual(top_level_returns, [])


if __name__ == "__main__":
    unittest.main()
