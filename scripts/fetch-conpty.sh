#!/usr/bin/env bash
# Fetch Microsoft's redistributable ConPTY, which accela prefers over the one in Windows.
#
#   scripts/fetch-conpty.sh <dir>
#
# Writes <dir>/x64/ and <dir>/arm64/, each with conpty.dll and OpenConsole.exe, and
# <dir>/LICENSE-ConPTY.txt (MIT; it has to travel with the binaries). Put the two files of the
# right architecture next to accela.exe. Needs curl, unzip and sha256sum.
#
# Keep in step with fetch-conpty.ps1. To update, change the version and the hash together.
#
# About 1.25.261218001: it is the first with the December 2026 security fixes (out-of-bounds
# writes that a program could reach by printing sixels), so don't go back to an older one. Its
# x64 OpenConsole.exe needs a CPU with AVX because of a compiler bug, fixed after it; accela
# uses the system's ConPTY on the others. With the next version, remove that check from
# crates/accela-pty/src/windows/conpty.rs.
set -euo pipefail

package=microsoft.windows.console.conpty
version=1.25.261218001
sha256=86e2d70f26646b6d717471d31d3c66651de9c2d96fd3e893a798e1682c9054ed

[[ $# -eq 1 && $1 != -* ]] || { echo "usage: $0 <dir>" >&2; exit 2; }
dir=$1

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
curl -fsSL --proto '=https' --retry 3 -o "$tmp/conpty.zip" \
    "https://api.nuget.org/v3-flatcontainer/$package/$version/$package.$version.nupkg"
echo "$sha256  $tmp/conpty.zip" | sha256sum --check --quiet || { echo "hash mismatch, nothing written" >&2; exit 1; }

for arch in x64 arm64; do
    mkdir -p "$dir/$arch"
    unzip -qojd "$dir/$arch" "$tmp/conpty.zip" \
        "runtimes/win-$arch/native/conpty.dll" "build/native/runtimes/$arch/OpenConsole.exe"
done
cat > "$dir/LICENSE-ConPTY.txt" <<'LICENSE'
Copyright (c) Microsoft Corporation. All rights reserved.

MIT License

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED *AS IS*, WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
LICENSE
echo "ConPTY $version -> $dir"
