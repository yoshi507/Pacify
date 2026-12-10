.PHONY: test build run deb flatpak macos

test:
	cargo test --locked

build:
	cargo build --release --locked

run:
	cargo run --release --locked

deb:
	./packaging/build_deb.sh

flatpak:
	./packaging/build_flatpak.sh

macos:
	./packaging/build_macos.sh
