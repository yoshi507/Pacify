.PHONY: test deb flatpak macos

test:
	python3 -m unittest discover -s tests -v

deb:
	./packaging/build_deb.sh

flatpak:
	./packaging/build_flatpak.sh

macos:
	./packaging/build_macos.sh
