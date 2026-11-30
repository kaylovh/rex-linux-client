//! The window's own title bar: whether the app draws the window buttons, and the room it leaves.

/// What the top bar does about window buttons.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Buttons {
    /// Draw close, minimize and zoom at the bar's left end.
    pub draw: bool,
    /// Room left at the bar's left end for buttons the system draws (macOS), in pixels.
    pub leading_inset: f32,
}

/// The buttons for a window whose decorations are the app's (`client_decorated`) or the system's.
pub fn buttons(client_decorated: bool, macos: bool) -> Buttons {
    if macos {
        return Buttons { draw: false, leading_inset: 78.0 };
    }
    Buttons { draw: client_decorated, leading_inset: 0.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shadow stays off the see-through content: its strips cover the margin and no more.
    #[test]
    fn shadow_is_drawn_only_in_the_margin() {
        use gpui_kit::{Edges, px, size};
        let e = Edges { left: px(20.), top: px(20.), right: px(20.), bottom: px(20.) };
        let strips = gpui_component::shadow_strips(size(px(240.), px(140.)), e);
        let mut area = 0.0;
        for ([x, y, w, h], at) in &strips {
            let (x, y, w, h) = (f32::from(*x), f32::from(*y), f32::from(*w), f32::from(*h));
            area += w * h;
            let inside = x < 220. && x + w > 20. && y < 120. && y + h > 20.;
            assert!(!inside, "a strip over the frame: {x} {y} {w} {h}");
            assert!(x >= 0. && y >= 0. && x + w <= 240. && y + h <= 140.);
            // Every strip shows its part of the same frame.
            assert_eq!((x + f32::from(at.x), y + f32::from(at.y)), (20., 20.));
        }
        assert_eq!(area, 240. * 140. - 200. * 100.);
        // Against the screen's left edge there is no margin, and no strip, there.
        let e = Edges { left: px(0.), ..e };
        assert_eq!(gpui_component::shadow_strips(size(px(240.), px(140.)), e).len(), 3);
        assert!(gpui_component::shadow_strips(size(px(240.), px(140.)), Edges::all(px(0.))).is_empty());
    }

    #[test]
    fn buttons_follow_decorations() {
        assert_eq!(buttons(true, false), Buttons { draw: true, leading_inset: 0.0 });
        // The window manager draws them: never a second set.
        assert_eq!(buttons(false, false), Buttons { draw: false, leading_inset: 0.0 });
        // macOS draws its own traffic lights over the bar.
        assert_eq!(buttons(true, true), Buttons { draw: false, leading_inset: 78.0 });
        assert_eq!(buttons(false, true), Buttons { draw: false, leading_inset: 78.0 });
    }
}
