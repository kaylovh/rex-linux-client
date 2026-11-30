# Rexa Desktop

A desktop client for [Rex](https://superlogical.com) on Linux (macOS later): terminals that
survive disconnects and sleep, with a file panel, a small editor and file transfer for the
machines your Rex servers run on.

Alpha: everyday use works, expect rough edges.

## What it does

- **Sessions on every machine** — the sidebar lists sessions per machine (this computer, ssh
  machines from Settings, and the server's own `rex hosts`); tabs and splits come from the
  server, so they are the same in every Rex client. Alt-1…9 jumps to a session, Ctrl-Shift-K
  opens the session switcher (type a new name to create one).
- **Terminals** — libghostty-vt rendering, scrollback search (Ctrl-Shift-F), OSC 52 clipboard,
  tab titles from the running program, a `Ctrl-b` prefix with tmux-like keys.
- **Reconnects on its own** after a network drop or sleep; a stalled server shows as
  "not responding" before the connection is dropped.
- **Files** — a file panel that follows the focused terminal's machine and folder, previews
  (code, Markdown, images), a safe editor for small files, uploads and downloads over SFTP.
- **Command palette** (Ctrl-Shift-P) with submenus; every shortcut, including the prefix key,
  can be changed in Settings → Shortcuts.
- **Looks** — one-piece window with its own title bar, built-in themes (One Dark, Dracula,
  Catppuccin, Tokyo Night, Gruvbox, Nord, GitHub Light, Solarized Light, Basalt Shore…) plus
  your own JSON themes, window opacity and blur behind (KDE). English and Chinese.

## Install

Download `rexa-desktop-<version>-x86_64-linux.tar.gz` from the
[releases](https://github.com/kaylovh/rex-linux-client/releases), then:

    tar xzf rexa-desktop-*-x86_64-linux.tar.gz
    install -Dm755 rexa-desktop-*/rexa-desktop ~/.local/bin/rexa-desktop
    ~/.local/bin/rexa-desktop

On first start it adds a **Rexa Desktop** entry with an icon to your app launcher. You need a
Rex server, on this computer or reachable over ssh. The prebuilt binary needs glibc 2.44 or
newer (e.g. Fedora 45) and libxkbcommon-x11; on other distributions build it yourself.

## Build

Needs Rust (see `rust-toolchain.toml`) and, on Linux, Zig 0.17 for libghostty-vt
(`tools/zig` points at `~/.local/share/zig/0.17.1/zig`; set `ZIG` to use another one), plus
the libxkbcommon-x11 development package.

    cargo build --release

## The earlier terminal client

The full-screen terminal client `rexa` (Zig, v0.1.0 alphas) lives on the
[`tui`](https://github.com/kaylovh/rex-linux-client/tree/tui) branch.

## Credits

- Terminal component adapted from [gpui-cn](https://crates.io/crates/gpui-cn) 0.9.0 (Apache-2.0), see `vendor/gpui-cn/VENDORED.md`.
- [gpui-component](https://crates.io/crates/gpui-component) 0.8.1 (Apache-2.0), one file changed, see `vendor/gpui-component/VENDORED.md`.
- Terminal icons: [Nerd Fonts](https://www.nerdfonts.com) Symbols Only (MIT), `crates/app/assets/fonts/`.
- Basalt Shore theme colours after the T3Code community theme by ultramenid.
