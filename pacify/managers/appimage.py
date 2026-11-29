from ..appimage import AppImageCatalog, AppImageStore
from ..runner import executable
from .base import PackageManager


class AppImageManager(PackageManager):
    name = "AppImage"
    command = ""
    universal = True
    platforms = ("linux",)

    def __init__(self, distribution):
        super().__init__(distribution)
        self.catalog = AppImageCatalog()
        self.store = AppImageStore()

    @property
    def available(self):
        return True

    def search(self, query):
        return self.catalog.search(query)

    def installed(self):
        return self.store.list()

    def updates(self):
        return []

    @property
    def updater_available(self):
        return bool(executable("AppImageUpdate"))

    def install(self, name):
        return self.store.install_file(name)

    def install_catalog_item(self, package):
        downloaded = self.catalog.download(package)
        try:
            return self.store.install_file(
                downloaded, package.description, package.version
            )
        finally:
            import os
            os.unlink(downloaded)

    def remove(self, name):
        return self.store.remove(name)

    def update(self, name):
        return self.store.update(name)

    def update_package(self, name):
        return self.update(name)

    def _change(self, action, name):
        raise NotImplementedError

    def update_all(self):
        raise NotImplementedError(
            "AppImages can only be updated individually when AppImageUpdate is installed."
        )
