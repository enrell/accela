<div align="center">

<img src="assets/icon.svg" alt="" width="112">

# accela

**One window for all your shells. Fast, light, and good to look at.**

A GPU terminal for Linux and Windows with its own VT core, tabs in a sidebar, and every
command marked with how it went.

[![ci](https://github.com/enrell/accela/actions/workflows/ci.yml/badge.svg)](https://github.com/enrell/accela/actions/workflows/ci.yml)
[![release](https://github.com/enrell/accela/actions/workflows/release.yml/badge.svg)](https://github.com/enrell/accela/actions/workflows/release.yml)
[![license: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![platform: Linux and Windows](https://img.shields.io/badge/platform-Linux%20·%20Windows-informational)
![rust](https://img.shields.io/badge/rust-2024%20edition-orange)

<img src="assets/screenshot.png" alt="accela: a sidebar with grouped tabs next to split panes" width="920">

</div>

## What you get

- **A sidebar instead of a tab strip.** Each tab shows what is running, where, on which git
  branch, how far along it is and, if you were elsewhere, whether it worked. Group tabs, color
  them, drag them around, drop one on a pane to split. Collapse the sidebar to icons, or hide it.
- **Commands, not just text.** Shell integration turns itself on for bash, zsh, fish,
  PowerShell and cmd. Every prompt gets a mark (failed? how long?), the command stays pinned
  while you scroll its output, one key copies that output, another jumps between commands.
- **Everything from the keyboard.** A command palette for every action, tab and recent folder;
  one-letter hints to open or copy any link, path or hash on screen; type in every pane at once.
- **34 themes** with live preview, each styling the whole window, following the system's light
  and dark mode if you want. Settings have a screen, and the file it edits stays yours.
- **It picks up where you left off.** Tabs, groups, splits and folders come back. Running
  `accela` again adds a tab to the window you already have.
- **Light.** 0 wakeups per second when idle, one small binary, nothing in the background, no
  account, no telemetry, no network.
- **Compatible.** The whole `xterm-256color` terminfo entry, checked capability by capability,
  plus kitty keyboard and graphics, sixel, synchronized output and hyperlinks.
- **Careful.** Nothing a program prints can turn into a command or leak your data.

The same on both systems: the Windows version isn't a port of some of it, it's the same
program with the same tests.

## Install

### Windows

Windows 10 1809 or later, x64 or ARM64. From the [latest release](https://github.com/enrell/accela/releases/latest):

- `accela-v*-setup.exe` installs for your user, without administrator rights: Start Menu,
  "Open in accela" in the folder menu, and `accela` in PATH.
- `accela-v*-windows-msvc.zip` is portable: unpack and run `accela.exe`. `install.ps1` inside
  does what the installer does.

Both bring Microsoft's current console host (`conpty.dll`, `OpenConsole.exe`), so images,
colors and keys work the same on every Windows version. The binaries aren't signed with a paid
certificate, so SmartScreen may ask the first time; verify them as shown below.

### Linux

x86_64 and ARM64, Wayland and X11.

```sh
sudo apt install ./accela_*_amd64.deb            # Debian, Ubuntu
```

```sh
tar -xzf accela-v*-x86_64-unknown-linux-gnu.tar.gz
accela-v*/install.sh                             # any distribution, into ~/.local
```

### Verify a download

```sh
sha256sum -c SHA256SUMS --ignore-missing
gh attestation verify accela-v*-setup.exe --repo enrell/accela
```

### From source

You need Rust (`rustup` picks the version pinned in `rust-toolchain.toml`). On Windows, also the
Visual Studio Build Tools with the C++ workload. On Debian or Ubuntu:

```sh
sudo apt install pkg-config libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev \
    libx11-xcb-dev libxcb1-dev libfontconfig1-dev libfreetype-dev libvulkan-dev
```

```sh
git clone https://github.com/enrell/accela && cd accela
scripts/install.sh          # Linux
scripts\install.ps1         # Windows
```

## Use

`Ctrl+Shift+P` finds everything. The rest is for your fingers:

| Shortcut | Action |
|---|---|
| Ctrl+Shift+P | command palette |
| Ctrl+Shift+A | go to a tab or a recent folder |
| Ctrl+Shift+T | new tab here (Ctrl+Shift+Alt+T picks the shell) |
| Alt+1 … Alt+8, Alt+9 | jump to a tab, to the last one (hold Alt to see the numbers) |
| Ctrl+Tab, Ctrl+Shift+Tab | next, previous tab |
| Ctrl+Shift+D / Ctrl+Shift+E | split right / down |
| Ctrl+Shift+H/J/K/L | focus the pane to the left / below / above / right (with Alt: resize) |
| Ctrl+Shift+Enter | maximize the pane, and back |
| Ctrl+Shift+W / Ctrl+Shift+Z | close the pane / reopen the last closed tab |
| Ctrl+Shift+B | sidebar: full or icons only (with Alt: hide) |
| Ctrl+Shift+G / Ctrl+Shift+R | group the tab / rename it |
| Ctrl+Shift+↑ / ↓ | jump between commands |
| Ctrl+Shift+Y | copy the last command's output |
| Ctrl+Shift+O | hints: a letter for every link, path, hash and address on screen |
| Ctrl+Shift+F | find in the scrollback |
| Ctrl+Shift+C / Ctrl+Shift+V | copy / paste (on Windows also Ctrl+C with a selection, and Ctrl+V) |
| Ctrl+Shift+I | type in every pane of the tab |
| Ctrl+, | settings |
| Ctrl+click | open a link |

Double click selects a word, triple a line, Alt+drag a block. Shift selects even when the
program has captured the mouse. Right click has the rest.

```sh
accela                          # a window, or a tab in the one you have
accela ~/projects               # there
accela -d ~/projects -e htop    # one program instead of a shell
accela -p fish --window         # another shell, in a new window
```

## Configure

Settings (`Ctrl+,`) edits `~/.config/accela/config`, or `%APPDATA%\accela\config` on Windows.
Change it by hand if you prefer: it applies when saved, and mistakes are reported in the window
and ignored. `accela --default-config` prints every option with its default.

```ini
theme = light:github-light, dark:tokyo-night    # accela --list-themes
font_family = JetBrains Mono
font_size = 14
opacity = 0.95
sidebar = rail                                  # expanded, rail, hidden
notify_after = 30                               # seconds; tells you when long commands end
background = #101014                            # over the theme; also color0 … color255

# bind = <keys> <action>  |  <keys> none (gives the keys back to programs)  |  clear
bind = alt+t new_tab                            # accela --list-actions
bind = ctrl+shift+w none

# More entries for the new-tab menu
profile = Python: python3 -q
```

On Linux `gpu` chooses between the GPUs of a hybrid laptop (`auto` is the integrated one), and
so it does on Windows.

### Shell integration

Nothing to install: accela starts your shell with it, after your own startup files and without
changing them. It adds no processes and well under a millisecond to a prompt. `shell_integration
= false` turns it off. Shells that already announce their prompts (Nushell, fish 4, or your own
setup with OSC 133) are left alone. Over SSH, use the shell's own support for OSC 133.

## Compatibility

accela announces `TERM=xterm-256color`, `COLORTERM=truecolor` and `TERM_PROGRAM=accela`, and
honours that entry in full. A test reads the installed terminfo and checks **all** 104 output
capabilities (exact effect), all 159 key capabilities (byte for byte, including the whole
keypad in application mode) and the 26 line-drawing characters (`acsc`), with no exceptions.

| Area | Support |
|---|---|
| Base | VT100/VT220/xterm: cursor movement, editing (ICH/DCH/IL/DL/ECH/REP), scroll region, **left/right margins (DECLRMM/DECSLRM)**, origin mode, tabs, DEC charsets (G0–G3, SO/SI, SS2/SS3), DECALN, RIS/DECSTR |
| Text | UTF-8, wide characters (CJK, emoji), combining marks and ZWJ, reflow on resize, box drawing and block elements drawn as geometry so lines always connect |
| Style | full SGR: 16/256/truecolor (`;` and `:` forms), bold, dim, italic, single/double/curly/dotted/dashed underline with colour (SGR 58), strikethrough, overline, inverse, hidden, reverse video |
| Screens | 47 / 1047 / 1048 / 1049, bounded scrollback |
| Keyboard | legacy xterm (modifiers, application cursor/keypad, full keypad in application mode), **kitty keyboard protocol** (every flag, per-screen stack), IME/compose |
| Mouse | 9 / 1000 / 1002 / 1003 with X10, UTF-8 (1005), SGR (1006), urxvt (1015) and SGR-pixels (1016) encodings; alternate scroll (1007) |
| Modern modes | bracketed paste (2004), **synchronized output** (2026, with a timeout), focus events (1004), light/dark theme reports (996 / 2031) |
| Queries | DA1/DA2/DA3, XTVERSION, DSR/CPR, DECRQM, DECRQSS, XTGETTCAP, XTWINOPS 14/16/18, XTSMGRAPHICS, colours via OSC 4/10/11/12 (answers with the terminator the question used) |
| OSC | title (0/2) and title stack (22/23), cwd (7), hyperlinks (8), notifications (9 / 777), clipboard (52, write only), shell integration (133), resets 104/110/111/112 |
| Images | **kitty graphics** (RGB/RGBA/PNG, chunked transfer, `a=t/T/p/q/d`, z-index, `C=1`, anchored to the text through scrolling and reflow) and **sixel** (raster attributes, RGB and HLS colours) |
| Cursor | block/bar/underline, blinking (DECSCUSR), hollow outline when unfocused |

Tested end to end with bash/readline, fish, vim, neovim, less, htop, btop, nano, Python
curses, git with a pager, and tput.

<details>
<summary><b>Programs that pick features by terminal name</b></summary>

Some programs don't ask the terminal what it supports. They look `TERM_PROGRAM` up in a list
of names they know and switch everything else off for names they don't, such as `accela`.
grok, for example, sends images and uses the kitty keyboard only for kitty, Ghostty, WezTerm
and iTerm2. Measured with the real program: as `accela` it sends 0 image commands; presented
as `kitty` it sends the image and accela draws it.

The fix that doesn't lie to every other program is to present accela as kitty to that one
program, and only inside accela (fish):

```fish
# ~/.config/fish/functions/grok.fish
function grok --wraps grok
    if test "$TERM_PROGRAM" = accela
        TERM_PROGRAM=kitty command grok $argv
    else
        command grok $argv
    end
end
```

</details>

## Security

Nothing a program writes to the screen can become a command or leak data.

- **No echo of program-controlled data.** CSI 21 t (report the title) and reading the
  clipboard through OSC 52 are refused: both are classic injection and exfiltration vectors.
- **Pasting is safe.** Control characters are stripped, so pasted text can't close bracketed
  paste (`ESC[201~`) or run escape sequences.
- **Images are in-band only.** Transfer by file, temporary file or shared memory (`t=f/t/s`)
  is refused, so a program (a remote one included) can't make the terminal read local files.
- **Links.** Only `http(s)`, `file`, `mailto` and `ftp` are opened, and only on Ctrl+click.
- **Memory limits** on everything a program controls: screen size, title, stacks, hyperlinks,
  DCS/APC strings, images (64 MiB each, 256 MiB in total, oldest evicted first), sixel (about
  4K) and repeat counts. `cat /dev/urandom` does not take the terminal down.
- **Titles and notifications** have control characters removed and a bounded length.
  `notify-send` is called without a shell.
- **PTY.** Every fd is `O_CLOEXEC` and the child closes everything above 2 before `exec`; the
  signal mask and dispositions are reset; only async-signal-safe calls run after `fork` (the
  environment and `PATH` are resolved beforehand). On close: SIGHUP, then SIGKILL after a
  grace period, and the child is reaped (no zombies).

Found a problem? Please open a private security advisory on GitHub rather than a public issue.

## Performance

Measured on the real app (release build, 933×1000 window, hybrid Intel + NVIDIA laptop).

| Situation | Memory (RSS / anonymous) | CPU |
|---|---|---|
| Idle | **45 MB / 21 MB** | 0%, 0 wakeups/s (cursor not blinking) |
| Full scrollback (10k lines) | 55 MB / 30 MB | — |
| After 21 MB of output | 63 MB / 38 MB, stable across runs | back to ~0 |

All three rendering paths were checked on the same machine and draw identically:

| Renderer | RSS (anonymous) | Idle CPU | Driver loaded |
|---|---|---|---|
| Integrated (Intel; the default on hybrids) | **48 MB (21)** | 0 | `libvulkan_intel` |
| Discrete (`gpu = discrete`) | 323 MB (104) | 0.6% | NVIDIA |
| No GPU (lavapipe, on the CPU) | 133 MB (42) | 0 | `libvulkan_lvp` |

Core throughput (`cargo run --release -p accela-vt --example bench`; 200×50, 10k scrollback):

| Workload | Throughput |
|---|---|
| ASCII | ~460 MB/s |
| short lines (`seq`) | ~170 MB/s |
| coloured logs (256 colours + truecolor) | ~220 MB/s |
| mixed Unicode (CJK, emoji, combining) | ~110 MB/s |
| full-screen redraw (vim/htop style) | ~950 MB/s |

The real ceiling is the kernel: the Linux tty layer hands over about 38 bytes per read on
average, and output tops out near 30 MB/s with no terminal at all
(`cargo run --release -p accela-e2e --example pty_throughput`). The app reaches **~24 MB/s,
about 80% of that ceiling**, with `seq` or `cat`.

<details>
<summary><b>What keeps it light</b></summary>

- **GPU.** Only the Vulkan drivers for GPUs that are present get loaded. On hybrid laptops the
  terminal uses the integrated GPU and doesn't wake the discrete one: that alone took idle
  memory from 150 MB to 45 MB. `gpu = discrete` (or `any`) changes it, and a
  `VK_LOADER_DRIVERS_SELECT` you set yourself always wins. The variable accela sets for itself
  is **not** passed to the shell, so programs started in it see the original environment.
- **Rows.** Each row remembers how far it has been written. Clearing or trimming a row touches
  only that span (7 cells for `seq`, not 200). On scroll the screen row is reused and the
  history gets a copy of the exact size.
- **PTY reads.** A dedicated thread drains everything already available into one batch (up to
  256 KB) instead of waking the interface hundreds of thousands of times. The channel is
  bounded, so a slow interface applies backpressure to the program instead of piling up
  memory. Writes have their own thread too, so a large paste doesn't freeze the window.
- **Drawing.** The screen is redrawn only when there is new output. Synchronized output holds
  the frame until the update ends. The blink timer runs only while focused. Text is batched
  by style and trailing spaces aren't drawn.
- **An idle window stays asleep.** Upstream GPUI asks the compositor for a frame callback on
  every frame, waking the main thread about 60 times a second forever. A small patch
  ([`third_party/gpui/ACCELA_PATCH.md`](third_party/gpui/ACCELA_PATCH.md), with the diff)
  requests frames only when something needs drawing: at rest, **0 wakeups/s**
  (`scripts/idle-wakeups.sh`).

</details>

## Architecture

```
crates/
  accela-vt    emulator: VT parser, screen, protocols, keyboard, mouse, selection, images   (unicode-width only)
  accela-pty   hardened PTY on top of libc                                                 (libc only)
  accela       GPUI app: tabs, splits, search, rendering, events, IME, clipboard, config
  accela-e2e   harness: real programs (vim, nvim, htop, less…) running on accela-pty + accela-vt
third_party/
  gpui         vendored GPUI 0.2.2 with the idle-frame patch
  xattr        vendored with a one-line libc fix
```

The core has no GUI and does no I/O: bytes in, grid out. That is what makes it possible to
test and fuzz it in milliseconds.

## Tests

```sh
scripts/check.sh                            # the gate: fmt + clippy (-D warnings) + every test
ACCELA_FUZZ_CASES=20000 scripts/check.sh    # plus deep fuzzing (~6M operations)
scripts/coverage.sh [--html]                # coverage of the core crates
```

No test sleeps. Each one waits for a condition (text on screen, EOF, a mode being set) with a
timeout, so the suite is deterministic.

| Layer | Where | What it guarantees |
|---|---|---|
| Unit | `src/*` (`#[cfg(test)]`) | parser, cells, colours, base64, keyboard, mouse, selection, URLs, search, images, config, frame building, box drawing, scrollbar, split tree, bindings, CLI |
| Conformance | `accela-vt/tests/screen.rs` | VT/xterm behaviour of each sequence (cursor, editing, scrolling, wrapping, margins, charsets, screens) |
| Terminfo contract | `accela-vt/tests/terminfo.rs` | every `xterm-256color` capability; a new unclassified capability fails the test |
| Protocols and security | `accela-vt/tests/protocols.rs` | exact replies to queries, and refusal of what is dangerous |
| Reflow | `accela-vt/tests/reflow.rs` | resizing loses no text, cursor position, wide or combining characters, or marks |
| Images | `accela-vt/tests/graphics.rs` | placement, scrolling, reflow, clearing and limits |
| Fuzz | `accela-vt/tests/fuzz.rs` | random streams (fixed seed, reproducible) plus every byte after every parser state, checking structural invariants at each step |
| PTY | `accela-pty/tests/pty.rs` | real processes: output, status, signals, size, environment, fd leaks, signal mask, Ctrl+C, cleanup |
| Interface (headless) | `accela/src/workspace.rs` (`gui_tests`) | the real `Workspace` with real terminals and shells, driven by keys through GPUI's normal dispatch with no window or GPU |
| End to end | `accela-e2e/tests/apps.rs` | real programs render and respond; skipped when a program isn't installed |

Today: **248 tests in about 2 s** once compiled, and **93% line coverage** in the core (parser
97%). The fuzzer has already caught 5 real bugs (orphaned wide characters in edge cases)
before they reached anyone.

## Releases

Pushing a `vX.Y.Z` tag that matches the version in `Cargo.toml` runs
[`release.yml`](.github/workflows/release.yml): it runs the full test gate, builds x86_64 and
aarch64 binaries with locked dependencies, and publishes them with checksums and a signed
provenance attestation. The workflow uses only GitHub's own actions pinned by commit hash,
needs no secrets, and grants write access only to the final publishing job.

## The name

*Accela* is the nanomachine in *Serial Experiments Lain* that speeds up perception.

## License

[MIT](LICENSE). The vendored crates under `third_party/` keep their own licenses (Apache-2.0
for GPUI; MIT or Apache-2.0 for xattr).
