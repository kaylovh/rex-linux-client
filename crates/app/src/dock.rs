//! Where the panels sit: each panel (sessions, files, preview, transfers) is docked on the
//! left, the right or the bottom, open or not, with its own size. Panels on the same side
//! stack top to bottom (left, right) or sit side by side (bottom), in their order, each
//! with its share. The status bar toggles them; dragging a title bar moves them.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Panel {
    Sessions,
    Files,
    Preview,
    Transfers,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Left,
    Right,
    Bottom,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PanelState {
    pub panel: Panel,
    pub side: Side,
    pub open: bool,
    /// Width (left, right) or height (bottom) in pixels.
    pub size: f32,
    /// Its share of the side, against the other open panels there.
    #[serde(default = "one")]
    pub weight: f32,
}

fn one() -> f32 {
    1.0
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Docks {
    pub panels: Vec<PanelState>,
}

/// Read leniently: an entry this build doesn't know (a newer panel, a bad side) is skipped,
/// a missing field takes the panel's default.
impl<'de> Deserialize<'de> for Docks {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Raw {
            #[serde(default)]
            panels: Vec<serde_json::Value>,
        }
        #[derive(Deserialize)]
        struct Entry {
            panel: Panel,
            side: Option<Side>,
            open: Option<bool>,
            size: Option<f32>,
            weight: Option<f32>,
        }
        let raw = Raw::deserialize(d)?;
        let panels = raw
            .panels
            .into_iter()
            .filter_map(|v| serde_json::from_value::<Entry>(v).ok())
            .map(|e| {
                let def = Docks::default().get(e.panel);
                PanelState { panel: e.panel, side: e.side.unwrap_or(def.side), open: e.open.unwrap_or(def.open), size: e.size.unwrap_or(f32::NAN), weight: e.weight.unwrap_or(1.0) }
            })
            .collect();
        Ok(Docks { panels })
    }
}

pub const MIN_SIZE: f32 = 120.0;
/// What the terminals keep at least, beside the side docks.
pub const MIN_CENTER: f32 = 320.0;

/// The side docks' widths, scaled down together when they'd leave the terminals less than
/// MIN_CENTER of `window`.
pub fn fit_widths(widths: &[f32], window: f32) -> Vec<f32> {
    let sum: f32 = widths.iter().sum();
    let room = (window - MIN_CENTER).max(0.0);
    if sum <= room || sum <= 0.0 {
        return widths.to_vec();
    }
    widths.iter().map(|w| w * room / sum).collect()
}
pub const MAX_SIZE: f32 = 1600.0;

impl Default for Docks {
    fn default() -> Self {
        let p = |panel, side, open, size| PanelState { panel, side, open, size, weight: 1.0 };
        Docks {
            panels: vec![
                p(Panel::Sessions, Side::Left, true, 220.0),
                p(Panel::Preview, Side::Right, false, 520.0),
                p(Panel::Files, Side::Right, false, 300.0),
                p(Panel::Transfers, Side::Bottom, false, 180.0),
            ],
        }
    }
}

impl Docks {
    /// From a state.json written before docks: the sidebar and the file panel as they were.
    pub fn from_old(sidebar_open: bool, sidebar_width: Option<f32>, files_open: bool) -> Self {
        let mut d = Docks::default();
        d.set_open(Panel::Sessions, sidebar_open);
        if let Some(w) = sidebar_width {
            d.resize(Panel::Sessions, w);
        }
        d.set_open(Panel::Files, files_open);
        d
    }

    fn slot(&mut self, p: Panel) -> &mut PanelState {
        if !self.panels.iter().any(|s| s.panel == p) {
            let d = Docks::default().get(p);
            self.panels.push(d);
        }
        self.panels.iter_mut().find(|s| s.panel == p).expect("just added")
    }

    pub fn get(&self, p: Panel) -> PanelState {
        self.panels.iter().find(|s| s.panel == p).copied().unwrap_or_else(|| {
            Docks::default().panels.into_iter().find(|s| s.panel == p).expect("every panel has a default")
        })
    }

    pub fn is_open(&self, p: Panel) -> bool {
        self.get(p).open
    }

    /// The open panels on `side`, in order.
    pub fn shown(&self, side: Side) -> Vec<PanelState> {
        self.panels.iter().filter(|s| s.side == side && s.open).copied().collect()
    }

    /// Every panel docked on `side`, open or not (for the status bar).
    pub fn on(&self, side: Side) -> Vec<Panel> {
        self.panels.iter().filter(|s| s.side == side).map(|s| s.panel).collect()
    }

    pub fn set_open(&mut self, p: Panel, open: bool) {
        self.slot(p).open = open;
    }

    pub fn toggle(&mut self, p: Panel) {
        let open = !self.is_open(p);
        self.set_open(p, open);
    }

    /// Moves `p` to the end of `side` and opens it; on its own side it stays where it is.
    pub fn move_to(&mut self, p: Panel, side: Side) {
        if self.get(p).side == side {
            self.set_open(p, true);
        } else {
            self.place(p, Drop::Edge(side));
        }
    }

    pub fn resize(&mut self, p: Panel, size: f32) {
        self.slot(p).size = if size.is_finite() { size.clamp(MIN_SIZE, MAX_SIZE) } else { Docks::default().get(p).size };
    }

    /// As the app starts: the preview shows only when files are to be restored into it.
    pub fn on_start(mut self, has_previews: bool) -> Self {
        if !has_previews {
            self.set_open(Panel::Preview, false);
        }
        self
    }

    /// Repairs a state file: every panel once, sizes in range.
    pub fn normalized(self) -> Self {
        let mut out = Docks { panels: Vec::new() };
        for s in self.panels {
            if out.panels.iter().any(|x| x.panel == s.panel) {
                continue;
            }
            out.panels.push(s);
            out.resize(s.panel, s.size);
            let w = s.weight;
            out.slot(s.panel).weight = if w.is_finite() && w > 0.0 { w.clamp(0.01, 100.0) } else { 1.0 };
        }
        for d in Docks::default().panels {
            if !out.panels.iter().any(|x| x.panel == d.panel) {
                out.panels.push(d);
            }
        }
        out
    }
}


/// The status bar under everything.
pub const STATUS_H: f32 = 28.0;
/// A panel's title bar, which is also what drags it.
pub const TITLE_H: f32 = 24.0;
/// How near the window's edge a dragged panel docks to that (empty) side.
pub const EDGE: f32 = 48.0;
/// The least share of its dock a panel keeps when the divider beside it is dragged.
pub const MIN_SHARE: f32 = 0.1;
/// The tab strip over the terminals, which the bottom dock never covers.
const TABS_H: f32 = 40.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

/// Where everything sits in a window of a given size, in window pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    pub w: f32,
    pub left: f32,
    pub right: f32,
    pub bottom: f32,
    /// Everything above the status bar.
    pub body_h: f32,
    pub panels: Vec<(Panel, Side, Rect)>,
}

impl Layout {
    pub fn rect(&self, p: Panel) -> Option<Rect> {
        self.panels.iter().find(|x| x.0 == p).map(|x| x.2)
    }
}

/// Where a dragged panel goes: an empty side, or before/after (above/below, or left/right
/// in the bottom dock) another panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Drop {
    Edge(Side),
    Before(Panel),
    After(Panel),
}

/// Cuts `r` into pieces by `shares`, top to bottom or left to right.
fn split(r: Rect, shares: &[f32], vertical: bool) -> Vec<Rect> {
    let mut at = 0.0;
    shares
        .iter()
        .map(|s| {
            let piece = if vertical {
                Rect { x: r.x, y: r.y + at * r.h, w: r.w, h: s * r.h }
            } else {
                Rect { x: r.x + at * r.w, y: r.y, w: s * r.w, h: r.h }
            };
            at += s;
            piece
        })
        .collect()
}

fn default_of(p: Panel) -> PanelState {
    Docks::default().panels.into_iter().find(|s| s.panel == p).expect("every panel has a default")
}

/// A size for `p` on `side` when its own one measures the other way (a width for a height).
fn fresh_size(p: Panel, side: Side) -> f32 {
    let d = default_of(p);
    if (d.side == Side::Bottom) == (side == Side::Bottom) {
        d.size
    } else if side == Side::Bottom {
        default_of(Panel::Transfers).size
    } else {
        default_of(Panel::Files).size
    }
}

impl Docks {
    /// The width (left, right) or height (bottom) of a side: its widest open panel, 0 when
    /// none is open.
    pub fn side_size(&self, side: Side) -> f32 {
        self.shown(side).iter().map(|s| s.size).fold(0.0, f32::max)
    }

    pub fn resize_side(&mut self, side: Side, size: f32) {
        for p in self.on(side) {
            self.resize(p, size);
        }
    }

    /// The part of its side each open panel takes, in order; they add up to 1.
    pub fn shares(&self, side: Side) -> Vec<f32> {
        let shown = self.shown(side);
        let sum: f32 = shown.iter().map(|s| s.weight).sum();
        if !(sum > 0.0 && sum.is_finite()) {
            return vec![1.0 / shown.len() as f32; shown.len()];
        }
        shown.iter().map(|s| s.weight / sum).collect()
    }

    /// Moves the divider after the `i`th open panel of `side` to `at` (0..1 along the dock),
    /// keeping both panels beside it at least MIN_SHARE.
    pub fn set_split(&mut self, side: Side, i: usize, at: f32) {
        let shown = self.shown(side);
        if i + 1 >= shown.len() || !at.is_finite() {
            return;
        }
        let shares = self.shares(side);
        let sum: f32 = shown.iter().map(|s| s.weight).sum();
        let start: f32 = shares[..i].iter().sum();
        let end = start + shares[i] + shares[i + 1];
        let b = if end - start <= 2.0 * MIN_SHARE { (start + end) / 2.0 } else { at.clamp(start + MIN_SHARE, end - MIN_SHARE) };
        self.slot(shown[i].panel).weight = (b - start) * sum;
        self.slot(shown[i + 1].panel).weight = (end - b) * sum;
    }

    pub fn layout(&self, w: f32, h: f32) -> Layout {
        let body_h = (h - STATUS_H).max(0.0);
        let lr = fit_widths(&[self.side_size(Side::Left), self.side_size(Side::Right)], w);
        let (left, right) = (lr[0], lr[1]);
        let bottom = self.side_size(Side::Bottom).min((body_h - TABS_H - MIN_SIZE).max(0.0));
        let mut panels = Vec::new();
        let docks = [
            (Side::Left, Rect { x: 0.0, y: 0.0, w: left, h: body_h }, true),
            (Side::Right, Rect { x: w - right, y: 0.0, w: right, h: body_h }, true),
            (Side::Bottom, Rect { x: left, y: body_h - bottom, w: (w - left - right).max(0.0), h: bottom }, false),
        ];
        for (side, r, vertical) in docks {
            let shown = self.shown(side);
            for (s, piece) in shown.iter().zip(split(r, &self.shares(side), vertical)) {
                panels.push((s.panel, side, piece));
            }
        }
        Layout { w, left, right, bottom, body_h, panels }
    }

    /// Where `dragged` lands when let go at (x, y); None leaves it where it is.
    pub fn drop_at(&self, lay: &Layout, dragged: Panel, x: f32, y: f32) -> Option<Drop> {
        if let Some(&(q, side, r)) = lay.panels.iter().find(|(_, _, r)| r.contains(x, y)) {
            if q == dragged {
                return None;
            }
            let first = if side == Side::Bottom { x < r.x + r.w / 2.0 } else { y < r.y + r.h / 2.0 };
            return Some(if first { Drop::Before(q) } else { Drop::After(q) });
        }
        if !(0.0..lay.body_h).contains(&y) {
            return None;
        }
        let empty = |side| self.shown(side).iter().all(|s| s.panel == dragged);
        if x < EDGE && empty(Side::Left) {
            return Some(Drop::Edge(Side::Left));
        }
        if x >= lay.w - EDGE && empty(Side::Right) {
            return Some(Drop::Edge(Side::Right));
        }
        if y >= lay.body_h - EDGE && x >= lay.left && x < lay.w - lay.right && empty(Side::Bottom) {
            return Some(Drop::Edge(Side::Bottom));
        }
        None
    }

    /// The part of the window to light up while `p` hovers over `d`.
    pub fn hint(&self, lay: &Layout, p: Panel, d: Drop) -> Rect {
        let side_w = self.get(p).size.min(lay.w / 3.0);
        let bottom_h = (lay.body_h / 3.0).min(200.0);
        let half = |q: Panel, first: bool| {
            let Some(r) = lay.rect(q) else {
                return Rect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 };
            };
            match (self.get(q).side == Side::Bottom, first) {
                (true, true) => Rect { w: r.w / 2.0, ..r },
                (true, false) => Rect { x: r.x + r.w / 2.0, w: r.w / 2.0, ..r },
                (false, true) => Rect { h: r.h / 2.0, ..r },
                (false, false) => Rect { y: r.y + r.h / 2.0, h: r.h / 2.0, ..r },
            }
        };
        match d {
            Drop::Edge(Side::Left) => Rect { x: 0.0, y: 0.0, w: side_w, h: lay.body_h },
            Drop::Edge(Side::Right) => Rect { x: lay.w - side_w, y: 0.0, w: side_w, h: lay.body_h },
            Drop::Edge(Side::Bottom) => Rect { x: lay.left, y: lay.body_h - bottom_h, w: (lay.w - lay.left - lay.right).max(0.0), h: bottom_h },
            Drop::Before(q) => half(q, true),
            Drop::After(q) => half(q, false),
        }
    }

    /// Puts `p` where it was dropped, open. Joining open panels, it takes their width and an
    /// average share.
    pub fn place(&mut self, p: Panel, d: Drop) {
        let (side, anchor) = match d {
            Drop::Edge(s) => (s, None),
            Drop::Before(q) | Drop::After(q) => {
                if q == p {
                    return;
                }
                (self.get(q).side, Some((q, matches!(d, Drop::After(_)))))
            }
        };
        let mut s = *self.slot(p);
        if (s.side == Side::Bottom) != (side == Side::Bottom) {
            s.size = fresh_size(p, side);
        }
        let others: Vec<PanelState> = self.shown(side).into_iter().filter(|x| x.panel != p).collect();
        if !others.is_empty() {
            s.size = others.iter().map(|x| x.size).fold(0.0, f32::max);
            s.weight = others.iter().map(|x| x.weight).sum::<f32>() / others.len() as f32;
        }
        s.side = side;
        s.open = true;
        self.panels.retain(|x| x.panel != p);
        let at = match anchor {
            None => self.panels.len(),
            Some((q, after)) => self.panels.iter().position(|x| x.panel == q).map(|i| i + after as usize).unwrap_or(self.panels.len()),
        };
        self.panels.insert(at, s);
    }
}


/// Where the app's content sits in the window: inside any border and shadow the window draws
/// itself (client-side decorations). Pointer positions come in window pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Frame {
    /// From the window's size and the content's insets [left, top, right, bottom].
    pub fn from_insets(viewport: (f32, f32), insets: [f32; 4]) -> Frame {
        let [l, t, r, b] = insets;
        Frame { x: l, y: t, w: (viewport.0 - l - r).max(0.0), h: (viewport.1 - t - b).max(0.0) }
    }

    /// A window position, in the content's own pixels.
    pub fn local(&self, x: f32, y: f32) -> (f32, f32) {
        (x - self.x, y - self.y)
    }
}

impl Docks {
    /// The grips between the open panels of `side`: (index of the panel before it, where it is).
    pub fn dividers(&self, lay: &Layout, side: Side) -> Vec<(usize, Rect)> {
        let rects: Vec<Rect> = lay.panels.iter().filter(|x| x.1 == side).map(|x| x.2).collect();
        rects
            .windows(2)
            .enumerate()
            .map(|(i, pair)| {
                let r = pair[1];
                let grip = if side == Side::Bottom { Rect { x: r.x - 3.0, y: r.y, w: 6.0, h: r.h } } else { Rect { x: r.x, y: r.y - 3.0, w: r.w, h: 6.0 } };
                (i, grip)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widths_leave_room_for_the_terminals() {
        // Enough room: unchanged.
        assert_eq!(fit_widths(&[220.0, 300.0], 1600.0), vec![220.0, 300.0]);
        // A laptop window with a state from a big monitor: scaled to leave MIN_CENTER.
        let w = fit_widths(&[600.0, 900.0, 500.0], 1200.0);
        let sum: f32 = w.iter().sum();
        assert!((sum - (1200.0 - MIN_CENTER)).abs() < 0.5, "{w:?}");
        assert!(w[1] > w[0] && w[0] > w[2]);
        // A tiny window: nothing negative.
        assert!(fit_widths(&[300.0], 100.0).iter().all(|x| *x >= 0.0));
    }

    #[test]
    fn preview_opens_only_with_files_to_show() {
        let mut d = Docks::default();
        d.set_open(Panel::Preview, true);
        assert!(!d.clone().on_start(false).is_open(Panel::Preview));
        assert!(d.on_start(true).is_open(Panel::Preview));
    }

    #[test]
    fn unknown_entries_are_skipped() {
        let json = r#"{"panels": [
            {"panel": "sessions", "side": "right", "open": false, "size": 250},
            {"panel": "minimap", "side": "left", "open": true, "size": 100},
            {"panel": "files", "side": "left"}
        ]}"#;
        let d: Docks = serde_json::from_str(json).unwrap();
        let d = d.normalized();
        assert_eq!(d.get(Panel::Sessions).side, Side::Right);
        assert_eq!(d.get(Panel::Files).side, Side::Left);
        assert_eq!(d.get(Panel::Files).size, Docks::default().get(Panel::Files).size);
        assert_eq!(d.panels.len(), 4);
    }

    #[test]
    fn defaults() {
        let d = Docks::default();
        assert_eq!(d.on(Side::Left), [Panel::Sessions]);
        assert_eq!(d.on(Side::Right), [Panel::Preview, Panel::Files]);
        assert_eq!(d.on(Side::Bottom), [Panel::Transfers]);
        assert!(d.is_open(Panel::Sessions));
        assert!(!d.is_open(Panel::Files));
        assert_eq!(d.shown(Side::Left).len(), 1);
    }

    #[test]
    fn old_state_keeps_its_look() {
        let d = Docks::from_old(false, Some(300.0), true);
        assert!(!d.is_open(Panel::Sessions));
        assert_eq!(d.get(Panel::Sessions).size, 300.0);
        assert!(d.is_open(Panel::Files));
        let d = Docks::from_old(true, None, false);
        assert!(d.is_open(Panel::Sessions));
        assert_eq!(d.get(Panel::Sessions).size, Docks::default().get(Panel::Sessions).size);
    }

    #[test]
    fn move_and_toggle() {
        let mut d = Docks::default();
        d.move_to(Panel::Files, Side::Left);
        assert_eq!(d.on(Side::Left), [Panel::Sessions, Panel::Files]);
        assert_eq!(d.on(Side::Right), [Panel::Preview]);
        assert!(d.is_open(Panel::Files), "a moved panel shows");
        // Moving to where it is keeps it there (and open).
        d.set_open(Panel::Files, false);
        d.move_to(Panel::Files, Side::Left);
        assert_eq!(d.on(Side::Left), [Panel::Sessions, Panel::Files]);
        assert!(d.is_open(Panel::Files));
        d.toggle(Panel::Sessions);
        assert_eq!(d.shown(Side::Left).iter().map(|p| p.panel).collect::<Vec<_>>(), [Panel::Files]);
        d.move_to(Panel::Sessions, Side::Bottom);
        assert_eq!(d.on(Side::Bottom), [Panel::Transfers, Panel::Sessions]);
    }

    #[test]
    fn sizes_stay_in_range_and_bad_states_are_repaired() {
        let mut d = Docks::default();
        d.resize(Panel::Files, 10.0);
        assert_eq!(d.get(Panel::Files).size, MIN_SIZE);
        d.resize(Panel::Files, 1e9);
        assert_eq!(d.get(Panel::Files).size, MAX_SIZE);
        let broken = Docks {
            panels: vec![
                PanelState { panel: Panel::Files, side: Side::Left, open: true, size: f32::NAN, weight: 1.0 },
                PanelState { panel: Panel::Files, side: Side::Right, open: false, size: 200.0, weight: 1.0 },
            ],
        }
        .normalized();
        assert_eq!(broken.panels.len(), 4);
        assert_eq!(broken.get(Panel::Files).side, Side::Left);
        assert_eq!(broken.get(Panel::Files).size, Docks::default().get(Panel::Files).size);
        assert!(broken.get(Panel::Sessions).open);
        let json = serde_json::to_string(&d).unwrap();
        assert_eq!(serde_json::from_str::<Docks>(&json).unwrap(), d);
    }

    fn stacked_left() -> Docks {
        let mut d = Docks::default();
        d.move_to(Panel::Files, Side::Left);
        d
    }

    #[test]
    fn a_side_shares_one_width() {
        let mut d = stacked_left();
        // Files takes the width of the side it joins.
        assert_eq!(d.get(Panel::Files).size, 220.0);
        assert_eq!(d.side_size(Side::Left), 220.0);
        d.resize_side(Side::Left, 260.0);
        assert_eq!(d.get(Panel::Files).size, 260.0);
        assert_eq!(d.get(Panel::Sessions).size, 260.0);
        assert_eq!(d.side_size(Side::Right), 0.0, "nothing shown on the right");
    }

    #[test]
    fn side_panels_stack_and_the_divider_moves() {
        let mut d = stacked_left();
        let lay = d.layout(1600.0, 1028.0);
        assert_eq!(lay.body_h, 1000.0);
        assert_eq!(lay.left, 220.0);
        assert_eq!(lay.rect(Panel::Sessions), Some(Rect { x: 0.0, y: 0.0, w: 220.0, h: 500.0 }));
        assert_eq!(lay.rect(Panel::Files), Some(Rect { x: 0.0, y: 500.0, w: 220.0, h: 500.0 }));
        d.set_split(Side::Left, 0, 0.3);
        let lay = d.layout(1600.0, 1028.0);
        assert!((lay.rect(Panel::Sessions).unwrap().h - 300.0).abs() < 0.01);
        // Neither panel is squeezed away.
        d.set_split(Side::Left, 0, 0.0);
        assert!((d.shares(Side::Left)[0] - MIN_SHARE).abs() < 1e-4);
        d.set_split(Side::Left, 0, f32::NAN);
        assert!((d.shares(Side::Left)[0] - MIN_SHARE).abs() < 1e-4);
        // No panel after the last one: nothing changes.
        let before = d.clone();
        d.set_split(Side::Left, 1, 0.5);
        assert_eq!(d, before);
    }

    #[test]
    fn bottom_panels_sit_side_by_side() {
        let mut d = Docks::default();
        d.set_open(Panel::Transfers, true);
        d.move_to(Panel::Files, Side::Bottom);
        let lay = d.layout(1600.0, 1028.0);
        assert_eq!(lay.bottom, 180.0);
        assert_eq!(lay.rect(Panel::Transfers), Some(Rect { x: 220.0, y: 820.0, w: 690.0, h: 180.0 }));
        assert_eq!(lay.rect(Panel::Files), Some(Rect { x: 910.0, y: 820.0, w: 690.0, h: 180.0 }));
        // The tabs and some terminal always stay.
        d.resize_side(Side::Bottom, 1500.0);
        assert_eq!(d.layout(1600.0, 1028.0).bottom, 1000.0 - 40.0 - MIN_SIZE);
    }

    #[test]
    fn where_a_dragged_panel_lands() {
        let mut d = Docks::default();
        d.set_open(Panel::Files, true);
        let lay = d.layout(1600.0, 1028.0);
        assert_eq!(d.drop_at(&lay, Panel::Files, 100.0, 100.0), Some(Drop::Before(Panel::Sessions)));
        assert_eq!(d.drop_at(&lay, Panel::Files, 100.0, 900.0), Some(Drop::After(Panel::Sessions)));
        assert_eq!(d.drop_at(&lay, Panel::Files, 1400.0, 100.0), None, "back on itself");
        assert_eq!(d.drop_at(&lay, Panel::Files, 800.0, 500.0), None, "the terminals");
        assert_eq!(d.drop_at(&lay, Panel::Sessions, 1400.0, 900.0), Some(Drop::After(Panel::Files)));
        // Empty sides take a panel at the window's edge.
        assert_eq!(d.drop_at(&lay, Panel::Files, 800.0, 990.0), Some(Drop::Edge(Side::Bottom)));
        assert_eq!(d.drop_at(&lay, Panel::Files, 800.0, 1010.0), None, "the status bar");
        d.set_open(Panel::Sessions, false);
        let lay = d.layout(1600.0, 1028.0);
        assert_eq!(d.drop_at(&lay, Panel::Files, 10.0, 500.0), Some(Drop::Edge(Side::Left)));
        assert_eq!(d.drop_at(&lay, Panel::Sessions, 1590.0, 100.0), Some(Drop::Before(Panel::Files)));
        // The only panel of a side, dragged to that side's edge, stays.
        assert_eq!(d.drop_at(&lay, Panel::Files, 1590.0, 500.0), None);
    }

    #[test]
    fn hints_show_where_it_goes() {
        let mut d = Docks::default();
        d.set_open(Panel::Files, true);
        let lay = d.layout(1600.0, 1028.0);
        assert_eq!(d.hint(&lay, Panel::Files, Drop::Before(Panel::Sessions)), Rect { x: 0.0, y: 0.0, w: 220.0, h: 500.0 });
        assert_eq!(d.hint(&lay, Panel::Files, Drop::After(Panel::Sessions)), Rect { x: 0.0, y: 500.0, w: 220.0, h: 500.0 });
        let b = d.hint(&lay, Panel::Files, Drop::Edge(Side::Bottom));
        assert_eq!((b.x, b.w, b.y + b.h), (220.0, 1600.0 - 220.0 - 300.0, 1000.0));
        let l = d.hint(&lay, Panel::Files, Drop::Edge(Side::Left));
        assert_eq!((l.x, l.y, l.w, l.h), (0.0, 0.0, 300.0, 1000.0));
    }

    #[test]
    fn dropping_places_the_panel() {
        let mut d = Docks::default();
        d.place(Panel::Files, Drop::Before(Panel::Sessions));
        assert_eq!(d.on(Side::Left), [Panel::Files, Panel::Sessions]);
        assert!(d.is_open(Panel::Files));
        assert_eq!(d.get(Panel::Files).size, 220.0);
        assert_eq!(d.on(Side::Right), [Panel::Preview]);
        // Already there: nothing moves.
        d.place(Panel::Sessions, Drop::After(Panel::Files));
        d.place(Panel::Files, Drop::Before(Panel::Files));
        assert_eq!(d.on(Side::Left), [Panel::Files, Panel::Sessions]);
        // To the bottom: it gets a height, not its width.
        d.place(Panel::Preview, Drop::Edge(Side::Bottom));
        assert_eq!(d.on(Side::Bottom), [Panel::Transfers, Panel::Preview]);
        assert_eq!(d.get(Panel::Preview).size, 180.0);
        // Joining open panels: their share, not a huge one.
        d.set_split(Side::Left, 0, 0.8);
        d.place(Panel::Transfers, Drop::After(Panel::Sessions));
        let s = d.shares(Side::Left);
        assert_eq!(s.len(), 3);
        assert!((s[2] - 1.0 / 3.0).abs() < 0.01, "{s:?}");
    }

    #[test]
    fn shares_are_stored_and_old_states_read() {
        let mut d = stacked_left();
        d.set_split(Side::Left, 0, 0.25);
        let json = serde_json::to_string(&d).unwrap();
        assert_eq!(serde_json::from_str::<Docks>(&json).unwrap(), d);
        // Written before shares: every panel gets an even one.
        let old = r#"{"panels": [{"panel": "sessions", "side": "left", "open": true, "size": 220},
            {"panel": "files", "side": "left", "open": true, "size": 300, "weight": -4}]}"#;
        let d = serde_json::from_str::<Docks>(old).unwrap().normalized();
        assert_eq!(d.shares(Side::Left), vec![0.5, 0.5]);
    }

    #[test]
    fn dividers_sit_between_open_panels() {
        let mut d = stacked_left();
        d.set_open(Panel::Transfers, true);
        d.move_to(Panel::Preview, Side::Bottom);
        let lay = d.layout(1600.0, 1028.0);
        assert_eq!(d.dividers(&lay, Side::Left), vec![(0, Rect { x: 0.0, y: 497.0, w: 220.0, h: 6.0 })]);
        let b = d.dividers(&lay, Side::Bottom);
        assert_eq!(b.len(), 1);
        assert_eq!((b[0].0, b[0].1.x, b[0].1.w, b[0].1.h), (0, 220.0 + 690.0 - 3.0, 6.0, 180.0));
        assert!(d.dividers(&lay, Side::Right).is_empty());
    }

    #[test]
    fn pointer_positions_are_read_inside_the_window_border() {
        // A client-drawn border and shadow of 21 px around the app.
        let f = Frame::from_insets((1442.0, 922.0), [21.0, 21.0, 21.0, 21.0]);
        assert_eq!((f.w, f.h), (1400.0, 880.0));
        assert_eq!(f.local(121.0, 581.0), (100.0, 560.0));
        // No border: the window itself.
        let f = Frame::from_insets((1400.0, 880.0), [0.0; 4]);
        assert_eq!(f.local(5.0, 6.0), (5.0, 6.0));
    }
}
