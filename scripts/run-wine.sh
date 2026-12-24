#!/usr/bin/env bash
# Runs a Windows executable under Wine in a virtual X server (software OpenGL, a window
# manager, nothing on your screen) and optionally takes a screenshot.
#
#   scripts/run-wine.sh [-s shot.png] [-d seconds] [-c command] [-g WxH] [-k] program.exe [args...]
#
#   -s FILE   take a screenshot after the delay, then stop the program
#   -d N      delay before the command and the screenshot (default 6; the first run of a
#             prefix needs about 20 more, which are waited for separately)
#   -c CMD    shell command to run after the delay, before the screenshot: `xdotool key a`...
#             ($WINE_PID is the program; may be repeated)
#   -g WxH    screen size (default 1280x800)
#   -k        leave the program running until it exits by itself
#
# Without -s and -c it waits for the program and returns its exit code. WINEPREFIX (default
# /tmp/wine-accela) can be set per use: two runs in the same prefix share a wineserver.
#
# The environment set here only avoids noise. gpui itself needs nothing special: it finds out
# that Wine has no DirectComposition and uses a plain swap chain.
set -euo pipefail

shot= delay=6 geometry=1280x800 keep= commands=()
while getopts "s:d:c:g:k" opt; do
    case $opt in
        s) shot=$OPTARG ;;
        d) delay=$OPTARG ;;
        c) commands+=("$OPTARG") ;;
        g) geometry=$OPTARG ;;
        k) keep=1 ;;
        *) sed -n '2,/^set -/{/^set -/d;s/^# \{0,1\}//;p}' "$0" >&2; exit 2 ;;
    esac
done
shift $((OPTIND - 1))
[ $# -gt 0 ] || { sed -n '5p' "$0" | cut -c5- >&2; exit 2; }

export WINEPREFIX=${WINEPREFIX:-/tmp/wine-accela} WINEARCH=win64 WINEDEBUG=${WINEDEBUG:--all}
# No offers to install Mono and Gecko.
export WINEDLLOVERRIDES="mscoree,mshtml=${WINEDLLOVERRIDES:+;$WINEDLLOVERRIDES}"
export LIBGL_ALWAYS_SOFTWARE=1
# Debian's Wine 9 crashes at startup ("free(): invalid pointer") when TMPDIR is set.
unset TMPDIR

pids=()
cleanup() {
    for ((i = ${#pids[@]} - 1; i >= 0; i--)); do kill "${pids[i]}" 2>/dev/null || true; done
    wait 2>/dev/null || true
}
trap cleanup EXIT

# Xvfb picks a free display number and writes it once it accepts connections.
display=$(mktemp)
Xvfb -displayfd 3 -screen 0 "${geometry}x24" -nolisten tcp 3>"$display" 2>/dev/null &
pids+=($!)
for _ in $(seq 100); do [ -s "$display" ] && break; sleep 0.1; done
DISPLAY=:$(cat "$display") && export DISPLAY
rm -f "$display"
[ "$DISPLAY" != : ] || { echo "Xvfb did not start" >&2; exit 1; }
if command -v openbox >/dev/null; then openbox >/dev/null 2>&1 & pids+=($!); fi

if [ ! -e "$WINEPREFIX/system.reg" ]; then
    wineboot -i >/dev/null 2>&1 || true
fi
# Otherwise the X11 window manager draws a title bar on top of the one that the program draws.
if ! grep -qs '^"Decorated"="N"' "$WINEPREFIX/user.reg"; then
    wine reg add 'HKCU\Software\Wine\X11 Driver' /v Decorated /d N /f >/dev/null 2>&1 || true
fi

wine "$@" &
WINE_PID=$! && export WINE_PID
pids+=("$WINE_PID")
if [ -z "$shot" ] && [ ${#commands[@]} -eq 0 ]; then
    code=0
    wait "$WINE_PID" || code=$?
    exit $code
fi

sleep "$delay"
kill -0 "$WINE_PID" 2>/dev/null || { echo "the program exited before the screenshot" >&2; exit 1; }
for command in "${commands[@]}"; do bash -c "$command"; done
if [ -n "$shot" ]; then
    import -window root "$shot"
    echo "$shot"
fi
if [ -n "$keep" ]; then wait "$WINE_PID"; fi
