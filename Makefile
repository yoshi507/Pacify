.PHONY: test deb flatpak appimage macos

test:
	python3 -m unittest discover -s tests -v

deb:
	./packaging/build_deb.sh

flatpak:
	./packaging/build_flatpak.sh

appimage:
	./packaging/build_appimage.sh

macos:
	./packaging/build_macos.sh
