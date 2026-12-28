<img src="assets/logo.svg" width="96" alt="">

# openquartzcomp

A Wayland compositor and desktop shell in Rust, built on Smithay, with the look
and workflow of macOS Sequoia. The menu bar, dock and panels are drawn by the
compositor itself.

It runs as a login session, or as a window inside another session. It is young,
keep another session installed.

## Install

```sh
sh install.sh          # build and install
sh install.sh --deps   # same, with the packages below (Arch Linux)
```

Then log out and pick **openquartzcomp** in ly, SDDM or any login manager that
reads `/usr/share/wayland-sessions`. `sh install.sh --uninstall` removes it.

The log of the session is `~/.local/state/openquartzcomp/session.log`. If the
screen stays black, Ctrl Alt F3 opens a terminal.

Building needs Rust, libinput, libseat, libudev, libgbm and libxkbcommon, and a
GLES 3 driver to run. Without GLES 3 there is no blur and translucent surfaces
turn opaque. The rest is optional:

| Tool | Used for |
| --- | --- |
| `xwayland-satellite`, `Xwayland` | X11 apps |
| `swaylock` | Lock screen, any ext-session-lock client works |
| `grim`, `slurp`, `wl-copy` | Screenshots |
| `xdg-desktop-portal-gtk` | File picker, also used to add wallpapers |
| `xdg-desktop-portal-wlr` | Screen sharing |
| `wpctl`, `pactl` | Volume |
| `brightnessctl` | Brightness |
| `nmcli` | Wi-Fi |
| `rfkill` | Bluetooth |

## Try it in a window

```sh
cargo run -- --command-key alt --run ghostty
```

`--command-key alt` helps when the host compositor already uses Super. Apps that
keep a single instance (browsers, some terminals) may open on the host if they
are already running there. Pointer speed, tap to click, idle and power stay with
the host. Volume, brightness, Wi-Fi and Bluetooth act on the real machine.

## Font and icons

Install the Inter font, it is the closest free match to San Francisco. If SF Pro
is installed it is used instead. Apps keep the icons they ship with. Both can be
changed in the config file.

## Window frames

Every window gets the same titlebar, borders and shadow, even when the app asks
to draw its own. Apps with a toolbar built into their frame keep that toolbar
below ours.

## Shortcuts

Command is Super by default.

| Keys | Action |
| --- | --- |
| Command Space | Search apps |
| Command Tab | Switch app |
| Command + key above Tab | Next window of the app |
| Ctrl Up, F3 | Mission Control |
| Ctrl Command Left, Right | Previous, next desktop |
| Ctrl Shift Command Left, Right | Same, and take the window along |
| Shift Command Left, Right | Left half, right half |
| Shift Command Up, Down | Fill the screen, restore the size |
| Command W, Q | Close window, quit app |
| Command M, H | Minimize window, hide app |
| Command Shift H | Hide other apps |
| Ctrl Command F | Full screen |
| Command Shift D | Toggle dock hiding |
| Shift Command 3, Print | Screenshot of the screen |
| Shift Command 4, Shift Print | Screenshot of an area |
| Ctrl Command Q | Lock the screen |
| Volume and brightness keys | Change the level and show it on screen |
| Ctrl Command drag | Move a window from anywhere |
| Ctrl Alt F1 to F12 | Other terminals |
| Ctrl Shift Backspace | Log out, or quit in a window |

Screenshots go to the Pictures folder and to the clipboard.

On a trackpad, swipe with three fingers sideways to change desktop, up for
Mission Control and down to leave it.

## Windows and dock

- Drag a window to the left or right edge for a half, to the top to fill.
- Drag an icon to reorder it, drag it away to remove it.
- Drag the separator to resize, hold Shift to move the dock to another edge.
- Right click an icon or the separator for options.
- The dock can hide always, or only when the active window is over its spot
  (Avoid Windows). Push the pointer against the edge to bring it back.

## Configuration

`~/.config/openquartzcomp/config.toml` is written on first run. Most options are
in System Settings. These are only in the file, and read at startup:

| Key | Meaning |
| --- | --- |
| `font`, `icon_theme` | `"auto"` or a name |
| `terminal` | Command for apps that need a terminal |
| `display` | Screen to use, such as `"HDMI-A-1"`, or `"auto"` |
| `spaces` | Number of desktops, 1 to 9 |
| `autostart` | List of commands to run at login |
| `lock.command` | Lock screen |

## Not there yet

- One display at a time. The built-in one is used unless `display` says so, and
  another takes over when it is unplugged.
- Scale is 1x, 2x or 3x, nothing in between.
- No touch screen, drawing tablet or input method support.
- Networks and Bluetooth devices are added from a terminal.

## Code map

| File | Role |
| --- | --- |
| `state.rs` | Compositor state, window operations, actions |
| `spaces.rs` | Desktops, halves and fill |
| `session.rs`, `bus.rs` | Lock, idle, power, screenshots, notifications |
| `backend.rs`, `tty.rs` | Window or real screen, KMS, input devices |
| `handlers.rs`, `protocols.rs`, `screencopy.rs` | Wayland protocols |
| `input.rs`, `pointer.rs` | Shortcuts, hit testing, drags, gestures |
| `render.rs`, `shaders.rs` | Frame composition, rounded corners, shadows |
| `glass.rs` | Background blur |
| `cursor.rs` | Cursor themes |
| `system.rs` | Sound, brightness, network, battery |
| `theme.rs`, `glyphs.rs` | Colors, metrics, symbols |
| `window.rs` | Decorations and animations |
| `canvas.rs` | CPU drawing and text |
| `shell/` | Menu bar, dock, menus, search, switcher, settings, OSD, banners |
| `menus.rs` | Menu contents |
| `apps.rs`, `wallpaper.rs` | Desktop entries, icons, wallpapers |
| `data/`, `install.sh` | Login session files and installer |

## License

GPL-3.0, see `LICENSE`.

## Credits

Symbols come from [Phosphor Icons](https://phosphoricons.com), MIT License, see
`assets/PHOSPHOR-LICENSE`.
