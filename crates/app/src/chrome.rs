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
