#!/usr/bin/env bash
# Wakeups per second of an idle accela window, over all its threads. Should be 0 without a
# blinking cursor; see third_party/gpui/ACCELA_PATCH.md. Also prints the memory in use.
#
#   scripts/idle-wakeups.sh            on the current display
#   scripts/idle-wakeups.sh --xvfb     in a virtual X server (needs Xvfb and a Vulkan driver)
set -euo pipefail
cd "$(dirname "$0")/.."
[[ -n "${SKIP_BUILD:-}" ]] || cargo build -q --release -p accela
if [[ "${1:-}" == --xvfb ]]; then
    exec env -u WAYLAND_DISPLAY SKIP_BUILD=1 xvfb-run -a -s "-screen 0 1280x800x24" "$0"
fi
state=$(mktemp -d)
printf 'cursor_blink = false\n' > "$state/config"
ACCELA_CONFIG="$state/config" ACCELA_STATE_DIR="$state" target/release/accela --new-process >/dev/null 2>&1 &
pid=$!
trap 'kill $pid 2>/dev/null; rm -rf "$state"' EXIT
sleep 4
total() { awk '/^voluntary_ctxt/{n += $2} END{print n}' /proc/$pid/task/*/status; }
a=$(total); sleep 10; b=$(total)
echo "idle wakeups: $(( (b - a) / 10 ))/s ($((b - a)) in 10 s)"
awk '/^VmRSS|^RssAnon/{printf "%s %d MB\n", $1, $2 / 1024}' /proc/$pid/status
