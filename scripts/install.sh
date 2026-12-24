#!/usr/bin/env bash
# Install accela for the current user: the binary, the menu entry and the icons.
#
#   scripts/install.sh              build an optimized binary and install it
#   ./install.sh                    in an unpacked release: install the binary next to it
#   ... --uninstall                 remove what this script installs (not your config)
#
# PREFIX (default ~/.local) chooses where; /usr/local needs root.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
prefix="${PREFIX:-$HOME/.local}"

if [[ "${1:-}" == "--uninstall" ]]; then
    rm -f "$prefix/bin/accela" "$prefix/share/applications/accela.desktop" \
        "$prefix/share/metainfo/io.github.enrell.accela.metainfo.xml" \
        "$prefix"/share/icons/hicolor/*/apps/accela.{png,svg}
    echo "removed accela from $prefix"
    exit
fi

if [[ -x "$here/accela" ]]; then
    binary="$here/accela" share="$here/share"
else
    cd "$here/.."
    cargo build --release --locked -p accela
    binary=target/release/accela share=target/share
    scripts/stage-share.sh "$share"
fi
install -Dm755 "$binary" "$prefix/bin/accela"
(cd "$share" && find . -type f -exec install -Dm644 {} "$prefix/share/{}" \;)
# Menus notice new entries by themselves; these only make it immediate.
command -v update-desktop-database >/dev/null && update-desktop-database -q "$prefix/share/applications" || true
command -v gtk-update-icon-cache >/dev/null && gtk-update-icon-cache -qtf "$prefix/share/icons/hicolor" || true

echo "installed $("$prefix/bin/accela" --version) in $prefix/bin"
case ":$PATH:" in
    *":$prefix/bin:"*) ;;
    *) echo "note: $prefix/bin is not in your PATH" ;;
esac
