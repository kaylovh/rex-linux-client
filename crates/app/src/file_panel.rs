//! The file panel: a tree of one machine's files beside the terminals, following the focused
//! terminal unless pinned, with several things selected at once and a right-click menu of what can be done with them.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use files::{FileEntry, FileSystem, FsError, Kind, Listing, join, parent};
use files::relocate::top_paths;
use gpui_cn::{Button, ButtonSize, ContextMenu, Input, MenuEntry, MenuItem, MenuState};
use gpui_kit::assets::IconName;
use gpui_kit::base::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::base::Disableable as _;
use gpui_kit::{
    App, AppContext as _, ClickEvent, ExternalPaths, MouseButton, Focusable as _, ClipboardItem, Context, Div, Entity, EventEmitter, InteractiveElement as _, IntoElement, ParentElement as _, PromptButton,
    PromptLevel, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px, rgb, uniform_list,
};

use crate::i18n::t;
use crate::open_rules::OpenRules;

/// One visible line of the tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub path: String,
    pub name: String,
    pub depth: usize,
    pub dir: bool,
    pub expanded: bool,
}

/// Folders first, then by name ignoring case; hidden names (a leading dot) only when asked.
pub fn sort_entries(entries: &[FileEntry], show_hidden: bool) -> Vec<FileEntry> {
    let mut v: Vec<FileEntry> = entries.iter().filter(|e| show_hidden || !e.name.starts_with('.')).cloned().collect();
    v.sort_by(|a, b| b.is_dir().cmp(&a.is_dir()).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())).then_with(|| a.name.cmp(&b.name)));
    v
}

/// The rows to show under `root`: its entries, and the entries of every expanded folder
/// right under it, deeper by one.
pub fn rows_for_tree(root: &str, children: &HashMap<String, Vec<FileEntry>>, expanded: &HashSet<String>, show_hidden: bool) -> Vec<Row> {
    fn walk(dir: &str, depth: usize, children: &HashMap<String, Vec<FileEntry>>, expanded: &HashSet<String>, show_hidden: bool, out: &mut Vec<Row>) {
        let Some(entries) = children.get(dir) else { return };
        for e in sort_entries(entries, show_hidden) {
            let path = join(dir, &e.name);
            let open = e.is_dir() && expanded.contains(&path);
            out.push(Row { path: path.clone(), name: e.name.clone(), depth, dir: e.is_dir(), expanded: open });
            if open {
                walk(&path, depth + 1, children, expanded, show_hidden, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(root, 0, children, expanded, show_hidden, &mut out);
    out
}

/// The entry at `path` from its folder's last listing, shown or not.
pub fn lookup<'a>(children: &'a HashMap<String, Vec<FileEntry>>, path: &str) -> Option<&'a FileEntry> {
    let dir = parent(path)?;
    let name = path.trim_end_matches('/').rsplit('/').next()?;
    children.get(&dir)?.iter().find(|e| e.name == name)
}

/// What the panel asks the workspace for.
pub enum PanelEvent {
    OpenFile { path: String },
    /// Open with this computer's default app.
    OpenExternal { path: String },
    /// Open an empty editor for a file to create on its first save.
    NewFile { path: String },
    /// Refresh with nothing to refresh (the connection failed): find the place again.
    Retry,
    /// Upload into this folder (files to be picked).
    Upload { dir: String },
    /// Files dropped on the panel, to upload into this folder.
    Dropped { paths: Vec<std::path::PathBuf>, dir: String },
    /// Download these files and folders.
    Download { paths: Vec<String> },
    /// Copy or move these to a folder to be chosen.
    CopyTo { paths: Vec<String> },
    MoveTo { paths: Vec<String> },
    CdHere { path: String },
    PickMachine(String),
    Follow,
}

/// What is selected in the tree: one thing after a click, more with the modifier (Ctrl, ⌘ on
/// macOS) or Shift held.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Selection {
    paths: HashSet<String>,
    /// Where a Shift range starts.
    anchor: Option<String>,
    /// The one clicked last: new things go next to it.
    lead: Option<String>,
}

impl Selection {
    pub fn contains(&self, path: &str) -> bool {
        self.paths.contains(path)
    }

    pub fn clear(&mut self) {
        *self = Selection::default();
    }

    pub fn only(&mut self, path: &str) {
        self.paths = [path.to_string()].into();
        self.anchor = Some(path.to_string());
        self.lead = Some(path.to_string());
    }

    /// In or out, the rest kept.
    pub fn toggle(&mut self, path: &str) {
        if self.paths.remove(path) {
            self.lead = None;
        } else {
            self.paths.insert(path.to_string());
            self.lead = Some(path.to_string());
        }
        self.anchor = Some(path.to_string());
    }

    /// Everything from the anchor to `path` (`add`: and what is selected already).
    pub fn extend(&mut self, rows: &[Row], path: &str, add: bool) {
        let at = |p: &str| rows.iter().position(|r| r.path == p);
        let Some(to) = at(path) else { return };
        let Some(from) = self.anchor.as_deref().and_then(at) else {
            self.only(path);
            return;
        };
        if !add {
            self.paths.clear();
        }
        self.paths.extend(rows[from.min(to)..=from.max(to)].iter().map(|r| r.path.clone()));
        self.lead = Some(path.to_string());
    }

    /// The selected things that show, in order; what is in a folder folded since doesn't count.
    pub fn shown(&self, rows: &[Row]) -> Vec<Row> {
        rows.iter().filter(|r| self.paths.contains(&r.path)).cloned().collect()
    }
}

#[derive(Clone)]
enum Prompt {
    NewFile,
    NewDir,
    Rename(String),
}

/// The most rows one folder shows.
const ROW_CAP: usize = 2000;

pub struct FilePanel {
    machine: Option<String>,
    machine_name: String,
    fs: Option<Arc<dyn FileSystem>>,
    read_only: Option<String>,
    root: Option<String>,
    children: HashMap<String, Vec<FileEntry>>,
    capped: HashSet<String>,
    expanded: HashSet<String>,
    selected: Selection,
    /// Which files a click opens.
    open_rules: OpenRules,
    menu: Entity<MenuState>,
    /// The row the menu is for; None: the folder shown.
    menu_row: Option<String>,
    show_hidden: bool,
    pinned: bool,
    message: Option<String>,
    unavailable: Option<String>,
    path_input: Entity<InputState>,
    prompt: Option<(Prompt, Entity<InputState>, Subscription)>,
    picker_open: bool,
    machines: Vec<(String, String)>,
    /// Bumped on every new location: answers for an older one are dropped.
    generation: u64,
    /// The path field shows the new top folder on the next render.
    sync_path_input: bool,
    /// The folder last asked for (refreshed when its listing failed).
    wanted: Option<String>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<PanelEvent> for FilePanel {}

/// An error in the panel's language.
pub fn fs_error_text(e: &FsError) -> String {
    match e {
        FsError::NotFound => t("Not found.", "找不到。").into(),
        FsError::Exists => t("Something with that name is already there.", "已有同名文件或文件夹。").into(),
        FsError::Denied if cfg!(target_os = "macos") => t(
            "Permission denied. On this Mac, check System Settings → Privacy & Security → Files and Folders (or Full Disk Access) for Rexa Desktop; on a remote Mac, Full Disk Access for remote login.",
            "没有权限。本机请在“系统设置 → 隐私与安全性 → 文件与文件夹(或完全磁盘访问权限)”里检查 Rexa Desktop;远程 Mac 请为“远程登录”打开完全磁盘访问权限。",
        )
        .into(),
        FsError::Denied => t("Permission denied.", "没有权限。").into(),
        FsError::NotDir => t("Not a folder.", "不是文件夹。").into(),
        FsError::ReadOnly(_) => t("Read-only: files here are reached through Rex, which can only read them.", "只读:这台机器的文件经 Rex 访问,只能读取。").into(),
        FsError::Gone(why) => format!("{}{why}", t("Connection lost: ", "连接断开:")),
        FsError::Unsupported(why) => format!("{}{why}", t("Not supported here: ", "这里不支持:")),
        FsError::Other(why) => why.clone(),
    }
}

impl FilePanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let path_input = cx.new(|cx| InputState::new(window, cx).placeholder(t("Path", "路径")));
        let sub = cx.subscribe_in(&path_input, window, |this, input, ev: &InputEvent, _, cx| {
            if let InputEvent::PressEnter { .. } = ev {
                let path = input.read(cx).value().trim().to_string();
                if !path.is_empty() {
                    this.go(Some(path), cx);
                }
            }
        });
        FilePanel {
            machine: None,
            machine_name: String::new(),
            fs: None,
            read_only: None,
            root: None,
            children: HashMap::new(),
            capped: HashSet::new(),
            expanded: HashSet::new(),
            selected: Selection::default(),
            open_rules: OpenRules::default(),
            menu: cx.new(MenuState::new),
            menu_row: None,
            show_hidden: false,
            pinned: false,
            message: None,
            unavailable: None,
            path_input,
            prompt: None,
            picker_open: false,
            machines: Vec::new(),
            generation: 0,
            sync_path_input: false,
            wanted: None,
            _subs: vec![sub],
        }
    }

    /// The file system shown now.
    pub fn fs(&self) -> Option<Arc<dyn FileSystem>> {
        self.fs.clone()
    }
    pub fn machine(&self) -> Option<&str> {
        self.machine.as_deref()
    }
    pub fn root(&self) -> Option<&str> {
        self.root.as_deref()
    }
    pub fn pinned(&self) -> bool {
        self.pinned
    }
    pub fn show_hidden(&self) -> bool {
        self.show_hidden
    }
    pub fn set_pinned(&mut self, pinned: bool, cx: &mut Context<Self>) {
        self.pinned = pinned;
        cx.notify();
    }
    pub fn set_show_hidden(&mut self, on: bool, cx: &mut Context<Self>) {
        self.show_hidden = on;
        cx.notify();
    }
    pub fn set_open_rules(&mut self, rules: OpenRules) {
        self.open_rules = rules;
    }
    pub fn set_machines(&mut self, machines: Vec<(String, String)>, cx: &mut Context<Self>) {
        self.machines = machines;
        cx.notify();
    }

    /// Whether one of the panel's text fields has the keyboard (the workspace then leaves keys alone).
    pub fn typing(&self, window: &Window, cx: &App) -> bool {
        self.path_input.read(cx).focus_handle(cx).is_focused(window)
            || self.prompt.as_ref().is_some_and(|(_, i, _)| i.read(cx).focus_handle(cx).is_focused(window))
    }

    /// Shows another machine (or the same at another folder). `dir` None: its home.
    pub fn set_location(
        &mut self,
        machine: String,
        name: String,
        fs: Result<Arc<dyn FileSystem>, String>,
        dir: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let same_fs = match (&self.fs, &fs) {
            (Some(a), Ok(b)) => Arc::ptr_eq(a, b),
            _ => false,
        };
        if same_fs && self.machine.as_deref() == Some(machine.as_str()) && dir.is_some() && dir.as_deref() == self.root.as_deref() {
            return;
        }
        if !same_fs || self.machine.as_deref() != Some(machine.as_str()) {
            self.children.clear();
            self.capped.clear();
            self.expanded.clear();
            self.selected.clear();
            self.root = None;
        }
        self.machine = Some(machine);
        self.machine_name = name;
        self.message = None;
        self.prompt = None;
        match fs {
            Ok(fs) => {
                self.read_only = fs.writable().err();
                self.fs = Some(fs);
                self.unavailable = None;
                self.go(dir, cx);
            }
            Err(why) => {
                self.fs = None;
                self.unavailable = Some(why);
                cx.notify();
            }
        }
    }

    /// Lists `dir` (None: home) and shows it as the top of the tree.
    pub fn go(&mut self, dir: Option<String>, cx: &mut Context<Self>) {
        self.wanted = dir.clone();
        let Some(fs) = self.fs.clone() else { return };
        self.generation += 1;
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let dir = match dir {
                        Some(d) => d,
                        None => fs.home()?,
                    };
                    fs.list(&dir)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                match result {
                    Ok(listing) => {
                        let root = listing.path.clone();
                        this.store(listing);
                        if this.root.as_deref() != Some(root.as_str()) {
                            this.expanded.clear();
                            this.selected.clear();
                        }
                        this.root = Some(root);
                        this.message = None;
                        this.sync_path_input = true;
                    }
                    Err(e) => this.message = Some(fs_error_text(&e)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn store(&mut self, mut listing: Listing) {
        if listing.entries.len() > ROW_CAP || listing.truncated {
            listing.entries.truncate(ROW_CAP);
            self.capped.insert(listing.path.clone());
        } else {
            self.capped.remove(&listing.path);
        }
        self.children.insert(listing.path, listing.entries);
    }

    /// Loads one folder's entries (a folder opened in the tree, or one changed).
    fn load(&mut self, dir: String, cx: &mut Context<Self>) {
        let Some(fs) = self.fs.clone() else { return };
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            let d = dir.clone();
            let result = cx.background_spawn(async move { fs.list(&d) }).await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                match result {
                    Ok(mut listing) => {
                        // Keyed by the path asked for, so the tree finds it.
                        listing.path = dir;
                        this.store(listing);
                    }
                    Err(e) => {
                        this.expanded.remove(&dir);
                        this.message = Some(fs_error_text(&e));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.fs.is_none() {
            cx.emit(PanelEvent::Retry);
            return;
        }
        let Some(root) = self.root.clone() else {
            self.go(self.wanted.clone(), cx);
            return;
        };
        self.load(root, cx);
        for d in self.expanded.clone() {
            self.load(d, cx);
        }
    }

    fn toggle(&mut self, path: String, cx: &mut Context<Self>) {
        if !self.expanded.remove(&path) {
            self.expanded.insert(path.clone());
            self.load(path, cx);
        }
        cx.notify();
    }

    /// A click selects; one without modifiers also unfolds a folder, and opens a file of a kind
    /// the settings say. A double click opens any file.
    fn click(&mut self, row: &Row, ev: &ClickEvent, cx: &mut Context<Self>) {
        let mods = ev.modifiers();
        let add = if cfg!(target_os = "macos") { mods.platform } else { mods.control };
        cx.notify();
        if mods.shift {
            let rows = self.rows();
            self.selected.extend(&rows, &row.path, add);
            return;
        }
        if add {
            self.selected.toggle(&row.path);
            return;
        }
        self.selected.only(&row.path);
        if row.dir {
            self.toggle(row.path.clone(), cx);
            return;
        }
        let rule = self.open_rules.opens(&row.name);
        if (rule && ev.click_count() == 1) || (!rule && ev.click_count() == 2) {
            cx.emit(PanelEvent::OpenFile { path: row.path.clone() });
        }
    }

    /// The selected things, without those inside another selected one.
    fn chosen(&self) -> Vec<String> {
        let paths: Vec<String> = self.selected.shown(&self.rows()).into_iter().map(|r| r.path).collect();
        top_paths(&paths)
    }

    /// The menu of the row it was opened on (of all that is selected, when that row is).
    fn menu_items(&mut self, cx: &mut Context<Self>) -> Vec<MenuEntry> {
        let row = self.menu_row.take();
        if self.fs.is_none() || self.root.is_none() || self.unavailable.is_some() {
            return Vec::new();
        }
        let this = cx.weak_entity();
        let item = |key: &'static str, label: &'static str, icon: IconName, f: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            let this = this.clone();
            MenuItem::new(key, label).icon(icon).on_select(move |window, cx| {
                let _ = this.update(cx, |this, cx| f(this, window, cx));
            })
        };
        let writable = self.read_only.is_none();
        let Some(path) = row else {
            self.selected.clear();
            cx.notify();
            return vec![
                item("new-file", t("New file", "新建文件"), IconName::FilePlus, |this, window, cx| this.start_prompt(Prompt::NewFile, window, cx)).disabled(!writable).into(),
                item("new-dir", t("New folder", "新建文件夹"), IconName::FolderPlus, |this, window, cx| this.start_prompt(Prompt::NewDir, window, cx)).disabled(!writable).into(),
                item("upload", t("Upload here", "上传到这里"), IconName::Upload, |this, _, cx| this.upload(cx)).disabled(!writable).into(),
                MenuEntry::Separator,
                item("refresh", t("Refresh", "刷新"), IconName::RefreshCw, |this, _, cx| this.refresh(cx)).into(),
            ];
        };
        if !self.selected.contains(&path) {
            self.selected.only(&path);
        }
        cx.notify();
        let shown = self.selected.shown(&self.rows());
        let one = shown.len() == 1;
        let mut items: Vec<MenuEntry> = Vec::new();
        if one && !shown[0].dir {
            items.push(item("open", t("Open", "打开"), IconName::FileText, Self::open_selected).into());
            items.push(item("open-external", t("Open with default app", "用本机默认应用打开"), IconName::ExternalLink, Self::open_external).into());
            items.push(MenuEntry::Separator);
        }
        if one && shown[0].dir && writable {
            items.push(item("new-file", t("New file in it", "在其中新建文件"), IconName::FilePlus, |this, window, cx| this.start_prompt(Prompt::NewFile, window, cx)).into());
            items.push(item("new-dir", t("New folder in it", "在其中新建文件夹"), IconName::FolderPlus, |this, window, cx| this.start_prompt(Prompt::NewDir, window, cx)).into());
            items.push(MenuEntry::Separator);
        }
        items.push(item("download", t("Download", "下载"), IconName::Download, |this, _, cx| this.download(cx)).into());
        items.push(MenuEntry::Separator);
        items.push(item("rename", t("Rename", "重命名"), IconName::Pencil, Self::rename).disabled(!writable || !one).into());
        items.push(item("copy-to", t("Copy to…", "复制到…"), IconName::Copy, |this, _, cx| cx.emit(PanelEvent::CopyTo { paths: this.chosen() })).into());
        items.push(item("move-to", t("Move to…", "移动到…"), IconName::FolderInput, |this, _, cx| cx.emit(PanelEvent::MoveTo { paths: this.chosen() })).disabled(!writable).into());
        items.push(item("copy-path", t("Copy path", "复制路径"), IconName::ClipboardCopy, |this, _, cx| this.copy_path(cx)).into());
        items.push(MenuEntry::Separator);
        items.push(item("delete", t("Delete", "删除"), IconName::Trash, Self::delete).destructive().disabled(!writable).into());
        items
    }

    fn open_selected(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if let [row] = &self.selected.shown(&self.rows())[..]
            && !row.dir
        {
            cx.emit(PanelEvent::OpenFile { path: row.path.clone() });
        }
    }

    fn open_external(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if let [row] = &self.selected.shown(&self.rows())[..]
            && !row.dir
        {
            cx.emit(PanelEvent::OpenExternal { path: row.path.clone() });
        }
    }

    fn rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let [row] = &self.selected.shown(&self.rows())[..] {
            self.start_prompt(Prompt::Rename(row.path.clone()), window, cx);
        }
    }

    fn download(&mut self, cx: &mut Context<Self>) {
        let paths = self.chosen();
        if !paths.is_empty() {
            cx.emit(PanelEvent::Download { paths });
        }
    }

    fn upload(&mut self, cx: &mut Context<Self>) {
        if let Some(dir) = self.target_dir() {
            cx.emit(PanelEvent::Upload { dir });
        }
    }

    /// The selected paths, one a line; the folder shown when nothing is.
    fn copy_path(&mut self, cx: &mut Context<Self>) {
        let mut paths: Vec<String> = self.selected.shown(&self.rows()).into_iter().map(|r| r.path).collect();
        if paths.is_empty() {
            paths.extend(self.root.clone());
        }
        if !paths.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(paths.join("\n")));
        }
    }

    /// The folder new things go in: the selected folder, the selected file's folder, or the top.
    fn target_dir(&self) -> Option<String> {
        // Nothing selected: the folder shown.
        let row = self.selected.lead.as_ref().and_then(|sel| self.rows().into_iter().find(|r| &r.path == sel));
        match row {
            Some(r) if r.dir => Some(r.path),
            Some(r) => parent(&r.path),
            None => None,
        }
        .or_else(|| self.root.clone())
    }

    pub fn rows(&self) -> Vec<Row> {
        self.root.as_deref().map(|r| rows_for_tree(r, &self.children, &self.expanded, self.show_hidden)).unwrap_or_default()
    }

    fn start_prompt(&mut self, kind: Prompt, window: &mut Window, cx: &mut Context<Self>) {
        let initial = match &kind {
            Prompt::Rename(p) => p.rsplit('/').next().unwrap_or("").to_string(),
            _ => String::new(),
        };
        let input = cx.new(|cx| InputState::new(window, cx).default_value(initial));
        let sub = cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = ev {
                this.finish_prompt(true, window, cx);
            }
        });
        input.update(cx, |i, cx| i.focus(window, cx));
        self.prompt = Some((kind, input, sub));
        cx.notify();
    }

    pub fn cancel_prompt(&mut self, cx: &mut Context<Self>) -> bool {
        let had = self.prompt.take().is_some();
        cx.notify();
        had
    }

    fn finish_prompt(&mut self, apply: bool, _window: &mut Window, cx: &mut Context<Self>) {
        let Some((kind, input, _)) = self.prompt.take() else { return };
        let name = input.read(cx).value().trim().to_string();
        cx.notify();
        if !apply || name.is_empty() {
            return;
        }
        if name.contains('/') {
            self.message = Some(t("A name can't contain /.", "名称里不能有 /。").into());
            return;
        }
        let (Some(fs), Some(dir)) = (self.fs.clone(), self.target_dir()) else { return };
        let (op_dir, op): (String, Box<dyn FnOnce() -> Result<(), FsError> + Send>) = match kind {
            Prompt::NewFile => {
                let p = join(&dir, &name);
                // Something already there is refused now, not at the first save.
                let check = fs.clone();
                let path = p.clone();
                cx.spawn(async move |this, cx| {
                    let there = cx.background_spawn(async move { check.stat(&path) }).await;
                    let _ = this.update(cx, |this, cx| {
                        match there {
                            Err(FsError::NotFound) => cx.emit(PanelEvent::NewFile { path: p }),
                            Ok(_) => this.message = Some(fs_error_text(&FsError::Exists)),
                            Err(e) => this.message = Some(fs_error_text(&e)),
                        }
                        cx.notify();
                    });
                })
                .detach();
                return;
            }
            Prompt::NewDir => {
                let p = join(&dir, &name);
                (dir, Box::new(move || fs.create_dir(&p)))
            }
            Prompt::Rename(from) => {
                let Some(d) = parent(&from) else { return };
                let to = join(&d, &name);
                (d, Box::new(move || fs.rename(&from, &to)))
            }
        };
        self.run(op_dir, op, cx);
    }

    /// Runs a change in the background, then reloads the folder it touched.
    fn run(&mut self, dir: String, op: Box<dyn FnOnce() -> Result<(), FsError> + Send>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { op() }).await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(()) => {
                        this.message = None;
                        if this.root.as_deref() != Some(dir.as_str()) {
                            this.expanded.insert(dir.clone());
                        }
                        this.load(dir, cx);
                    }
                    Err(e) => this.message = Some(fs_error_text(&e)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (paths, Some(fs)) = (self.chosen(), self.fs.clone()) else { return };
        if paths.is_empty() {
            return;
        }
        let folders = paths.iter().filter(|p| lookup(&self.children, p).is_none_or(|e| e.kind == Kind::Dir)).count();
        let mut detail = match &paths[..] {
            [one] => one.clone(),
            many => crate::preview::unsaved_summary(&many.iter().map(|p| files::relocate::base_name(p).to_string()).collect::<Vec<_>>()),
        };
        if folders == 1 && paths.len() == 1 {
            let count = self.children.get(&paths[0]).map(|c| format!(" ({} {})", c.len(), t("items", "项")));
            detail = format!("{detail}\n{}{}", t("The folder and everything in it will be deleted.", "文件夹及其中的所有内容都会被删除。"), count.unwrap_or_default());
        } else if folders > 0 {
            detail = format!("{detail}\n{}", t("Folders are deleted with everything in them.", "文件夹会连同其中的所有内容一起删除。"));
        }
        let title = if paths.len() == 1 { t("Delete?", "删除?").to_string() } else { format!("{} {} {}", t("Delete", "删除"), paths.len(), t("items?", "项?")) };
        let answer = window.prompt(
            if folders > 0 || paths.len() > 1 { PromptLevel::Critical } else { PromptLevel::Warning },
            &title,
            Some(&detail),
            &[PromptButton::Ok(t("Delete", "删除").into()), PromptButton::Cancel(t("Cancel", "取消").into())],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if answer.await != Ok(0) {
                return;
            }
            let done = paths.clone();
            // Each is tried, whatever happens to the others.
            let failed: Vec<(String, FsError)> = cx
                .background_spawn(async move { paths.into_iter().filter_map(|p| fs.remove(&p).err().map(|e| (p, e))).collect() })
                .await;
            let _ = this.update(cx, |this, cx| {
                for p in &done {
                    if !failed.iter().any(|(f, _)| f == p) {
                        this.selected.paths.remove(p);
                        this.expanded.retain(|e| !files::relocate::within(e, p));
                    }
                }
                this.message = failed.first().map(|(p, e)| {
                    let more = if failed.len() > 1 { format!(" (+{})", failed.len() - 1) } else { String::new() };
                    format!("{}{more}: {}", files::relocate::base_name(p), fs_error_text(e))
                });
                // Another machine's files may show by now: they are only read again.
                this.refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> Div {
        let writable = self.read_only.is_none() && self.fs.is_some();
        let shown = self.selected.shown(&self.rows());
        let (has_sel, one_sel) = (!shown.is_empty(), shown.len() == 1);
        let why = self.read_only.clone().map(|_| t("Read-only here", "这里只读").to_string());
        let tool = |id: &'static str, icon: IconName, tip: &'static str, enabled: bool| {
            Button::new(id).ghost().size(ButtonSize::Xs).icon(icon).tooltip(tip).disabled(!enabled)
        };
        div()
            .flex()
            .flex_wrap()
            .gap_0p5()
            .child(tool("files-up", IconName::ArrowUp, t("Up", "上一级"), self.root.as_deref().is_some_and(|r| r != "/")).on_click(cx.listener(|this, _, _, cx| {
                if let Some(p) = this.root.as_deref().and_then(parent) {
                    this.go(Some(p), cx);
                }
            })))
            .child(tool("files-refresh", IconName::RefreshCw, t("Refresh", "刷新"), self.machine.is_some()).on_click(cx.listener(|this, _, _, cx| this.refresh(cx))))
            .child(
                tool("files-hidden", if self.show_hidden { IconName::Eye } else { IconName::EyeOff }, t("Show hidden files", "显示隐藏文件"), true)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.show_hidden = !this.show_hidden;
                        cx.notify();
                    })),
            )
            .child(
                tool("files-new-file", IconName::FilePlus, why.clone().map_or(t("New file", "新建文件"), |_| t("Read-only here", "这里只读")), writable)
                    .on_click(cx.listener(|this, _, window, cx| this.start_prompt(Prompt::NewFile, window, cx))),
            )
            .child(
                tool("files-new-dir", IconName::FolderPlus, why.clone().map_or(t("New folder", "新建文件夹"), |_| t("Read-only here", "这里只读")), writable)
                    .on_click(cx.listener(|this, _, window, cx| this.start_prompt(Prompt::NewDir, window, cx))),
            )
            .child(tool("files-rename", IconName::Pencil, t("Rename", "改名"), writable && one_sel).on_click(cx.listener(|this, _, window, cx| this.rename(window, cx))))
            .child(tool("files-delete", IconName::Trash, t("Delete", "删除"), writable && has_sel).on_click(cx.listener(|this, _, window, cx| this.delete(window, cx))))
            .child(tool("files-copy", IconName::Copy, t("Copy path", "复制路径"), has_sel || self.root.is_some()).on_click(cx.listener(|this, _, _, cx| this.copy_path(cx))))
            .child(tool("files-upload", IconName::Upload, t("Upload here", "上传到这里"), writable).on_click(cx.listener(|this, _, _, cx| this.upload(cx))))
            .child(tool("files-download", IconName::Download, t("Download", "下载"), has_sel).on_click(cx.listener(|this, _, _, cx| this.download(cx))))
            .child(tool("files-cd", IconName::SquareTerminal, t("cd the terminal here", "让终端 cd 到这里"), self.root.is_some()).on_click(cx.listener(|this, _, _, cx| {
                if let Some(d) = this.target_dir() {
                    cx.emit(PanelEvent::CdHere { path: d });
                }
            })))
    }
}

impl Render for FilePanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.sync_path_input)
            && let Some(root) = self.root.clone()
        {
            self.path_input.update(cx, |i, cx| i.set_value(root, window, cx));
        }
        let rows = self.rows();
                let header = div()
            .flex()
            .items_center()
            .gap_1()
            .child(
                Button::new("files-machine")
                    .ghost()
                    .size(ButtonSize::Xs)
                    .label(if self.machine_name.is_empty() { t("Files", "文件").to_string() } else { format!("{} ▾", self.machine_name) })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.picker_open = !this.picker_open;
                        cx.notify();
                    })),
            )
            .child(div().flex_1())
            .child(
                Button::new("files-follow")
                    .ghost()
                    .size(ButtonSize::Xs)
                    .icon(if self.pinned { IconName::Pin } else { IconName::Crosshair })
                    .tooltip(if self.pinned { t("Pinned — click to follow the terminal", "已固定 — 点击改为跟随终端") } else { t("Following the terminal", "跟随终端") })
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.pinned {
                            this.pinned = false;
                            cx.emit(PanelEvent::Follow);
                        }
                        cx.notify();
                    })),
            );
        let mut panel = div()
            .id("file-panel")
            .size_full()
            .flex()
            .flex_col()
            .gap_1()
            .p_1()
            .text_sm()
            .text_color(rgb(crate::theme::ui().text))
            // Files from the desktop: uploaded into the folder shown (or the selected one).
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                if this.read_only.is_none()
                    && let Some(d) = this.target_dir()
                {
                    cx.emit(PanelEvent::Dropped { paths: paths.paths().to_vec(), dir: d });
                }
            }))
            .child(header);
        if self.picker_open {
            let mut list = div().flex().flex_col().border_1().border_color(rgb(crate::theme::ui().border)).rounded_md();
            for (key, name) in &self.machines {
                let k = key.clone();
                list = list.child(
                    div()
                        .id(SharedString::from(format!("pick-{key}")))
                        .px_2()
                        .py_0p5()
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(crate::theme::ui().hover)))
                        .child(name.clone())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.picker_open = false;
                            this.pinned = true;
                            cx.emit(PanelEvent::PickMachine(k.clone()));
                            cx.notify();
                        })),
                );
            }
            panel = panel.child(list);
        }
        panel = panel.child(Input::new(&self.path_input)).child(self.render_toolbar(cx));
        if let Some((kind, input, _)) = &self.prompt {
            let label = match kind {
                Prompt::NewFile => t("New file name", "新文件名"),
                Prompt::NewDir => t("New folder name", "新文件夹名"),
                Prompt::Rename(_) => t("New name", "新名称"),
            };
            panel = panel.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_color(rgb(crate::theme::ui().muted)).child(label))
                    .child(Input::new(input))
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .child(Button::new("prompt-cancel").size(ButtonSize::Xs).label(t("Cancel", "取消")).on_click(cx.listener(|this, _, _, cx| {
                                this.cancel_prompt(cx);
                            })))
                            .child(Button::new("prompt-ok").primary().size(ButtonSize::Xs).label(t("OK", "确定")).on_click(cx.listener(|this, _, window, cx| this.finish_prompt(true, window, cx)))),
                    ),
            );
        }
        if let Some(m) = &self.message {
            panel = panel.child(div().text_color(rgb(crate::theme::ui().warning)).child(m.clone()));
        }
        if let Some(why) = &self.read_only {
            let _ = why;
            panel = panel.child(div().text_color(rgb(crate::theme::ui().muted)).child(t("Read-only: reached through Rex.", "只读:经 Rex 访问。")));
        }
        if let Some(u) = &self.unavailable {
            return panel.child(div().text_color(rgb(crate::theme::ui().muted)).child(u.clone()));
        }
        if self.root.as_ref().is_some_and(|r| self.capped.contains(r)) {
            panel = panel.child(div().text_color(rgb(crate::theme::ui().muted)).child(format!("{} {ROW_CAP}", t("Showing the first", "只显示前"))));
        }
        let count = rows.len();
        let this = cx.weak_entity();
        panel.child(
            ContextMenu::new("file-menu", &self.menu)
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .items(move |_, cx| this.update(cx, |this, cx| this.menu_items(cx)).unwrap_or_default())
                .child(uniform_list(
                "file-rows",
                count,
                cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                    let rows = this.rows();
                    range
                        .filter_map(|i| rows.get(i).cloned())
                        .map(|row| {
                            let sel = this.selected.contains(&row.path);
                            let icon = if row.dir {
                                if row.expanded { "▾ " } else { "▸ " }
                            } else {
                                "  "
                            };
                            let (r2, menu_path) = (row.clone(), row.path.clone());
                            div()
                                .id(SharedString::from(format!("row-{}", row.path)))
                                .pl(px(6. + 12. * row.depth as f32))
                                .pr_1()
                                .w_full()
                                .h(px(22.))
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .when(sel, |d| d.bg(rgb(crate::theme::ui().selected)))
                                .when(!sel, |d| d.hover(|s| s.bg(rgb(crate::theme::ui().hover))))
                                .child(div().text_color(rgb(crate::theme::ui().muted)).child(icon))
                                .child(div().overflow_hidden().text_ellipsis().whitespace_nowrap().child(row.name.clone()))
                                .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| this.click(&r2, ev, cx)))
                                .on_mouse_down(MouseButton::Right, cx.listener(move |this, _, _, _| this.menu_row = Some(menu_path.clone())))
                        })
                        .collect::<Vec<_>>()
                }),
            )
            .w_full()
            .flex_1()
            .min_h_0())
                .when(count == 0 && self.root.is_some(), |d| d.child(div().text_color(rgb(crate::theme::ui().muted)).child(t("Empty folder", "空文件夹")))),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(name: &str, kind: Kind) -> FileEntry {
        FileEntry { name: name.into(), kind, size: None, modified: None, mode: None, uid: None, gid: None, nlink: None }
    }

    #[test]
    fn sort_entries_rules() {
        let list = vec![e("b.txt", Kind::File), e("Alpha", Kind::Dir), e(".env", Kind::File), e("a.txt", Kind::File), e("zlink", Kind::Symlink { to_dir: true }), e("beta", Kind::Dir)];
        let names = |v: Vec<FileEntry>| v.into_iter().map(|e| e.name).collect::<Vec<_>>();
        assert_eq!(names(sort_entries(&list, false)), ["Alpha", "beta", "zlink", "a.txt", "b.txt"]);
        assert_eq!(names(sort_entries(&list, true)), ["Alpha", "beta", "zlink", ".env", "a.txt", "b.txt"]);
    }

    #[test]
    fn lookup_finds_hidden_and_collapsed_entries() {
        let mut children = HashMap::new();
        children.insert("/r".to_string(), vec![e(".config", Kind::Dir), e("a", Kind::File)]);
        children.insert("/r/.config".to_string(), vec![e("x", Kind::File), e("y", Kind::File)]);
        assert_eq!(lookup(&children, "/r/.config").map(|e| e.kind), Some(Kind::Dir));
        assert_eq!(lookup(&children, "/r/a").map(|e| e.kind), Some(Kind::File));
        assert_eq!(lookup(&children, "/r/zzz"), None);
        assert_eq!(children.get("/r/.config").map(Vec::len), Some(2));
    }

    #[test]
    fn selecting_several() {
        let rows: Vec<Row> = ["/r/a", "/r/a/x", "/r/b", "/r/c", "/r/d"].iter().map(|p| Row { path: p.to_string(), name: p[3..].into(), depth: 0, dir: false, expanded: false }).collect();
        let shown = |s: &Selection, rows: &[Row]| s.shown(rows).into_iter().map(|r| r.path).collect::<Vec<_>>();
        let mut s = Selection::default();
        s.only("/r/c");
        s.toggle("/r/a");
        assert_eq!(shown(&s, &rows), ["/r/a", "/r/c"]);
        // A range from the last one clicked, either way; a plain one replaces the rest.
        s.extend(&rows, "/r/b", true);
        assert_eq!(shown(&s, &rows), ["/r/a", "/r/a/x", "/r/b", "/r/c"]);
        s.only("/r/c");
        s.extend(&rows, "/r/a/x", false);
        assert_eq!(shown(&s, &rows), ["/r/a/x", "/r/b", "/r/c"]);
        s.extend(&rows, "/r/d", false);
        assert_eq!(shown(&s, &rows), ["/r/c", "/r/d"]);
        s.toggle("/r/d");
        assert_eq!(shown(&s, &rows), ["/r/c"]);
        // What a folded folder hides isn't acted on.
        s.only("/r/a/x");
        s.toggle("/r/b");
        let folded: Vec<Row> = rows.iter().filter(|r| r.path != "/r/a/x").cloned().collect();
        assert_eq!(shown(&s, &folded), ["/r/b"]);
        // No anchor: just that one.
        s.clear();
        s.extend(&rows, "/r/b", false);
        assert_eq!(shown(&s, &rows), ["/r/b"]);
    }

    #[test]
    fn rows_flatten_expanded_folders() {
        let mut children = HashMap::new();
        children.insert("/r".to_string(), vec![e("src", Kind::Dir), e("README.md", Kind::File), e("docs", Kind::Dir)]);
        children.insert("/r/src".to_string(), vec![e("main.rs", Kind::File), e("lib", Kind::Dir)]);
        children.insert("/r/src/lib".to_string(), vec![e("x.rs", Kind::File)]);
        let expanded: HashSet<String> = ["/r/src".to_string(), "/r/src/lib".to_string()].into();
        let rows = rows_for_tree("/r", &children, &expanded, false);
        let flat: Vec<(String, usize, bool)> = rows.iter().map(|r| (r.path.clone(), r.depth, r.expanded)).collect();
        assert_eq!(
            flat,
            vec![
                ("/r/docs".into(), 0, false),
                ("/r/src".into(), 0, true),
                ("/r/src/lib".into(), 1, true),
                ("/r/src/lib/x.rs".into(), 2, false),
                ("/r/src/main.rs".into(), 1, false),
                ("/r/README.md".into(), 0, false),
            ]
        );
        // An expanded folder not loaded yet shows nothing under it.
        let only_root: HashSet<String> = ["/r/docs".to_string()].into();
        assert_eq!(rows_for_tree("/r", &children, &only_root, false).len(), 3);
        let _ = join("/", "x");
    }
}
