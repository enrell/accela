#!/usr/bin/env bash
# Package target/release/accela as a tarball and a .deb in dist/.
#
#   scripts/package-linux.sh x86_64-unknown-linux-gnu
set -euo pipefail
target="${1:?usage: package-linux.sh TARGET}"
cd "$(dirname "$0")/.."
version=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"$/\1/p' Cargo.toml)
name="accela-v$version-$target"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p dist

# Tarball: unpack anywhere and run ./install.sh, or just ./accela.
root="$work/$name"
install -Dm755 target/release/accela "$root/accela"
install -m755 scripts/install.sh "$root/install.sh"
scripts/stage-share.sh "$root/share"
cp README.md LICENSE "$root/"
cp third_party/gpui/LICENSE-APACHE "$root/LICENSE-APACHE.gpui"
mkdir "$root/licenses" && cp crates/accela/assets/fonts/*.txt "$root/licenses/"
cp crates/accela/assets/icons/LICENSE "$root/licenses/icons.txt"
tar -C "$work" --owner=0 --group=0 --numeric-owner -czf "dist/$name.tar.gz" "$name"

# Debian and Ubuntu.
command -v dpkg-deb >/dev/null || exit 0
case "$target" in
    x86_64-*) arch=amd64 ;;
    aarch64-*) arch=arm64 ;;
    *) exit 0 ;;
esac
deb="$work/deb"
install -Dm755 target/release/accela "$deb/usr/bin/accela"
mkdir -p "$deb/usr" && cp -r "$root/share" "$deb/usr/share"
install -Dm644 LICENSE "$deb/usr/share/doc/accela/copyright"
cp -r "$root/licenses" "$deb/usr/share/doc/accela/"
mkdir "$deb/DEBIAN"
cat > "$deb/DEBIAN/control" <<CONTROL
Package: accela
Version: $version
Architecture: $arch
Maintainer: enrell <noreply@github.com>
Installed-Size: $(du -sk "$deb/usr" | cut -f1)
Depends: libc6, libfontconfig1, libfreetype6, libwayland-client0, libxcb1, libxkbcommon0, libxkbcommon-x11-0, libvulkan1
Recommends: mesa-vulkan-drivers, libnotify-bin
Provides: x-terminal-emulator
Section: utils
Priority: optional
Homepage: https://github.com/enrell/accela
Description: fast GPU terminal with tabs in a sidebar
 One window for all your shells: tabs and groups in a sidebar, splits, a command
 palette, and every command marked with how it went.
CONTROL
cat > "$deb/DEBIAN/postinst" <<'POSTINST'
#!/bin/sh
set -e
if [ "$1" = configure ]; then
    update-alternatives --install /usr/bin/x-terminal-emulator x-terminal-emulator /usr/bin/accela 30
fi
POSTINST
cat > "$deb/DEBIAN/prerm" <<'PRERM'
#!/bin/sh
set -e
if [ "$1" != upgrade ]; then
    update-alternatives --remove x-terminal-emulator /usr/bin/accela
fi
PRERM
chmod 755 "$deb/DEBIAN/postinst" "$deb/DEBIAN/prerm"
dpkg-deb --root-owner-group -b "$deb" "dist/accela_${version}_$arch.deb" >/dev/null
ls -l dist
