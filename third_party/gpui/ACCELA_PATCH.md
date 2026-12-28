# What accela changes in gpui 0.2.2

Every change is marked `accela patch:` in the source, with its reason. To see them all, diff
this directory against the crate published as `gpui 0.2.2` on crates.io. To update gpui, copy
the new release here and go through that list.

## An idle window sleeps

Upstream keeps a loop running at the display's refresh rate for as long as a window exists.
Frames are demand driven instead: `PlatformWindow::frame_waker()` returns a function that asks
for one frame, and `WindowInvalidator` and `Window::on_next_frame` call it. The first frame
after a pause is drawn at once; the ones that follow keep the pace of the display.

- **Wayland**: the frame callback is armed only when a frame was asked for.
- **X11**: the per-window refresh timer is gone. The GPU driver gets a connection of its own,
  because its threads read (and used to swallow) input events that the timer then picked up.
- **Windows**: the vsync thread sleeps until a window needs a frame (`FramePacer`).
- `blocking` is pinned to 1.6.2: the idle threads of 1.7.0 wake up twice per second, forever.

`scripts/idle-wakeups.sh` measures it.

## Windows, built anywhere and running everywhere

- Cross builds (Linux with MinGW) and machines without the SDK have no `fxc.exe`: the HLSL is
  embedded and compiled at startup by `d3dcompiler_47.dll`. With `fxc.exe`, bytecode is embedded
  as upstream does.
- Falls back instead of failing: no DirectComposition, no font sets, no ICU, no comctl32 6, old
  shader compilers (`portable_shaders.rs`). Wine needs all of these; Windows needs some of them on
  stripped-down installations. Losing the GPU device is survived more often.
- `ACCELA_GPU` = `display` (default: the one the primary monitor is plugged into) | `integrated` |
  `discrete` | `any` picks the adapter.
- Tasks run on the Win32 thread pool rather than the WinRT one, and are never dropped.
- Translucent layers blend like on the other platforms.
- DLLs are loaded from the system directory only.

## Keyboard and input methods

- Keypad keys have their own names (`kp_7`, `kp_enter`, `add`…) on every platform, so a terminal
  can send the application-keypad codes.
- **Dead keys** are not characters: "não" on a Brazilian keyboard no longer types "n'ão".
- **AltGr** is recognized from the layout itself instead of a list of 16 languages.
- Alt+key and F10 reach the application; Alt+F4 and Alt+Space still reach Windows.
- Input methods: finished text comes before the start of the next word, canceled compositions
  disappear, the emoji panel works.

## Clipboard

- Windows: a bitmap is read as an image when there is nothing better (Print Screen).

## Title bars

- Window control areas are tested at the position the system asks about, the topmost one wins
  (buttons inside a draggable bar), and focusable content no longer blocks them.
- Windows: the top edge resizes, drags may cross the bar, and `start_window_move`,
  `start_window_resize` and `show_window_menu` work.
- Linux: the window redraws when only its decorations or maximized state change.
- `Window::activate_window_with_token`: a second launch passes its xdg-activation token, so the
  running window may come to the front.

## Text

- Windows: a glyph run without offsets or advances (both optional in DirectWrite) no longer
  reads through a null pointer, which ended the process while truncating text.
- `shape_line` with a forced width puts every character exactly on the grid (upstream counts
  glyphs, tolerates a pixel of error and leaves the line's width wrong).
- Truncated text gets its "…" (upstream reused a measurement made without a width).
- Embedded fonts are read from the executable instead of being copied to the heap, and an icon
  font without letters isn't deleted from the font database.
