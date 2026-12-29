<div align="center">

<img src="assets/icon.png" alt="" width="112">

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
- **Agents that outlive the window.** With `keep_running`, closing only hides the window: open
  accela again and everything is as you left it, still running. With `resume_programs`, after a
  real quit or a reboot, `opencode`, `claude`, `codex` and editors are started again (shell
  integration required).
- **Pictures.** opencode and Claude Code show images in the terminal. Over `ssh`, pasting or
  dropping a picture copies it to the other machine and pastes its path there, so an agent on a
  server can take it ([details](#pictures)).
- **Light.** 0 wakeups per second when idle, one small binary, no account, no telemetry. The only
  network use of its own is looking for new releases, which you can [turn off](#updates).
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
- `accela-v*-windows-msvc.zip` is portable: unpack and run `accela.exe`. `install.cmd` inside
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

If accela ever crashes, the reason is in `crash.log`, in `~/.local/state/accela` or
`%LOCALAPPDATA%\accela`.

`gpu` chooses between the GPUs of a computer with two. On Linux `auto` is the integrated one; on
Windows it is the one the main monitor is plugged into, because drawing on the other means copying
every frame between them. `gpu = discrete` picks the fast one.

### Shell integration

Nothing to install: accela starts your shell with it, after your own startup files and without
changing them. It adds no processes and well under a millisecond to a prompt. `shell_integration
= false` turns it off. Shells that already announce their prompts (Nushell, fish 4, or your own
setup with OSC 133) are left alone. Over SSH, use the shell's own support for OSC 133.

## Tray and updates

On Windows accela has an icon by the clock: a click brings the window back, a right click offers
updates and Quit. With `keep_running = true`, closing the window leaves accela there with its
programs running. `tray = false` takes the icon away.

### Updates

accela asks GitHub for the latest release shortly after starting and every six hours. A copy
installed by the Windows installer downloads it, checks its SHA-256 against the one GitHub
publishes, and installs it silently when you quit, so nothing running is interrupted. **Restart to
update** (tray menu or command palette) does it at once. Other copies (the zip, Linux packages,
your own builds) are only told that a new version is out. `auto_update = false` stops the checks
and the installing; **Check for updates** still works when you ask.

## Pictures

**Showing them.** Programs that ask whether the terminal has kitty graphics get a yes.

- **opencode** keeps previews off until told otherwise, in `~/.config/opencode/cli.json` of the
  machine it runs on:

  ```json
  { "prompt": { "image_preview": true }, "session": { "image_preview": true } }
  ```

- **Claude Code** shows thumbnails in fullscreen mode (`/tui fullscreen`), but only in terminals
  it knows by name. accela sets `CLAUDE_CODE_FORCE_TERMINAL_IMAGES=1` for what it starts, unless
  you set it yourself. Environment variables don't cross an `ssh`: export it on the server too. An
  old tmux, or one with `allow-passthrough` off, can't show them; set it to `0` there.

**Pasting them.** With a picture in the clipboard (a screenshot, say), Ctrl+V on Windows tells
opencode and Claude Code to take it from there. From inside WSL the program can't be seen, and
gets an empty paste.

**Sending them over ssh.** A program on a server can't see your clipboard. When the pane is
running `ssh` and what's in the clipboard is a picture, or a picture file, accela copies it to a
new file under `/tmp` over there and pastes the path, which opencode and Claude Code turn into an
attachment. Dropping files does the same.

- It opens a second connection with the options of the first and never asks for anything, so it
  needs a key, an agent or a shared connection (`ControlPath`). If it can't get in, it says why.
- The other machine needs `sh`, `mktemp` and `cat`. The files are left for the system to clean up.
- Pictures up to 20 MB. From an `ssh` inside another `ssh`, they reach the first machine only.
  An `ssh` started inside WSL can't be seen from Windows.

## Compatibility

accela announces `TERM=xterm-256color`, `COLORTERM=truecolor` and `TERM_PROGRAM=accela`, and
honours that entry in full. A test reads the installed terminfo and checks **all** 104 output
capabilities (exact effect), all 159 key capabilities (byte for byte, including the whole
keypad in application mode) and the 26 line-drawing characters (`acsc`), with no exceptions.

| Area | Support |
|---|---|
| Base | VT100/VT220/xterm: cursor movement, editing (ICH/DCH/IL/DL/ECH/REP), scroll region, **left/right margins (DECLRMM/DECSLRM)**, origin mode, tabs, DEC charsets (G0–G3, SO/SI, SS2/SS3), DECALN, RIS/DECSTR |
| Text | UTF-8, wide characters (CJK), whole emoji sequences in one cell pair (mode 2027), combining marks, reflow on resize; box drawing, blocks, sextants, braille and Powerline separators drawn as geometry so lines always connect; Nerd Font icons built in |
| Style | full SGR: 16/256/truecolor (`;` and `:` forms), bold, dim, italic, single/double/curly/dotted/dashed underline with colour (SGR 58), strikethrough, overline, inverse, hidden, reverse video |
| Screens | 47 / 1047 / 1048 / 1049, bounded scrollback |
| Keyboard | legacy xterm (modifiers, application cursor/keypad, full keypad in application mode), **kitty keyboard protocol** (every flag, per-screen stack), modifyOtherKeys, win32-input-mode (9001, for ConPTY), IME, dead keys and compose |
| Mouse | 9 / 1000 / 1002 / 1003 with X10, UTF-8 (1005), SGR (1006), urxvt (1015) and SGR-pixels (1016) encodings; alternate scroll (1007) |
| Modern modes | bracketed paste (2004), **synchronized output** (2026, with a timeout), focus events (1004), light/dark theme reports (996 / 2031), in-band resize (2048) |
| Queries | DA1/DA2/DA3, XTVERSION, DSR/CPR, DECRQM, DECRQSS, XTGETTCAP, XTWINOPS 14/16/18, XTSMGRAPHICS, colours via OSC 4/10/11/12 (answers with the terminator the question used) |
| OSC | title (0/2) and title stack (22/23), cwd (7, 9;9), hyperlinks (8), notifications (9 / 777), progress (9;4), clipboard (52, write only), shell integration (133, and VS Code's 633), resets 104/110/111/112 |
| Images | **kitty graphics**, which is also what Ghostty and WezTerm speak (RGB/RGBA/PNG, zlib, chunked transfer, image numbers, `a=t/T/p/q/d` with every kind of deletion, feature queries, cropping, scaling, offsets, z-index, `C=1`, **Unicode placeholders**, anchored to the text through scrolling, scroll regions and reflow; no animations, relative placements or reading of local files) and **sixel** (raster attributes, RGB and HLS colours) |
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
- **Links.** Only `http(s)`, `file`, `mailto` and `ftp` are opened, only when you ask, and the
  real target is shown first: a link's text can say anything.
- **Commands stay yours.** Any program can claim that an earlier command was something else, so
  "Type it again" puts the text on your prompt and leaves Enter to you. Pasting several lines
  into a program that would run them one by one asks first.
- **Memory limits** on everything a program controls: screen size, title, stacks, hyperlinks,
  DCS/APC strings, images (64 MiB each, 256 MiB in total, oldest evicted first), sixel (about
  4K) and repeat counts. `cat /dev/urandom` does not take the terminal down.
- **Pictures go to another machine only when you paste or drop them** in a pane whose foreground
  program is `ssh`, and only to where that `ssh` went, in a directory only you can read.
- **Titles and notifications** have control characters removed and a bounded length.
  `notify-send` is called without a shell.
- **PTY.** Every fd is `O_CLOEXEC` and the child closes everything above 2 before `exec`; the
  signal mask and dispositions are reset; only async-signal-safe calls run after `fork` (the
  environment and `PATH` are resolved beforehand). On close: SIGHUP, then SIGKILL after a
  grace period, and the child is reaped (no zombies).
- **Windows.** The child gets no handle it shouldn't; programs are looked up in `PATH` and never
  in the current directory; arguments for batch files are escaped or refused; DLLs load only
  from the system directory, or from accela's own.
- **Single instance.** Later launches talk to the running one over a socket (or named pipe) that
  only your user can reach, with the peer's identity checked and every message bounded.

Found a problem? Please open a private security advisory on GitHub rather than a public issue.

## Performance

Idle, a window costs nothing: **0 wakeups per second** summed over every thread, on Wayland and
X11 (`scripts/idle-wakeups.sh`; with a blinking cursor, two redraws per second while focused).

Output runs at the speed of the kernel. `cat` of a 50 MB colored log, 0.2.0 in a virtual machine
without a GPU:

| | Throughput |
|---|---|
| the PTY alone, no terminal at all | 76 MB/s |
| accela, on screen | **70 MB/s** |

Core only (`cargo run --release -p accela-vt --example bench`; 200×50, 10k scrollback, same
machine):

| Workload | Throughput |
|---|---|
| ASCII | ~290 MB/s |
| short lines (`seq`) | ~160 MB/s |
| coloured logs (256 colours + truecolor) | ~180 MB/s |
| mixed Unicode (CJK, emoji, combining) | ~140 MB/s |
| full-screen redraw (vim/htop style) | ~800 MB/s |

Memory depends mostly on the GPU driver. Measured with 0.1.0 on a hybrid Intel + NVIDIA laptop:

| Renderer | RSS (anonymous) | Idle CPU |
|---|---|---|
| Integrated (the default on hybrids) | **48 MB (21)** | 0 |
| Discrete (`gpu = discrete`) | 323 MB (104) | 0.6% |
| No GPU (lavapipe, on the CPU) | 133 MB (42) | 0 |

0.2.0, with the sidebar and everything else, takes 145 MB (43) on the same software renderer;
the difference in RSS is fonts and icons mapped from the executable, which is 23 MB.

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
- **An idle window stays asleep.** Upstream GPUI wakes up at the display's refresh rate for as
  long as a window exists. The vendored copy
  ([`ACCELA_PATCH.md`](third_party/gpui/ACCELA_PATCH.md)) asks for frames only when something
  needs drawing, on Wayland, X11 and Windows.
- **Nothing polls.** Git branches, running programs and folders are looked up shortly after
  output or input, never on a timer. The config file and the single-instance socket are watched
  by threads that sleep in the kernel.

</details>

## Architecture

```
crates/
  accela-vt    emulator: parser, screen, protocols, keyboard, mouse, command blocks, images   (unicode-width only)
  accela-pty   pseudoterminals: Unix PTYs and Windows ConPTY behind one interface             (libc / windows-sys only)
  accela-sys   the rest of the system: shells and their integration, processes, git, file
               watching, notifications, single instance                                       (libc / windows only)
  accela       GPUI app: sidebar, splits, palette, settings, themes, rendering, session
  accela-e2e   harness: real programs (vim, nvim, htop, less…) running on accela-pty + accela-vt
packaging/     menu entry, installer
third_party/
  gpui         vendored GPUI 0.2.2; what changed and why is in its ACCELA_PATCH.md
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
| Command blocks | `accela-vt/tests/blocks.rs` | blocks stay right through redraws, resizes, `clear`, Ctrl+C and nested shells |
| Reflow | `accela-vt/tests/reflow.rs` | resizing loses no text, cursor position, wide or combining characters, or marks |
| Images | `accela-vt/tests/graphics.rs` | placement, placeholders, scrolling, reflow, clearing and limits |
| Pictures over ssh | `gui_tests.rs` with `ACCELA_TEST_SSH="ssh user@host"` | pasting one against a real server; skipped without it |
| Fuzz | `accela-vt/tests/fuzz.rs` | random streams (fixed seed, reproducible) plus every byte after every parser state, checking structural invariants at each step |
| PTY | `accela-pty/tests/pty.rs` | real processes: output, status, signals, size, environment, fd leaks, signal mask, Ctrl+C, cleanup |
| PTY on both systems | `accela-pty/tests/contract.rs`, `windows.rs` | the same promises on Unix and ConPTY; batch-file injection, handle leaks, lost output |
| Shells | `accela-sys/tests/shells.rs` | bash, zsh, fish, PowerShell and cmd with hostile startup files: exact marks, and nothing else changes |
| System services | `accela-sys/tests/services.rs` | git, processes, watching, single instance against hostile and stalled clients |
| Interface (headless) | `accela/src/gui_tests.rs` | the real `Workspace` with real terminals and shells, driven by keys through GPUI's normal dispatch with no window or GPU |
| End to end | `accela-e2e/tests/` | real programs render and respond; skipped when a program isn't installed |
| Real Windows | `scripts/windows-smoke.ps1`, in CI | the packaged app opens, runs what is typed, takes a second launch, idles and closes |

Today: **559 tests**, in a few seconds once compiled, on Linux and on a real Windows
machine for every push. The fuzzer keeps finding the corner cases first.

## Releases

Pushing a `vX.Y.Z` tag that matches the version in `Cargo.toml` runs
[`release.yml`](.github/workflows/release.yml): it runs the full test gate, builds
x86_64 and aarch64 binaries for Linux and Windows with locked dependencies, packages them (tar.gz,
.deb, .zip, installer), and publishes them with checksums and a signed provenance attestation. The workflow uses only GitHub's own actions pinned by commit hash,
needs no secrets, and grants write access only to the final publishing job.

## The name

*Accela* is the nanomachine in *Serial Experiments Lain* that speeds up perception.

## License

[MIT](LICENSE). The vendored crates under `third_party/` keep their own licenses (Apache-2.0
for GPUI; MIT or Apache-2.0 for xattr), and so do the fonts (JetBrains Mono and Inter: SIL OFL;
Symbols Nerd Font: MIT and others) and icons (Lucide: ISC; Tabler: MIT) in `crates/accela/assets`.
Windows packages include Microsoft's ConPTY (MIT).
