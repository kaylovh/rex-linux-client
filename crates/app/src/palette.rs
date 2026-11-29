//! What the command palette offers: the window's commands, then submenus for switching
//! session or tab, a new session on a machine, the theme and where a panel docks. Typing
//! searches the commands and every submenu's rows at once.

use gpui_kit::assets::IconName;
use rex_client::prefix::Command;

use crate::dock::{Panel, Side};
use crate::i18n::t;
use crate::keys::{Action, Keymap};

/// A second level of the palette.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sub {
    Sessions,
    NewSessionOn,
    Tabs,
    Theme,
    MovePanel,
}

impl Sub {
    pub const ALL: [Sub; 5] = [Sub::Sessions, Sub::NewSessionOn, Sub::Tabs, Sub::Theme, Sub::MovePanel];

    pub fn label(self) -> &'static str {
        match self {
            Sub::Sessions => t("Switch session", "切换 session"),
            Sub::NewSessionOn => t("New session on", "新建 session 于"),
            Sub::Tabs => t("Switch tab", "切换 tab"),
            Sub::Theme => t("Theme", "主题"),
            Sub::MovePanel => t("Move panel", "移动面板"),
        }
    }

    fn icon(self) -> IconName {
        match self {
            Sub::Sessions => IconName::SquareTerminal,
            Sub::NewSessionOn => IconName::Plus,
            Sub::Tabs => IconName::SquareTerminal,
            Sub::Theme => IconName::Palette,
            Sub::MovePanel => IconName::FolderTree,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaletteAction {
    Run(Command),
    /// A keymap action with no window command (the session switcher).
    Act(Action),
    Open { machine: String, session: String },
    NewSession(String),
    Enter(Sub),
    /// The tab at this index in the current session.
    Tab(usize),
    Theme(String),
    MovePanel(Panel, Side),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteEntry {
    pub key: String,
    pub label: String,
    pub hint: Option<String>,
    pub action: PaletteAction,
    pub icon: IconName,
    /// Opens a second level.
    pub submenu: bool,
    /// The keymap action, whose shortcut Ctrl-Enter changes.
    pub action_id: Option<Action>,
}

pub struct PaletteSession<'a> {
    pub machine_key: &'a str,
    pub machine_name: &'a str,
    pub id: &'a str,
    pub label: &'a str,
    pub current: bool,
}

/// What the palette is built from.
pub struct PaletteContext<'a> {
    pub sessions: &'a [PaletteSession<'a>],
    /// The connected machines: (key, name).
    pub machines: &'a [(&'a str, &'a str)],
    /// The current session's tab names, in order.
    pub tabs: &'a [String],
    /// (name, dark).
    pub themes: &'a [(String, bool)],
    pub has_session: bool,
    pub keymap: &'a Keymap,
}

/// Every session as (machine key, session id), machines in sidebar order and each one's
/// sessions in its own order: what Alt-1…9 count through.
pub fn session_order(machines: &[(&str, &[&str])]) -> Vec<(String, String)> {
    machines.iter().flat_map(|(m, ids)| ids.iter().map(move |id| (m.to_string(), id.to_string()))).collect()
}

/// A session's name in lists: its label, or the end of its id.
pub fn session_name(id: &str, label: &str) -> String {
    if label.is_empty() {
        let n = id.chars().count();
        id.chars().skip(n.saturating_sub(6)).collect()
    } else {
        label.to_string()
    }
}

fn entry(key: String, label: String, hint: Option<String>, action: PaletteAction, icon: IconName) -> PaletteEntry {
    PaletteEntry { key, label, hint, action, icon, submenu: false, action_id: None }
}

fn panel_name(p: Panel) -> &'static str {
    match p {
        Panel::Sessions => t("Sessions", "会话列表"),
        Panel::Files => t("Files", "文件栏"),
        Panel::Preview => t("Preview", "预览"),
        Panel::Transfers => t("Transfers", "传输列表"),
    }
}

/// The rows of a submenu.
fn leaves(cx: &PaletteContext, sub: Sub) -> Vec<PaletteEntry> {
    match sub {
        Sub::Sessions => cx
            .sessions
            .iter()
            .filter(|s| !s.current)
            .map(|s| {
                entry(
                    format!("open:{}:{}", s.machine_key, s.id),
                    format!("{} / {}", s.machine_name, session_name(s.id, s.label)),
                    None,
                    PaletteAction::Open { machine: s.machine_key.into(), session: s.id.into() },
                    IconName::SquareTerminal,
                )
            })
            .collect(),
        Sub::NewSessionOn => cx
            .machines
            .iter()
            .map(|(key, name)| entry(format!("new:{key}"), name.to_string(), None, PaletteAction::NewSession(key.to_string()), IconName::Plus))
            .collect(),
        Sub::Tabs if cx.has_session => cx
            .tabs
            .iter()
            .enumerate()
            .map(|(i, name)| entry(format!("tab:{i}"), name.clone(), (i < 9).then(|| format!("{} {}", cx.keymap.prefix().display(), i + 1)), PaletteAction::Tab(i), IconName::SquareTerminal))
            .collect(),
        Sub::Tabs => Vec::new(),
        Sub::Theme => cx
            .themes
            .iter()
            .map(|(name, dark)| {
                let kind = if *dark { t("dark", "深色") } else { t("light", "浅色") };
                entry(format!("theme:{name}"), format!("{name} ({kind})"), None, PaletteAction::Theme(name.clone()), IconName::Palette)
            })
            .collect(),
        Sub::MovePanel => {
            let mut out = Vec::new();
            for p in [Panel::Sessions, Panel::Files, Panel::Preview, Panel::Transfers] {
                for (side, where_) in [(Side::Left, t("left", "左侧")), (Side::Right, t("right", "右侧")), (Side::Bottom, t("bottom", "底部"))] {
                    out.push(entry(format!("move:{p:?}:{side:?}"), format!("{} → {where_}", panel_name(p)), None, PaletteAction::MovePanel(p, side), IconName::FolderTree));
                }
            }
            out
        }
    }
}

/// The rows at `level` (None: the top). At the top, an empty query shows the commands and
/// the submenus; a query searches the commands and every submenu's rows.
pub fn palette_entries(cx: &PaletteContext, level: Option<Sub>, query_empty: bool) -> Vec<PaletteEntry> {
    use Command::*;
    if let Some(sub) = level {
        return leaves(cx, sub);
    }
    let prefix = cx.keymap.prefix().display();
    let commands: [(Command, &str, &str, Option<&str>, bool, Option<Action>, IconName); 16] = [
        (NewTab, "New tab", "新建 tab", Some("c"), true, Some(Action::NewTab), IconName::Plus),
        (SplitRight, "Split right", "向右分屏", Some("%"), true, Some(Action::SplitRight), IconName::SquareTerminal),
        (SplitDown, "Split down", "向下分屏", Some("\""), true, Some(Action::SplitDown), IconName::SquareTerminal),
        (Zoom, "Zoom pane", "放大 pane", Some("z"), true, Some(Action::Zoom), IconName::SquareTerminal),
        (Search, "Search scrollback", "搜索回滚内容", Some("/"), true, Some(Action::Search), IconName::Search),
        (ClosePane, "Close pane", "关闭 pane", Some("x"), true, Some(Action::ClosePane), IconName::X),
        (RenameTab, "Rename tab", "重命名 tab", Some(","), true, Some(Action::RenameTab), IconName::SquareTerminal),
        (RenameSession, "Rename session", "重命名 session", Some("$"), true, Some(Action::RenameSession), IconName::SquareTerminal),
        (CloseSession, "Close session", "关闭 session", None, true, Some(Action::CloseSession), IconName::X),
        (NewSession, "New session", "新建 session", Some("N"), false, Some(Action::NewSession), IconName::Plus),
        (ToggleSidebar, "Toggle sidebar", "显示/隐藏侧栏", Some("s"), false, Some(Action::ToggleSidebar), IconName::SquareTerminal),
        (ToggleFiles, "Toggle file panel", "显示/隐藏文件栏", Some("e"), false, Some(Action::ToggleFiles), IconName::FolderTree),
        (Settings, "Settings", "设置", None, false, Some(Action::Settings), IconName::Settings),
        (Save, "Save file", "保存文件", None, false, None, IconName::FileText),
        (ToggleTransfers, "Toggle transfers", "显示/隐藏传输列表", None, false, Some(Action::ToggleTransfers), IconName::ArrowUpDown),
        (ServerInfo, "Server info", "服务端信息", Some("S"), false, Some(Action::ServerInfo), IconName::Info),
    ];
    let mut out = Vec::new();
    for (cmd, en, zh, key, needs_session, action_id, icon) in commands {
        if needs_session && !cx.has_session {
            continue;
        }
        let hint = action_id.and_then(|a| cx.keymap.hint(a)).or_else(|| key.map(|k| format!("{prefix} {k}")));
        out.push(PaletteEntry { key: format!("cmd:{cmd:?}"), label: t(en, zh).into(), hint, action: PaletteAction::Run(cmd), icon, submenu: false, action_id });
    }
    out.push(PaletteEntry {
        key: "act:SessionSwitcher".into(),
        label: Action::SessionSwitcher.label(),
        hint: cx.keymap.hint(Action::SessionSwitcher),
        action: PaletteAction::Act(Action::SessionSwitcher),
        icon: IconName::SquareTerminal,
        submenu: false,
        action_id: Some(Action::SessionSwitcher),
    });
    for sub in Sub::ALL {
        let rows = leaves(cx, sub);
        if rows.is_empty() {
            continue;
        }
        if query_empty {
            out.push(PaletteEntry {
                key: format!("sub:{sub:?}"),
                label: sub.label().into(),
                hint: None,
                action: PaletteAction::Enter(sub),
                icon: sub.icon(),
                submenu: true,
                action_id: None,
            });
        } else {
            out.extend(rows.into_iter().map(|mut e| {
                e.label = format!("{}: {}", sub.label(), e.label);
                e
            }));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::Keymap;

    fn sess<'a>(m: &'a str, name: &'a str, id: &'a str, label: &'a str, current: bool) -> PaletteSession<'a> {
        PaletteSession { machine_key: m, machine_name: name, id, label, current }
    }

    struct Fx {
        sessions: Vec<PaletteSession<'static>>,
        machines: Vec<(&'static str, &'static str)>,
        tabs: Vec<String>,
        themes: Vec<(String, bool)>,
        keymap: Keymap,
    }

    fn fx() -> Fx {
        Fx {
            sessions: vec![sess("local", "This computer", "s1", "work", true), sess("local", "This computer", "s2", "", false), sess("m:dev", "dev", "s3", "api", false)],
            machines: vec![("local", "This computer"), ("m:dev", "dev")],
            tabs: vec!["zsh".into(), "vim".into(), "logs".into()],
            themes: vec![("One Dark".into(), true), ("GitHub Light".into(), false)],
            keymap: Keymap::defaults(),
        }
    }

    fn ctx<'a>(f: &'a Fx, has_session: bool) -> PaletteContext<'a> {
        PaletteContext { sessions: &f.sessions, machines: &f.machines, tabs: &f.tabs, themes: &f.themes, has_session, keymap: &f.keymap }
    }

    #[test]
    fn commands_need_a_session() {
        let f = fx();
        let e = palette_entries(&ctx(&f, false), None, true);
        let has = |a: PaletteAction| e.iter().any(|x| x.action == a);
        assert!(!has(PaletteAction::Run(Command::SplitRight)));
        assert!(!has(PaletteAction::Run(Command::ClosePane)));
        assert!(has(PaletteAction::Run(Command::Settings)));
        assert!(has(PaletteAction::Run(Command::ServerInfo)));
        // Without a session there are no tabs to switch to.
        assert!(!has(PaletteAction::Enter(Sub::Tabs)));
    }

    #[test]
    fn top_level_shows_submenus() {
        let f = fx();
        let e = palette_entries(&ctx(&f, true), None, true);
        let subs: Vec<&PaletteEntry> = e.iter().filter(|x| x.submenu).collect();
        assert_eq!(subs.len(), 5, "{:?}", subs.iter().map(|x| &x.label).collect::<Vec<_>>());
        assert!(!e.iter().any(|x| matches!(x.action, PaletteAction::Theme(_))));
        assert!(!e.iter().any(|x| matches!(x.action, PaletteAction::Open { .. })));
    }

    #[test]
    fn search_reaches_leaves() {
        let f = fx();
        let e = palette_entries(&ctx(&f, true), None, false);
        assert!(e.iter().any(|x| x.action == PaletteAction::Theme("GitHub Light".into()) && x.label.contains("GitHub Light") && x.label.contains(':')));
        assert!(e.iter().any(|x| x.action == PaletteAction::Open { machine: "m:dev".into(), session: "s3".into() }));
        assert!(!e.iter().any(|x| x.submenu));
    }

    #[test]
    fn inside_sub_only_leaves() {
        let f = fx();
        let e = palette_entries(&ctx(&f, true), Some(Sub::Tabs), true);
        assert_eq!(e.len(), 3);
        assert!(e.iter().all(|x| matches!(x.action, PaletteAction::Tab(_))));
        assert_eq!(e[1].action, PaletteAction::Tab(1));
        let e = palette_entries(&ctx(&f, true), Some(Sub::Sessions), true);
        // The current session isn't offered; a session with no label shows the end of its id.
        assert_eq!(e.len(), 2);
        assert!(e.iter().any(|x| x.label.contains("s2")));
    }

    #[test]
    fn hints_from_keymap() {
        let mut f = fx();
        let e = palette_entries(&ctx(&f, true), None, true);
        let new_tab = e.iter().find(|x| x.action == PaletteAction::Run(Command::NewTab)).unwrap();
        assert_eq!(new_tab.action_id, Some(Action::NewTab));
        if !cfg!(target_os = "macos") {
            assert_eq!(new_tab.hint.as_deref(), Some("Ctrl-Shift-T"));
        }
        let s = crate::config::ShortcutSettings { prefix: None, bindings: [("new_tab".to_string(), String::new())].into() };
        f.keymap = Keymap::from_settings(&s).0;
        let e = palette_entries(&ctx(&f, true), None, true);
        let new_tab = e.iter().find(|x| x.action == PaletteAction::Run(Command::NewTab)).unwrap();
        assert_eq!(new_tab.hint.as_deref(), Some(format!("{} c", f.keymap.prefix().display()).as_str()));
    }

    #[test]
    fn palette_opens_the_switcher() {
        let f = fx();
        let e = palette_entries(&ctx(&f, false), None, true);
        let sw = e.iter().find(|x| x.action == PaletteAction::Act(Action::SessionSwitcher)).expect("a switcher entry");
        assert_eq!(sw.action_id, Some(Action::SessionSwitcher));
        assert_eq!(sw.hint, f.keymap.hint(Action::SessionSwitcher));
    }

    #[test]
    fn keys_are_unique() {
        let f = fx();
        for (level, empty) in [(None, true), (None, false), (Some(Sub::Sessions), true), (Some(Sub::Theme), true), (Some(Sub::MovePanel), true)] {
            let e = palette_entries(&ctx(&f, true), level, empty);
            let mut keys: Vec<&str> = e.iter().map(|x| x.key.as_str()).collect();
            let n = keys.len();
            keys.sort();
            keys.dedup();
            assert_eq!(keys.len(), n, "{level:?} {empty}");
        }
    }

    #[test]
    fn session_order_follows_sidebar() {
        let a: &[&str] = &["s1", "s2"];
        let b: &[&str] = &["s3"];
        let o = session_order(&[("local", a), ("m:dev", b)]);
        let want: Vec<(String, String)> = [("local", "s1"), ("local", "s2"), ("m:dev", "s3")].iter().map(|(m, s)| (m.to_string(), s.to_string())).collect();
        assert_eq!(o, want);
        assert!(session_order(&[]).is_empty());
    }
}
