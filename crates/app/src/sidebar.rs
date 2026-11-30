//! The session list's groups: which machines are folded, and the mark before each session.

use std::collections::BTreeSet;

/// Folds machine `key`, or unfolds it.
pub fn toggle(folded: &mut BTreeSet<String>, key: &str) {
    if !folded.remove(key) {
        folded.insert(key.to_string());
    }
}

/// What a session named `was` is to be called after `typed` was entered; none to leave it.
pub fn new_name(typed: &str, was: &str) -> Option<String> {
    let name = typed.trim();
    (!name.is_empty() && name != was).then(|| name.to_string())
}

/// What a session's row shows before its name.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mark {
    Nothing,
    /// The session on screen.
    Check,
    /// What its program is doing, as a dot of this colour.
    Dot(u32),
}

/// The mark for a session with a status dot of colour `status`. A dot the selected row's
/// background would hide is drawn in the row's text colour.
pub fn mark(status: Option<u32>, selected: bool, selected_bg: u32, selected_fg: u32) -> Mark {
    match status {
        Some(c) if selected && c == selected_bg => Mark::Dot(selected_fg),
        Some(c) => Mark::Dot(c),
        None if selected => Mark::Check,
        None => Mark::Nothing,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggling_folds_and_unfolds() {
        let mut f = BTreeSet::new();
        toggle(&mut f, "local");
        toggle(&mut f, "mac");
        toggle(&mut f, "local");
        assert_eq!(f.into_iter().collect::<Vec<_>>(), ["mac"]);
    }

    #[test]
    fn a_blank_or_unchanged_name_is_no_rename() {
        assert_eq!(new_name(" build ", "dusty-river"), Some("build".into()));
        assert_eq!(new_name("  ", "dusty-river"), None);
        assert_eq!(new_name("dusty-river ", "dusty-river"), None);
    }

    #[test]
    fn marks() {
        assert_eq!(mark(None, false, 1, 2), Mark::Nothing);
        assert_eq!(mark(None, true, 1, 2), Mark::Check);
        assert_eq!(mark(Some(7), false, 1, 2), Mark::Dot(7));
        assert_eq!(mark(Some(7), true, 1, 2), Mark::Dot(7));
        assert_eq!(mark(Some(1), true, 1, 2), Mark::Dot(2));
    }
}
