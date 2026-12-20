# Taskbaar

**The missing PowerToy for a Windows 11 taskbar that never runs out of room.**

Taskbaar makes the Windows 11 taskbar scroll. It doesn't replace the taskbar.
Start, pinned apps, the notification area and the clock all stay where they
are. When the buttons no longer fit, the taskbar scrolls instead of shrinking
them or hiding them behind the "…" overflow.

Taskbaar is an independent project. Microsoft PowerToys is a separate project.

- **No button shrinks** and nothing goes into the overflow menu.
- **The mouse wheel scrolls the buttons** anywhere over the taskbar.
- **Running apps come first**, right after Start; pinned-only apps follow.
- **The view stays where you left it.** A newly opened app is brought into
  view, and so is the active window when it changes.
- **Right-click menus and thumbnails open next to the button**, even when the
  taskbar is scrolled.
- Works with a vertical or a horizontal taskbar.

## Run it on Windows

1. Download the portable Windows x64 ZIP from [Releases](https://github.com/fonsecajr/taskbaar/releases).
2. Extract the ZIP and run **install.cmd**. No administrator approval is needed.
3. Scroll the mouse wheel over the taskbar.
4. Click the **T** icon in the notification area to change the settings. It
   may be under the hidden-icons arrow; drag it onto the taskbar to keep it in
   view.

Taskbaar is available at no charge. `install.cmd` copies it to
`%LOCALAPPDATA%\Taskbaar` and has it start at sign-in. `uninstall.cmd` removes
it and gives back the stock taskbar.

## Screenshots

![Taskbaar tray menu](assets/tray-menu.png)

## Settings

The **T** menu has **Wheel speed** (Slow, Medium, Fast), **Running apps
first** (clear it to keep the Windows order), **Follow the active window**,
**Invert the wheel** and **Open config.toml**. A choice changes only its own
line in `%APPDATA%\taskbaar\config.toml` and takes effect at once, without a
restart.

| Key | Default | What it does |
|---|---|---|
| `[taskbar] running_first` | `true` | Running apps right after Start. `false` keeps the Windows order. |
| `[taskbar] follow_active` | `true` | Bring the active window's button into view when the active window changes. |
| `[scroll] speed` | `"medium"` | `"slow"` (1 button per notch, at most one notch every 150 ms), `"medium"` (3 buttons, 80 ms) or `"fast"` (6 buttons, 40 ms). |
| `[scroll] buttons_per_notch` | `3` | Buttons per wheel notch (1 to 20). Overrides the speed. |
| `[scroll] pace_ms` | `80` | Shortest time between two notches, in ms (0 to 1000). Tames smooth-scrolling mice. Overrides the speed. |
| `[scroll] invert` | `false` | Wheel down scrolls toward Start. |
| `[scroll] animation_ms` | `0` | Smooth the move (0 to 2000). `0` jumps. |
| `[log] enabled` | `false` | Write `mod.log` (at once) and `crash.log` (from the next Explorer start). Turn it on to look into a problem, then off again. |

## How it works

Taskbaar is written in Rust. Its mod is a DLL that `taskbaar-watch` loads into
`explorer.exe` through the XAML Diagnostics API, the same path UWPSpy and
Windows Taskbar Styler use.

1. The mod finds the taskbar's `ItemsRepeater` and hooks its layout
   (`TaskbarCollapsibleLayout`) through the vtable.
2. The native layout is measured and arranged as if the taskbar were long
   enough for every button, so it never collapses anything.
3. The mod then places the buttons its own way and shows a window of them the
   size of the space between Start and the notification area.
4. A low-level mouse hook (`WH_MOUSE_LL`) sees the wheel and hands each notch
   over the taskbar to the taskbar's thread. No input is swallowed.
5. The layout keeps every button's bounds and passes them to Explorer for the
   right-click menu and thumbnails. The mod rewrites them with the scrolled
   places. Where they live is read from the layout's own code with exact
   instruction patterns. If a Windows update changes that code, the mod
   leaves the bounds alone and says so in its log.
6. "Running" is read from each button's own running indicator, so it works for
   every app, Store apps included.

## Safety

- **Crash guard.** If `explorer.exe` exits within a minute of an injection
  three times in ten minutes, the watcher turns on safe mode and stops
  injecting until `taskbaar-ctl safe-mode off`.
- **Panics don't take down the shell.** Every entry from Windows is guarded,
  and the mod backs off on its own.
- **Windows updates.** The mod anchors to the taskbar's XAML tree, not to fixed
  addresses. If it doesn't find what it expects, it stays idle and logs why.
- **Logs** are in `%LOCALAPPDATA%\Taskbaar`. `watch.log` is always written;
  `mod.log` and `crash.log` only with `[log] enabled = true`.

## Build from source

Install the Rust MSVC toolchain. Run `cargo test` and `cargo build --release`,
then `target\release\taskbaar-ctl.exe install`. The new build loads when
`explorer.exe` next restarts.

## Preview notes

This preview is unsigned and loads a DLL into `explorer.exe`. It was tested on
one machine: Windows 11 26H2 (build 26300), vertical taskbar on the left, at
125% and 200% scale. The horizontal taskbar uses the same code but hasn't been
tested on a real one. Don't run it together with Windows Taskbar Styler or
TranslucentTB: a process takes one XAML Diagnostics client at a time. Use it in
a trusted test environment.

Developer notes in Portuguese: [docs/README.pt-BR.md](docs/README.pt-BR.md).
