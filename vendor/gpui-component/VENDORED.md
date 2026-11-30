# Vendored gpui-component

This is gpui-component 0.8.1 (Apache-2.0) as published on crates.io, minus its tests and
Cargo.lock. Its license is in LICENSE-APACHE. The workspace's `[patch.crates-io]` puts it in
place of the published crate, for gpui-kit too; take it out together with an upgrade.

Local changes:

- `src/window_border.rs`: the shadow of a client-decorated window is drawn in the margin only
  (`shadow_strips`), not under the content, which it darkened when the window is see-through;
  no fixed grey 1px border round the frame.
- `src/lib.rs`: exports `shadow_strips` (tested in `crates/app/src/chrome.rs`).
- `Cargo.toml`: no `[[test]]`.
