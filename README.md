# Bloop

A fast, lightweight emoji picker for Wayland, written in Rust (GTK4 + layer-shell).

Bloop runs as one resident process with the window already built, so a keybind opens it instantly instead of launching an app each time. Pick an emoji and Bloop copies it and pastes it into the window you came from.

## Requirements

- A Wayland compositor that supports **layer-shell**: Hyprland, Sway, river, niri, KDE Plasma, etc.
- **Not supported:** GNOME (no layer-shell) and X11.
- Auto-paste uses `wtype`, which works on wlroots-style compositors. Elsewhere, copying still works but you'll have to press Ctrl+V yourself.
- Rust **1.85 or newer** (edition 2024). If your distro's `rustc` is older, install [rustup](https://rustup.rs) instead.

## Install

### 1. Dependencies

Package names vary by distro and release, so treat these as a starting point.

**Arch**
```
sudo pacman -S --needed base-devel pkgconf rust gtk4 gtk4-layer-shell wl-clipboard wtype noto-fonts-emoji
```

**Debian / Ubuntu**
```
sudo apt install build-essential pkg-config cargo libgtk-4-dev libgtk4-layer-shell-dev wl-clipboard wtype fonts-noto-color-emoji
```

**Fedora**
```
sudo dnf install gcc make pkgconf-pkg-config cargo gtk4-devel gtk4-layer-shell-devel wl-clipboard wtype google-noto-color-emoji-fonts
```

If your distro doesn't package `gtk4-layer-shell`, you'll need to build it from [its repository](https://github.com/wmww/gtk4-layer-shell) first.

### 2. Build and install

```
git clone https://github.com/0-Fishy-0/bloop
cd bloop
make
sudo make install
```

For an install without sudo:

```
make install PREFIX=$HOME/.local
```

This puts `bloop` and `bloopctl` in `$PREFIX/bin` (default `/usr/local/bin`). If you use `~/.local`, make sure `~/.local/bin` is on the PATH your compositor starts with, or use absolute paths in the config lines below.

To remove it: `sudo make uninstall` (or `make uninstall PREFIX=$HOME/.local`).

## Setup

Bloop needs two lines in your compositor config: one to start it at login, one keybind to toggle it. Use `bloopctl toggle` for the keybind. It's a tiny client that talks to the running process in about 1ms.

**Hyprland (.conf syntax)**
```
exec-once = bloop start
bind = SUPER, period, exec, bloopctl toggle
```
**Hyprland (lua syntax)**
```
hl.exec_cmd("bloop start")
hl.bind("SUPER + period", hl.dsp.exec_cmd("bloopctl toggle"))
```

**Sway**
```
exec bloop start
bindsym $mod+period exec bloopctl toggle
```

Other compositors: run `bloop start` at login and bind a key to `bloopctl toggle`.

## Commands

| Command | What it does |
|---|---|
| `bloop start` | Start the background process (does nothing if already running) |
| `bloopctl toggle` | Show or hide the picker |
| `bloop stop` | Quit Bloop |
| `bloop` | Run in the foreground (shows errors, useful for debugging) |

## Using it

| Key | Action |
|---|---|
| Type | Search emojis by name |
| Arrow keys | Move through results (Down from search enters the grid) |
| Enter | Paste the selected emoji and close |
| Shift+Enter | Add the selected emoji to the collection strip (max 100) |
| Enter (strip not empty) | Paste the whole strip |
| Backspace (empty search) | Remove the last emoji from the strip |
| Alt+Left / Alt+Right | Switch category |
| Ctrl+, | Open settings |
| Esc | Close (or leave settings) |

You can also click categories, emojis and strip items. The last 30 pasted emojis show up under the Recent tab.

## Settings

Press Ctrl+, to change the skin tone and theme or clear your recents. Changes apply instantly.

Settings are saved to `~/.config/bloop/config.toml`, which you can also edit by hand. It's re-read every time the picker opens, so no restart is needed.

```toml
skin_tone = "default" # default, light, medium-light, medium, medium-dark, dark
theme = "dark" # dark, light, or the name of a file in ~/.config/bloop/themes/
```

### Themes

Built-in themes are `dark` and `light`. They're copied to `~/.config/bloop/themes/` on first run as examples. To make your own, add `~/.config/bloop/themes/<name>.toml`:

```toml
bg = "#1c1c1f"
surface = "#28282c"
surface-hover = "#343439"
border = "#3b3b41"
fg = "#e6e6e9"
fg-muted = "#8e8e96"
accent = "#5b9dff"
accent-fg = "#0f1115"
radius-lg = "16px"
radius-md = "10px"
radius-sm = "8px"
```

Values must be strings. Any key you leave out falls back to the default dark color.

> [!TIP]
> For more control, put CSS in `~/.config/bloop/style.css`. It loads last and overrides everything else.

## Troubleshooting

- **Nothing happens on the keybind:** make sure Bloop is running (`bloop start`) and that `bloopctl` is on the PATH your compositor sees.
- **Settings or theme seem ignored:** a broken `config.toml` or theme silently falls back to defaults. Run `bloop` in a terminal (after `bloop stop`) to see the error.
- **Empty boxes instead of some emojis:** they're newer than your installed emoji font. Update the font.
- **Pastes into terminals don't work:** Bloop sends Ctrl+V, but most terminals use Ctrl+Shift+V. The emoji is still on your clipboard, so paste it manually.
- **Theme edits do nothing after updating Bloop:** your copies in `~/.config/bloop/themes/` override the built-ins. Delete them to get the new defaults.

## License

MIT, see [LICENSE](LICENSE).
