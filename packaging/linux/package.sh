#!/bin/bash
# Makes a .deb and a .rpm file from a folder with the finished program.
#
#   packaging/linux/package.sh FOLDER OUTPUT
#
# FOLDER has bytewatch, bytewatch.desktop, bytewatch.png (256 x 256), LICENSE and
# THIRD-PARTY.txt. Needs dpkg-deb and rpmbuild, on the kind of processor that the
# program is for.
set -euo pipefail

from=$(realpath "$1") to=$(realpath "$2")
version=$("$from/bytewatch" --version | awk '{ print $NF }')
arch=$(uname -m)
case "$arch" in
  x86_64) deb_arch=amd64 ;;
  aarch64) deb_arch=arm64 ;;
  *) echo "unknown processor: $arch" >&2 && exit 1 ;;
esac
summary="See which apps are using your network, live"
website="https://github.com/bariiss/bytewatch"
maintainer="Baris Dogu <49743443+bariiss@users.noreply.github.com>"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

files=$work/files
install -D -m 755 "$from/bytewatch" "$files/usr/bin/bytewatch"
install -D -m 644 "$from/bytewatch.desktop" "$files/usr/share/applications/bytewatch.desktop"
install -D -m 644 "$from/bytewatch.png" "$files/usr/share/icons/hicolor/256x256/apps/bytewatch.png"

deb=$work/deb
mkdir -p "$deb/DEBIAN"
cp -a "$files/usr" "$deb/"
{
  cat "$from/LICENSE"
  echo
  cat "$from/THIRD-PARTY.txt"
} | install -D -m 644 /dev/stdin "$deb/usr/share/doc/bytewatch/copyright"
cat > "$deb/DEBIAN/control" <<END
Package: bytewatch
Version: $version
Architecture: $deb_arch
Maintainer: $maintainer
Installed-Size: $(du -sk "$deb/usr" | cut -f1)
Depends: libc6 (>= 2.28), libgcc-s1 | libgcc1
Recommends: fonts-dejavu-core | fonts-noto-core, libpangocairo-1.0-0
Section: net
Priority: optional
Homepage: $website
Description: $summary
 Bytewatch shows the speed of your network, the apps that use it, and the sites,
 countries and networks they talk to. It warns about unusual traffic. The app
 itself sends nothing anywhere.
END
dpkg-deb --root-owner-group --build -Zxz "$deb" "$to/bytewatch_$deb_arch.deb"

cat > "$work/bytewatch.spec" <<END
%global debug_package %{nil}
%global __os_install_post %{nil}
%global _build_id_links none
%global _binary_payload w6.xzdio
Name: bytewatch
Version: $version
Release: 1
Summary: $summary
License: MIT
URL: $website
Packager: $maintainer
Recommends: pango
Recommends: dejavu-sans-fonts

%description
Bytewatch shows the speed of your network, the apps that use it, and the sites,
countries and networks they talk to. It warns about unusual traffic. The app
itself sends nothing anywhere.

%install
cp -a "$files/usr" "%{buildroot}/"
install -D -m 644 "$from/LICENSE" "%{buildroot}/usr/share/licenses/bytewatch/LICENSE"
install -D -m 644 "$from/THIRD-PARTY.txt" "%{buildroot}/usr/share/licenses/bytewatch/THIRD-PARTY.txt"

%files
%defattr(-,root,root)
/usr/bin/bytewatch
/usr/share/applications/bytewatch.desktop
/usr/share/icons/hicolor/256x256/apps/bytewatch.png
%license /usr/share/licenses/bytewatch
END
rpmbuild -bb --quiet --define "_topdir $work/rpm" --define "_rpmdir $work/out" "$work/bytewatch.spec"
cp "$work/out/$arch"/*.rpm "$to/bytewatch.$arch.rpm"
