import json
import os
import re
import shutil
import tempfile
import urllib.error
import urllib.parse
import urllib.request
import uuid
from pathlib import Path

from .model import Package, Update
from .runner import CommandError, executable, run


FEED_URL = "https://appimage.github.io/feed.json"
API_ROOT = "https://api.github.com/repos/"
ALLOWED_DOWNLOAD_HOSTS = {
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
}


class AppImageCatalog:
    def __init__(self):
        self._items = None

    def search(self, query):
        if self._items is None:
            try:
                self._items = self._request_json(FEED_URL).get("items", [])
            except (OSError, ValueError, json.JSONDecodeError) as error:
                raise CommandError(f"Could not load the AppImage catalog: {error}") from error
        terms = query.casefold().split()
        results = []
        for item in self._items:
            name = str(item.get("name", ""))
            description = str(item.get("description", ""))
            if all(term in f"{name} {description}".casefold() for term in terms):
                download = next(
                    (
                        link["url"] for link in item.get("links", [])
                        if link.get("type") == "Download" and link.get("url")
                    ),
                    "",
                )
                results.append(Package("AppImage", name, description, "", False, download))
                if len(results) >= 50:
                    break
        return results

    def download(self, package):
        repository = self._repository_url(package.download_url)
        metadata = self._request_json(f"{API_ROOT}{repository}/releases/latest")
        assets = [
            asset.get("browser_download_url", "")
            for asset in metadata.get("assets", [])
            if asset.get("name", "").lower().endswith(".appimage")
        ]
        if not assets:
            raise CommandError(
                f"No downloadable .AppImage asset was found for {package.name}."
            )
        return self._download_asset(assets[0], package.name)

    @staticmethod
    def _request_json(url):
        request = urllib.request.Request(
            url,
            headers={"User-Agent": "Pacify/1.0", "Accept": "application/json"},
        )
        with urllib.request.urlopen(request, timeout=20) as response:
            if response.status != 200:
                raise CommandError(f"AppImage catalog request failed (HTTP {response.status}).")
            payload = response.read(20 * 1024 * 1024 + 1)
            if len(payload) > 20 * 1024 * 1024:
                raise CommandError("AppImage catalog response exceeds the 20 MiB safety limit.")
            return json.loads(payload)

    @staticmethod
    def _repository_url(url):
        parsed = urllib.parse.urlparse(url or "")
        parts = [part for part in parsed.path.strip("/").split("/") if part]
        if parsed.scheme != "https" or parsed.hostname != "github.com" or len(parts) < 2:
            raise CommandError("This AppImage catalog entry does not link to a supported GitHub release.")
        if not all(re.fullmatch(r"[A-Za-z0-9_.-]+", part) for part in parts[:2]):
            raise CommandError("Invalid GitHub repository path in the AppImage catalog.")
        return "/".join(parts[:2])

    @staticmethod
    def _download_asset(url, name):
        parsed = urllib.parse.urlparse(url)
        if parsed.scheme != "https" or parsed.hostname not in ALLOWED_DOWNLOAD_HOSTS:
            raise CommandError("Refusing AppImage download from an untrusted host.")
        request = urllib.request.Request(url, headers={"User-Agent": "Pacify/1.0"})
        try:
            response = urllib.request.urlopen(request, timeout=45)
        except (OSError, urllib.error.URLError) as error:
            raise CommandError(f"AppImage download failed: {error}") from error

        with response:
            final_url = urllib.parse.urlparse(response.geturl())
            if final_url.scheme != "https" or final_url.hostname not in ALLOWED_DOWNLOAD_HOSTS:
                raise CommandError("The AppImage download redirected to an untrusted host.")
            length = response.headers.get("Content-Length")
            if length and int(length) > 2 * 1024 * 1024 * 1024:
                raise CommandError("AppImage download exceeds the 2 GiB safety limit.")
            directory = Path(tempfile.gettempdir())
            file_descriptor, temporary = tempfile.mkstemp(
                prefix="pacify-", suffix=".AppImage", dir=directory
            )
            size = 0
            try:
                with os.fdopen(file_descriptor, "wb") as target:
                    while chunk := response.read(1024 * 1024):
                        size += len(chunk)
                        if size > 2 * 1024 * 1024 * 1024:
                            raise CommandError("AppImage download exceeds the 2 GiB safety limit.")
                        target.write(chunk)
                with open(temporary, "rb") as downloaded:
                    if downloaded.read(4) != b"\x7fELF":
                        raise CommandError("The download is not an ELF AppImage.")
                os.chmod(temporary, 0o700)
                return temporary
            except Exception:
                try:
                    os.unlink(temporary)
                except FileNotFoundError:
                    pass
                raise


class AppImageStore:
    def __init__(self, home=None):
        root = Path(home or Path.home())
        self.directory = root / ".local" / "opt" / "pacify" / "appimages"
        self.manifest = root / ".local" / "share" / "pacify" / "appimages.json"
        self.desktop_directory = root / ".local" / "share" / "applications"

    def list(self):
        records = self._read_manifest()
        return [
            Package("AppImage", item["id"], item.get("description", ""),
                    item.get("version", ""), True)
            for item in records
            if self._tracked_file(item)
        ]

    def install_file(self, source, description="", version=""):
        source = Path(source).expanduser().resolve(strict=True)
        if not source.is_file():
            raise CommandError("The selected AppImage is not a regular file.")
        with source.open("rb") as image:
            if image.read(4) != b"\x7fELF":
                raise CommandError("The selected file is not an ELF AppImage.")

        self.directory.mkdir(parents=True, exist_ok=True)
        self.desktop_directory.mkdir(parents=True, exist_ok=True)
        identifier = self._identifier(source.stem)
        destination = self.directory / f"{identifier}.AppImage"
        desktop_file = self.desktop_directory / f"pacify-{identifier}.desktop"
        record = {
            "id": identifier,
            "name": source.stem,
            "description": description,
            "version": version,
            "file": str(destination),
            "desktop": str(desktop_file),
        }
        try:
            shutil.copy2(source, destination)
            destination.chmod(0o755)
            desktop_file.write_text(
                "[Desktop Entry]\n"
                "Type=Application\n"
                f"Name={self._desktop_value(source.stem)}\n"
                f"Comment={self._desktop_value(description or source.stem)}\n"
                f"Exec={self._desktop_exec(str(destination))}\n"
                "Icon=application-x-executable\n"
                "Terminal=false\n"
                "Categories=Utility;\n",
                encoding="utf-8",
            )
            records = self._read_manifest()
            records = [item for item in records if item.get("id") != identifier]
            records.append(record)
            self._write_manifest(records)
        except Exception:
            destination.unlink(missing_ok=True)
            desktop_file.unlink(missing_ok=True)
            raise
        return Package("AppImage", identifier, description, version, True)

    def remove(self, identifier):
        records = self._read_manifest()
        remaining = []
        found = False
        for item in records:
            if item.get("id") != identifier:
                remaining.append(item)
                continue
            found = True
            for field in ("file", "desktop"):
                path = Path(item.get(field, "")).resolve()
                allowed_root = self.directory.resolve() if field == "file" else self.desktop_directory.resolve()
                if path.parent == allowed_root:
                    path.unlink(missing_ok=True)
        if not found:
            raise CommandError(f"No tracked AppImage is named {identifier!r}.")
        self._write_manifest(remaining)

    def update(self, identifier):
        if not executable("AppImageUpdate"):
            raise CommandError("AppImageUpdate is not installed.")
        record = next(
            (item for item in self._read_manifest() if item.get("id") == identifier),
            None,
        )
        if not record or not self._tracked_file(record):
            raise CommandError(f"No tracked AppImage is named {identifier!r}.")
        return run(["AppImageUpdate", record["file"]], timeout=1800)

    def _tracked_file(self, item):
        try:
            path = Path(item["file"]).resolve(strict=True)
            return path.parent == self.directory.resolve() and path.is_file()
        except (KeyError, OSError):
            return False

    def _read_manifest(self):
        try:
            records = json.loads(self.manifest.read_text(encoding="utf-8"))
        except FileNotFoundError:
            return []
        except (OSError, json.JSONDecodeError) as error:
            raise CommandError(f"Could not read the AppImage tracking file: {error}") from error
        if not isinstance(records, list):
            raise CommandError("The AppImage tracking file has an invalid format.")
        return [item for item in records if isinstance(item, dict)]

    def _write_manifest(self, records):
        self.manifest.parent.mkdir(parents=True, exist_ok=True)
        temporary = self.manifest.with_suffix(f".{uuid.uuid4().hex}.tmp")
        try:
            temporary.write_text(json.dumps(records, indent=2) + "\n", encoding="utf-8")
            temporary.replace(self.manifest)
        finally:
            temporary.unlink(missing_ok=True)

    @staticmethod
    def _identifier(value):
        slug = re.sub(r"[^A-Za-z0-9._-]+", "-", value).strip("-.")[:48] or "appimage"
        return f"{slug}-{uuid.uuid4().hex[:8]}"

    @staticmethod
    def _desktop_value(value):
        return value.replace("\n", " ").replace("\r", " ").replace("%", "%%")

    @staticmethod
    def _desktop_exec(path):
        return '"' + path.replace("\\", "\\\\").replace('"', '\\"').replace("%", "%%") + '"'
