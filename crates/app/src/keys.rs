//! Shortcuts: the GUI keys (Ctrl-Shift on Linux, Cmd on macOS) for the app's actions and the
//! prefix key, from built-in defaults changed by the settings' `shortcuts` block.

use std::collections::HashMap;

use gpui_kit::Keystroke;
use rex_client::prefix::{Command, Dir};

use crate::config::ShortcutSettings;
use crate::i18n::t;

/// Something a shortcut can be bound to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action {
    NewTab,
    ClosePane,
    SplitRight,
    SplitDown,
    Zoom,
    NextTab,
    PrevTab,
    FocusLeft,
    FocusRight,
    FocusUp,
    FocusDown,
    RenameTab,
    SessionSwitcher,
    NewSession,
    /// The nth session (1..=9) in sidebar order.
    Session(u8),
    RenameSession,
    CloseSession,
    ToggleSidebar,
    ToggleFiles,
    ToggleTransfers,
    Palette,
    Search,
    Settings,
    ServerInfo,
}

/// How the settings page groups the actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    TabsPanes,
    Sessions,
    Panels,
    App,
}

impl Group {
    pub const ALL: &'static [Group] = &[Group::TabsPanes, Group::Sessions, Group::Panels, Group::App];

    pub fn label(self) -> String {
        match self {
            Group::TabsPanes => t("Tabs and panes", "Tab 与 pane"),
            Group::Sessions => t("Sessions", "Session"),
            Group::Panels => t("Panels", "面板"),
            Group::App => t("App", "应用"),
        }
        .into()
    }
}

impl Action {
    /// Every action, in the order the settings page lists them.
    pub const ALL: &'static [Action] = &[
        Action::NewTab,
        Action::ClosePane,
        Action::SplitRight,
        Action::SplitDown,
        Action::Zoom,
        Action::NextTab,
        Action::PrevTab,
        Action::FocusLeft,
        Action::FocusRight,
        Action::FocusUp,
        Action::FocusDown,
        Action::RenameTab,
        Action::SessionSwitcher,
        Action::NewSession,
        Action::Session(1),
        Action::Session(2),
        Action::Session(3),
        Action::Session(4),
        Action::Session(5),
        Action::Session(6),
        Action::Session(7),
        Action::Session(8),
        Action::Session(9),
        Action::RenameSession,
        Action::CloseSession,
        Action::ToggleSidebar,
        Action::ToggleFiles,
        Action::ToggleTransfers,
        Action::Palette,
        Action::Search,
        Action::Settings,
        Action::ServerInfo,
    ];

    /// The name in settings.json.
    pub fn id(self) -> &'static str {
        const SESSIONS: [&str; 9] = ["session_1", "session_2", "session_3", "session_4", "session_5", "session_6", "session_7", "session_8", "session_9"];
        match self {
            Action::NewTab => "new_tab",
            Action::ClosePane => "close_pane",
            Action::SplitRight => "split_right",
            Action::SplitDown => "split_down",
            Action::Zoom => "zoom",
            Action::NextTab => "next_tab",
            Action::PrevTab => "prev_tab",
            Action::FocusLeft => "focus_left",
            Action::FocusRight => "focus_right",
            Action::FocusUp => "focus_up",
            Action::FocusDown => "focus_down",
            Action::RenameTab => "rename_tab",
            Action::SessionSwitcher => "session_switcher",
            Action::NewSession => "new_session",
            Action::Session(n) => SESSIONS[(n.clamp(1, 9) - 1) as usize],
            Action::RenameSession => "rename_session",
            Action::CloseSession => "close_session",
            Action::ToggleSidebar => "toggle_sidebar",
            Action::ToggleFiles => "toggle_files",
            Action::ToggleTransfers => "toggle_transfers",
            Action::Palette => "palette",
            Action::Search => "search",
            Action::Settings => "settings",
            Action::ServerInfo => "server_info",
        }
    }

    pub fn from_id(id: &str) -> Option<Action> {
        Action::ALL.iter().copied().find(|a| a.id() == id)
    }

    pub fn label(self) -> String {
        match self {
            Action::NewTab => t("New tab", "新建 tab").into(),
            Action::ClosePane => t("Close pane", "关闭 pane").into(),
            Action::SplitRight => t("Split right", "向右分屏").into(),
            Action::SplitDown => t("Split down", "向下分屏").into(),
            Action::Zoom => t("Zoom pane", "放大 pane").into(),
            Action::NextTab => t("Next tab", "下一个 tab").into(),
            Action::PrevTab => t("Previous tab", "上一个 tab").into(),
            Action::FocusLeft => t("Focus pane on the left", "聚焦左侧 pane").into(),
            Action::FocusRight => t("Focus pane on the right", "聚焦右侧 pane").into(),
            Action::FocusUp => t("Focus pane above", "聚焦上方 pane").into(),
            Action::FocusDown => t("Focus pane below", "聚焦下方 pane").into(),
            Action::RenameTab => t("Rename tab", "重命名 tab").into(),
            Action::SessionSwitcher => t("Switch session…", "切换 session…").into(),
            Action::NewSession => t("New session", "新建 session").into(),
            Action::Session(n) => format!("{} {n}", t("Go to session", "转到 session")),
            Action::RenameSession => t("Rename session", "重命名 session").into(),
            Action::CloseSession => t("Close session", "关闭 session").into(),
            Action::ToggleSidebar => t("Show or hide the sidebar", "显示/隐藏侧栏").into(),
            Action::ToggleFiles => t("Show or hide the file panel", "显示/隐藏文件栏").into(),
            Action::ToggleTransfers => t("Show or hide transfers", "显示/隐藏传输列表").into(),
            Action::Palette => t("Command palette", "命令面板").into(),
            Action::Search => t("Search scrollback", "搜索回滚内容").into(),
            Action::Settings => t("Settings", "设置").into(),
            Action::ServerInfo => t("Server info", "服务端信息").into(),
        }
    }

    pub fn group(self) -> Group {
        use Action::*;
        match self {
            NewTab | ClosePane | SplitRight | SplitDown | Zoom | NextTab | PrevTab | FocusLeft | FocusRight | FocusUp | FocusDown | RenameTab => Group::TabsPanes,
            SessionSwitcher | NewSession | Session(_) | RenameSession | CloseSession => Group::Sessions,
            ToggleSidebar | ToggleFiles | ToggleTransfers => Group::Panels,
            Palette | Search | Settings | ServerInfo => Group::App,
        }
    }

    /// The window command it runs; None for the ones the workspace handles itself.
    pub fn command(self) -> Option<Command> {
        Some(match self {
            Action::NewTab => Command::NewTab,
            Action::ClosePane => Command::ClosePane,
            Action::SplitRight => Command::SplitRight,
            Action::SplitDown => Command::SplitDown,
            Action::Zoom => Command::Zoom,
            Action::NextTab => Command::NextTab,
            Action::PrevTab => Command::PrevTab,
            Action::FocusLeft => Command::Focus(Dir::Left),
            Action::FocusRight => Command::Focus(Dir::Right),
            Action::FocusUp => Command::Focus(Dir::Up),
            Action::FocusDown => Command::Focus(Dir::Down),
            Action::RenameTab => Command::RenameTab,
            Action::NewSession => Command::NewSession,
            Action::RenameSession => Command::RenameSession,
            Action::CloseSession => Command::CloseSession,
            Action::ToggleSidebar => Command::ToggleSidebar,
            Action::ToggleFiles => Command::ToggleFiles,
            Action::ToggleTransfers => Command::ToggleTransfers,
            Action::Palette => Command::Palette,
            Action::Search => Command::Search,
            Action::Settings => Command::Settings,
            Action::ServerInfo => Command::ServerInfo,
            Action::SessionSwitcher | Action::Session(_) => return None,
        })
    }
}

/// A key with modifiers, as written in settings.json ("ctrl-shift-t").
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Shortcut {
    pub key: String,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub cmd: bool,
}

impl Shortcut {
    pub fn parse(s: &str) -> Option<Shortcut> {
        let mut sc = Shortcut { key: String::new(), ctrl: false, shift: false, alt: false, cmd: false };
        let mut rest = s.trim();
        loop {
            match rest.split_once('-') {
                // "ctrl--": the key is "-".
                Some((m, k)) if !m.is_empty() => {
                    match m.to_ascii_lowercase().as_str() {
                        "ctrl" | "control" => sc.ctrl = true,
                        "shift" => sc.shift = true,
                        "alt" | "option" => sc.alt = true,
                        "cmd" | "super" | "platform" | "win" => sc.cmd = true,
                        _ => return None,
                    }
                    rest = k;
                }
                _ => break,
            }
        }
        let key = rest.to_lowercase();
        if !known_key(&key) {
            return None;
        }
        sc.key = key;
        Some(sc)
    }

    pub fn to_config(&self) -> String {
        let mut s = String::new();
        for (on, name) in [(self.ctrl, "ctrl-"), (self.alt, "alt-"), (self.shift, "shift-"), (self.cmd, "cmd-")] {
            if on {
                s.push_str(name);
            }
        }
        s + &self.key
    }

    /// As the platform writes it: "Ctrl-Shift-T" on Linux, "⇧⌘T" on macOS.
    pub fn display(&self) -> String {
        let key = match self.key.as_str() {
            "pagedown" => "PageDown".to_string(),
            "pageup" => "PageUp".to_string(),
            "enter" if cfg!(target_os = "macos") => "↩".to_string(),
            "}" if cfg!(target_os = "macos") => "⇧]".to_string(),
            "{" if cfg!(target_os = "macos") => "⇧[".to_string(),
            "left" if cfg!(target_os = "macos") => "←".to_string(),
            "right" if cfg!(target_os = "macos") => "→".to_string(),
            "up" if cfg!(target_os = "macos") => "↑".to_string(),
            "down" if cfg!(target_os = "macos") => "↓".to_string(),
            k => {
                let mut c = k.chars();
                match c.next() {
                    Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
                    None => String::new(),
                }
            }
        };
        if cfg!(target_os = "macos") {
            let mut s = String::new();
            for (on, sym) in [(self.ctrl, "⌃"), (self.alt, "⌥"), (self.shift, "⇧"), (self.cmd, "⌘")] {
                if on {
                    s.push_str(sym);
                }
            }
            s + &key
        } else {
            let mut parts: Vec<&str> = Vec::new();
            for (on, name) in [(self.ctrl, "Ctrl"), (self.alt, "Alt"), (self.shift, "Shift"), (self.cmd, "Super")] {
                if on {
                    parts.push(name);
                }
            }
            parts.push(&key);
            parts.join("-")
        }
    }

    pub fn matches(&self, ks: &Keystroke) -> bool {
        let m = &ks.modifiers;
        m.control == self.ctrl && m.shift == self.shift && m.alt == self.alt && m.platform == self.cmd && ks.key.eq_ignore_ascii_case(&self.key)
    }

    pub fn from_keystroke(ks: &Keystroke) -> Shortcut {
        let m = &ks.modifiers;
        Shortcut { key: ks.key.to_lowercase(), ctrl: m.control, shift: m.shift, alt: m.alt, cmd: m.platform }
    }
}

/// A key name GPUI reports: one printable character, or a named key.
fn known_key(k: &str) -> bool {
    const NAMED: &[&str] = &["enter", "escape", "tab", "space", "backspace", "delete", "insert", "home", "end", "pageup", "pagedown", "up", "down", "left", "right"];
    let mut chars = k.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) => !c.is_whitespace() && !c.is_control(),
        _ => NAMED.contains(&k) || k.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()).is_some_and(|n| (1..=24).contains(&n)),
    }
}

/// What a shortcut belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Prefix,
    Action(Action),
}

/// The shortcuts in use.
#[derive(Debug, Clone, PartialEq)]
pub struct Keymap {
    bindings: HashMap<Action, Shortcut>,
    prefix: Shortcut,
}

fn sc(s: &str) -> Shortcut {
    Shortcut::parse(s).expect("built-in shortcut")
}

/// With an arrow: focus the pane there.
const FOCUS: &str = if cfg!(target_os = "macos") { "alt-cmd-" } else { "alt-" };

/// The built-in shortcut of `a`, if it has one.
pub fn default_shortcut(a: Action) -> Option<Shortcut> {
    let main = if cfg!(target_os = "macos") { "cmd-" } else { "ctrl-shift-" };
    let k = |key: &str| Some(sc(&format!("{main}{key}")));
    match a {
        Action::NewTab => k("t"),
        Action::ClosePane => k("w"),
        Action::SplitRight => k("d"),
        Action::SplitDown => k("e"),
        Action::Zoom => k("enter"),
        Action::ToggleSidebar => k("b"),
        Action::Palette => k("p"),
        Action::Search => k("f"),
        Action::ToggleFiles => k("o"),
        Action::Settings => k(","),
        Action::SessionSwitcher => k("k"),
        Action::NewSession => k("n"),
        // macOS reports Shift-] as "}". Option with the arrows moves by word in shells there.
        Action::NextTab => Some(sc(if cfg!(target_os = "macos") { "cmd-}" } else { "ctrl-pagedown" })),
        Action::PrevTab => Some(sc(if cfg!(target_os = "macos") { "cmd-{" } else { "ctrl-pageup" })),
        Action::FocusLeft => Some(sc(&format!("{FOCUS}left"))),
        Action::FocusRight => Some(sc(&format!("{FOCUS}right"))),
        Action::FocusUp => Some(sc(&format!("{FOCUS}up"))),
        Action::FocusDown => Some(sc(&format!("{FOCUS}down"))),
        Action::Session(n) => Some(sc(&format!("{}{n}", if cfg!(target_os = "macos") { "cmd-" } else { "alt-" }))),
        _ => None,
    }
}

pub fn default_prefix() -> Shortcut {
    sc("ctrl-b")
}

impl Keymap {
    pub fn defaults() -> Keymap {
        let bindings = Action::ALL.iter().filter_map(|a| default_shortcut(*a).map(|s| (*a, s))).collect();
        Keymap { bindings, prefix: default_prefix() }
    }

    /// The defaults changed by the settings, and what in them couldn't be used.
    pub fn from_settings(s: &ShortcutSettings) -> (Keymap, Vec<String>) {
        let mut km = Keymap::defaults();
        let mut notes = Vec::new();
        let bad = |what: &str, v: &str| format!("{} {what}: \"{v}\"", t("Shortcut setting not used:", "未使用的快捷键设置:"));
        if let Some(p) = &s.prefix {
            // The same rule as recording one: Ctrl or Alt, no Cmd.
            match Shortcut::parse(p).filter(|p| (p.ctrl || p.alt) && !p.cmd) {
                Some(p) => km.prefix = p,
                None => notes.push(bad("prefix", p)),
            }
        }
        for (id, v) in &s.bindings {
            let Some(a) = Action::from_id(id) else {
                notes.push(format!("{} \"{id}\"", t("Unknown action in the shortcut settings:", "快捷键设置里有未知的操作:")));
                continue;
            };
            if v.trim().is_empty() {
                km.bindings.remove(&a);
                continue;
            }
            match Shortcut::parse(v) {
                Some(sc) => {
                    km.bindings.insert(a, sc);
                }
                None => notes.push(bad(id, v)),
            }
        }
        // One shortcut, one use: the prefix first, then the actions in list order.
        let mut seen: Vec<Shortcut> = vec![km.prefix.clone()];
        for a in Action::ALL {
            if let Some(sc) = km.bindings.get(a).cloned() {
                if seen.contains(&sc) {
                    km.bindings.remove(a);
                    notes.push(format!("{} {} ({})", sc.display(), t("is used twice; unbound from", "被重复使用,已从此操作解除:"), a.id()));
                } else {
                    seen.push(sc);
                }
            }
        }
        (km, notes)
    }

    pub fn lookup(&self, ks: &Keystroke) -> Option<Action> {
        Action::ALL.iter().copied().find(|a| self.bindings.get(a).is_some_and(|s| s.matches(ks)))
    }

    pub fn get(&self, t: Target) -> Option<&Shortcut> {
        match t {
            Target::Prefix => Some(&self.prefix),
            Target::Action(a) => self.bindings.get(&a),
        }
    }

    pub fn prefix(&self) -> &Shortcut {
        &self.prefix
    }

    /// What already uses `sc`.
    pub fn user_of(&self, sc: &Shortcut) -> Option<Target> {
        if &self.prefix == sc {
            return Some(Target::Prefix);
        }
        Action::ALL.iter().copied().find(|a| self.bindings.get(a) == Some(sc)).map(Target::Action)
    }

    /// The shortcut of `a` as shown.
    pub fn hint(&self, a: Action) -> Option<String> {
        self.bindings.get(&a).map(Shortcut::display)
    }
}

/// Why a recorded key can't be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// A shortcut needs Ctrl, Alt or Cmd (Shift alone types a letter).
    NeedsModifier,
    /// The prefix is pressed in the terminal, so it needs Ctrl or Alt.
    PrefixNeedsCtrlOrAlt,
    /// Only a modifier was pressed.
    ModifierOnly,
    /// A key a shortcut can't use.
    UnknownKey,
}

impl Refusal {
    pub fn text(self) -> &'static str {
        match self {
            Refusal::NeedsModifier => t("Use Ctrl, Alt or Cmd with the key.", "请配合 Ctrl、Alt 或 Cmd 使用。"),
            Refusal::PrefixNeedsCtrlOrAlt => t("The prefix needs Ctrl or Alt.", "前缀键需要 Ctrl 或 Alt。"),
            Refusal::ModifierOnly => t("Press a key with the modifiers.", "请在按住修饰键的同时按一个键。"),
            Refusal::UnknownKey => t("This key can't be used in a shortcut.", "这个键不能用作快捷键。"),
        }
    }
}

/// The shortcut a key press records for `t`, or why it can't be one.
pub fn accept(t: Target, ks: &Keystroke) -> Result<Shortcut, Refusal> {
    if matches!(ks.key.as_str(), "shift" | "control" | "ctrl" | "alt" | "platform" | "super" | "cmd" | "function" | "fn" | "capslock") {
        return Err(Refusal::ModifierOnly);
    }
    let sc = Shortcut::from_keystroke(ks);
    if !known_key(&sc.key) {
        return Err(Refusal::UnknownKey);
    }
    match t {
        Target::Prefix if !(sc.ctrl || sc.alt) || sc.cmd => Err(Refusal::PrefixNeedsCtrlOrAlt),
        Target::Action(_) if !(sc.ctrl || sc.alt || sc.cmd) => Err(Refusal::NeedsModifier),
        _ => Ok(sc),
    }
}

/// Whether programs in the terminal commonly need this key (so taking it hides it from them).
pub fn warns_terminal(sc: &Shortcut) -> bool {
    (sc.ctrl || sc.alt) && !sc.shift && !sc.cmd
}

impl ShortcutSettings {
    /// Binds `t` to `sc` (None: unbound). The default is stored as no entry at all.
    pub fn set(&mut self, t: Target, sc: Option<&Shortcut>) {
        match t {
            Target::Prefix => {
                // The prefix can't be unbound.
                if let Some(sc) = sc {
                    self.prefix = (*sc != default_prefix()).then(|| sc.to_config());
                }
            }
            Target::Action(a) => {
                if sc.cloned() == default_shortcut(a) {
                    self.bindings.remove(a.id());
                } else {
                    self.bindings.insert(a.id().to_string(), sc.map(Shortcut::to_config).unwrap_or_default());
                }
            }
        }
    }

    pub fn reset(&mut self, t: Target) {
        match t {
            Target::Prefix => self.prefix = None,
            Target::Action(a) => {
                self.bindings.remove(a.id());
            }
        }
    }

    /// Every known shortcut back to its default; entries this version doesn't know stay.
    pub fn reset_all(&mut self) {
        self.prefix = None;
        self.bindings.retain(|id, _| Action::from_id(id).is_none());
    }
}

/// The prefix as a key press, to send to the program (the prefix pressed twice).
pub fn prefix_key_input(sc: &Shortcut) -> rexterm::terminal::input::KeyInput {
    let mut m = rexterm::terminal::input::Modifiers::default();
    m.control = sc.ctrl;
    m.shift = sc.shift;
    m.alt = sc.alt;
    m.super_key = sc.cmd;
    rexterm::terminal::input::KeyInput::new(sc.key.as_str()).with_modifiers(m)
}

/// Save in an editor: Ctrl-S (Cmd-S on macOS). Only while an editor has the keyboard; in a
/// terminal Ctrl-S belongs to the program.
pub fn is_save(ks: &Keystroke) -> bool {
    let m = &ks.modifiers;
    let main = if cfg!(target_os = "macos") { m.platform && !m.control } else { m.control && !m.platform };
    main && !m.shift && !m.alt && ks.key == "s"
}

/// A key that pastes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PasteKey {
    /// The terminal's own (Ctrl-Shift-V, Cmd-V).
    Paste,
    /// Ctrl-V, which programs such as Claude Code take as "read the clipboard".
    Program,
}

pub fn paste_key(ks: &Keystroke) -> Option<PasteKey> {
    let m = &ks.modifiers;
    if ks.key != "v" || m.alt {
        return None;
    }
    match (m.control, m.shift, m.platform) {
        (true, false, false) => Some(PasteKey::Program),
        (true, true, false) if !cfg!(target_os = "macos") => Some(PasteKey::Paste),
        (false, false, true) if cfg!(target_os = "macos") => Some(PasteKey::Paste),
        _ => None,
    }
}

/// Whether the key sends the clipboard's image. A program on this computer reads the clipboard
/// itself at Ctrl-V; one elsewhere can't. In an editor Ctrl-V is something else.
pub fn sends_image(key: PasteKey, here: bool, program: Option<&str>) -> bool {
    const EDITORS: [&str; 11] = ["vi", "vim", "nvim", "view", "vimdiff", "emacs", "nano", "hx", "helix", "kak", "micro"];
    let program = program.and_then(|p| p.split_whitespace().next()).map(|p| p.rsplit('/').next().unwrap_or(p));
    match key {
        PasteKey::Paste => true,
        PasteKey::Program => !here && !program.is_some_and(|p| EDITORS.contains(&p)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_image_is_sent_where_the_program_cannot_read_the_clipboard() {
        let ctrl_v = paste_key(&Keystroke::parse("ctrl-v").unwrap());
        assert_eq!(ctrl_v, Some(PasteKey::Program));
        let paste = if cfg!(target_os = "macos") { "cmd-v" } else { "ctrl-shift-v" };
        assert_eq!(paste_key(&Keystroke::parse(paste).unwrap()), Some(PasteKey::Paste));
        assert_eq!(paste_key(&Keystroke::parse("ctrl-alt-v").unwrap()), None);
        assert_eq!(paste_key(&Keystroke::parse("v").unwrap()), None);
        assert!(sends_image(PasteKey::Program, false, Some("claude")));
        assert!(sends_image(PasteKey::Program, false, None));
        assert!(!sends_image(PasteKey::Program, true, Some("claude")));
        assert!(!sends_image(PasteKey::Program, false, Some("nvim notes.md")));
        assert!(sends_image(PasteKey::Paste, true, Some("zsh")));
    }
    use std::collections::BTreeMap;

    fn ks(s: &str) -> Keystroke {
        let s: &'static str = s.to_string().leak();
        Keystroke::parse(s).map_err(|e| e.to_string()).unwrap()
    }

    fn act(km: &Keymap, s: &str) -> Option<Action> {
        km.lookup(&ks(s))
    }

    fn settings(prefix: Option<&str>, b: &[(&str, &str)]) -> ShortcutSettings {
        ShortcutSettings { prefix: prefix.map(String::from), bindings: b.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<BTreeMap<_, _>>() }
    }

    const MAIN: &str = if cfg!(target_os = "macos") { "cmd-" } else { "ctrl-shift-" };

    #[test]
    fn defaults_match_todays_keys() {
        let km = Keymap::defaults();
        let m = |k: &str| act(&km, &format!("{MAIN}{k}"));
        assert_eq!(m("t"), Some(Action::NewTab));
        assert_eq!(m("w"), Some(Action::ClosePane));
        assert_eq!(m("d"), Some(Action::SplitRight));
        assert_eq!(m("e"), Some(Action::SplitDown));
        assert_eq!(m("b"), Some(Action::ToggleSidebar));
        assert_eq!(m("enter"), Some(Action::Zoom));
        assert_eq!(m("p"), Some(Action::Palette));
        assert_eq!(m("f"), Some(Action::Search));
        assert_eq!(m("o"), Some(Action::ToggleFiles));
        assert_eq!(m(","), Some(Action::Settings));
        assert_eq!(m("k"), Some(Action::SessionSwitcher));
        assert_eq!(m("n"), Some(Action::NewSession));
        let (next, prev) = if cfg!(target_os = "macos") { ("cmd-}", "cmd-{") } else { ("ctrl-pagedown", "ctrl-pageup") };
        assert_eq!(act(&km, next), Some(Action::NextTab));
        assert_eq!(act(&km, prev), Some(Action::PrevTab));
        assert_eq!(act(&km, &format!("{FOCUS}left")), Some(Action::FocusLeft));
        assert_eq!(act(&km, &format!("{FOCUS}down")), Some(Action::FocusDown));
        if cfg!(target_os = "macos") {
            // Word moves in the shell.
            assert_eq!(act(&km, "alt-left"), None);
            assert_eq!(km.hint(Action::NextTab).as_deref(), Some("⌘⇧]"));
        }
        let n = if cfg!(target_os = "macos") { "cmd-3" } else { "alt-3" };
        assert_eq!(act(&km, n), Some(Action::Session(3)));
        assert!(km.prefix().matches(&ks("ctrl-b")));
        assert_eq!(Action::NewTab.command(), Some(Command::NewTab));
        assert_eq!(Action::FocusUp.command(), Some(Command::Focus(Dir::Up)));
        assert_eq!(Action::SessionSwitcher.command(), None);
    }

    #[test]
    fn plain_keys_are_not_shortcuts() {
        let km = Keymap::defaults();
        assert_eq!(act(&km, "t"), None);
        assert_eq!(act(&km, "ctrl-t"), None);
        assert_eq!(act(&km, "ctrl-c"), None);
        assert_eq!(act(&km, "left"), None);
    }

    #[test]
    fn override_and_unbind() {
        let (km, notes) = Keymap::from_settings(&settings(None, &[("new_tab", "ctrl-alt-t")]));
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(act(&km, "ctrl-alt-t"), Some(Action::NewTab));
        assert_eq!(act(&km, &format!("{MAIN}t")), None);
    }

    #[test]
    fn empty_binding_unbinds() {
        let (km, _) = Keymap::from_settings(&settings(None, &[("zoom", "")]));
        assert_eq!(act(&km, &format!("{MAIN}enter")), None);
        assert_eq!(km.get(Target::Action(Action::Zoom)), None);
    }

    #[test]
    fn unknown_entries_are_reported_and_kept() {
        let s = settings(None, &[("no_such", "ctrl-q")]);
        let (_, notes) = Keymap::from_settings(&s);
        assert_eq!(notes.len(), 1);
        assert!(notes[0].contains("no_such"), "{notes:?}");
        let back: ShortcutSettings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.bindings.get("no_such").map(String::as_str), Some("ctrl-q"));
    }

    #[test]
    fn bad_key_is_reported() {
        let (km, notes) = Keymap::from_settings(&settings(None, &[("new_tab", "ctrl-")]));
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert_eq!(act(&km, &format!("{MAIN}t")), Some(Action::NewTab));
    }

    #[test]
    fn duplicate_keeps_the_first() {
        let (km, notes) = Keymap::from_settings(&settings(None, &[("search", "ctrl-shift-t"), ("new_tab", "ctrl-shift-t")]));
        assert_eq!(notes.len(), 1, "{notes:?}");
        // new_tab comes first in Action::ALL.
        assert_eq!(act(&km, "ctrl-shift-t"), Some(Action::NewTab));
        assert_eq!(km.get(Target::Action(Action::Search)), None);
    }

    #[test]
    fn parse_display_round_trip() {
        let sc = Shortcut::parse("ctrl-shift-t").unwrap();
        assert_eq!(sc.to_config(), "ctrl-shift-t");
        assert_eq!(Shortcut::parse("shift-ctrl-T").unwrap(), sc);
        assert_eq!(Shortcut::parse("ctrl--").unwrap().key, "-");
        assert_eq!(Shortcut::parse("ctrl-"), None);
        assert_eq!(Shortcut::parse(""), None);
        assert_eq!(Shortcut::parse("hyper-t"), None);
        if !cfg!(target_os = "macos") {
            assert_eq!(sc.display(), "Ctrl-Shift-T");
            assert_eq!(Shortcut::parse("ctrl-pagedown").unwrap().display(), "Ctrl-PageDown");
            assert_eq!(Shortcut::parse("alt-1").unwrap().display(), "Alt-1");
        }
        assert!(sc.matches(&ks("ctrl-shift-t")));
        assert!(!sc.matches(&ks("ctrl-t")));
        assert_eq!(Shortcut::from_keystroke(&ks("ctrl-shift-t")), sc);
    }

    #[test]
    fn custom_prefix() {
        let (km, notes) = Keymap::from_settings(&settings(Some("ctrl-a"), &[]));
        assert!(notes.is_empty());
        assert!(km.prefix().matches(&ks("ctrl-a")));
        assert!(!km.prefix().matches(&ks("ctrl-b")));
        assert_eq!(km.user_of(&Shortcut::parse("ctrl-a").unwrap()), Some(Target::Prefix));
    }

    #[test]
    fn send_prefix_uses_configured_key() {
        use rexterm::rex::keys::to_rex_key;
        use rexterm::terminal::input::KeyInput;
        let mut m = rexterm::terminal::input::Modifiers::default();
        m.control = true;
        let ctrl_a = to_rex_key(&KeyInput::new("a").with_modifiers(m));
        let ctrl_b = to_rex_key(&KeyInput::new("b").with_modifiers(m));
        let sent = to_rex_key(&prefix_key_input(&Shortcut::parse("ctrl-a").unwrap()));
        assert!(sent.is_some());
        assert_eq!(sent, ctrl_a);
        assert_ne!(sent, ctrl_b);
    }

    #[test]
    fn accept_rules() {
        let a = |s: &str| accept(Target::Action(Action::NewTab), &ks(s));
        assert_eq!(a("t"), Err(Refusal::NeedsModifier));
        assert_eq!(a("shift-t"), Err(Refusal::NeedsModifier));
        assert_eq!(a("ctrl-shift-t"), Ok(Shortcut::parse("ctrl-shift-t").unwrap()));
        assert_eq!(a("shift"), Err(Refusal::ModifierOnly));
        assert_eq!(a("ctrl-printscreen"), Err(Refusal::UnknownKey));
        let p = |s: &str| accept(Target::Prefix, &ks(s));
        assert_eq!(p("shift-a"), Err(Refusal::PrefixNeedsCtrlOrAlt));
        assert_eq!(p("cmd-a"), Err(Refusal::PrefixNeedsCtrlOrAlt));
        assert_eq!(p("alt-a"), Ok(Shortcut::parse("alt-a").unwrap()));
    }

    #[test]
    fn terminal_warning() {
        let w = |s: &str| warns_terminal(&Shortcut::parse(s).unwrap());
        assert!(w("ctrl-a"));
        assert!(w("alt-x"));
        assert!(!w("ctrl-shift-a"));
        assert!(!w("cmd-k"));
    }

    #[test]
    fn set_default_removes_entry() {
        let mut s = settings(None, &[("new_tab", "ctrl-alt-t")]);
        s.set(Target::Action(Action::NewTab), default_shortcut(Action::NewTab).as_ref());
        assert!(!s.bindings.contains_key("new_tab"));
        s.set(Target::Action(Action::Zoom), None);
        assert_eq!(s.bindings.get("zoom").map(String::as_str), Some(""));
        s.set(Target::Prefix, Shortcut::parse("ctrl-a").as_ref());
        assert_eq!(s.prefix.as_deref(), Some("ctrl-a"));
        s.set(Target::Prefix, Some(&default_prefix()));
        assert_eq!(s.prefix, None);
        s.reset(Target::Action(Action::Zoom));
        assert!(s.bindings.is_empty());
    }

    #[test]
    fn reset_all_keeps_unknown() {
        let mut s = settings(Some("ctrl-a"), &[("no_such", "ctrl-q"), ("zoom", "")]);
        s.reset_all();
        assert_eq!(s.prefix, None);
        assert_eq!(s.bindings.len(), 1);
        assert!(s.bindings.contains_key("no_such"));
    }

    #[test]
    fn replace_moves_binding() {
        let mut s = ShortcutSettings::default();
        let sc = Shortcut::parse(&format!("{MAIN}t")).unwrap();
        let (km, _) = Keymap::from_settings(&s);
        let Some(Target::Action(other)) = km.user_of(&sc) else { panic!("ctrl-shift-t should be taken") };
        assert_eq!(other, Action::NewTab);
        s.set(Target::Action(other), None);
        s.set(Target::Action(Action::Search), Some(&sc));
        let (km, notes) = Keymap::from_settings(&s);
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(km.get(Target::Action(Action::NewTab)), None);
        assert_eq!(km.lookup(&ks(&format!("{MAIN}t"))), Some(Action::Search));
    }

    #[test]
    fn prefix_conflicts_with_action() {
        let km = Keymap::defaults();
        assert_eq!(km.user_of(&Shortcut::parse("ctrl-b").unwrap()), Some(Target::Prefix));
    }

    #[test]
    fn unknown_key_names_are_refused() {
        assert_eq!(Shortcut::parse("ctrl+shift+t"), None);
        assert_eq!(Shortcut::parse("ctrl-shift-return"), None);
        assert_eq!(Shortcut::parse("ctrl-shift-enter").unwrap().key, "enter");
        assert_eq!(Shortcut::parse("alt-f12").unwrap().key, "f12");
        assert_eq!(Shortcut::parse("ctrl-,").unwrap().key, ",");
        assert_eq!(Shortcut::parse("ctrl-pagedown").unwrap().key, "pagedown");
        let (km, notes) = Keymap::from_settings(&settings(None, &[("new_tab", "ctrl+shift+t")]));
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert_eq!(act(&km, &format!("{MAIN}t")), Some(Action::NewTab));
    }

    #[test]
    fn prefix_from_file_needs_ctrl_or_alt() {
        for bad in ["a", "shift-a", "cmd-a", "ctrl+a"] {
            let (km, notes) = Keymap::from_settings(&settings(Some(bad), &[]));
            assert_eq!(notes.len(), 1, "{bad}: {notes:?}");
            assert_eq!(km.prefix(), &default_prefix(), "{bad}");
        }
    }

    #[test]
    fn ids_round_trip() {
        for a in Action::ALL {
            assert_eq!(Action::from_id(a.id()), Some(*a), "{}", a.id());
        }
        assert_eq!(Action::from_id("session_10"), None);
        assert_eq!(Action::from_id("session_0"), None);
    }

    #[test]
    fn save_key() {
        let k = |s: &str| is_save(&ks(s));
        let main = if cfg!(target_os = "macos") { "cmd-s" } else { "ctrl-s" };
        assert!(k(main));
        assert!(!k("s"));
        assert!(!k("ctrl-shift-s"));
        assert!(!k("alt-s"));
    }
}
