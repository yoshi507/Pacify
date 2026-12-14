# The Rust release profile strips the binary, so there is no debuginfo to
# extract; without this rpmbuild fails on an empty debugfiles.list.
%global debug_package %{nil}

Name:           pacify
Version:        1.1.0
Release:        1
Summary:        Lightweight cross-platform package manager frontend
License:        Unknown
BuildArch:      x86_64
Source0:        pacify-1.1.0.tar.gz
Requires:       polkit
Requires:       libxkbcommon
Requires:       libxkbcommon-x11
Requires:       libX11
Requires:       libwayland-client
Requires:       mesa-libGL

%description
Pacify is a lightweight desktop application for discovering, installing,
removing, and updating software through package managers available on Linux.

%prep
%setup -q -n pacify-1.1.0

%build
cargo build --release --locked

%install
install -d %{buildroot}/usr/bin
install -d %{buildroot}/usr/share/applications
install -d %{buildroot}/usr/share/icons/hicolor/scalable/apps
install -m 0755 target/release/pacify %{buildroot}/usr/bin/pacify
install -m 0644 packaging/pacify.desktop %{buildroot}/usr/share/applications/pacify.desktop
install -m 0644 packaging/pacify.svg %{buildroot}/usr/share/icons/hicolor/scalable/apps/pacify.svg

%files
/usr/bin/pacify
/usr/share/applications/pacify.desktop
/usr/share/icons/hicolor/scalable/apps/pacify.svg

%changelog
* Mon Dec 14 2026 Pacify maintainers - 1.1.0-1
- Window-first startup, background manager detection, faster search

* Sun Nov 29 2026 Pacify maintainers - 1.0.0-1
- Initial RPM package
