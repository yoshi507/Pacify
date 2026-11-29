Name:           pacify
Version:        1.0.0
Release:        1
Summary:        Lightweight cross-platform package manager frontend
License:        Unknown
BuildArch:      noarch
Source0:        pacify-1.0.0.tar.gz
Requires:       python3
Requires:       python3-tkinter
Requires:       polkit

%description
Pacify is a lightweight desktop application for discovering, installing,
removing, and updating software through package managers available on Linux.

%prep
%setup -q -n pacify-1.0.0

%build

%install
install -d %{buildroot}/usr/lib/pacify
install -d %{buildroot}/usr/bin
install -d %{buildroot}/usr/share/applications
install -d %{buildroot}/usr/share/icons/hicolor/scalable/apps
cp -a pacify %{buildroot}/usr/lib/pacify/
install -m 0755 packaging/pacify-launcher %{buildroot}/usr/bin/pacify
install -m 0644 packaging/pacify.desktop %{buildroot}/usr/share/applications/pacify.desktop
install -m 0644 packaging/pacify.svg %{buildroot}/usr/share/icons/hicolor/scalable/apps/pacify.svg

%files
/usr/lib/pacify
/usr/bin/pacify
/usr/share/applications/pacify.desktop
/usr/share/icons/hicolor/scalable/apps/pacify.svg

%changelog
* Sun Nov 29 2026 Pacify maintainers - 1.0.0-1
- Initial RPM package
