#!/usr/bin/env bash
# Regenerate the interface font (Inter-*.ttf) from an Inter release.
#
#   curl -LO https://github.com/rsms/inter/releases/download/v4.1/Inter-4.1.zip && unzip -d inter Inter-4.1.zip
#   crates/accela/assets/fonts/subset-inter.sh inter/extras/ttf
#
# Needs fonttools (pip install fonttools). Inter has no reserved font name, so the OFL lets a
# subset keep the name. The other fonts in that directory are byte for byte the released files.
set -euo pipefail
src=${1:?usage: subset-inter.sh <directory with the static Inter-*.ttf>}
out=$(dirname "$0")

# Latin (Western, Central European, Baltic, Romanian, Pinyin, Vietnamese), Greek, Cyrillic,
# punctuation, currencies, key symbols, arrows and the few shapes an interface needs.
unicodes=U+0020-007E,U+00A0-017F,U+018F,U+0192,U+01A0-01A1,U+01AF-01B0,U+01CD-01DC,U+01E6-01E7,U+0218-021B,U+0259,\
U+02BB-02BC,U+02C6-02C7,U+02D8-02DD,U+0300-0304,U+0306-030C,U+031B,U+0323,U+0326-0328,U+0331,\
U+0384-03CE,U+0400-045F,U+0490-04FF,U+1E80-1E85,U+1E9E,U+1EA0-1EF9,\
U+2000-2015,U+2018-2026,U+202F-203A,U+2044,U+205F,U+2070-208E,U+20A0-20C0,U+2116,U+2122,U+2126,U+212E,U+215B-215E,\
U+2190-21FF,U+2200-22FF,U+2300-23FF,U+25A0-25FF,U+2605-2606,U+26A0,U+2713,U+2717,U+FFFD

for w in Regular Medium SemiBold; do
    # No `calt`: Inter uses it to turn "->" into an arrow, and a tab title or a command shown in
    # the interface must read exactly as it is. No hinting: the shapes stay the same at every scale.
    pyftsubset "$src/Inter-$w.ttf" --output-file="$out/Inter-$w.ttf" --unicodes="$unicodes" \
        --layout-features=kern,mark,mkmk,ccmp,locl,tnum,case,zero \
        --name-IDs='*' --notdef-outline --no-glyph-names --no-hinting
done
