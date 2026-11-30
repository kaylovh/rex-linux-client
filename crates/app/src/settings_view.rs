//! The settings sheet: a sidebar of pages (searchable, with back and forward) and cards of
//! rows, laid out like the Rex app's settings on the Mac. Changes apply as they are made.

use gpui_cn::{Button, ButtonSize, Input, Switch};
use gpui_kit::assets::IconName;
use gpui_kit::base::input::{InputEvent, InputState};
use gpui_kit::base::Disableable as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Div, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, InteractiveElement as _,
    IntoElement, KeyDownEvent, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    Window, div, px, rgb,
};
use rexterm::terminal::{TerminalAppearance, TerminalConfig};
use serde_json::Value;

use crate::config::{FontSettings, Language, MachineConfig, Settings, ShortcutSettings, ShownHosts};
use crate::keys::{Action, Group, Keymap, Shortcut, Target, accept, default_prefix, default_shortcut, warns_terminal};
use crate::hosts::{shown_for, toggle_shown};
use crate::i18n::t;
use crate::machines::validate_machine;
use crate::open_rules::{OpenRules, parse_list};
use crate::style::*;

/// The terminal's look from the settings; what isn't set follows the theme.
pub fn terminal_config(font: &FontSettings) -> TerminalConfig {
    let mut a = TerminalAppearance::default();
    if let Some(f) = &font.family {
        a = a.with_font_family(f.clone());
    }
    if let Some(s) = font.size.filter(|s| (6.0..=72.0).contains(s)) {
        a = a.with_font_size(px(s));
    }
    if !font.fallbacks.is_empty() {
        a = a.with_font_fallbacks(font.fallbacks.clone());
    }
    TerminalConfig::default().with_appearance(a).with_colors(crate::theme::terminal_colors(&crate::theme::current()))
}

/// The font fields as typed: empty means "the theme's"; the fallbacks are comma-separated.
pub fn parse_font(family: &str, size: &str, fallbacks: &str) -> Result<FontSettings, String> {
    let family = Some(family.trim().to_string()).filter(|f| !f.is_empty());
    let size = match size.trim() {
        "" => None,
        s => match s.parse::<f32>() {
            Ok(v) if (6.0..=72.0).contains(&v) => Some(v),
            _ => return Err(t("The font size must be a number from 6 to 72.", "字号必须是 6 到 72 之间的数字。").into()),
        },
    };
    let fallbacks = fallbacks.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect();
    Ok(FontSettings { family, size, fallbacks })
}

/// One server's Rex hosts, for choosing which the sidebar shows.
pub struct HostGroup {
    pub server: String,
    pub name: String,
    pub labels: Vec<String>,
    pub default_visible: bool,
}

/// A machine whose Rex server the Server page can show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerMachine {
    pub key: String,
    pub name: String,
    pub connected: bool,
}

/// What the Server page knows about the chosen server.
#[derive(Debug, Clone, PartialEq)]
pub enum ServerInfo {
    Loading,
    NotConnected,
    Failed(String),
    Ready { version: Value, status: Value, clients: Value },
}

pub enum SettingsEvent {
    /// The settings as now edited: save and apply them.
    Save(Settings),
    Close,
    /// Show this machine's server on the Server page (ask it about itself).
    LoadServer(String),
    ReloadConfig(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Server,
    General,
    Files,
    Hosts,
    Themes,
    Terminal,
    Shortcuts,
}

impl Page {
    pub const ALL: [Page; 7] = [Page::Server, Page::General, Page::Files, Page::Hosts, Page::Themes, Page::Terminal, Page::Shortcuts];

    pub fn title(self) -> &'static str {
        match self {
            Page::Server => t("Server", "服务器"),
            Page::General => t("General", "通用"),
            Page::Files => t("Files", "文件"),
            Page::Hosts => t("Remote Hosts", "远程主机"),
            Page::Themes => t("Themes", "主题"),
            Page::Terminal => t("Terminal", "终端"),
            Page::Shortcuts => t("Shortcuts", "快捷键"),
        }
    }

    fn icon(self) -> IconName {
        match self {
            Page::Server => IconName::HardDrive,
            Page::General => IconName::Settings,
            Page::Files => IconName::FolderTree,
            Page::Hosts => IconName::Globe,
            Page::Themes => IconName::Palette,
            Page::Terminal => IconName::SquareTerminal,
            Page::Shortcuts => IconName::Command,
        }
    }

    /// The icon tile's color, as on the Mac.
    fn tint(self) -> u32 {
        match self {
            Page::Server => crate::theme::tile::SERVER,
            Page::General => crate::theme::tile::GENERAL,
            Page::Files => crate::theme::tile::FILES,
            Page::Hosts => crate::theme::tile::HOSTS,
            Page::Themes => crate::theme::tile::THEMES,
            Page::Terminal => crate::theme::tile::TERMINAL,
            Page::Shortcuts => crate::theme::tile::SHORTCUTS,
        }
    }

    /// Words a search finds the page by, in both languages.
    fn keywords(self) -> &'static str {
        match self {
            Page::Server => "server rex version api compatible tailscale process sessions clients config reload uptime running 服务器 服务端 版本 兼容 配置 重新加载 运行",
            Page::General => "general language english chinese app icon 通用 语言 英文 中文 图标",
            Page::Files => "files file open click preview text code images extensions downloads folder 文件 打开 点击 预览 文本 代码 图片 扩展名 下载 目录",
            Page::Hosts => "remote hosts machines ssh address add remove rex hosts sidebar 远程 主机 机器 地址 添加 移除 侧栏",
            Page::Themes => "themes theme colors colours dark light appearance palette window opacity transparency transparent blur 主题 颜色 深色 浅色 外观 配色 窗口 透明 透明度 不透明度 模糊",
            Page::Terminal => "terminal option alt keyboard 键盘 font family size fallbacks emoji cjk 终端 字体 字号 备用",
            Page::Shortcuts => "shortcuts keys keyboard prefix ctrl-b bindings 快捷键 按键 键盘 前缀",
        }
    }
}

/// The pages a search finds: by title (in either language) or keyword; all for an empty one.
pub fn matching_pages(query: &str) -> Vec<Page> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Page::ALL.to_vec();
    }
    Page::ALL
        .into_iter()
        .filter(|p| {
            let hay = format!("{} {} {}", p.title(), en_title(*p), p.keywords()).to_lowercase();
            q.split_whitespace().all(|w| hay.contains(w))
        })
        .collect()
}

fn en_title(p: Page) -> &'static str {
    match p {
        Page::Server => "Server",
        Page::General => "General",
        Page::Files => "Files",
        Page::Hosts => "Remote Hosts",
        Page::Themes => "Themes",
        Page::Terminal => "Terminal",
        Page::Shortcuts => "Shortcuts",
    }
}

/// Seconds since 1970 for an RFC 3339 time such as "2026-11-23T01:07:30.94Z" or
/// "2026-11-28T11:47:00-05:00".
pub fn parse_rfc3339(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || !matches!(b[10], b'T' | b't' | b' ') || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let num = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (y, mo, d, h, mi, se) = (num(0..4)?, num(5..7)?, num(8..10)?, num(11..13)?, num(14..16)?, num(17..19)?);
    let mut rest = &s[19..];
    if let Some(r) = rest.strip_prefix('.') {
        rest = r.trim_start_matches(|c: char| c.is_ascii_digit());
    }
    let offset = match rest {
        "Z" | "z" => 0,
        r if (r.starts_with('+') || r.starts_with('-')) && r.len() == 6 && &r[3..4] == ":" => {
            let v = r[1..3].parse::<i64>().ok()? * 3600 + r[4..6].parse::<i64>().ok()? * 60;
            if r.starts_with('-') { -v } else { v }
        }
        _ => return None,
    };
    // Days from the civil date (Howard Hinnant's algorithm).
    let y2 = if mo <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * (mo + if mo > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some(days * 86400 + h * 3600 + mi * 60 + se - offset)
}

/// "20m", "3h 5m", "2d 4h"; in Chinese "20 分钟", "3 小时 5 分钟", "2 天 4 小时".
pub fn short_duration(secs: i64) -> String {
    let secs = secs.max(0);
    let (d, h, m) = (secs / 86400, secs % 86400 / 3600, secs % 3600 / 60);
    let zh = crate::i18n::zh();
    let unit = |n: i64, en: &str, cn: &str| if zh { format!("{n} {cn}") } else { format!("{n}{en}") };
    if d > 0 {
        format!("{} {}", unit(d, "d", "天"), unit(h, "h", "小时"))
    } else if h > 0 {
        format!("{} {}", unit(h, "h", "小时"), unit(m, "m", "分钟"))
    } else {
        unit(m.max(if secs < 60 { 0 } else { 1 }), "m", "分钟")
    }
}

/// Whether this app can use a server that speaks `server` (its API revision): a newer
/// server serves older apps; an older one may lack what the app asks for.
pub fn compatible(server: u64, app: u64) -> bool {
    server >= app
}

fn now_secs() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// The shortcut being recorded, if the page that shows it is open: keys go to the
/// recorder only there.
pub fn active_recording(page: Page, recording: Option<Target>) -> Option<Target> {
    recording.filter(|_| page == Page::Shortcuts)
}

/// The sheet's fields, applied as they change.
pub struct SettingsView {
    page: Page,
    back: Vec<Page>,
    forward: Vec<Page>,
    search: Entity<InputState>,
    /// The settings as last saved; what the fields started from.
    base: Settings,
    language: Language,
    machines: Vec<MachineConfig>,
    /// The machine is pinned with -S: the list is shown but not edited here.
    pinned: bool,
    family: Entity<InputState>,
    size: Entity<InputState>,
    fallbacks: Entity<InputState>,
    new_name: Entity<InputState>,
    new_endpoint: Entity<InputState>,
    adding: bool,
    error: Option<String>,
    focus: FocusHandle,
    host_groups: Vec<HostGroup>,
    shown_hosts: Vec<ShownHosts>,
    downloads: Entity<InputState>,
    theme: Option<String>,
    window_opacity: Option<u8>,
    window_blur: bool,
    option_types: bool,
    open_text: bool,
    open_images: bool,
    open_also: Entity<InputState>,
    open_never: Entity<InputState>,
    icon: Entity<InputState>,
    config_dir: Option<std::path::PathBuf>,
    servers: Vec<ServerMachine>,
    server: Option<String>,
    server_info: ServerInfo,
    server_message: Option<String>,
    shortcuts: ShortcutSettings,
    /// Waiting for the key of a new shortcut.
    recording: Option<Target>,
    /// Why the last key pressed while recording can't be used.
    record_note: Option<String>,
    /// A recorded shortcut another one already has: (for, the shortcut, its user).
    conflict: Option<(Target, Shortcut, Target)>,
    /// Just bound to a key terminal programs use.
    warned: Option<Target>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<SettingsEvent> for SettingsView {}

impl Focusable for SettingsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl SettingsView {
    pub fn new(settings: &Settings, pinned: bool, host_groups: Vec<HostGroup>, servers: Vec<ServerMachine>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = |value: String, placeholder: &'static str, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).placeholder(placeholder).default_value(value))
        };
        let f = &settings.font;
        let family = input(f.family.clone().unwrap_or_default(), t("theme font", "主题字体"), window, cx);
        let size = input(f.size.map(|s| s.to_string()).unwrap_or_default(), t("theme size", "主题字号"), window, cx);
        let fallbacks = input(f.fallbacks.join(", "), "Noto Color Emoji, Symbols Nerd Font Mono", window, cx);
        let downloads = input(settings.download_dir.clone().unwrap_or_default(), "~/Downloads", window, cx);
        let rules = &settings.open_files;
        let open_also = input(rules.also.join(", "), t("e.g. dat, out", "例如 dat, out"), window, cx);
        let open_never = input(rules.never.join(", "), t("e.g. log, csv", "例如 log, csv"), window, cx);
        let icon = input(settings.icon.clone().unwrap_or_default(), t("rexa's icon (PNG or SVG file)", "rexa 默认图标(PNG 或 SVG 文件)"), window, cx);
        let search = input(String::new(), t("Search Settings", "搜索设置"), window, cx);
        let mut subs = Vec::new();
        // Text fields apply on Enter or when the field is left.
        for e in [&family, &size, &fallbacks, &downloads, &open_also, &open_never, &icon] {
            subs.push(cx.subscribe_in(e, window, |this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    this.commit(cx);
                }
            }));
        }
        subs.push(cx.subscribe_in(&search, window, |this, _, ev: &InputEvent, _, cx| match ev {
            InputEvent::Change => {
                let found = matching_pages(&this.query(cx));
                if !found.contains(&this.page)
                    && let Some(first) = found.first()
                {
                    this.page = *first;
                }
                cx.notify();
            }
            InputEvent::PressEnter { .. } => {
                if let Some(first) = matching_pages(&this.query(cx)).first() {
                    this.go(*first, cx);
                }
            }
            _ => {}
        }));
        let server = servers.iter().find(|s| s.key == "local").or(servers.first()).map(|s| s.key.clone());
        Self {
            page: Page::Server,
            back: Vec::new(),
            forward: Vec::new(),
            search,
            base: settings.clone(),
            language: settings.language,
            machines: settings.machines.clone(),
            pinned,
            family,
            size,
            fallbacks,
            new_name: input(String::new(), t("Name, e.g. Thinkpad P1", "名称,如 Thinkpad P1"), window, cx),
            new_endpoint: input(String::new(), "ssh://user@host", window, cx),
            adding: false,
            error: None,
            focus: cx.focus_handle(),
            host_groups,
            shown_hosts: settings.shown_hosts.clone(),
            downloads,
            theme: settings.theme.clone(),
            window_opacity: settings.window_opacity,
            window_blur: settings.window_blur,
            option_types: settings.option_types,
            open_text: rules.text,
            open_images: rules.images,
            open_also,
            open_never,
            icon,
            config_dir: crate::config::config_dir(|k| std::env::var(k).ok()),
            servers,
            server,
            server_info: ServerInfo::Loading,
            server_message: None,
            shortcuts: settings.shortcuts.clone(),
            recording: None,
            record_note: None,
            conflict: None,
            warned: None,
            _subs: subs,
        }
    }

    /// The server the Server page shows (the workspace asks it, then calls set_server_info).
    pub fn server_key(&self) -> Option<String> {
        self.server.clone()
    }

    pub fn set_server_info(&mut self, key: &str, info: ServerInfo, cx: &mut Context<Self>) {
        if self.server.as_deref() == Some(key) {
            self.server_info = info;
            cx.notify();
        }
    }

    pub fn set_server_message(&mut self, key: &str, message: String, cx: &mut Context<Self>) {
        if self.server.as_deref() == Some(key) {
            self.server_message = Some(message);
            cx.notify();
        }
    }

    pub fn set_error(&mut self, error: String, cx: &mut Context<Self>) {
        self.error = Some(error);
        cx.notify();
    }

    /// The workspace saved and applied `s`.
    pub fn saved(&mut self, s: Settings, cx: &mut Context<Self>) {
        self.base = s;
        self.error = None;
        cx.notify();
    }

    fn query(&self, cx: &App) -> String {
        self.search.read(cx).value().to_string()
    }

/// Opens the Remote Hosts page's "Add Remote Host" form.
    pub fn start_add_host(&mut self, cx: &mut Context<Self>) {
        self.go(Page::Hosts, cx);
        self.adding = true;
        cx.notify();
    }

    pub fn go(&mut self, page: Page, cx: &mut Context<Self>) {
        if page != Page::Shortcuts {
            self.stop_recording();
        }
        if page != self.page {
            self.back.push(self.page);
            self.forward.clear();
            self.page = page;
        }
        cx.notify();
    }

    fn step(&mut self, older: bool, cx: &mut Context<Self>) {
        let (from, to) = if older { (&mut self.back, &mut self.forward) } else { (&mut self.forward, &mut self.back) };
        if let Some(p) = from.pop() {
            to.push(self.page);
            self.page = p;
            if p != Page::Shortcuts {
                self.stop_recording();
            }
            cx.notify();
        }
    }

    fn pick_server(&mut self, key: String, cx: &mut Context<Self>) {
        if self.server.as_deref() != Some(key.as_str()) {
            self.server = Some(key.clone());
            self.server_info = ServerInfo::Loading;
            self.server_message = None;
            cx.emit(SettingsEvent::LoadServer(key));
            cx.notify();
        }
    }

    fn download_value(&self, cx: &App) -> Option<String> {
        Some(self.downloads.read(cx).value().trim().to_string()).filter(|d| !d.is_empty())
    }

    fn host_visible(&self, group: &HostGroup, label: &str) -> bool {
        shown_for(&self.shown_hosts, &group.server).map_or(group.default_visible, |s| s.iter().any(|l| l == label))
    }

    fn toggle_host(&mut self, group: usize, label: &str, cx: &mut Context<Self>) {
        let Some(g) = self.host_groups.get(group) else { return };
        let visible: Vec<String> = g.labels.iter().filter(|l| self.host_visible(g, l)).cloned().collect();
        let server = g.server.clone();
        toggle_shown(&mut self.shown_hosts, &server, label, &visible);
        self.commit(cx);
    }

    fn add_machine(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.new_name.read(cx).value().to_string();
        let endpoint = self.new_endpoint.read(cx).value().to_string();
        match validate_machine(&name, &endpoint, &self.machines) {
            Ok(m) => {
                self.machines.push(m);
                self.error = None;
                self.adding = false;
                self.new_name.update(cx, |i, cx| i.set_value("", window, cx));
                self.new_endpoint.update(cx, |i, cx| i.set_value("", window, cx));
                self.commit(cx);
            }
            Err(e) => self.error = Some(e.text()),
        }
        cx.notify();
    }

    /// The settings as the fields have them, or why they can't be used.
    fn current(&self, cx: &App) -> Result<Settings, String> {
        let read = |e: &Entity<InputState>| e.read(cx).value().to_string();
        let font = parse_font(&read(&self.family), &read(&self.size), &read(&self.fallbacks))?;
        Ok(Settings {
            language: self.language,
            machines: self.machines.clone(),
            font,
            shown_hosts: self.shown_hosts.clone(),
            download_dir: self.download_value(cx),
            theme: self.theme.clone(),
            window_opacity: self.window_opacity.filter(|&o| o < 100),
            window_blur: self.window_blur,
            option_types: self.option_types,
            open_files: OpenRules { text: self.open_text, images: self.open_images, also: parse_list(&read(&self.open_also)), never: parse_list(&read(&self.open_never)) },
            icon: Some(self.icon.read(cx).value().trim().to_string()).filter(|s| !s.is_empty()),
            shortcuts: self.shortcuts.clone(),
            ..self.base.clone()
        })
    }

    /// Applies what changed (the workspace saves it and answers with saved or set_error).
    fn commit(&mut self, cx: &mut Context<Self>) {
        match self.current(cx) {
            Ok(s) if s != self.base => cx.emit(SettingsEvent::Save(s)),
            Ok(_) => self.error = None,
            Err(e) => self.error = Some(e),
        }
        cx.notify();
    }

    fn browse(&mut self, target: Entity<InputState>, directories: bool, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(gpui_kit::PathPromptOptions { files: !directories, directories, multiple: false, prompt: None });
        let this = cx.weak_entity();
        window
            .spawn(cx, async move |cx| {
                if let Ok(Ok(Some(mut paths))) = picked.await
                    && let Some(p) = paths.pop()
                {
                    let _ = cx.update(|window, cx| {
                        target.update(cx, |i, cx| i.set_value(p.to_string_lossy().into_owned(), window, cx));
                        let _ = this.update(cx, |this, cx| this.commit(cx));
                    });
                }
            })
            .detach();
    }

    // ---- the sidebar ------------------------------------------------------------------

    fn nav_item(&self, page: Page, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette();
        let on = page == self.page;
        let server_line = (page == Page::Server).then(|| self.server_status_line());
        let big = server_line.is_some();
        div()
            .id(SharedString::from(format!("nav-{page:?}")))
            .flex()
            .items_center()
            .gap_3()
            .px_2()
            .py(px(if big { 8. } else { 5. }))
            .rounded_lg()
            .cursor_pointer()
            .when(on, |d| d.bg(rgb(p.selected)))
            .when(!on, |d| d.hover(|s| s.bg(rgb(p.hover))))
            .child(tile(page.icon(), page.tint(), if big { 34. } else { 24. }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(div().text_sm().text_color(rgb(p.text)).when(on, |d| d.font_weight(FontWeight::SEMIBOLD)).child(page.title()))
                    .children(server_line.map(|s| div().text_xs().text_color(rgb(p.muted)).child(s))),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.go(page, cx)))
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> Div {
        let p = palette();
        let found = matching_pages(&self.query(cx));
        let searching = found.len() != Page::ALL.len();
        let mut list = div().flex().flex_col().gap_0p5();
        if searching {
            for page in &found {
                list = list.child(self.nav_item(*page, cx));
            }
            if found.is_empty() {
                list = list.child(div().px_2().py_2().text_sm().text_color(rgb(p.muted)).child(t("No results", "没有结果")));
            }
        } else {
            let groups: [&[Page]; 4] = [&[Page::Server], &[Page::General, Page::Files, Page::Hosts], &[Page::Themes], &[Page::Terminal, Page::Shortcuts]];
            for (i, g) in groups.iter().enumerate() {
                if i > 0 {
                    list = list.child(div().h(px(14.)));
                }
                for page in *g {
                    list = list.child(self.nav_item(*page, cx));
                }
            }
        }
        div()
            .w(px(232.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .gap_3()
            .px_3()
            .pt_4()
            .bg(rgb(p.sidebar))
            .border_r_1()
            .border_color(rgb(p.line))
            .child(Input::new(&self.search).prefix(gpui_component::Icon::new(IconName::Search).size(px(14.)).text_color(rgb(p.muted))))
            .child(list)
    }

    fn server_status_line(&self) -> String {
        match &self.server_info {
            ServerInfo::Ready { .. } => t("Running", "运行中").into(),
            ServerInfo::Loading => t("Checking…", "正在检查…").into(),
            ServerInfo::NotConnected => t("Not connected", "未连接").into(),
            ServerInfo::Failed(_) => t("Not answering", "没有响应").into(),
        }
    }

    // ---- the pages --------------------------------------------------------------------

    fn render_server(&self, cx: &mut Context<Self>) -> Div {
        let p = palette();
        let mut col = div().flex().flex_col();
        if self.servers.len() > 1 {
            let mut chooser = div().flex().flex_wrap().gap_2().pb_3();
            for s in &self.servers {
                let key = s.key.clone();
                let b = Button::new(SharedString::from(format!("server-pick-{}", s.key)))
                    .size(ButtonSize::Sm)
                    .label(s.name.clone())
                    .on_click(cx.listener(move |this, _, _, cx| this.pick_server(key.clone(), cx)));
                chooser = chooser.child(if self.server.as_deref() == Some(s.key.as_str()) { b.primary() } else { b.outline() });
            }
            col = col.child(chooser);
        }
        let name = self.server.as_ref().and_then(|k| self.servers.iter().find(|s| &s.key == k)).map(|s| s.name.clone()).unwrap_or_default();
        let subtitle = match &self.server_info {
            ServerInfo::Ready { status, .. } => match status["started_at"].as_str().and_then(parse_rfc3339) {
                Some(at) => format!("{} {}", t("Running for", "已运行"), short_duration(now_secs() - at)),
                None => t("Running", "运行中").into(),
            },
            ServerInfo::Failed(e) => format!("{}{e}", t("Can't ask the server: ", "无法读取服务端信息:")),
            _ => self.server_status_line(),
        };
        let key = self.server.clone();
        let k2 = key.clone();
        let ready = matches!(self.server_info, ServerInfo::Ready { .. });
        col = col.child(
            card().child(
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .px_4()
                    .py_4()
                    .child(tile(IconName::HardDrive, Page::Server.tint(), 44.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(div().text_base().font_weight(FontWeight::SEMIBOLD).text_color(rgb(p.text)).child(format!("Rex Server · {name}")))
                            .child(div().text_sm().text_color(rgb(p.muted)).child(subtitle)),
                    )
                    .child(
                        Button::new("server-refresh").ghost().size(ButtonSize::Sm).icon(IconName::RefreshCw).tooltip(t("Refresh", "刷新")).on_click(cx.listener(
                            move |this, _, _, cx| {
                                if let Some(k) = key.clone() {
                                    this.server_info = ServerInfo::Loading;
                                    cx.emit(SettingsEvent::LoadServer(k));
                                    cx.notify();
                                }
                            },
                        )),
                    )
                    .child(Button::new("server-reload").outline().size(ButtonSize::Sm).label(t("Reload Config", "重新加载配置")).disabled(!ready).on_click(cx.listener(
                        move |_, _, _, cx| {
                            if let Some(k) = k2.clone() {
                                cx.emit(SettingsEvent::ReloadConfig(k));
                            }
                        },
                    ))),
            ),
        );
        if let Some(m) = &self.server_message {
            col = col.child(note(m.clone()));
        }
        let ServerInfo::Ready { version, status, clients } = &self.server_info else { return col };
        let server_api = version["api_revision"].as_u64().unwrap_or(0);
        let app_api = u64::from(rex_proto::API_REVISION);
        let ok = compatible(server_api, app_api);
        col = col.child(section(t("Server Version", "服务端版本"))).child(
            card()
                .child(row(
                    t("Installed", "已安装"),
                    Some(format!("{} · {}", name, version["platform"].as_str().unwrap_or(""))),
                    div().text_sm().text_color(rgb(p.muted)).child(version["rex_version"].as_str().unwrap_or("?").to_string()),
                ))
                .child(divider())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_4()
                        .py_3()
                        .child(
                            gpui_component::Icon::new(if ok { IconName::CircleCheck } else { IconName::Info })
                                .size(px(16.))
                                .text_color(rgb(if ok { p.success } else { p.warning })),
                        )
                        .child(div().flex_1().text_sm().text_color(rgb(p.text)).child(if ok {
                            t("Fully compatible with this app", "与本程序完全兼容").to_string()
                        } else {
                            t("This server is older than this app; update Rex on it", "服务端比本程序旧,请更新那台机器上的 Rex").to_string()
                        }))
                        .child(div().text_xs().text_color(rgb(p.muted)).child(format!("API {server_api} · {} {app_api}", t("app", "本程序")))),
                ),
        );
        let rows = crate::server_info::info_rows(version, status, clients);
        let mut details = card();
        for (i, (label, value)) in rows.into_iter().skip(1).enumerate() {
            if i > 0 {
                details = details.child(divider());
            }
            details = details.child(row(label, None, div().max_w(px(420.)).text_sm().text_color(rgb(p.muted)).overflow_hidden().text_ellipsis().whitespace_nowrap().child(value)));
        }
        col.child(section(t("Details", "详情"))).child(details)
    }

    fn render_general(&self, cx: &mut Context<Self>) -> Div {
        let lang = |id: &'static str, label: &'static str, l: Language, cx: &mut Context<Self>| {
            let b = Button::new(id).size(ButtonSize::Sm).label(label).on_click(cx.listener(move |this, _, _, cx| {
                this.language = l;
                this.commit(cx);
            }));
            if self.language == l { b.primary() } else { b.ghost() }
        };
        let icon = self.icon.clone();
        div()
            .flex()
            .flex_col()
            .child(section(t("Language", "语言")).pt_0())
            .child(card().child(row(
                t("Language", "语言"),
                Some(t("The language of the app's windows and menus.", "程序窗口和菜单使用的语言。").into()),
                div()
                    .flex()
                    .gap_1()
                    .p_0p5()
                    .rounded_lg()
                    .bg(rgb(palette().sidebar))
                    .child(lang("lang-auto", t("System", "跟随系统"), Language::Auto, cx))
                    .child(lang("lang-en", "English", Language::En, cx))
                    .child(lang("lang-zh", "中文", Language::Zh, cx)),
            )))
            // On macOS the icon is the app bundle's.
            .when(cfg!(target_os = "linux"), |d| d.child(section(t("App", "程序"))).child(card().child(row(
                t("App icon", "程序图标"),
                Some(t("A PNG or SVG file. The taskbar shows it after the app restarts.", "PNG 或 SVG 文件。任务栏在程序重启后显示新图标。").into()),
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(260.)).child(Input::new(&self.icon)))
                    .child(Button::new("icon-browse").outline().size(ButtonSize::Sm).label(t("Choose…", "选择…")).on_click(cx.listener(
                        move |this, _, window, cx| this.browse(icon.clone(), false, window, cx),
                    ))),
            ))))
    }

    fn render_files(&self, cx: &mut Context<Self>) -> Div {
        let downloads = self.downloads.clone();
        let this = cx.weak_entity();
        let switch = |id: &'static str, label: &'static str, on: bool, set: fn(&mut Self, bool)| {
            let this = this.clone();
            Switch::new(id).checked(on).accessibility_label(label).on_change(move |on: &bool, _, cx| {
                let on = *on;
                let _ = this.update(cx, |this, cx| {
                    set(this, on);
                    this.commit(cx);
                });
            })
        };
        let (text, images) = (t("Text and code", "文本和代码"), t("Images", "图片"));
        div()
            .flex()
            .flex_col()
            .child(section(t("Open with a click", "单击打开")).pt_0())
            .child(
                card()
                    .child(row(text, Some(t("Source code, Markdown, logs, configuration files and the like.", "源代码、Markdown、日志、配置文件等。").into()), switch("open-text", text, self.open_text, |this, on| this.open_text = on)))
                    .child(divider())
                    .child(row(images, Some("PNG, JPEG, GIF, WebP, BMP, SVG".into()), switch("open-images", images, self.open_images, |this, on| this.open_images = on)))
                    .child(divider())
                    .child(row(t("Also open", "另外打开"), Some(t("Extensions, comma-separated.", "扩展名,用逗号分隔。").into()), div().w(px(280.)).child(Input::new(&self.open_also))))
                    .child(divider())
                    .child(row(t("Never open", "不要打开"), Some(t("Extensions, comma-separated; wins over the rest.", "扩展名,用逗号分隔;优先于其他设置。").into()), div().w(px(280.)).child(Input::new(&self.open_never)))),
            )
            .child(note(t("A click only selects any other file. A double click, or Open in its menu, opens it.", "单击其他文件只会选中。双击或在右键菜单里选“打开”即可打开。")))
            .child(section(t("Downloads", "下载")))
            .child(card().child(row(
                t("Downloads", "下载位置"),
                Some(t("Where downloaded files go.", "下载的文件放在这里。").into()),
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(260.)).child(Input::new(&self.downloads)))
                    .child(Button::new("downloads-browse").outline().size(ButtonSize::Sm).label(t("Choose…", "选择…")).on_click(cx.listener(
                        move |this, _, window, cx| this.browse(downloads.clone(), true, window, cx),
                    ))),
            )))
    }

    fn render_hosts(&self, cx: &mut Context<Self>) -> Div {
        let p = palette();
        let host_row = |name: String, address: String, right: Option<AnyElement>| {
            div()
                .flex()
                .items_center()
                .gap_3()
                .px_4()
                .py_3()
                .child(tile(IconName::HardDrive, crate::theme::tile::HOST, 30.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .child(div().text_sm().text_color(rgb(p.text)).child(name))
                        .child(div().text_xs().text_color(rgb(p.muted)).overflow_hidden().text_ellipsis().whitespace_nowrap().child(address)),
                )
                .children(right)
        };
        let mut list = card().child(host_row(t("This computer", "本机").into(), t("Always shown", "始终显示").into(), None));
        for (i, m) in self.machines.iter().enumerate() {
            let remove = (!self.pinned).then(|| {
                Button::new(SharedString::from(format!("remove-machine-{i}")))
                    .ghost()
                    .size(ButtonSize::Sm)
                    .icon(IconName::Trash)
                    .tooltip(t("Remove", "移除"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if i < this.machines.len() {
                            this.machines.remove(i);
                        }
                        this.commit(cx);
                    }))
                    .into_any_element()
            });
            list = list.child(divider()).child(host_row(m.name.clone(), m.endpoint.clone(), remove));
        }
        let mut col = div().flex().flex_col().child(list);
        if self.pinned {
            col = col.child(note(t(
                "Started with -S: only that machine is shown, and the list can't be changed here.",
                "用 -S 启动时只显示那一台机器,这里不能修改列表。",
            )));
        } else if self.adding {
            col = col.child(section(t("New Remote Host", "新的远程主机"))).child(
                card()
                    .child(row(t("Name", "名称"), None, div().w(px(320.)).child(Input::new(&self.new_name))))
                    .child(divider())
                    .child(row(
                        t("Address", "地址"),
                        Some(t("ssh://[user@]host[:port], unix:///path, or a Rex host label", "ssh://[用户@]主机[:端口]、unix:///路径 或 Rex host 名").into()),
                        div().w(px(320.)).child(Input::new(&self.new_endpoint)),
                    ))
                    .child(divider())
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .px_4()
                            .py_3()
                            .child(Button::new("add-cancel").ghost().size(ButtonSize::Sm).label(t("Cancel", "取消")).on_click(cx.listener(|this, _, _, cx| {
                                this.adding = false;
                                this.error = None;
                                cx.notify();
                            })))
                            .child(Button::new("add-machine").primary().size(ButtonSize::Sm).label(t("Add", "添加")).on_click(cx.listener(|this, _, window, cx| this.add_machine(window, cx)))),
                    ),
            );
        } else {
            col = col.child(
                div().flex().justify_end().pt_3().child(
                    Button::new("add-host").outline().size(ButtonSize::Sm).label(t("Add Remote Host…", "添加远程主机…")).on_click(cx.listener(|this, _, window, cx| {
                        this.adding = true;
                        this.new_name.read(cx).focus_handle(cx).focus(window, cx);
                        cx.notify();
                    })),
                ),
            );
        }
        for (gi, g) in self.host_groups.iter().enumerate() {
            col = col.child(section(format!("{} — {}", t("Rex Hosts", "Rex hosts"), g.name)));
            let mut c = card();
            for (li, label) in g.labels.iter().enumerate() {
                let on = self.host_visible(g, label);
                let l = label.clone();
                if li > 0 {
                    c = c.child(divider());
                }
                c = c.child(row(
                    label.clone(),
                    None,
                    Switch::new(SharedString::from(format!("host-{gi}-{li}")))
                        .checked(on)
                        .accessibility_label(label.clone())
                        .on_change({
                            let this = cx.weak_entity();
                            move |_, _, cx| {
                                let _ = this.update(cx, |this, cx| this.toggle_host(gi, &l, cx));
                            }
                        }),
                ));
            }
            col = col.child(c).child(note(t("Shown hosts appear in the sidebar as machines of their own.", "打开的 host 会作为单独的机器显示在侧栏。")));
        }
        col
    }

    fn theme_card(&self, th: &crate::theme::AppTheme, on: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette();
        let tc = th.terminal;
        let name = th.name.clone();
        let mut dots = div().flex().items_center().pl_1();
        for (i, c) in tc.palette.iter().take(8).enumerate() {
            dots = dots.child(div().size(px(15.)).when(i > 0, |d| d.ml(px(-4.))).rounded_full().bg(rgb(*c)).border_1().border_color(rgb(tc.background)));
        }
        div()
            .id(SharedString::from(format!("theme-{name}")))
            .flex()
            .flex_col()
            .items_center()
            .gap_1p5()
            .cursor_pointer()
            .child(
                div()
                    .w(px(150.))
                    .h(px(78.))
                    .rounded_xl()
                    .border_2()
                    .border_color(rgb(if on { p.accent } else { p.line }))
                    .p(px(2.))
                    .child(
                        div()
                            .size_full()
                            .rounded_lg()
                            .bg(rgb(tc.background))
                            .flex()
                            .flex_col()
                            .justify_between()
                            .px_2()
                            .py_1p5()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(div().text_lg().text_color(rgb(tc.foreground)).child("Aa"))
                                    .child(div().flex_1())
                                    .child(div().px_1().rounded_md().bg(rgb(th.ui.selected)).text_sm().text_color(rgb(tc.foreground)).child("~/"))
                                    .child(div().w(px(8.)).h(px(16.)).rounded_sm().bg(rgb(tc.cursor))),
                            )
                            .child(dots),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(if on { p.text } else { p.muted }))
                    .when(on, |d| d.font_weight(FontWeight::SEMIBOLD))
                    .child(name.clone()),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.theme = Some(name.clone());
                this.commit(cx);
            }))
    }

    fn render_themes(&self, cx: &mut Context<Self>) -> Div {
        let p = palette();
        let (all, errors) = crate::theme::load_all(self.config_dir.as_deref());
        let current = crate::theme::find(&all, self.theme.as_deref()).clone();
        let mut col = div().flex().flex_col();
        let current_opacity = self.window_opacity.unwrap_or(100).clamp(60, 100);
        let mut steps = div().flex().items_center().gap_1();
        for o in crate::config::OPACITY_STEPS {
            steps = steps.child(
                crate::style::pill(o == current_opacity)
                    .id(SharedString::from(format!("opacity-{o}")))
                    .cursor_pointer()
                    .text_sm()
                    .child(format!("{o}%"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.window_opacity = Some(o);
                        this.commit(cx);
                    })),
            );
        }
        col = col.child(section(t("Window", "窗口")).pt_0()).child(
            card()
                .child(row(t("Opacity", "不透明度"), Some(t("How much of what is behind the window shows through its background. Text stays solid.", "窗口背景透出后面内容的程度,文字保持不透明。").into()), steps))
                .child(divider())
                .child(row(
                    t("Blur behind", "背景模糊"),
                    Some(if cfg!(target_os = "macos") { t("Blurs what shows through a see-through window.", "模糊透过窗口看到的内容。") } else { t("Blurs what shows through a see-through window (KDE).", "模糊透过窗口看到的内容(KDE)。") }.into()),
                    Switch::new("window-blur").checked(self.window_blur).accessibility_label(t("Blur behind", "背景模糊")).on_change({
                        let this = cx.weak_entity();
                        move |on: &bool, _, cx| {
                            let on = *on;
                            let _ = this.update(cx, |this, cx| {
                                this.window_blur = on;
                                this.commit(cx);
                            });
                        }
                    }),
                )),
        );
        for dark in [true, false] {
            let group: Vec<&crate::theme::AppTheme> = all.iter().filter(|th| th.dark == dark).collect();
            if group.is_empty() {
                continue;
            }
            let title = if dark { t("Dark", "深色") } else { t("Light", "浅色") };
            let head = div()
                .flex()
                .items_center()
                .gap_2()
                .child(title)
                .when(current.dark == dark, |d| d.child(div().font_weight(FontWeight::NORMAL).text_color(rgb(p.muted)).child(format!("— {}", t("Active", "当前")))));
            let mut grid = div().flex().flex_wrap().gap_4().p_4();
            for th in group {
                grid = grid.child(self.theme_card(th, th.name == current.name, cx));
            }
            col = col.child(section("").child(head)).child(card().child(grid));
        }
        if let Some(dir) = self.config_dir.as_ref().map(|d| d.join("themes")) {
            let shown = dir.display().to_string();
            col = col.child(section(t("Your Own Themes", "自定义主题"))).child(card().child(row(
                t("Theme files", "主题文件"),
                Some(format!("{} {shown}", t("JSON files in", "此目录下的 JSON 文件:"))),
                Button::new("themes-open").outline().size(ButtonSize::Sm).label(t("Open Folder", "打开目录")).on_click(move |_, _, cx| {
                    let _ = std::fs::create_dir_all(&dir);
                    crate::theme::write_example(&dir);
                    cx.open_url(&format!("file://{}", dir.display()));
                }),
            )));
        }
        for e in errors {
            col = col.child(div().pt_2().text_xs().text_color(rgb(p.error)).child(e));
        }
        col
    }

    fn render_terminal(&self, cx: &mut Context<Self>) -> Div {
        let col = div()
            .flex()
            .flex_col()
            .child(section(t("Font", "字体")).pt_0())
            .child(
                card()
                    .child(row(t("Font family", "字体"), Some(t("Empty: the theme's font.", "留空:使用主题的字体。").into()), div().w(px(280.)).child(Input::new(&self.family))))
                    .child(divider())
                    .child(row(t("Font size", "字号"), Some(t("6 to 72; empty: the theme's size.", "6 到 72;留空:使用主题的字号。").into()), div().w(px(96.)).child(Input::new(&self.size))))
                    .child(divider())
                    .child(row(
                        t("Fallback fonts", "备用字体"),
                        Some(t("For characters the font lacks (emoji, CJK, symbols), comma-separated.", "字体里没有的字符(emoji、中文、符号)用这些字体,用逗号分隔。").into()),
                        div().w(px(320.)).child(Input::new(&self.fallbacks)),
                    )),
            )
            .child(note(t("Changes apply when you press Enter or leave the field.", "按 Enter 或离开输入框后生效。")));
        if !cfg!(target_os = "macos") {
            return col;
        }
        let this = cx.weak_entity();
        col.child(section(t("Keyboard", "键盘"))).child(card().child(row(
            t("Option types symbols", "Option 键输入符号"),
            Some(t("Off: Option is Alt for the program (Claude Code and shells use it). On: Option types å, ∂ and the like.", "关闭:Option 作为 Alt 传给程序(Claude Code 和 shell 会用到)。打开:Option 输入 å、∂ 等符号。").into()),
            Switch::new("option-types").checked(self.option_types).accessibility_label(t("Option types symbols", "Option 键输入符号")).on_change(move |on: &bool, _, cx| {
                let on = *on;
                let _ = this.update(cx, |this, cx| {
                    this.option_types = on;
                    this.commit(cx);
                });
            }),
        )))
    }

    /// The shortcuts as they are now.
    fn keymap(&self) -> Keymap {
        Keymap::from_settings(&self.shortcuts).0
    }

    fn stop_recording(&mut self) {
        self.recording = None;
        self.record_note = None;
        self.conflict = None;
    }

    /// Starts recording a new shortcut for `target` (from "Change…" or the palette).
    pub fn record(&mut self, target: Target, window: &mut Window, cx: &mut Context<Self>) {
        if self.page != Page::Shortcuts {
            self.go(Page::Shortcuts, cx);
        }
        self.recording = Some(target);
        self.record_note = None;
        self.conflict = None;
        self.warned = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// A key pressed while recording.
    fn record_key(&mut self, target: Target, ks: &gpui_kit::Keystroke, cx: &mut Context<Self>) {
        let plain = !(ks.modifiers.control || ks.modifiers.alt || ks.modifiers.shift || ks.modifiers.platform);
        if plain && ks.key == "escape" {
            self.recording = None;
        } else if plain && ks.key == "backspace" {
            match target {
                Target::Prefix => self.record_note = Some(t("The prefix key can't be removed.", "前缀键不能清除。").into()),
                Target::Action(_) => {
                    self.recording = None;
                    self.shortcuts.set(target, None);
                    self.commit(cx);
                }
            }
        } else {
            match accept(target, ks) {
                Err(r) => self.record_note = Some(r.text().into()),
                Ok(sc) => {
                    self.recording = None;
                    match self.keymap().user_of(&sc) {
                        Some(other) if other != target => self.conflict = Some((target, sc, other)),
                        _ => self.bind(target, sc, cx),
                    }
                }
            }
        }
        cx.notify();
    }

    fn bind(&mut self, target: Target, sc: Shortcut, cx: &mut Context<Self>) {
        self.warned = warns_terminal(&sc).then_some(target);
        self.shortcuts.set(target, Some(&sc));
        self.commit(cx);
    }

    /// "Replace": the other one loses the shortcut, `target` gets it.
    fn replace(&mut self, cx: &mut Context<Self>) {
        let Some((target, sc, other)) = self.conflict.take() else { return };
        if other == Target::Prefix {
            return;
        }
        self.shortcuts.set(other, None);
        self.bind(target, sc, cx);
    }

    fn target_label(target: Target) -> String {
        match target {
            Target::Prefix => t("Prefix key", "前缀键").into(),
            Target::Action(a) => a.label(),
        }
    }

    fn target_id(target: Target) -> String {
        match target {
            Target::Prefix => "prefix".into(),
            Target::Action(a) => a.id().into(),
        }
    }

    /// One row of the shortcuts page, with what goes under it (a conflict, a warning, a refusal).
    fn shortcut_row(&self, target: Target, km: &Keymap, cx: &mut Context<Self>) -> Div {
        let p = palette();
        let id = Self::target_id(target);
        let current = km.get(target).cloned();
        let default = match target {
            Target::Prefix => Some(default_prefix()),
            Target::Action(a) => default_shortcut(a),
        };
        let right = if self.recording == Some(target) {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().px_2().py_0p5().rounded_md().border_1().border_color(rgb(p.accent)).text_xs().text_color(rgb(p.accent)).child(t(
                    "Press a shortcut… Esc cancels, Backspace clears",
                    "请按下快捷键… Esc 取消,Backspace 清除",
                )))
        } else {
            let chips = match &current {
                Some(sc) => kbd_chips(&sc.display()),
                None => div().text_sm().text_color(rgb(p.muted)).child("—"),
            };
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(chips)
                .when(current != default, |d| {
                    d.child(
                        Button::new(SharedString::from(format!("sc-reset-{id}")))
                            .ghost()
                            .size(ButtonSize::Xs)
                            .icon(IconName::RefreshCw)
                            .tooltip(t("Back to the default", "恢复默认"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.shortcuts.reset(target);
                                this.conflict = None;
                                this.warned = None;
                                this.commit(cx);
                            })),
                    )
                })
                .child(
                    Button::new(SharedString::from(format!("sc-change-{id}")))
                        .ghost()
                        .size(ButtonSize::Xs)
                        .label(t("Change…", "修改…"))
                        .on_click(cx.listener(move |this, _, window, cx| this.record(target, window, cx))),
                )
        };
        let mut col = div().flex().flex_col().child(row(Self::target_label(target), None, right));
        let line = |color: u32, text: String| div().px_4().pb_2().text_xs().text_color(rgb(color)).child(text);
        if self.recording == Some(target)
            && let Some(n) = &self.record_note
        {
            col = col.child(line(p.warning, n.clone()));
        }
        if let Some((tg, sc, other)) = &self.conflict
            && *tg == target
        {
            let other = *other;
            col = col.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_4()
                    .pb_2()
                    .text_xs()
                    .text_color(rgb(p.warning))
                    .child(format!("{} {} {}", sc.display(), t("is used by", "已被以下操作使用:"), Self::target_label(other)))
                    .when(other != Target::Prefix, |d| {
                        d.child(
                            Button::new(SharedString::from(format!("sc-replace-{id}")))
                                .ghost()
                                .size(ButtonSize::Xs)
                                .label(t("Replace", "替换"))
                                .on_click(cx.listener(|this, _, _, cx| this.replace(cx))),
                        )
                    })
                    .child(
                        Button::new(SharedString::from(format!("sc-cancel-{id}")))
                            .ghost()
                            .size(ButtonSize::Xs)
                            .label(t("Cancel", "取消"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.conflict = None;
                                cx.notify();
                            })),
                    ),
            );
        }
        if self.warned == Some(target) {
            col = col.child(line(p.warning, t("Programs in the terminal won't receive this key", "终端里的程序将收不到这个按键").into()));
        }
        col
    }

    fn render_shortcuts(&self, cx: &mut Context<Self>) -> Div {
        let km = self.keymap();
        let prefix_name = km.prefix().display();
        let p = palette();
        // Where the keys go is said at the top, whatever row is being recorded.
        let prompt = self.recording.map(|target| {
            card().border_color(rgb(p.accent)).child(row(
                format!("{} {}", t("Recording:", "正在录制:"), Self::target_label(target)),
                Some(t("Press a shortcut… Esc cancels, Backspace clears", "请按下快捷键… Esc 取消,Backspace 清除").into()),
                Button::new("sc-record-cancel").ghost().size(ButtonSize::Xs).label(t("Cancel", "取消")).on_click(cx.listener(|this, _, _, cx| {
                    this.stop_recording();
                    cx.notify();
                })),
            ))
        });
        let mut out = div().flex().flex_col().children(prompt.map(|c| div().pb_4().child(c))).child(section(t("Prefix", "前缀")).pt_0()).child(card().child(self.shortcut_row(Target::Prefix, &km, cx)));
        for g in Group::ALL {
            let mut c = card();
            for (i, a) in Action::ALL.iter().filter(|a| a.group() == *g).enumerate() {
                if i > 0 {
                    c = c.child(divider());
                }
                c = c.child(self.shortcut_row(Target::Action(*a), &km, cx));
            }
            out = out.child(section(g.label())).child(c);
        }
        out = out.child(
            div().pt_4().flex().child(
                Button::new("sc-reset-all").label(t("Restore defaults", "全部恢复默认")).on_click(cx.listener(|this, _, _, cx| {
                    this.shortcuts.reset_all();
                    this.conflict = None;
                    this.warned = None;
                    this.recording = None;
                    this.commit(cx);
                })),
            ),
        );
        let send = format!("{} {prefix_name} {}", t("Send", "把"), t("to the program", "发给程序"));
        let prefix: Vec<(String, String)> = vec![
            (t("New tab", "新建 tab").into(), "c".into()),
            (t("Next / previous tab", "下一个 / 上一个 tab").into(), "n / p".into()),
            (t("Go to tab 1–9", "切到第 1–9 个 tab").into(), "1 … 9".into()),
            (t("Split right / down", "向右 / 向下分屏").into(), "% / \"".into()),
            (t("Move focus / next pane", "移动焦点 / 下一个窗格").into(), "←↑↓→ / o".into()),
            (t("Zoom pane", "放大窗格").into(), "z".into()),
            (t("Close pane", "关闭窗格").into(), "x".into()),
            (t("Rename tab", "重命名 tab").into(), ",".into()),
            (t("Previous / next session", "上一个 / 下一个 session").into(), "( / )".into()),
            (t("New session / rename session", "新建 / 重命名 session").into(), "N / $".into()),
            (t("Command palette / search", "命令面板 / 搜索").into(), ": / /".into()),
            (t("Server info", "服务器信息").into(), "S".into()),
            (t("Files / sidebar", "文件面板 / 侧栏").into(), "e / s".into()),
            (t("Quit", "退出").into(), "d".into()),
            (send, prefix_name.clone()),
        ];
        let mut b = card();
        for (i, (label, keys)) in prefix.into_iter().enumerate() {
            if i > 0 {
                b = b.child(divider());
            }
            b = b.child(row(label, None, kbd(&keys)));
        }
        out.child(section(format!("{} {prefix_name}{}", t("After", "先按"), t("", ",再按")))).child(b)
    }

    fn render_header(&self, cx: &mut Context<Self>) -> Div {
        let p = palette();
        div()
            .flex_none()
            .h(px(56.))
            .flex()
            .items_center()
            .gap_4()
            .px_5()
            .child(
                div()
                    .flex()
                    .items_center()
                    .rounded_full()
                    .border_1()
                    .border_color(rgb(p.line))
                    .bg(rgb(p.card))
                    .px_1()
                    .child(Button::new("nav-back").ghost().size(ButtonSize::Sm).icon(IconName::ChevronLeft).disabled(self.back.is_empty()).on_click(cx.listener(|this, _, _, cx| this.step(true, cx))))
                    .child(div().w(px(1.)).h(px(16.)).bg(rgb(p.line)))
                    .child(Button::new("nav-forward").ghost().size(ButtonSize::Sm).icon(IconName::ChevronRight).disabled(self.forward.is_empty()).on_click(cx.listener(|this, _, _, cx| this.step(false, cx)))),
            )
            .child(div().flex_1().text_lg().font_weight(FontWeight::SEMIBOLD).text_color(rgb(p.text)).child(self.page.title()))
            .child(Button::new("settings-close").ghost().size(ButtonSize::Sm).icon(IconName::X).tooltip(t("Close (Esc)", "关闭(Esc)")).on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::Close))))
    }
}

impl Render for SettingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette();
        let body = match self.page {
            Page::Server => self.render_server(cx),
            Page::General => self.render_general(cx),
            Page::Files => self.render_files(cx),
            Page::Hosts => self.render_hosts(cx),
            Page::Themes => self.render_themes(cx),
            Page::Terminal => self.render_terminal(cx),
            Page::Shortcuts => self.render_shortcuts(cx),
        };
        let error = self.error.clone().map(|e| {
            div()
                .mb_3()
                .px_4()
                .py_2()
                .rounded_lg()
                .border_1()
                .border_color(rgb(p.error))
                .text_sm()
                .text_color(rgb(p.error))
                .child(e)
        });
        div()
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .bg(rgb(p.sheet))
            .text_color(rgb(p.text))
            .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                // While recording, every key is the new shortcut's.
                if let Some(target) = active_recording(this.page, this.recording) {
                    cx.stop_propagation();
                    this.record_key(target, &ev.keystroke, cx);
                }
            }))
            .on_key_down(cx.listener(|_, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" {
                    cx.stop_propagation();
                    cx.emit(SettingsEvent::Close);
                }
            }))
            .child(self.render_sidebar(cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(self.render_header(cx))
                    .child(
                        div()
                            .id("settings-content")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .px_6()
                            .pb_8()
                            .pt_1()
                            .child(div().max_w(px(860.)).flex().flex_col().children(error).child(body)),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_config_uses_font_settings() {
        let font = FontSettings { family: Some("Iosevka".into()), size: Some(16.0), fallbacks: vec!["Noto Color Emoji".into()] };
        let c = terminal_config(&font);
        let a = c.appearance();
        assert_eq!(a.font_family().map(|f| f.to_string()), Some("Iosevka".to_string()));
        assert_eq!(a.font_size(), Some(px(16.0)));
        assert_eq!(a.font_fallbacks(), ["Noto Color Emoji".to_string()]);
        // Nothing set: the theme's font.
        let d = terminal_config(&FontSettings { family: None, size: None, fallbacks: vec![] });
        assert_eq!(d.appearance().font_family(), None);
        assert_eq!(d.appearance().font_size(), None);
        // A hand-edited size outside 6–72 is ignored.
        for bad in [0.0, -4.0, 500.0, f32::NAN] {
            assert_eq!(terminal_config(&FontSettings { family: None, size: Some(bad), fallbacks: vec![] }).appearance().font_size(), None);
        }
    }

    #[test]
    fn recording_only_on_the_shortcuts_page() {
        let t = Some(Target::Action(Action::Zoom));
        assert_eq!(active_recording(Page::Shortcuts, t), t);
        assert_eq!(active_recording(Page::Hosts, t), None);
        assert_eq!(active_recording(Page::Shortcuts, None), None);
    }

    #[test]
    fn search_finds_pages_in_both_languages() {
        assert_eq!(matching_pages(""), Page::ALL.to_vec());
        assert_eq!(matching_pages("font"), vec![Page::Terminal]);
        assert_eq!(matching_pages("字体"), vec![Page::Terminal]);
        assert_eq!(matching_pages("ssh"), vec![Page::Hosts]);
        assert_eq!(matching_pages("  THEME "), vec![Page::Themes]);
        assert!(matching_pages("dark")[..].contains(&Page::Themes));
        assert!(matching_pages("nothing-like-this").is_empty());
        assert!(matching_pages("下载").contains(&Page::Files));
        // Every word must match.
        assert_eq!(matching_pages("server version"), vec![Page::Server]);
    }

    #[test]
    fn rfc3339_times() {
        assert_eq!(parse_rfc3339("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_rfc3339("2026-11-23T01:07:30.946179584Z"), Some(1_795_396_050));
        assert_eq!(parse_rfc3339("2026-11-28T11:47:00.176382371-05:00"), parse_rfc3339("2026-11-28T16:47:00Z"));
        assert_eq!(parse_rfc3339("2000-02-29T12:00:00+01:00"), Some(951_822_000));
        assert_eq!(parse_rfc3339("yesterday"), None);
        assert_eq!(parse_rfc3339("2026-11-23T01:07:30"), None);
    }

    #[test]
    fn durations_and_compatibility() {
        crate::i18n::set_language(Language::En);
        assert_eq!(short_duration(20 * 60 + 5), "20m");
        assert_eq!(short_duration(3 * 3600 + 5 * 60), "3h 5m");
        assert_eq!(short_duration(2 * 86400 + 4 * 3600 + 59), "2d 4h");
        assert_eq!(short_duration(-5), "0m");
        assert!(compatible(27, 19));
        assert!(compatible(19, 19));
        assert!(!compatible(14, 19));
    }


    #[test]
    fn parse_font_fields() {
        let f = parse_font(" JetBrains Mono ", "14", "Noto Color Emoji, , Symbols Nerd Font Mono ").unwrap();
        assert_eq!(f.family.as_deref(), Some("JetBrains Mono"));
        assert_eq!(f.size, Some(14.0));
        assert_eq!(f.fallbacks, ["Noto Color Emoji", "Symbols Nerd Font Mono"]);
        let e = parse_font("", "", "").unwrap();
        assert_eq!((e.family, e.size, e.fallbacks.len()), (None, None, 0));
        assert!(parse_font("", "abc", "").is_err());
        assert!(parse_font("", "3", "").is_err());
        assert!(parse_font("", "100", "").is_err());
    }
}
