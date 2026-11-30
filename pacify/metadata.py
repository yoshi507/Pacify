"""Automatic package metadata enrichment from public registries and AppStream.

No user submissions or Pacify-hosted catalogue are required. Every provider is
best-effort: missing fields are left empty and package operations never depend
on metadata availability.
"""
from __future__ import annotations

import json
import hashlib
import html
import re
import urllib.error
import urllib.parse
import urllib.request
import xml.etree.ElementTree as ET
from pathlib import Path


_USER_AGENT = "Pacify/1.0 (+https://github.com/yoshi507/Pacify)"
_TIMEOUT = 5
_MAX_BYTES = 2 * 1024 * 1024


def _get(url: str, accept: str = "application/json", extra_headers=None):
    if not url.startswith("https://"):
        return None
    headers = {"User-Agent": _USER_AGENT, "Accept": accept}
    headers.update(extra_headers or {})
    request = urllib.request.Request(url, headers=headers)
    try:
        with urllib.request.urlopen(request, timeout=_TIMEOUT) as response:
            data = response.read(_MAX_BYTES + 1)
            if len(data) > _MAX_BYTES:
                return None
            return data
    except (OSError, urllib.error.URLError, TimeoutError, ValueError):
        return None


def _text(element, path):
    node = element.find(path)
    if node is None:
        return ""
    return " ".join(part.strip() for part in node.itertext() if part.strip())


def _appstream_local(package):
    """Read AppStream component metadata cached by Linux software centres."""
    import gzip
    from urllib.parse import urljoin

    roots = [
        Path("/usr/share/metainfo"),
        Path("/usr/local/share/metainfo"),
        Path.home() / ".local/share/metainfo",
        Path("/var/lib/flatpak/app"),
        Path("/var/cache/swcatalog/xml"),
        Path("/var/lib/app-info/xmls"),
    ]
    wanted = {
        package.name.casefold(),
        (package.source or "").casefold(),
        package.name.rsplit(".", 1)[-1].casefold(),
    }
    checked = 0
    for root in roots:
        if not root.exists():
            continue
        try:
            files = (
                path for pattern in ("*.metainfo.xml", "*.xml", "*.xml.gz")
                for path in root.rglob(pattern)
            )
            for path in files:
                checked += 1
                if checked > 600:
                    return {}
                try:
                    if path.stat().st_size > _MAX_BYTES:
                        continue
                    opener = gzip.open if path.name.endswith(".gz") else open
                    with opener(path, "rb") as stream:
                        document = ET.parse(stream).getroot()
                except (OSError, ET.ParseError):
                    continue
                components = (
                    [document] if document.tag.rsplit("}", 1)[-1] == "component"
                    else document.findall(".//component")
                )
                media_base = document.get("media_baseurl", "")
                for component in components:
                    ids = {
                        _text(component, "id").casefold(),
                        _text(component, "pkgname").casefold(),
                    }
                    name = _text(component, "name")
                    if not (wanted & ids or name.casefold() == package.name.casefold()):
                        continue
                    screenshots = []
                    for screenshot in component.findall("./screenshots/screenshot"):
                        image = screenshot.find("image")
                        if image is not None and image.text:
                            value = image.text.strip()
                            screenshots.append(_cache_icon(urljoin(media_base, value) if media_base else value) or (urljoin(media_base, value) if media_base else value))
                    icon = component.find("icon")
                    icon_url = ""
                    if icon is not None:
                        icon_value = (icon.text or "").strip()
                        if icon.get("type") == "local" and icon_value and Path(icon_value).is_file():
                            icon_url = Path(icon_value).as_uri()
                        elif icon_value.startswith("https://"):
                            icon_url = _cache_icon(icon_value)
                        elif icon_value and media_base:
                            icon_url = _cache_icon(urljoin(media_base, icon_value))
                    homepage = next(
                        (link.text.strip() for link in component.findall("url")
                         if link.get("type") in ("homepage", None) and link.text),
                        "",
                    )
                    description = _text(component, "description") or _text(component, "summary")
                    return {
                        "description": description,
                        "homepage": homepage,
                        "license": component.get("license") or _text(component, "project_license"),
                        "icon_url": icon_url,
                        "screenshots": tuple(screenshots[:8]),
                    }
        except OSError:
            continue
    return {}


def _cache_icon(url):
    if not isinstance(url, str) or not url.startswith("https://"):
        return ""
    raw = _get(url, "image/*")
    if not raw or len(raw) > 2 * 1024 * 1024:
        return ""
    if raw.startswith(bytes.fromhex("89504e470d0a1a0a")):
        suffix = ".png"
    elif raw[:6] in (b"GIF87a", b"GIF89a"):
        suffix = ".gif"
    else:
        return ""
    folder = Path.home() / ".cache" / "pacify" / "icons"
    try:
        folder.mkdir(parents=True, exist_ok=True)
        target = folder / (hashlib.sha256(url.encode("utf-8")).hexdigest() + suffix)
        if not target.exists():
            target.write_bytes(raw)
        return target.as_uri()
    except OSError:
        return ""


def _brew(package):
    token = package.source or package.name
    token = token.rsplit("/", 1)[-1]
    if not re.fullmatch(r"[A-Za-z0-9@+._-]+", token):
        return {}
    for kind in ("cask", "formula"):
        raw = _get(f"https://formulae.brew.sh/api/{kind}/{urllib.parse.quote(token, safe='')}.json")
        if not raw:
            continue
        try:
            item = json.loads(raw)
        except (ValueError, TypeError):
            continue
        icon = item.get("icon", {}).get("url", "") if isinstance(item.get("icon"), dict) else ""
        return {
            "description": item.get("desc") or item.get("name", ""),
            "homepage": item.get("homepage", ""),
            "license": item.get("license") or "",
            "icon_url": _cache_icon(icon),
        }
    return {}


def _npm(package):
    name = package.source or package.name
    if not re.fullmatch(r"(?:@[A-Za-z0-9._-]+/)?[A-Za-z0-9._~-]+", name):
        return {}
    raw = _get("https://registry.npmjs.org/" + urllib.parse.quote(name, safe="@/"))
    if not raw:
        return {}
    try:
        item = json.loads(raw)
        latest = item.get("dist-tags", {}).get("latest", "")
        version = item.get("versions", {}).get(latest, {})
        return {
            "description": version.get("description") or item.get("description", ""),
            "homepage": (version.get("homepage") or item.get("homepage") or ""),
            "license": version.get("license") or "",
        }
    except (ValueError, TypeError, AttributeError):
        return {}


def _pypi(package):
    name = package.source or package.name
    if not re.fullmatch(r"[A-Za-z0-9._-]+", name):
        return {}
    raw = _get(f"https://pypi.org/pypi/{urllib.parse.quote(name, safe='')}/json")
    if not raw:
        return {}
    try:
        info = json.loads(raw).get("info", {})
        project_urls = info.get("project_urls") or {}
        homepage = info.get("home_page") or next(iter(project_urls.values()), "")
        return {
            "description": info.get("summary") or "",
            "homepage": homepage,
            "license": info.get("license") or "",
        }
    except (ValueError, TypeError, AttributeError):
        return {}


def _flatpak(package):
    app_id = package.source or package.name
    if not re.fullmatch(r"[A-Za-z0-9._-]+", app_id):
        return {}
    raw = _get("https://flathub.org/api/v2/appstream/" + urllib.parse.quote(app_id, safe=""))
    if not raw:
        return {}
    try:
        item = json.loads(raw)
        screenshots = []
        for screenshot in item.get("screenshots") or []:
            if isinstance(screenshot, dict):
                images = screenshot.get("images") or screenshot.get("image") or screenshot
                if isinstance(images, dict):
                    images = list(images.values())
                elif isinstance(images, str):
                    images = [images]
                screenshots.extend(
                    image for image in images
                    if isinstance(image, str) and image.startswith("https://")
                )
        icon = item.get("icon", "")
        urls = item.get("urls") or {}
        description = item.get("description") or item.get("summary") or ""
        description = html.unescape(re.sub(r"<[^>]+>", " ", description))
        description = re.sub(r"\s+", " ", description).strip()
        return {
            "description": description,
            "homepage": item.get("homepage") or urls.get("homepage") or "",
            "license": item.get("project_license") or item.get("license") or "",
            "icon_url": _cache_icon(icon),
            "screenshots": tuple(_cache_icon(url) or url for url in dict.fromkeys(screenshots))[:8],
        }
    except (ValueError, TypeError, AttributeError):
        return {}


def _winget(package):
    identifier = package.source or package.name
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._+-]*", identifier):
        return {}
    publisher = identifier.split(".", 1)[0]
    if not publisher:
        return {}
    root = (
        "https://api.github.com/repos/microsoft/winget-pkgs/contents/manifests/"
        + urllib.parse.quote(publisher[0].lower(), safe="")
        + "/" + urllib.parse.quote(publisher, safe="")
        + "/" + urllib.parse.quote(identifier, safe="")
    )
    raw = _get(root, "application/vnd.github+json")
    if not raw:
        return {}
    try:
        entries = json.loads(raw)
        versions = sorted(
            entry["name"] for entry in entries
            if entry.get("type") == "dir"
            and re.fullmatch(r"[0-9][A-Za-z0-9.+_-]*", entry.get("name", ""))
        )
        if not versions:
            return {}
        base = (
            "https://raw.githubusercontent.com/microsoft/winget-pkgs/master/"
            f"manifests/{publisher[0].lower()}/{publisher}/{identifier}/{versions[-1]}/"
        )
        package_manifest = _get(base + "Package.yaml", "text/plain")
        locale_manifest = _get(base + "locale.en-US.yaml", "text/plain")
        text = (package_manifest or b"").decode("utf-8", "replace")
        locale = (locale_manifest or b"").decode("utf-8", "replace")
        def field(source, key):
            match = re.search(r"^" + key + r":\s*['\"]?(.*?)['\"]?\s*$", source, re.M)
            return match.group(1).strip() if match else ""
        return {
            "homepage": field(text, "PackageUrl"),
            "license": field(text, "License"),
            "description": field(locale, "ShortDescription"),
        }
    except (ValueError, TypeError, KeyError):
        return {}



def _snap(package):
    name = package.source or package.name
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9+.-]*", name):
        return {}
    raw = _get(
        "https://api.snapcraft.io/v2/snaps/info/" + urllib.parse.quote(name, safe=""),
        "application/json",
        {"Snap-Device-Series": "16"},
    )
    if not raw:
        return {}
    try:
        payload = json.loads(raw)
        snap = payload.get("snap") or payload
        media = snap.get("media") or []
        icon = next((item.get("url", "") for item in media if item.get("type") == "icon"), "")
        screenshots = tuple(
            item.get("url") for item in media
            if item.get("type") == "screenshot" and item.get("url", "").startswith("https://")
        )
        return {
            "description": snap.get("description") or snap.get("summary") or "",
            "homepage": snap.get("website") or "",
            "license": snap.get("license") or "",
            "icon_url": _cache_icon(icon),
            "screenshots": screenshots[:8],
        }
    except (ValueError, TypeError, AttributeError):
        return {}


def _chocolatey(package):
    name = package.source or package.name
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]*", name):
        return {}
    escaped = name.replace("'", "''")
    url = (
        "https://community.chocolatey.org/api/v2/Packages()?$filter="
        + urllib.parse.quote(f"Id eq '{escaped}'", safe="")
        + "&$top=1"
    )
    raw = _get(url, "application/atom+xml, application/xml")
    if not raw:
        return {}
    try:
        root = ET.fromstring(raw)
        fields = {}
        for element in root.iter():
            key = element.tag.rsplit("}", 1)[-1]
            if key in ("Summary", "Description", "ProjectUrl", "IconUrl", "LicenseUrl"):
                fields[key] = (element.text or "").strip()
        return {
            "description": fields.get("Description") or fields.get("Summary") or "",
            "homepage": fields.get("ProjectUrl", ""),
            "icon_url": _cache_icon(fields.get("IconUrl", "")),
        }
    except ET.ParseError:
        return {}


def _scoop(package):
    name = package.source or package.name
    parts = name.split("/", 1)
    bucket, token = (parts[0], parts[1]) if len(parts) == 2 else ("Main", parts[0])
    if not re.fullmatch(r"[A-Za-z0-9._-]+", bucket) or not re.fullmatch(r"[A-Za-z0-9._-]+", token):
        return {}
    raw = _get(
        "https://raw.githubusercontent.com/ScoopInstaller/"
        + urllib.parse.quote(bucket, safe="")
        + "/master/bucket/" + urllib.parse.quote(token, safe="") + ".json",
        "application/json",
    )
    if not raw:
        return {}
    try:
        item = json.loads(raw)
        license_value = item.get("license", "")
        if isinstance(license_value, dict):
            license_value = license_value.get("identifier", "")
        return {
            "description": item.get("description") or "",
            "homepage": item.get("homepage") or "",
            "license": license_value or "",
        }
    except (ValueError, TypeError, AttributeError):
        return {}


def lookup_metadata(package, manager=None):
    """Return metadata fields discovered automatically; safe to call in a worker."""
    name = (getattr(manager, "name", None) or package.manager).casefold()
    providers = {
        "homebrew": _brew,
        "flatpak": _flatpak,
        "snap": _snap,
        "chocolatey": _chocolatey,
        "scoop": _scoop,
        "npm": _npm,
        "python 3": _pypi,
        "pypi": _pypi,
        "winget": _winget,
    }
    result = {}
    # AppStream is a shared Linux metadata standard, not tied to one manager.
    if getattr(getattr(manager, "distribution", None), "platform", "") == "linux":
        result.update(_appstream_local(package))
    provider = providers.get(name)
    if provider:
        result.update({key: value for key, value in provider(package).items() if value})
    return result
