//! The shared look of the settings sheet and the main window: colours from the theme and the
//! building blocks (cards, rows, pills, icon tiles, key chips).

use gpui_kit::assets::IconName;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, SharedString, Styled as _, div, px, rgb};

/// Colors of the sheet, from the window's theme.
pub struct Palette {
    pub sheet: u32,
    pub sidebar: u32,
    pub card: u32,
    pub line: u32,
    pub text: u32,
    pub muted: u32,
    pub accent: u32,
    pub hover: u32,
    pub selected: u32,
    pub error: u32,
    pub success: u32,
    pub warning: u32,
    /// A selected row or tab: the accent, and text readable on it.
    pub selected_bg: u32,
    pub selected_fg: u32,
    /// A row under the pointer.
    pub hover_bg: u32,
    /// A row under the pointer in a menu or a dialog: told apart from the card in every theme.
    pub card_hover: u32,
    /// The session chip's fill, its fill under the pointer and its outline: tinted with the
    /// accent, so it doesn't look like one of the tabs beside it.
    pub chip: u32,
    pub chip_hover: u32,
    pub chip_line: u32,
    /// The ring round the focused pane.
    pub ring: u32,
    /// The one surface the main window's bars, docks and terminals sit on.
    pub chrome: u32,
    /// The thin line between areas of that surface.
    pub hairline: u32,
}

pub fn palette() -> Palette {
    palette_of(&crate::theme::current())
}

/// The palette for theme `th`.
pub fn palette_of(th: &crate::theme::AppTheme) -> Palette {
    let u = th.ui;
    Palette {
        sheet: u.background,
        sidebar: u.panel,
        card: u.elevated,
        line: if th.dark { blend(u.elevated, 0xffffff, 0.07) } else { blend(u.elevated, 0x000000, 0.08) },
        text: u.text,
        muted: u.muted,
        accent: u.accent,
        hover: u.hover,
        selected: u.selected,
        error: u.error,
        success: u.success,
        warning: u.warning,
        selected_bg: u.accent,
        selected_fg: readable_on(u.accent),
        hover_bg: blend(u.background, u.text, 0.06),
        card_hover: blend(u.elevated, u.text, 0.1),
        chip: blend(th.terminal.background, u.accent, 0.22),
        chip_hover: blend(th.terminal.background, u.accent, 0.34),
        chip_line: blend(th.terminal.background, u.accent, 0.6),
        ring: blend(u.background, u.accent, 0.6),
        chrome: th.terminal.background,
        hairline: blend(th.terminal.background, u.text, if th.dark { 0.12 } else { 0.14 }),
    }
}

/// The main window's surface, as see-through as the window opacity setting says.
pub fn chrome_fill() -> gpui_kit::Hsla {
    let mut c: gpui_kit::Hsla = rgb(palette().chrome).into();
    c.a = crate::theme::opacity();
    c
}

/// `a` moved toward `b` by `f` (0..1).
pub fn blend(a: u32, b: u32, f: f32) -> u32 {
    let ch = |c: u32, s: u32| ((c >> s) & 0xff) as f32;
    let mix = |s: u32| ((ch(a, s) + (ch(b, s) - ch(a, s)) * f).round().clamp(0.0, 255.0) as u32) << s;
    mix(16) | mix(8) | mix(0)
}

pub fn tile(icon: IconName, tint: u32, size: f32) -> Div {
    div()
        .flex_none()
        .size(px(size))
        .rounded(px(size * 0.25))
        .bg(rgb(tint))
        .flex()
        .items_center()
        .justify_center()
        .child(gpui_component::Icon::new(icon).size(px(size * 0.6)).text_color(rgb(crate::theme::tile::GLYPH)))
}

pub fn section(title: impl Into<SharedString>) -> Div {
    let p = palette();
    let title = title.into();
    div().pt_6().pb_2().px_1().text_base().font_weight(FontWeight::SEMIBOLD).text_color(rgb(p.text)).when(!title.is_empty(), |d| d.child(title))
}

pub fn card() -> Div {
    let p = palette();
    div().flex().flex_col().rounded_xl().bg(rgb(p.card)).border_1().border_color(rgb(p.line))
}

/// What floats over the window (menus, confirmations): the card with a shadow.
pub fn floating() -> Div {
    let p = palette();
    card().text_color(rgb(p.text)).shadow_lg()
}

pub fn divider() -> Div {
    div().h(px(1.)).mx_4().bg(rgb(palette().line))
}

/// A card row: a title with an optional line under it on the left, `right` on the right.
pub fn row(title: impl Into<SharedString>, subtitle: Option<String>, right: impl IntoElement) -> Div {
    let p = palette();
    div()
        .flex()
        .items_center()
        .gap_4()
        .px_4()
        .py(px(if subtitle.is_some() { 12. } else { 10. }))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_0p5()
                .child(div().text_sm().text_color(rgb(p.text)).child(title.into()))
                .children(subtitle.map(|s| div().text_xs().text_color(rgb(p.muted)).child(s))),
        )
        .child(div().flex_none().flex().items_center().gap_2().child(right))
}

pub fn note(text: impl Into<SharedString>) -> Div {
    let p = palette();
    div()
        .flex()
        .items_center()
        .gap_1p5()
        .px_1()
        .pt_2()
        .text_xs()
        .text_color(rgb(p.muted))
        .child(gpui_component::Icon::new(IconName::Info).size(px(12.)).text_color(rgb(p.muted)))
        .child(text.into())
}

pub fn kbd(text: &str) -> Div {
    let p = palette();
    div().px_1p5().py_0p5().rounded_md().border_1().border_color(rgb(p.line)).bg(rgb(p.sidebar)).text_xs().text_color(rgb(p.text)).child(text.to_string())
}

/// Relative luminance (WCAG).
fn luminance(c: u32) -> f32 {
    let ch = |s: u32| {
        let v = ((c >> s) & 0xff) as f32 / 255.0;
        if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * ch(16) + 0.7152 * ch(8) + 0.0722 * ch(0)
}

/// Black or white, whichever has the higher contrast on `bg`.
fn readable_on(bg: u32) -> u32 {
    let l = luminance(bg);
    // Contrast with black is (l + 0.05) / 0.05, with white 1.05 / (l + 0.05).
    if (l + 0.05) * (l + 0.05) > 0.0525 { 0x000000 } else { 0xffffff }
}

/// A rounded row background: the accent when selected, a soft fill under the pointer.
pub fn pill(selected: bool) -> Div {
    let p = palette();
    let d = div().flex().items_center().gap_2().px_2().py_1().rounded_md();
    if selected {
        d.bg(rgb(p.selected_bg)).text_color(rgb(p.selected_fg))
    } else {
        d.text_color(rgb(p.text)).hover(move |s| s.bg(rgb(p.hover_bg)))
    }
}

/// The heading of a group in a list: a small icon tile and the title.
pub fn group_header(icon: IconName, tint: u32, title: impl Into<SharedString>) -> Div {
    let p = palette();
    div()
        .flex()
        .items_center()
        .gap_2()
        .px_2()
        .pt_2()
        .pb_1()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(p.muted))
        .child(tile(icon, tint, 16.))
        .child(div().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().child(title.into()))
}

/// The parts of a shortcut as shown ("Ctrl-Shift-T" → Ctrl, Shift, T; "⌘⇧T" → ⌘, ⇧, T).
pub fn shortcut_parts(text: &str) -> Vec<String> {
    let mut parts = Vec::new();
    for word in text.split_whitespace() {
        if word.len() > 1 && word.contains('-') {
            // "Ctrl-Shift-T", "Alt--": the last piece may itself be "-".
            let mut rest = word;
            while let Some(i) = rest.find('-') {
                if i == 0 {
                    break;
                }
                parts.push(rest[..i].to_string());
                rest = &rest[i + 1..];
            }
            if !rest.is_empty() {
                parts.push(rest.to_string());
            }
        } else if word.is_ascii() {
            parts.push(word.to_string());
        } else {
            // Mac symbols: one chip each ("⌘⇧T").
            parts.extend(word.chars().map(|c| c.to_string()));
        }
    }
    parts
}

/// A shortcut as key chips.
pub fn kbd_chips(text: &str) -> Div {
    div().flex().items_center().gap_0p5().children(shortcut_parts(text).iter().map(|p| kbd(p)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lum(c: u32) -> f32 {
        let ch = |s: u32| {
            let v = ((c >> s) & 0xff) as f32 / 255.0;
            if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * ch(16) + 0.7152 * ch(8) + 0.0722 * ch(0)
    }

    fn contrast(a: u32, b: u32) -> f32 {
        let (x, y) = (lum(a), lum(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    #[test]
    fn blend_mixes_channels() {
        assert_eq!(blend(0x000000, 0xffffff, 0.5), 0x808080);
        assert_eq!(blend(0x123456, 0xffffff, 0.0), 0x123456);
        assert_eq!(blend(0x123456, 0x000000, 1.0), 0x000000);
    }

    #[test]
    fn selected_text_reads_on_any_accent() {
        for accent in [0x22c55e, 0x06b6d4, 0x14b8a6, 0x0ea5e9, 0xf97316, 0x3b82f6, 0x8b5cf6, 0xeab308, 0x000000, 0xffffff] {
            assert!(contrast(readable_on(accent), accent) >= 4.5, "{accent:06x}");
        }
    }

    #[test]
    fn chrome_fill_follows_opacity() {
        crate::theme::set_opacity(0.8);
        let see_through = chrome_fill();
        crate::theme::set_opacity(1.0);
        assert!((see_through.a - 0.8).abs() < 0.001);
        assert_eq!(chrome_fill().a, 1.0);
        // Out of range is held to what Settings offers.
        crate::theme::set_opacity(0.1);
        let low = chrome_fill().a;
        crate::theme::set_opacity(1.0);
        assert!((low - 0.6).abs() < 0.001);
    }

    #[test]
    fn chrome_is_one_surface() {
        for th in crate::theme::builtin() {
            let p = palette_of(&th);
            assert_eq!(p.chrome, th.terminal.background, "{}: chrome differs from the terminal", th.name);
            assert!(contrast(p.hairline, p.chrome) > 1.15, "{}: hairline invisible", th.name);
            assert!(contrast(p.hairline, p.chrome) < 2.0, "{}: hairline too loud", th.name);
        }
    }

    #[test]
    fn pill_colours_follow_theme() {
        for th in crate::theme::builtin() {
            let p = palette_of(&th);
            assert!(contrast(p.selected_fg, p.selected_bg) >= 3.0, "{}: selected text unreadable", th.name);
            assert_ne!(p.hover_bg, p.sheet, "{}: hover invisible", th.name);
            assert_eq!(p.selected_bg, th.ui.accent);
        }
    }
    #[test]
    fn shortcut_parts_split_words_and_symbols() {
        assert_eq!(shortcut_parts("Ctrl-Shift-T"), ["Ctrl", "Shift", "T"]);
        assert_eq!(shortcut_parts("Alt--"), ["Alt", "-"]);
        assert_eq!(shortcut_parts("⌘⇧T"), ["⌘", "⇧", "T"]);
        assert_eq!(shortcut_parts("Ctrl-B %"), ["Ctrl", "B", "%"]);
        assert_eq!(shortcut_parts("Enter"), ["Enter"]);
        assert_eq!(shortcut_parts("Ctrl-Enter"), ["Ctrl", "Enter"]);
        assert_eq!(shortcut_parts("⌘↩"), ["⌘", "↩"]);
        assert_eq!(shortcut_parts("Ctrl-B ,"), ["Ctrl", "B", ","]);
    }
}
