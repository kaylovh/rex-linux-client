# Vendored gpui-cn

This is gpui-cn 0.9.0 (Apache-2.0, https://github.com/prabirshrestha/gpui-cn) as published on
crates.io, minus its Cargo.lock. Its license is in LICENSE-APACHE.

Local changes (each changed file says so at its top):

- `src/terminal/options.rs`: `EngineOptions::with_snapshot` (start from a Ghostty snapshot)
  and `with_source_sized` (the source sets the grid size).
- `src/terminal/core.rs`: `Core::from_snapshot` (keeps the folder the snapshot's terminal reported; the engine publishes it with the first snapshot).
- `src/terminal/engine.rs`: `ByteHandle::route_input` / `InputRoute` (a source can take an
  input instead of having it encoded), `ByteSink::set_grid` (a grid change in stream order), and
  the engine changes behind them.
- `src/terminal/mod.rs`: re-exports `InputRoute`.
- Scrollback search: `Core::search` / `search_busy` over ghostty-vt's `Search` (bounded work per
  frame, needle kept across parking) in `core.rs`; `SearchFrame`, `SearchHighlight`,
  `SearchRequest` and `TerminalFrame.search` in `frame.rs`; a `search` mailbox command in
  `engine.rs` and `FrameHandle::search` in `source.rs` (never routed to the byte source);
  `TerminalState::search`, `search_step`, `search_info` in `state.rs`; highlights drawn in
  `element.rs`.
- `src/dialog.rs`: `Dialog::top` is public (the palette rests near the top like `CommandDialog`).
- `src/tabs.rs`: `Tabs::pill` (rounded tabs, no outline, shoulders, separators or hairline; the
  selected one has a stronger fill, a medium label and a line in the ring color under it).
- `src/root.rs`: `RootLayer::decorate` paints no background when the window draws its own decorations (it filled the shadow margin, a band round the window).
- `src/tabs.rs`: `Tabs::window_drag` (the empty room after the last control moves the window, double-click zooms, right-click opens the window menu; for a strip heading a client-decorated window).
- `Cargo.toml`: the crate's own tests turn its `test-support` on (tests/input.rs needs it).
- macOS keys: `keys.rs` `set_option_as_alt` (Option is Alt, or types symbols) and
  `set_chord_pending`, a control character is never a key's text; `ime.rs`
  `accepts_text_input` follows them (printable keys there go to the input method first).
- `src/tabs.rs`: the window-drag room's double click follows the system setting on macOS.
- `src/theme/config.rs`, `src/theme/tokens.rs`: `ThemeConfig::floating` (`FloatingColors`) and
  `ThemeConfig::primary`, which win over the derived menu, dialog, tooltip and primary button colors.
- `tests/terminal_rex.rs` (new) and its `[[test]]` entry in `Cargo.toml`; the
  `resolver` line is removed from `Cargo.toml` (the workspace sets it).
