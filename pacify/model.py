from dataclasses import dataclass, field
from typing import Optional


@dataclass(frozen=True)
class Package:
    manager: str
    name: str
    description: str = ""
    version: str = ""
    installed: bool = False
    download_url: Optional[str] = None
    source: Optional[str] = None
    icon_url: Optional[str] = None
    screenshots: tuple = field(default_factory=tuple)
    reviews: tuple = field(default_factory=tuple)
    homepage: Optional[str] = None
    license: Optional[str] = None


@dataclass(frozen=True)
class Update:
    manager: str
    name: str
    current_version: str = ""
    new_version: str = ""
