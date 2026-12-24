#!/usr/bin/env bash
# Lay out what goes under share/ (menu entry, metadata, icons) in the given directory.
set -euo pipefail
out="$(realpath -m "${1:?usage: stage-share.sh DIR}")"
cd "$(dirname "$0")/.."
rm -rf "$out"
install -Dm644 packaging/linux/accela.desktop "$out/applications/accela.desktop"
install -Dm644 packaging/linux/io.github.enrell.accela.metainfo.xml -t "$out/metainfo"
mkdir -p "$out/icons"
cp -r assets/icons/hicolor "$out/icons/"
