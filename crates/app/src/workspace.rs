//! The window's content: a sidebar with every machine and its sessions, a tab per Rex window
//! of the shown session, that window's panes laid out as the server says, and a status line.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui_cn::{
    Button, ButtonSize, CommandEvent, Command as CommandList, CommandItem, CommandState, ContextMenu, Dialog, Input,
    MenuEntry, MenuItem, MenuState, Tab, Tabs, TabsEvent, TabsState,
};
use gpui_kit::base::input::{InputEvent, InputState};
use gpui_kit::assets::IconName;
use gpui_kit::base::{Disableable as _, Selectable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rex_client::layout::{Direction, WindowLayout, window_layout};
use rex_client::model::{Effect, SessionInfo, SessionModel, Status};
use rex_client::prefix::{Command, Dir, prefix_command};
use rex_proto::control::Control;
use rexterm::rex::{BlockRef, RexEvent, RexSource, attach, is_transient, keys::to_rex_key, recover, upload};
use rexterm::terminal::input::KeyInput;
use rexterm::terminal::{Terminal, TerminalState};
use serde_json::{Value, json};

use crate::config::{self, FilesState, Settings, WorkspaceState};
use crate::hosts::{HostEntry, machines_with_hosts, parse_hosts, shown_by_default};
use crate::i18n::t;
use crate::keys::{Action, Keymap};
use crate::machines::{ConnState, MachineSpec, Offer, StartChoice, after_reconnect, offer, start_choice, start_error_text, state_target, status_line};
use crate::palette::{PaletteAction, PaletteContext, PaletteEntry, PaletteSession, Sub, palette_entries, session_name};
use crate::file_panel::{FilePanel, PanelEvent};
use crate::folder_picker::FolderPicker;
use crate::dock::{Docks, Frame, Layout, Panel, Rect, Side};
use crate::preview::{PreviewEvent, PreviewPanel};
use crate::transfers::{Direction as XferDirection, NewTransfer, Queue, State as XferState, TransferId};
use files::relocate::{Target, check_not_inside, copy_modes, move_item, same_folder, target_names};
use files::transfer::{CopyError, Flow, ItemKind, Progress as XferProgress, copy_file, copy_tree, plan_tree};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, Ordering};

/// A running transfer's stop flag: go on, cancel (drop the part), abort (keep it).
const RUN_GO: u8 = 0;
const RUN_CANCEL: u8 = 1;
const RUN_ABORT: u8 = 2;
use std::time::Instant;
use crate::locate::{Source, cd_command, restorable, source_for_block, source_for_machine, source_tag};
use crate::machines::machine_specs;
use crate::panes::{PaneEntry, PaneSet, PaneStatus, diff};
use crate::settings_view::{HostGroup, ServerInfo as SettingsServer, ServerMachine, SettingsEvent, SettingsView, terminal_config};

const SHELL: &str = "com.superlogical.terminal.shell";

fn shell_layout() -> Value {
    json!({"block": {"flavor": SHELL}})
}

/// What a connect learns besides the sessions: the server's host_id and its Rex hosts.
struct Learned {
    host_id: Option<String>,
    hosts: Vec<HostEntry>,
}

type Connected = (Arc<Control>, Vec<SessionInfo>, Learned);

struct ConnectFailure {
    why: String,
    /// Nothing listens there (see `ConnectError::no_server`).
    no_server: bool,
}

/// Connects, lists the sessions (and, with `want_hosts`, the server's Rex hosts) and
/// subscribes to every session's events. Blocks.
fn connect(endpoint: rex_proto::transport::Endpoint, want_hosts: bool) -> Result<Connected, ConnectFailure> {
    let control = Control::connect(endpoint, "rexa-desktop").map_err(|e| ConnectFailure { why: e.to_string(), no_server: e.no_server() })?;
    let list = control.call("session.list", json!({})).map_err(|e| ConnectFailure { why: e.to_string(), no_server: false })?;
    let sessions = list["sessions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| Some(SessionInfo { id: s["session_id"].as_str()?.to_string(), label: s["label"].as_str().unwrap_or("").to_string() }))
        .collect();
    // Every session's events (status badges for the sessions not shown too).
    let _ = control.call("session.attach_all", json!({"event_scope": "all"}));
    let host_id = control.call("server.status", json!({})).ok().and_then(|s| s["host_id"].as_str().map(str::to_string));
    let hosts = if want_hosts { list_hosts(&control) } else { Vec::new() };
    Ok((control, sessions, Learned { host_id, hosts }))
}

fn list_hosts(control: &Control) -> Vec<HostEntry> {
    control.call("hosts.list", json!({})).map(|v| parse_hosts(&v)).unwrap_or_default()
}

/// The folder of the program in front, from a terminal's `process` answer.
fn process_cwd(v: &Value) -> Option<String> {
    ["foreground", "child"].iter().find_map(|k| v[*k]["cwd"].as_str()).filter(|d| d.starts_with('/')).map(str::to_string)
}

/// The program status records of every terminal block in every session, for the sidebar.
fn initial_status(control: &Control, sessions: &[SessionInfo]) -> Vec<(String, String, String, Status)> {
    let mut out = Vec::new();
    for s in sessions {
        let Ok(view) = control.call("session.view", json!({"session_id": s.id})) else { continue };
        for w in view["windows"].as_array().into_iter().flatten() {
            for p in window_layout(w).panes.iter().filter(|p| p.terminal) {
                let Ok(r) = control.call(
                    "com.superlogical.terminal.program_status",
                    json!({"session_id": s.id, "block_id": p.block_id, "args": {}}),
                ) else {
                    continue;
                };
                for rec in r["records"].as_array().into_iter().flatten() {
                    out.push((
                        s.id.clone(),
                        p.block_id.clone(),
                        rec["id"].as_str().unwrap_or("").to_string(),
                        Status::parse(rec["state"].as_str().unwrap_or("")),
                    ));
                }
            }
        }
    }
    out
}

/// The empty-sidebar hint, with the keys as set.
/// Where a machine's name starts in the session list, and so its sessions' names: the heading's
/// padding, chevron, gap, icon and gap.
const NAME_INDENT: f32 = 4. + 12. + 4. + 16. + 8.;

/// The window opacity and blur from `s`; the surface under the app is left clear so the
/// workspace's own see-through background is what shows.
fn apply_window_look(s: &Settings, window: &mut Window, cx: &mut App) {
    crate::theme::set_opacity(s.opacity());
    window.set_background_appearance(if s.window_blur && s.opacity() < 1.0 {
        WindowBackgroundAppearance::Blurred
    } else if cfg!(target_os = "macos") && s.opacity() >= 1.0 {
        // The system draws the shadow there: nothing has to be see-through.
        WindowBackgroundAppearance::Opaque
    } else {
        WindowBackgroundAppearance::Transparent
    });
    window.defer(cx, |window, cx| {
        if let Some(Some(root)) = window.root::<gpui_kit::base::Root>() {
            root.update(cx, |r, cx| {
                r.style().background = Some(gpui_kit::hsla(0., 0., 0., 0.).into());
                cx.notify();
            });
        }
    });
}

fn no_sessions_text(km: &Keymap) -> String {
    match km.hint(Action::NewSession) {
        Some(h) => format!("{} {h} {}", t("No sessions. Press", "没有 session。按"), t("for a new one.", "新建。")),
        None => format!("{} {} N {}", t("No sessions. Press", "没有 session。按"), km.prefix().display(), t("for a new one.", "新建。")),
    }
}


/// The height of a pane's title line (shown only in a split tab).
const PANE_TITLE_H: f32 = 20.;

/// What the window starts with (from the command line, the settings and the saved state).
pub struct Init {
    pub specs: Vec<MachineSpec>,
    /// The machine to show first and the session wanted there.
    pub start: (String, Option<String>),
    /// The session was named on the command line: not finding it is an error.
    pub strict: bool,
    pub settings: Settings,
    pub settings_broken: bool,
    /// None: don't save the workspace (no config dir, or a machine pinned with -S).
    pub config: Option<PathBuf>,
    pub save_state: bool,
    pub state: WorkspaceState,
    pub notices: Vec<String>,
}

/// One machine: its connection, its sessions and what their programs report.
struct Machine {
    spec: MachineSpec,
    control: Option<Arc<Control>>,
    model: SessionModel,
    conn: ConnState,
    /// Its last liveness probe went unanswered (it may be gone).
    unresponsive: bool,
    /// It is this computer's own server, and nothing listens on its socket.
    no_server: bool,
    /// That server is being started, and why the last try to start it failed.
    starting: bool,
    start_error: Option<String>,
    /// What its server said about itself, and its Rex hosts (not loaded for a host).
    host_id: Option<String>,
    hosts: Vec<HostEntry>,
    tasks: Vec<Task<()>>,
}

impl Machine {
    fn new(spec: MachineSpec) -> Self {
        Machine { spec, control: None, model: SessionModel::default(), conn: ConnState::Connecting, unresponsive: false, no_server: false, starting: false, start_error: None, host_id: None, hosts: Vec::new(), tasks: Vec::new() }
    }

    /// Whether this app can start the server: the user's own one on this computer.
    fn can_start(&self) -> bool {
        self.spec.local && self.spec.endpoint.is_platform_default()
    }

    fn offer(&self) -> Offer {
        offer(&self.conn, self.unresponsive, self.no_server, self.starting)
    }

    /// What the sidebar says under it; nothing when it is connected.
    fn status(&self) -> Option<String> {
        match self.offer() {
            Offer::Starting => Some(t("starting the Rex server…", "正在启动 Rex server…").into()),
            Offer::Start => Some(self.start_error.clone().unwrap_or_else(|| t("Rex server isn't running", "Rex server 未运行").into())),
            _ => self.conn.status(self.unresponsive),
        }
    }
}

/// A dialog over the window.
enum Modal {
    None,
    Palette,
    Rename { machine: String, session: String, input: Entity<InputState>, _sub: Subscription },
    Settings { view: Entity<SettingsView>, _sub: Subscription },
    /// What one machine's Rex server says about itself; rows None while loading.
    ServerInfo { machine: String, rows: Option<Vec<(String, String)>>, message: Option<String> },
    /// Where an upload or a download goes.
    Transfer { req: TransferReq, folder: Entity<InputState>, target: Option<String> },
    /// Where things are copied or moved to.
    Relocate { req: TransferReq, picker: Entity<FolderPicker>, target: Option<String> },
    /// The search bar over one pane.
    Search { block: String, input: Entity<InputState>, _sub: Subscription },
    /// The session switcher under the session chip; `selected` indexes its rows.
    Switcher { input: Entity<InputState>, selected: usize, _sub: Subscription },
}

/// What the transfer dialog is about: the items and where they come from.
#[derive(Clone)]
struct TransferReq {
    direction: XferDirection,
    sources: Vec<String>,
    src_machine: String,
    src_fs: Arc<dyn files::FileSystem>,
}

/// What to do with names already at the target.
#[derive(Clone, Copy, PartialEq, Eq)]
enum OnConflict {
    Overwrite,
    KeepBoth,
    Skip,
}

/// Copies one transfer's item (a file, or a folder and what is in it). Blocks.
fn run_transfer(
    src: &dyn files::FileSystem,
    dst: &dyn files::FileSystem,
    job: &NewTransfer,
    resume: bool,
    progress: &Mutex<(u64, u64)>,
    stop: &AtomicU8,
    same_fs: bool,
) -> Result<usize, String> {
    let mut on = |p: XferProgress| {
        *progress.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = (p.done, p.total);
        match stop.load(Ordering::SeqCst) {
            RUN_GO => Flow::Go,
            RUN_CANCEL => Flow::Cancel,
            _ => Flow::Abort,
        }
    };
    if job.direction == XferDirection::Open {
        return crate::open_external::fetch(src, &job.src_path, &job.dst_dir, &job.dst_name, &mut on).map(|_| 0).map_err(copy_error_text);
    }
    if job.direction == XferDirection::Move {
        return move_item(src, &job.src_path, dst, &job.dst_dir, &job.dst_name, same_fs, job.overwrite, &mut on).map(|_| 0).map_err(copy_error_text);
    }
    if job.direction == XferDirection::Copy && same_fs {
        check_not_inside(src, &job.src_path, &job.dst_dir).map_err(copy_error_text)?;
    }
    let plan = plan_tree(src, &job.src_path).map_err(|e| crate::file_panel::fs_error_text(&e))?;
    if plan.items.is_empty() {
        return Err(t("Nothing to copy: not a file or a folder.", "没有可复制的内容:不是文件或文件夹。").into());
    }
    let to = files::join(&job.dst_dir, &job.dst_name);
    let result = match plan.items.first() {
        Some(i) if plan.items.len() == 1 && i.kind == ItemKind::File => copy_file(src, &job.src_path, dst, &to, resume, job.overwrite, &mut on).map(|_| ()),
        _ => copy_tree(src, &job.src_path, dst, &job.dst_dir, &job.dst_name, &plan, job.overwrite, &mut on).map(|_| ()),
    };
    if result.is_ok() && job.direction == XferDirection::Copy {
        copy_modes(src, &job.src_path, dst, &to);
    }
    result.map(|_| plan.skipped).map_err(copy_error_text)
}

fn copy_error_text(e: CopyError) -> String {
    match e {
        CopyError::Canceled | CopyError::Aborted => t("Canceled", "已取消").to_string(),
        CopyError::Exists => t("Something with that name is already there.", "目标位置已有同名文件或文件夹。").to_string(),
        CopyError::Inside => t("A folder can't go into itself.", "不能把文件夹放进它自己里面。").to_string(),
        CopyError::HasLinks(n) => format!("{n} {}", t("links or special files can't go to another machine or disk; nothing was moved.", "个链接或特殊文件无法移到另一台机器或磁盘;没有移动任何内容。")),
        CopyError::SourceChanged => t("Copied, but the original changed meanwhile, so it was kept.", "已复制,但原文件在此期间有变化,因此保留了原文件。").to_string(),
        CopyError::NotRemoved(e) => format!("{}{}", t("Copied, but the original can't be removed: ", "已复制,但无法删除原文件:"), crate::file_panel::fs_error_text(&e)),
        CopyError::Fs(e) => crate::file_panel::fs_error_text(&e),
    }
}

fn human(n: u64) -> String {
    crate::preview::human_size(n)
}

/// Where to go once a machine connects. `machine` None: the first machine that connects.
struct Start {
    machine: Option<String>,
    session: Option<String>,
    strict: bool,
}

/// What a press in the docks started.
#[derive(Debug, Clone, Copy, PartialEq)]
enum DockDrag {
    /// A dock's inner edge: (side, pointer at the start, size at the start).
    Edge(Side, f32, f32),
    /// The divider after the i-th open panel of a side: (side, i, where the dock starts and
    /// how long it is, along the divider's axis).
    Split(Side, usize, f32, f32),
    /// A panel, by its title bar or its status bar button; a release without a move off the
    /// button is a click.
    Move { panel: Panel, from: (f32, f32), at: (f32, f32), moved: bool, from_bar: bool },
}

/// A session's name being edited in the list.
struct Renaming {
    machine: String,
    session: String,
    was: String,
    input: Entity<InputState>,
    _sub: Subscription,
}

pub struct Workspace {
    machines: Vec<Machine>,
    /// The machine whose session is shown.
    shown: Option<String>,
    start: Option<Start>,
    settings: Settings,
    settings_broken: bool,
    config: Option<PathBuf>,
    save_enabled: bool,
    layout: WindowLayout,
    active_window: Option<String>,
    focused_block: Option<String>,
    panes: PaneSet,
    tabs: Entity<TabsState>,
    /// A tab's name is being edited (the terminal must not take the focus).
    tab_renaming: bool,
    /// The session renamed in the list.
    renaming: Option<Renaming>,
    /// The session list's right-click menu, and the session it was opened on.
    session_menu: Entity<MenuState>,
    menu_session: Option<(String, String)>,
    /// A message for the whole window (connecting, failed).
    banner: Option<String>,
    /// Standing warnings (a broken settings file, skipped machines), until clicked away or the settings are saved.
    notices: Vec<String>,
    /// The machine and session saved when the app was last closed.
    saved: (Option<String>, Option<String>),
    /// What is shown was picked by the app (start, fallback), not by the user: keep `saved`.
    automatic: bool,
    prefix: bool,
    area: Rc<Cell<Bounds<Pixels>>>,
    /// The border being dragged: (before block, after block, direction) and the ratio under the pointer.
    drag: Option<(String, String, Direction, f32)>,
    /// Keys reach the workspace even when no terminal has focus.
    focus: FocusHandle,
    _subs: Vec<Subscription>,
    fetching_view: bool,
    /// What each tab was named by the app (not the user), so renaming it back isn't taken for
    /// the user's rename.
    tab_names: std::collections::HashMap<String, String>,
    /// Blocks whose title and program were asked for (once per shown session).
    captions_asked: std::collections::HashSet<String>,
    modal: Modal,
    transfers: Queue,
    /// Where the panels sit (status bar toggles, drag to resize).
    docks: Docks,
    /// A dock edge, a divider or a panel being dragged.
    dock_drag: Option<DockDrag>,
    /// The app's insets in the window [left, top, right, bottom]: the border and shadow a
    /// client-decorated window draws around it. Measured as it paints.
    frame_insets: Rc<Cell<[f32; 4]>>,
    /// Where the session chip is, in the window (the switcher opens under it).
    chip_bounds: Rc<Cell<Bounds<Pixels>>>,
    /// The status bar menu for moving a panel.
    dock_menu: Option<Panel>,
    /// Preview tabs last seen (the preview opens when one is added, closes with the last).
    preview_tabs: usize,
    /// Each transfer's source and target file systems (kept for Retry).
    transfer_fs: std::collections::HashMap<TransferId, (Arc<dyn files::FileSystem>, Arc<dyn files::FileSystem>)>,
    /// Running transfers: progress (done, total) and the stop flag.
    transfer_runs: std::collections::HashMap<TransferId, (Arc<Mutex<(u64, u64)>>, Arc<AtomicU8>)>,
    transfer_tick: Option<Task<()>>,
    /// Quitting was confirmed with transfers running.
    quit_with_transfers: bool,
    files: Entity<FilePanel>,
    /// Restored once their machine connects: the pinned folder, the open previews.
    pending_pin: Option<(String, String)>,
    pending_previews: Vec<crate::config::SavedPreview>,
    /// Bumped by every file panel location change: a slow connect for an older one is dropped.
    files_seq: u64,
    /// The pin being restored, saved as is until the panel shows it.
    pin_target: Option<(String, String)>,
    preview: Entity<PreviewPanel>,
    /// What the file panel shows when following: (machine, source, folder).
    last_follow: Option<(String, Source, Option<String>)>,
    /// The focused program's folder in a terminal whose shell doesn't report one.
    process_cwd: HashMap<String, String>,
    /// Asking for it now, and whether to ask once more after.
    cwd_asking: bool,
    cwd_again: bool,
    /// The source the file panel shows now.
    files_source: Option<Source>,
    local_fs: Arc<dyn files::FileSystem>,
    /// One SFTP connection per ssh machine address.
    sftp: std::collections::HashMap<String, Arc<dyn files::FileSystem>>,
    palette: Entity<CommandState>,
    /// The shortcuts in use.
    keymap: Keymap,
    palette_entries: Vec<PaletteEntry>,
    /// The palette's submenu (None: the top level).
    palette_level: Option<Sub>,
    palette_query_empty: bool,
    tasks: Vec<Task<()>>,
    /// Machines (keys) folded in the session list.
    folded: std::collections::BTreeSet<String>,
}

impl Workspace {
    pub fn new(init: Init, window: &mut Window, cx: &mut Context<Self>) -> Self {
        apply_window_look(&init.settings, window, cx);
        let tabs = cx.new(|_| TabsState::new([]));
        let st = &init.state;
        let docks = st
            .docks
            .clone()
            .map(Docks::normalized)
            .unwrap_or_else(|| Docks::from_old(st.sidebar_open, st.sidebar_width, st.files.open))
            .on_start(!st.previews.is_empty());
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let this = cx.weak_entity();
        let key_sub = cx.intercept_keystrokes(move |ev, window, cx| {
            if let Some(w) = this.upgrade() {
                w.update(cx, |w, cx| w.on_keystroke(ev, window, cx));
            }
        });
        let palette = cx.new(|cx| CommandState::new(t("Search commands, sessions, and tabs…", "搜索命令、session 和 tab…"), window, cx));
        let keymap = Keymap::from_settings(&init.settings.shortcuts).0;
        let files = cx.new(|cx| FilePanel::new(window, cx));
        let preview = cx.new(PreviewPanel::new);
        cx.subscribe_in(&preview, window, |this, _, ev: &PreviewEvent, window, cx| match ev {
            PreviewEvent::Closed => {
                this.sync_preview_dock(cx);
                this.save_state(window, cx);
                cx.notify();
            }
            PreviewEvent::AllSaved => {
                // Saved for a quit: go on.
                this.save_state(window, cx);
                crate::quit(cx);
            }
            PreviewEvent::Saved => {
                // A new file shows up in its folder.
                this.files.update(cx, |f, cx| f.refresh(cx));
                this.save_state(window, cx);
            }
        })
        .detach();
        // Whether quitting has to ask (see render) follows the editors.
        #[cfg(target_os = "macos")]
        cx.observe(&preview, |_, _, cx| cx.notify()).detach();
        rexterm::terminal::set_option_as_alt(!init.settings.option_types);
        let files_state = init.state.files.clone();
        files.update(cx, |f, cx| {
            f.set_show_hidden(files_state.show_hidden, cx);
            f.set_pinned(files_state.pinned.is_some(), cx);
            f.set_open_rules(init.settings.open_files.clone());
        });
        cx.subscribe_in(&files, window, Self::on_files_event).detach();
        cx.subscribe_in(&palette, window, |this, _, ev: &CommandEvent, window, cx| {
            match ev {
                CommandEvent::Confirmed(key) => this.palette_chosen(key.to_string(), window, cx),
                CommandEvent::QueryChanged(q) => {
                    let empty = q.trim().is_empty();
                    if empty != this.palette_query_empty {
                        this.palette_query_empty = empty;
                        this.rebuild_palette(cx);
                    }
                }
                _ => {}
            }
        })
        .detach();
        let mut me = Self {
            machines: init
                .specs
                .into_iter()
                .map(Machine::new)
                .collect(),
            shown: None,
            start: Some(Start { machine: Some(init.start.0), session: init.start.1, strict: init.strict }),
            settings: init.settings,
            settings_broken: init.settings_broken,
            config: init.config,
            save_enabled: init.save_state,
            layout: WindowLayout::default(),
            active_window: None,
            focused_block: None,
            panes: PaneSet::default(),
            tabs: tabs.clone(),
            tab_renaming: false,
            renaming: None,
            session_menu: cx.new(MenuState::new),
            menu_session: None,
            banner: None,
            notices: init.notices,
            saved: (init.state.machine.clone(), init.state.session.clone()),
            automatic: true,
            prefix: false,
            area: Rc::new(Cell::new(Bounds::default())),
            drag: None,
            focus,
            _subs: vec![key_sub],
            fetching_view: false,
            tab_names: Default::default(),
            captions_asked: Default::default(),
            modal: Modal::None,
            transfers: Queue::default(),
            docks,
            dock_drag: None,
            frame_insets: Rc::new(Cell::new([0.0; 4])),
            chip_bounds: Rc::new(Cell::new(Bounds::default())),
            dock_menu: None,
            preview_tabs: 0,
            transfer_fs: std::collections::HashMap::new(),
            transfer_runs: std::collections::HashMap::new(),
            transfer_tick: None,
            quit_with_transfers: false,
            files,
            pending_pin: files_state.pinned,
            pending_previews: init.state.previews.clone(),
            pin_target: None,
            files_seq: 0,
            preview,
            last_follow: None,
            process_cwd: HashMap::new(),
            cwd_asking: false,
            cwd_again: false,
            files_source: None,
            local_fs: Arc::new(files::local::LocalFs),
            sftp: std::collections::HashMap::new(),
            palette,
            keymap,
            palette_entries: Vec::new(),
            palette_level: None,
            palette_query_empty: true,
            tasks: Vec::new(),
            folded: init.state.folded.clone(),
        };
        cx.subscribe_in(&tabs, window, Self::on_tab_event).detach();
        // A tab's name field holds the focus while it is open; the terminal gets it back after.
        cx.observe_in(&tabs, window, |this, tabs, window, cx| {
            let renaming = tabs.read(cx).renaming().is_some();
            let ended = this.tab_renaming && !renaming;
            this.tab_renaming = renaming;
            if ended {
                this.focus_terminal(window, cx);
            }
        })
        .detach();
        let keys: Vec<String> = me.machines.iter().map(|m| m.spec.key.clone()).collect();
        for k in keys {
            me.connect_machine(k, window, cx);
        }
        me
    }

    // ---- machines ---------------------------------------------------------------------

    fn machine(&self, key: &str) -> Option<&Machine> {
        self.machines.iter().find(|m| m.spec.key == key)
    }

    fn machine_mut(&mut self, key: &str) -> Option<&mut Machine> {
        self.machines.iter_mut().find(|m| m.spec.key == key)
    }

    fn shown_machine(&self) -> Option<&Machine> {
        self.machine(self.shown.as_deref()?)
    }

    fn shown_mut(&mut self) -> Option<&mut Machine> {
        let k = self.shown.clone()?;
        self.machine_mut(&k)
    }

    fn control(&self) -> Option<Arc<Control>> {
        self.shown_machine()?.control.clone()
    }

    fn sid(&self) -> Option<String> {
        self.shown_machine()?.model.current.clone()
    }

    fn view(&self) -> Option<&Value> {
        self.shown_machine()?.model.view.as_ref()
    }

    fn send(&self, method: &str, payload: Value) {
        if let Some(c) = self.control() {
            c.send(method, payload);
        }
    }

    /// (Re)connects a machine in the background.
    fn connect_machine(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = self.machine_mut(&key) else { return };
        m.conn = ConnState::Connecting;
        m.tasks.clear();
        if let Some(old) = m.control.take() {
            old.close();
        }
        let endpoint = m.spec.endpoint.clone();
        let want_hosts = m.spec.parent.is_none();
        let k = key.clone();
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = cx.background_spawn(async move { connect(endpoint, want_hosts) }).await;
            let _ = this.update_in(cx, |this, window, cx| this.machine_connected(&k, result, window, cx));
        });
        if let Some(m) = self.machine_mut(&key) {
            m.tasks.push(task);
        }
        cx.notify();
    }

    /// The Reconnect button: hurries a connection that is already trying again, else connects
    /// anew.
    fn reconnect_machine(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = self.machine(&key) else { return };
        match (&m.conn, m.control.clone()) {
            (ConnState::Reconnecting, Some(c)) | (ConnState::Connected, Some(c)) if m.conn != ConnState::Connected || m.unresponsive => {
                cx.background_spawn(async move { c.reconnect_now() }).detach();
            }
            (ConnState::Connecting, _) => {}
            _ => self.connect_machine(key, window, cx),
        }
    }

    /// The Start button: starts this computer's own Rex server, then connects to it.
    fn start_local_server(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = self.machine_mut(&key).filter(|m| m.offer() == Offer::Start) else { return };
        m.starting = true;
        m.start_error = None;
        self.tasks.push(cx.spawn_in(window, async move |this, cx| {
            let result = cx.background_spawn(async move { rex_proto::local_server::start() }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(m) = this.machine_mut(&key) else { return };
                m.starting = false;
                match result {
                    // It may have reconnected by itself meanwhile, or be about to: connecting
                    // anew also lists the new server's sessions.
                    Ok(()) => this.connect_machine(key, window, cx),
                    Err(e) => m.start_error = Some(start_error_text(&e)),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// The button `m`'s state calls for, in the sidebar and in the banner over the terminals.
    fn offer_button(&self, m: &Machine, id: &str, cx: &mut Context<Self>) -> Option<Button> {
        let key = m.spec.key.clone();
        let b = Button::new(SharedString::from(format!("{id}-{key}"))).size(ButtonSize::Xs);
        Some(match m.offer() {
            Offer::Nothing => return None,
            Offer::Reconnect => b
                .icon(IconName::RefreshCw)
                .label(t("Reconnect now", "立即重连"))
                .on_click(cx.listener(move |this, _, window, cx| this.reconnect_machine(key.clone(), window, cx))),
            Offer::Start => b
                .icon(IconName::Play)
                .label(t("Start Rex server", "启动 Rex server"))
                .on_click(cx.listener(move |this, _, window, cx| this.start_local_server(key.clone(), window, cx))),
            Offer::Starting => b.icon(IconName::Play).label(t("Starting…", "正在启动…")).disabled(true),
        })
    }

    fn machine_connected(
        &mut self,
        key: &str,
        result: Result<Connected, ConnectFailure>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(m) = self.machine_mut(key) else { return };
        match result {
            Err(ConnectFailure { why, no_server }) => {
                m.no_server = no_server && m.can_start();
                m.conn = ConnState::Failed(why.clone());
                // The machine to start on can't be reached: start on the first that can.
                if let Some(s) = &mut self.start
                    && s.machine.as_deref() == Some(key)
                {
                    if s.strict {
                        self.banner = Some(format!("{}{why}", t("Can't connect: ", "连不上:")));
                        self.start = None;
                    } else {
                        s.machine = None;
                        s.session = None;
                        let first = self.machines.iter().find(|m| m.conn == ConnState::Connected).map(|m| m.spec.key.clone());
                        if let Some(k) = first {
                            self.maybe_start(&k, window, cx);
                        }
                    }
                }
            }
            Ok((control, sessions, learned)) => {
                m.conn = ConnState::Connected;
                m.no_server = false;
                m.start_error = None;
                m.host_id = learned.host_id;
                m.hosts = learned.hosts;
                let previous = m.model.current.take();
                m.model = SessionModel::default();
                m.model.sessions = sessions.clone();
                m.control = Some(control.clone());
                let events = control.events();
                let k = key.to_string();
                m.tasks.push(cx.spawn_in(window, async move |this, cx| {
                    while let Ok(ev) = events.recv().await {
                        if this.update_in(cx, |this, window, cx| this.on_server_event(&k, ev, window, cx)).is_err() {
                            break;
                        }
                    }
                }));
                // Status badges for every session, in the background.
                let k = key.to_string();
                m.tasks.push(cx.spawn_in(window, async move |this, cx| {
                    let records = cx.background_spawn(async move { initial_status(&control, &sessions) }).await;
                    let _ = this.update(cx, |this, cx| {
                        if let Some(m) = this.machine_mut(&k) {
                            for (sid, bid, rid, st) in records {
                                m.model.set_status(&sid, &bid, rid, st);
                            }
                        }
                        cx.notify();
                    });
                }));
                // Whether this machine was shown before this connect (a Retry), decided before
                // syncing hosts: that sync may open the start session on it.
                let was_shown = self.shown.as_deref() == Some(key);
                self.sync_hosts(window, cx);
                self.restore_files_for(key, window, cx);
                if was_shown {
                    // The shown machine connected anew (Retry after a drop): its old panes
                    // belong to the closed connection; show the same session again.
                    self.leave(window, cx);
                    let sessions = self.machine(key).map(|m| m.model.sessions.clone()).unwrap_or_default();
                    match after_reconnect(&sessions, previous.as_deref()) {
                        Some(id) => self.open_session(id, window, cx),
                        None => self.banner = Some(no_sessions_text(&self.keymap)),
                    }
                } else {
                    self.maybe_start(key, window, cx);
                }
            }
        }
        cx.notify();
    }

    /// Opens the first session once the start machine (or, after it failed, any machine) is
    /// connected: the wanted one, else the first, else a new one.
    fn maybe_start(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.shown.is_some() {
            self.start = None;
            return;
        }
        let Some(start) = &self.start else { return };
        if start.machine.as_deref().is_some_and(|m| m != key) {
            return;
        }
        let Some(m) = self.machine(key) else { return };
        let planned = start.machine.as_deref() == Some(key);
        let choice = start_choice(&m.model.sessions, start.session.as_deref(), start.strict);
        self.start = None;
        match choice {
            StartChoice::Open(id) => self.show(key.to_string(), id, !planned, window, cx),
            StartChoice::Missing(w) => self.banner = Some(format!("{} \"{w}\"", t("no session matches", "没有匹配的 session"))),
            StartChoice::Create => self.new_session(key.to_string(), window, cx),
        }
    }

    // ---- sessions ---------------------------------------------------------------------

    /// Shows `sid` of machine `key`, leaving whatever was shown: the user's choice.
    fn open(&mut self, key: String, sid: String, window: &mut Window, cx: &mut Context<Self>) {
        self.show(key, sid, false, window, cx);
    }

    /// Shows a session; `automatic`: the app picked it (keep the saved one in the state).
    fn show(&mut self, key: String, sid: String, automatic: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.shown.as_deref() == Some(key.as_str()) && self.sid().as_deref() == Some(sid.as_str()) {
            return;
        }
        self.leave(window, cx);
        self.shown = Some(key);
        self.automatic = automatic;
        self.open_session(sid, window, cx);
        self.save_state(window, cx);
    }

    /// Detaches the shown session and closes its panes.
    fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let old = self.shown_mut().and_then(|m| {
            m.model.view = None;
            m.model.reset_announced();
            m.model.current.take().map(|s| (m.control.clone(), s))
        });
        if let Some((Some(c), s)) = old {
            c.send("session.detach", json!({"session_id": s}));
        }
        self.reconcile_panes(&[], window, cx);
        self.layout = WindowLayout::default();
        self.active_window = None;
        self.focused_block = None;
        self.fetching_view = false;
        self.captions_asked.clear();
        // The next session's terminals get the file panel anew (their connection may be new).
        self.last_follow = None;
    }

    /// Attaches `sid` on the shown machine and shows it (the caller has left the old one).
    fn open_session(&mut self, sid: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(control) = self.control() else { return };
        let Some(m) = self.shown_mut() else { return };
        m.model.current = Some(sid.clone());
        m.model.view = None;
        m.model.reset_announced();
        let label = m.model.sessions.iter().find(|s| s.id == sid).map(|s| session_name(&s.id, &s.label)).unwrap_or_default();
        let machine = m.spec.name.clone();
        self.active_window = None;
        self.banner = None;
        window.set_window_title(&format!("rexa-desktop — {machine} / {label}"));
        self.tasks.push(cx.spawn_in(window, async move |this, cx| {
            let c2 = control.clone();
            let s2 = sid.clone();
            let att = cx.background_spawn(async move { c2.call("session.attach", json!({"session_id": s2})) }).await;
            let _ = this.update_in(cx, |this, window, cx| match att {
                Ok(v) => this.apply_view(v["view"].clone(), window, cx),
                Err(e) => {
                    this.banner = Some(format!("{}{e}", t("Can't open the session: ", "打不开 session:")));
                    cx.notify();
                }
            });
        }));
    }

    fn switch_session(&mut self, sid: String, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(k) = self.shown.clone() {
            self.open(k, sid, window, cx);
        }
    }

    /// Quits, after asking about what would be lost.
    pub fn quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.request_close(window, cx) {
            crate::quit(cx);
        }
    }

    /// A menu item that is also a shortcut; not while a dialog is open, as with the keys.
    #[cfg(target_os = "macos")]
    pub fn menu_action(&mut self, a: Action, window: &mut Window, cx: &mut Context<Self>) {
        if !window.has_active_prompt() && self.renaming.is_none() && matches!(self.modal, Modal::None | Modal::Search { .. }) {
            self.run_action(a, window, cx);
        }
    }

    /// Whether the window can close now; with unsaved files, asks Save all / Discard / Cancel
    /// first and says no (the answer finishes the close).
    pub fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // A confirmation counts for this one close only.
        if self.transfers.active() > 0 && !std::mem::take(&mut self.quit_with_transfers) {
            let answer = window.prompt(
                PromptLevel::Warning,
                t("Transfers are still running.", "还有传输在进行。"),
                Some(t(
                    "Unfinished copies stay as .part files, never under their real names; sending the same items again offers to resume them.",
                    "未完成的部分会以 .part 文件保留,不会占用正式文件名;再次传输同样的内容时可以选择续传。",
                )),
                &[PromptButton::Ok(t("Stop and quit", "停止并退出").into()), PromptButton::Cancel(t("Cancel", "取消").into())],
                cx,
            );
            self.tasks.push(cx.spawn_in(window, async move |this, cx| {
                if answer.await == Ok(0) {
                    let _ = this.update_in(cx, |this, window, cx| {
                        this.quit_with_transfers = true;
                        if this.request_close(window, cx) {
                            this.abort_transfers();
                            crate::quit(cx);
                        }
                    });
                }
            }));
            return false;
        }
        let names = self.preview.read(cx).dirty_names();
        if names.is_empty() {
            self.save_state(window, cx);
            return true;
        }
        let detail = crate::preview::unsaved_summary(&names);
        let answer = window.prompt(
            PromptLevel::Warning,
            t("Some files have unsaved changes.", "有文件的修改尚未保存。"),
            Some(&detail),
            &[
                PromptButton::Ok(t("Save all", "全部保存").into()),
                PromptButton::Other(t("Discard", "不保存").into()),
                PromptButton::Cancel(t("Cancel", "取消").into()),
            ],
            cx,
        );
        self.tasks.push(cx.spawn_in(window, async move |this, cx| {
            let choice = answer.await;
            let _ = this.update_in(cx, |this, window, cx| match choice {
                Ok(0) => this.preview.update(cx, |p, cx| p.save_all_then_quit(window, cx)),
                Ok(1) => {
                    this.save_state(window, cx);
                    this.abort_transfers();
                    crate::quit(cx);
                }
                _ => {}
            });
        }));
        false
    }

    /// Writes which machine and session are shown, the sidebar and the window size.
    pub fn save_state(&self, window: &Window, cx: &App) {
        let (Some(dir), true) = (&self.config, self.save_enabled) else { return };
        let size = window.bounds().size;
        let sid = self.sid();
        let shown = self.shown.as_deref().map(|m| (m, sid.as_deref()));
        let (machine, session) = state_target(shown, (self.saved.0.as_deref(), self.saved.1.as_deref()), self.automatic);
        let panel = self.files.read(cx);
        let pinned = if panel.pinned() {
            panel
                .machine()
                .zip(panel.root())
                .map(|(m, r)| (m.to_string(), r.to_string()))
                .or_else(|| self.pending_pin.clone())
                .or_else(|| self.pin_target.clone())
        } else {
            None
        };
        let files = FilesState { open: self.docks.is_open(Panel::Files), pinned, show_hidden: panel.show_hidden() };
        let mut previews = self.preview.read(cx).files();
        previews.extend(self.pending_previews.iter().cloned());
        let state = WorkspaceState {
            files,
            previews,
            machine,
            session,
            sidebar_open: self.docks.is_open(Panel::Sessions),
            sidebar_width: Some(self.docks.get(Panel::Sessions).size),
            folded: self.folded.clone(),
            window_size: Some((f32::from(size.width), f32::from(size.height))),
            docks: Some(self.docks.clone()),
        };
        let _ = config::save_state(dir, &state);
    }

    fn refetch_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(control), Some(sid)) = (self.control(), self.sid()) else { return };
        if self.fetching_view {
            return;
        }
        self.fetching_view = true;
        self.tasks.push(cx.spawn_in(window, async move |this, cx| {
            let v = cx.background_spawn(async move { control.call("session.view", json!({"session_id": sid})) }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.fetching_view = false;
                if let Ok(v) = v {
                    this.apply_view(v, window, cx);
                }
                // A change announced while this fetch ran may not be in it.
                if this.shown_machine().is_some_and(|m| m.model.needs_refetch()) {
                    this.refetch_view(window, cx);
                }
            });
        }));
    }

    fn apply_view(&mut self, view: Value, window: &mut Window, cx: &mut Context<Self>) {
        if view["session_id"].as_str() != self.sid().as_deref() || !self.shown_mut().is_some_and(|m| m.model.set_view(view.clone())) {
            return;
        }
        let active = view["active_window_id"].as_str().map(str::to_string);
        let win = view["windows"].as_array().and_then(|ws| ws.iter().find(|w| w["window_id"].as_str() == active.as_deref())).cloned();
        self.layout = win.as_ref().map(window_layout).unwrap_or_default();
        let wanted: Vec<String> = self.layout.panes.iter().filter(|p| p.terminal).map(|p| p.block_id.clone()).collect();
        self.reconcile_panes(&wanted, window, cx);
        self.sync_tabs(&view, active.as_deref(), window, cx);
        self.active_window = active;
        let focused = win.as_ref().and_then(|w| w["focused_block_id"].as_str().map(str::to_string));
        if focused != self.focused_block {
            self.focused_block = focused;
            self.focus_terminal(window, cx);
        }
        self.follow(window, cx);
        cx.notify();
    }

    /// Focuses the server's focused block, or the workspace itself when that isn't a live
    /// terminal, so shortcuts keep working.
    fn focus_terminal(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.read(cx).renaming().is_some() || self.renaming.is_some() || window.has_active_prompt() {
            return;
        }
        match self.focused_block.as_deref().and_then(|b| self.panes.terminal(b)) {
            Some(term) => term.read(cx).focus_handle().clone().focus(window, cx),
            None => self.focus.focus(window, cx),
        }
    }

    fn sync_tabs(&mut self, view: &Value, active: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let (captions, home) = match self.shown_machine() {
            Some(m) => (m.model.captions.clone(), m.model.home.clone()),
            None => Default::default(),
        };
        let wanted: Vec<(String, String)> = view["windows"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
            .filter_map(|(i, w)| {
                let id = w["window_id"].as_str()?.to_string();
                Some((id, rex_client::model::window_name(w, i, &captions, home.as_deref())))
            })
            .collect();
        self.tab_names = wanted.iter().cloned().collect();
        self.ask_captions(view, window, cx);
        self.tabs.update(cx, |tabs, cx| {
            let have: Vec<(String, String)> = tabs.tabs().iter().map(|t| (t.id().to_string(), t.label().to_string())).collect();
            if have != wanted {
                for (id, _) in &have {
                    if !wanted.iter().any(|(w, _)| w == id) {
                        tabs.remove(id.clone(), cx);
                    }
                }
                for (i, (id, label)) in wanted.iter().enumerate() {
                    match have.iter().find(|(h, _)| h == id) {
                        Some((_, l)) if l != label => tabs.rename(id.clone(), label.clone(), cx),
                        Some(_) => {}
                        None => tabs.insert(i.min(tabs.tabs().len()), Tab::new(id.clone(), label.clone()).with_icon(IconName::SquareTerminal), cx),
                    }
                }
            }
            if let Some(a) = active
                && tabs.selected().map(|s| s.as_ref()) != Some(a)
            {
                tabs.select(a.to_string(), cx);
            }
        });
        let _ = window;
    }

    /// Names the tabs again from the held view (a title or program changed).
    fn resync_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.view().cloned() else { return };
        let active = self.active_window.clone();
        self.sync_tabs(&view, active.as_deref(), window, cx);
        cx.notify();
    }

    /// Asks once for the title and program of each window's focused block: until one changes,
    /// no event says what they are.
    fn ask_captions(&mut self, view: &Value, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(control), Some(sid)) = (self.control(), self.sid()) else { return };
        let blocks: Vec<String> = view["windows"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|w| rex_client::model::is_default_window_label(w["label"].as_str().unwrap_or(""), w["window_id"].as_str().unwrap_or("")))
            .filter_map(|w| w["focused_block_id"].as_str().map(str::to_string))
            .filter(|b| !self.captions_asked.contains(b))
            .collect();
        if blocks.is_empty() {
            return;
        }
        self.captions_asked.extend(blocks.iter().cloned());
        let key = self.shown.clone();
        self.tasks.push(cx.spawn_in(window, async move |this, cx| {
            let got = cx
                .background_spawn(async move {
                    blocks
                        .into_iter()
                        .map(|b| {
                            let ids = json!({"session_id": sid, "block_id": b});
                            let title = control.call("com.superlogical.terminal.title", ids.clone()).ok();
                            let process = control.call("com.superlogical.terminal.process", ids).ok();
                            (b, title, process)
                        })
                        .collect::<Vec<_>>()
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.shown != key {
                    return;
                }
                let Some(m) = this.shown_mut() else { return };
                for (b, title, process) in got {
                    if let Some(p) = process {
                        m.model.set_process(&b, &p);
                    }
                    if let Some(t) = title.as_ref().and_then(|t| t["title"].as_str()) {
                        m.model.captions.entry(b).or_default().title = t.to_string();
                    }
                }
                this.resync_tabs(window, cx);
            });
        }));
    }

    fn on_tab_event(&mut self, _tabs: &Entity<TabsState>, ev: &TabsEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sid) = self.sid() else { return };
        let in_view = |id: &str| {
            self.view().is_some_and(|v| v["windows"].as_array().into_iter().flatten().any(|w| w["window_id"] == id))
        };
        match ev {
            // Only a selection the strip still shows: removing tabs during a sync emits
            // Selected for a neighbour that the sync then replaces with the server's choice.
            TabsEvent::Selected(id)
                if Some(id.as_ref()) != self.active_window.as_deref()
                    && in_view(id)
                    && self.tabs.read(cx).selected().map(|s| s.as_ref()) == Some(id.as_ref()) =>
            {
                self.send("session.focus_window", json!({"session_id": sid, "window_id": id.as_ref()}));
            }
            TabsEvent::AddRequested => self.run(Command::NewTab, window, cx),
            TabsEvent::Renamed(id) if in_view(id) => {
                let label = self.tabs.read(cx).tabs().iter().find(|t| t.id() == id).map(|t| t.label().to_string());
                let current = self.view().and_then(|v| {
                    v["windows"].as_array()?.iter().find(|w| w["window_id"] == id.as_ref())?["label"].as_str().map(str::to_string)
                });
                // The app renamed it (a program set a title): nothing to save.
                let by_app = label.is_some() && label.as_ref() == self.tab_names.get(id.as_ref());
                if let Some(l) = label
                    && !by_app
                    && Some(&l) != current.as_ref()
                {
                    self.send("session.set_window_label", json!({"session_id": sid, "window_id": id.as_ref(), "label": l}));
                }
            }
            TabsEvent::CloseRequested(id) if in_view(id) => {
                let id = id.to_string();
                self.confirm(
                    t("Close this tab?", "关闭这个 tab?"),
                    t("Every program in it will end.", "里面的程序都会结束。"),
                    t("Close", "关闭"),
                    move |this, _, _| this.send("session.close_window", json!({"session_id": sid, "window_id": id})),
                    window,
                    cx,
                );
            }
            _ => {}
        }
    }

    /// Asks the user, then runs `yes`.
    fn confirm(
        &mut self,
        message: &str,
        detail: &str,
        ok: &str,
        yes: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let answer = window.prompt(
            PromptLevel::Warning,
            message,
            Some(detail),
            &[PromptButton::Ok(SharedString::from(ok.to_string())), PromptButton::Cancel(t("Cancel", "取消").into())],
            cx,
        );
        self.tasks.push(cx.spawn_in(window, async move |this, cx| {
            if answer.await == Ok(0) {
                let _ = this.update_in(cx, |this, window, cx| yes(this, window, cx));
            }
        }));
    }

    // ---- panes --------------------------------------------------------------------

    fn block_ref(&self, block_id: &str) -> Option<BlockRef> {
        Some(BlockRef { endpoint: self.shown_machine()?.spec.endpoint.clone(), control: self.control()?, session_id: self.sid()?, block_id: block_id.to_string() })
    }

    fn reconcile_panes(&mut self, wanted: &[String], window: &mut Window, cx: &mut Context<Self>) {
        let (add, remove) = diff(&self.panes.blocks(), wanted);
        if let Modal::Search { block, .. } = &self.modal
            && remove.contains(block)
        {
            self.modal = Modal::None;
        }
        for b in remove {
            if let Some(e) = self.panes.entries.remove(&b)
                && let Some(term) = e.terminal
            {
                term.update(cx, |t, cx| t.close(cx));
            }
        }
        for b in add {
            self.panes.entries.insert(b.clone(), PaneEntry { terminal: None, status: PaneStatus::Connecting, recovering: false, tasks: Vec::new(), kicker: None });
            self.start_pane(b, false, window, cx);
        }
    }

    /// Attaches (or, with `recovering`, re-attaches the session and then attaches) the block's
    /// stream, retrying while that may still work, then shows it.
    fn start_pane(&mut self, block_id: String, recovering: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(block) = self.block_ref(&block_id) else { return };
        let task = cx.spawn_in(window, async move |this, cx| {
            let mut delay = Duration::from_millis(500);
            loop {
                let b = block.clone();
                let result = cx.background_spawn(async move { if recovering { recover(&b) } else { attach(&b) } }).await;
                match result {
                    Ok(attached) => {
                        let _ = this.update_in(cx, |this, window, cx| this.show_pane(block, attached, window, cx));
                        return;
                    }
                    Err(e) if is_transient(&e) => {
                        let still = this
                            .update(cx, |this, _| {
                                this.panes.entries.get_mut(&block.block_id).map(|en| en.status = PaneStatus::Reconnecting).is_some()
                            })
                            .unwrap_or(false);
                        if !still {
                            return;
                        }
                        cx.background_executor().timer(delay).await;
                        delay = (delay * 2).min(Duration::from_secs(5));
                    }
                    Err(e) => {
                        let _ = this.update(cx, |this, cx| {
                            if let Some(en) = this.panes.entries.get_mut(&block.block_id) {
                                en.status = PaneStatus::Failed(e.to_string());
                                en.recovering = false;
                            }
                            cx.notify();
                        });
                        return;
                    }
                }
            }
        });
        if let Some(e) = self.panes.entries.get_mut(&block_id) {
            e.recovering = recovering;
            e.tasks.push(task);
        }
    }

    fn show_pane(&mut self, block: BlockRef, attached: rexterm::rex::Attached, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.panes.entries.get_mut(&block.block_id) else {
            // Gone from the layout while attaching: end the stream.
            attached.conn.close();
            return;
        };
        if let Some(old) = entry.terminal.take() {
            old.update(cx, |t, cx| t.close(cx));
        }
        // A re-attached pane gets a new terminal: a search bar on the old one goes.
        if let Modal::Search { block: b, .. } = &self.modal
            && *b == block.block_id
        {
            self.modal = Modal::None;
        }
        let (source, events) = RexSource::new(block.clone(), attached);
        entry.kicker = Some(source.kicker());
        let engine = source.engine();
        let terminal = cx.new(|cx| TerminalState::new(engine, terminal_config(&self.settings.font), window, cx));
        cx.observe_in(&terminal, window, |this, _, window, cx| {
            // A cd in the focused terminal moves a following file panel.
            if this.docks.is_open(Panel::Files) {
                this.follow(window, cx);
            }
            cx.notify();
        })
        .detach();
        let id = block.block_id.clone();
        entry.terminal = Some(terminal);
        entry.status = PaneStatus::Live;
        entry.recovering = false;
        entry.tasks.push(cx.spawn_in(window, async move |this, cx| {
            while let Ok(ev) = events.recv().await {
                if this.update_in(cx, |this, window, cx| this.on_pane_event(&id, ev, window, cx)).is_err() {
                    break;
                }
            }
        }));
        if self.focused_block.as_deref() == Some(block.block_id.as_str()) {
            self.focus_terminal(window, cx);
        }
        cx.notify();
    }

    fn on_pane_event(&mut self, block_id: &str, ev: RexEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.panes.entries.get_mut(block_id) else { return };
        match ev {
            RexEvent::Reattach => {
                if !entry.recovering {
                    entry.status = PaneStatus::Reconnecting;
                    self.start_pane(block_id.to_string(), true, window, cx);
                }
            }
            RexEvent::BlockClosed => entry.status = PaneStatus::Closed,
            RexEvent::Exited(code) => entry.status = PaneStatus::Exited(code),
            RexEvent::Theme(_) => {}
        }
        cx.notify();
    }

    fn recover_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sid) = self.sid() else { return };
        for b in self.panes.blocks() {
            if let Some(e) = self.panes.entries.get_mut(&b)
                && !e.recovering
            {
                e.status = PaneStatus::Reconnecting;
                self.start_pane(b, true, window, cx);
            }
        }
        // The new client is attached again by the first recover; read the view afresh.
        if let Some(m) = self.shown_mut() {
            m.model.view = None;
        }
        let _ = sid;
        self.refetch_view(window, cx);
    }

    // ---- events ---------------------------------------------------------------------

    fn on_server_event(&mut self, key: &str, ev: Value, window: &mut Window, cx: &mut Context<Self>) {
        let shown = self.shown.as_deref() == Some(key);
        let Some(m) = self.machine_mut(key) else { return };
        match ev["type"].as_str() {
            Some("rexa_unresponsive") => m.unresponsive = true,
            Some("rexa_responsive") => m.unresponsive = false,
            Some("rexa_reconnecting") => {
                m.unresponsive = false;
                m.no_server = false;
                m.start_error = None;
                m.conn = ConnState::Reconnecting;
            }
            Some("rexa_reconnect_failed") => m.no_server = ev["no_server"] == true && m.can_start(),
            Some("rexa_reconnected") => {
                m.unresponsive = false;
                m.no_server = false;
                m.start_error = None;
                m.conn = ConnState::Connected;
                if ev["resumed"] != true
                    && m.spec.parent.is_none()
                    && let Some(c) = m.control.clone()
                {
                    let k = key.to_string();
                    self.tasks.push(cx.spawn_in(window, async move |this, cx| {
                        let hosts = cx.background_spawn(async move { list_hosts(&c) }).await;
                        let _ = this.update_in(cx, |this, window, cx| {
                            if let Some(m) = this.machine_mut(&k) {
                                m.hosts = hosts;
                            }
                            this.sync_hosts(window, cx);
                        });
                    }));
                }
                let Some(m) = self.machine_mut(key) else { return };
                if ev["resumed"] != true {
                    // A new client: attach everything again.
                    if let Some(c) = m.control.clone() {
                        cx.background_spawn(async move {
                            let _ = c.call("session.attach_all", json!({"event_scope": "all"}));
                        })
                        .detach();
                    }
                    if shown {
                        // A file panel reading through the old connection gets the new one.
                        self.last_follow = None;
                        self.recover_all(window, cx);
                    }
                } else if shown {
                    // The same client again, but the panes' streams went over the same dead
                    // way and may hang without noticing: make them resume now.
                    for e in self.panes.entries.values() {
                        if let Some(k) = &e.kicker {
                            k.kick();
                        }
                    }
                    self.refetch_view(window, cx);
                }
            }
            Some("rexa_disconnected") => m.conn = ConnState::Failed(t("disconnected", "连接已断开").into()),
            Some("hosts_changed") if m.spec.parent.is_none() => {
                if let Some(c) = m.control.clone() {
                    let k = key.to_string();
                    self.tasks.push(cx.spawn_in(window, async move |this, cx| {
                        let hosts = cx.background_spawn(async move { list_hosts(&c) }).await;
                        let _ = this.update_in(cx, |this, window, cx| {
                            if let Some(m) = this.machine_mut(&k) {
                                m.hosts = hosts;
                            }
                            this.sync_hosts(window, cx);
                        });
                    }));
                }
            }
            // A program copied text (OSC 52): put it on this computer's clipboard, as the Rex app
            // does. A copy too big for the event is read with clipboard_read.
            Some("block_event") if shown && ev["payload"]["name"] == "clipboard_written" => {
                let p = &ev["payload"]["payload"];
                if let Some(text) = p["text"].as_str() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
                } else if p["bytes"].as_u64().unwrap_or(0) > 0
                    && let (Some(id), Some(block), Some(sid), Some(c)) = (p["id"].as_u64(), ev["payload"]["block_id"].as_str(), ev["session_id"].as_str(), m.control.clone())
                {
                    let (sid, block) = (sid.to_string(), block.to_string());
                    self.tasks.push(cx.spawn(async move |_, cx| {
                        // In parts, as the server hands them out, up to 16 MiB.
                        let got = cx
                            .background_spawn(async move {
                                let mut text = String::new();
                                loop {
                                    let args = json!({"id": id, "offset": text.len(), "max_bytes": 983040});
                                    let v = c.call("com.superlogical.terminal.clipboard_read", json!({"session_id": sid, "block_id": block, "args": args})).ok()?;
                                    let part = v["data"].as_str()?;
                                    text.push_str(part);
                                    if v["eof"] == true || part.is_empty() || text.len() > 16 << 20 {
                                        return Some(text);
                                    }
                                }
                            })
                            .await;
                        if let Some(text) = got {
                            let _ = cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string(text)));
                        }
                    }));
                }
            }
            _ => match m.model.apply_event(&ev) {
                Effect::RefetchView(_) if shown => self.refetch_view(window, cx),
                Effect::CaptionChanged if shown => self.resync_tabs(window, cx),
                Effect::SessionsChanged if shown => {
                    if let Some(cur) = m.model.current.clone()
                        && !m.model.sessions.iter().any(|s| s.id == cur)
                    {
                        // The shown session was destroyed: show another of this machine, if any.
                        let next = m.model.sessions.first().map(|s| s.id.clone());
                        m.model.current = None;
                        m.model.view = None;
                        self.reconcile_panes(&[], window, cx);
                        self.layout = WindowLayout::default();
                        self.active_window = None;
                        self.focused_block = None;
                        match next {
                            Some(next) => {
                                self.open_session(next, window, cx);
                                self.save_state(window, cx);
                            }
                            None => {
                                self.banner = Some(no_sessions_text(&self.keymap));
                            }
                        }
                    }
                }
                _ => {}
            },
        }
        cx.notify();
    }

    // ---- commands -------------------------------------------------------------------

    fn run(&mut self, cmd: Command, window: &mut Window, cx: &mut Context<Self>) {
        match cmd {
            Command::Save => {
                self.preview.update(cx, |p, cx| p.save_active(window, cx));
                return;
            }
            Command::ToggleTransfers => {
                self.toggle_panel(Panel::Transfers, window, cx);
                return;
            }
            Command::ToggleFiles => {
                self.docks.toggle(Panel::Files);
                self.last_follow = None;
                self.refresh_file_machines(cx);
                self.follow(window, cx);
                self.save_state(window, cx);
                cx.notify();
                return;
            }
            Command::ServerInfo => {
                let key = self.shown.clone().or_else(|| self.machines.first().map(|m| m.spec.key.clone()));
                if let Some(k) = key {
                    self.open_server_info(k, window, cx);
                }
                return;
            }
            Command::Palette => return self.open_palette(window, cx),
            Command::Settings => return self.open_settings(window, cx),
            _ => {}
        }
        let Some(sid) = self.sid() else {
            if cmd == Command::NewSession {
                let first = self.shown.clone().or_else(|| self.machines.iter().find(|m| m.conn == ConnState::Connected).map(|m| m.spec.key.clone()));
                if let Some(k) = first {
                    self.new_session(k, window, cx);
                }
            }
            return;
        };
        let focused = self.focused_block.clone();
        match cmd {
            Command::NewTab => self.send("session.new_window", json!({"session_id": sid, "layout": shell_layout()})),
            Command::NextTab => self.send("session.focus_next_window", json!({"session_id": sid})),
            Command::PrevTab => self.send("session.focus_previous_window", json!({"session_id": sid})),
            Command::Tab(i) => {
                let wid = self.view().and_then(|v| v["windows"].get(i as usize)?["window_id"].as_str().map(str::to_string));
                if let Some(w) = wid {
                    self.send("session.focus_window", json!({"session_id": sid, "window_id": w}));
                }
            }
            Command::SplitRight | Command::SplitDown => {
                let direction = if cmd == Command::SplitRight { "horizontal" } else { "vertical" };
                self.send(
                    "session.new_split",
                    json!({"session_id": sid, "direction": direction, "side": "after", "focus": true, "layout": shell_layout()}),
                );
            }
            Command::Focus(d) => {
                let dir = match d {
                    Dir::Left => "left",
                    Dir::Right => "right",
                    Dir::Up => "up",
                    Dir::Down => "down",
                };
                self.send("session.focus_direction", json!({"session_id": sid, "direction": dir, "wrap": true}));
            }
            Command::FocusNext => self.send("session.focus_next_pane", json!({"session_id": sid})),
            Command::Zoom => self.send("session.zoom_block", json!({"session_id": sid})),
            Command::ClosePane => {
                if let Some(b) = focused {
                    self.confirm(
                        t("Close this pane?", "关闭这个 pane?"),
                        t("Its program will end.", "里面的程序会结束。"),
                        t("Close", "关闭"),
                        move |this, _, _| this.send("block.close", json!({"session_id": sid, "block_id": b})),
                        window,
                        cx,
                    );
                }
            }
            Command::RenameTab => {
                if let Some(w) = self.active_window.clone() {
                    self.tabs.update(cx, |tabs, cx| tabs.start_rename(w, window, cx));
                }
            }
            Command::PrevSession | Command::NextSession => {
                let ids: Vec<String> = self.shown_machine().map(|m| m.model.sessions.iter().map(|s| s.id.clone()).collect()).unwrap_or_default();
                if let Some(i) = ids.iter().position(|s| *s == sid) {
                    let n = ids.len();
                    let j = if cmd == Command::NextSession { (i + 1) % n } else { (i + n - 1) % n };
                    self.switch_session(ids[j].clone(), window, cx);
                }
            }
            Command::NewSession => {
                if let Some(k) = self.shown.clone() {
                    self.new_session(k, window, cx);
                }
            }
            // Renaming sessions comes with the M2b palette/settings work.
            Command::RenameSession => self.open_rename(window, cx),
            Command::CloseSession => {
                if let Some(k) = self.shown.clone() {
                    self.close_session(k, sid, window, cx);
                }
            }
            Command::Palette | Command::Settings => {}
            Command::Search => self.open_search(window, cx),
            Command::ServerInfo | Command::ToggleFiles | Command::Save | Command::ToggleTransfers => {}
            Command::ToggleSidebar => {
                self.toggle_panel(Panel::Sessions, window, cx);
            }
            Command::Quit => self.quit(window, cx),
            Command::SendPrefix => {
                if let Some(b) = focused {
                    if let Some(key) = to_rex_key(&crate::keys::prefix_key_input(self.keymap.prefix())) {
                        self.send("client.key", json!({"session_id": sid, "block_id": b, "key": key}));
                    }
                }
            }
        }
    }

    fn new_session(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        self.new_session_named(key, None, window, cx);
    }

    /// Creates a session on machine `key`, named `label` if given, and shows it.
    fn new_session_named(&mut self, key: String, label: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(control) = self.machine(&key).and_then(|m| m.control.clone()) else { return };
        self.tasks.push(cx.spawn_in(window, async move |this, cx| {
            let mut req = json!({"initial_windows": [{"layout": shell_layout()}]});
            if let Some(l) = label {
                req["label"] = json!(l);
            }
            let created = cx.background_spawn(async move { control.call("session.create", req) }).await;
            match created {
                Ok(c) => {
                    let Some(id) = c["session_id"].as_str().map(str::to_string) else { return };
                    let _ = this.update_in(cx, |this, window, cx| {
                        if let Some(m) = this.machine_mut(&key)
                            && !m.model.sessions.iter().any(|s| s.id == id)
                        {
                            m.model.sessions.push(SessionInfo { id: id.clone(), label: c["label"].as_str().unwrap_or("").to_string() });
                        }
                        this.open(key, id, window, cx);
                    });
                }
                Err(e) => {
                    let _ = this.update(cx, |this, cx| {
                        this.banner = Some(format!("{}{e}", t("Can't create a session: ", "无法新建 session:")));
                        cx.notify();
                    });
                }
            }
        }));
    }

    /// Ctrl-b and the key after it, and the GUI shortcuts, before key bindings and the
    /// terminal see them.
    fn on_keystroke(&mut self, ev: &KeystrokeEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.take_keystroke(ev, window, cx);
        // The key after the prefix is a command, not the start of a composition (macOS offers
        // printable keys to the input method first).
        rexterm::terminal::set_chord_pending(self.prefix);
    }

    fn take_keystroke(&mut self, ev: &KeystrokeEvent, window: &mut Window, cx: &mut Context<Self>) {
        // Escape puts a dragged panel back.
        if self.dock_drag.is_some() && ev.keystroke.key == "escape" {
            self.finish_dock_drag(false, window, cx);
            cx.stop_propagation();
            return;
        }
        // A question takes every key.
        if window.has_active_prompt() {
            self.prefix = false;
            return;
        }
        // So does a session's name being edited.
        if let Some(r) = &self.renaming
            && r.input.read(cx).focus_handle(cx).is_focused(window)
        {
            self.prefix = false;
            if ev.keystroke.key == "escape" {
                self.end_rename(false, window, cx);
                cx.stop_propagation();
            }
            return;
        }
        // A dialog takes every key: typing a name must not start commands.
        let search_focused = match &self.modal {
            Modal::Search { input, .. } => Some(input.read(cx).focus_handle(cx).is_focused(window)),
            _ => None,
        };
        // Editing a file: keys are the editor's, except Save.
        if self.preview.read(cx).editor_focused(window, cx) {
            self.prefix = false;
            if crate::keys::is_save(&ev.keystroke) {
                self.preview.update(cx, |p, cx| p.save_active(window, cx));
                cx.stop_propagation();
            }
            return;
        }
        // Typing in the file panel: keys are its own (Escape closes its name field).
        if self.files.read(cx).typing(window, cx) {
            self.prefix = false;
            if ev.keystroke.key == "escape" {
                self.files.update(cx, |f, cx| f.cancel_prompt(cx));
            }
            return;
        }
        if matches!(self.modal, Modal::Switcher { .. }) && self.switcher_key(&ev.keystroke, window, cx) {
            cx.stop_propagation();
            return;
        }
        if matches!(self.modal, Modal::Palette) && self.palette_key(&ev.keystroke, window, cx) {
            cx.stop_propagation();
            return;
        }
        // A dialog, or the search field, takes every key: typing must not start commands.
        // With the search bar open but the terminal focused, keys work as usual.
        if !matches!(self.modal, Modal::None) && search_focused != Some(false) {
            self.prefix = false;
            if search_focused == Some(true) && ev.keystroke.key == "escape" {
                self.close_search(window, cx);
                cx.stop_propagation();
            }
            return;
        }
        let ks = &ev.keystroke;
        if self.prefix {
            self.prefix = false;
            // The prefix twice sends it to the program.
            let cmd = if self.keymap.prefix().matches(ks) { Some(Command::SendPrefix) } else { prefix_command(&ks.key, ks.modifiers.shift, ks.modifiers.control) };
            if let Some(cmd) = cmd {
                self.run(cmd, window, cx);
            }
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if self.keymap.prefix().matches(ks) {
            self.prefix = true;
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if let Some(a) = self.keymap.lookup(ks) {
            self.run_action(a, window, cx);
            cx.stop_propagation();
            return;
        }
        if self.paste_image(ks, window, cx) {
            cx.stop_propagation();
        }
    }

    /// Sends the clipboard's image to the focused terminal's machine, which types its path
    /// there; false leaves the key to the terminal.
    fn paste_image(&mut self, ks: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(key) = crate::keys::paste_key(ks) else { return false };
        let Some(id) = self.focused_block.clone() else { return false };
        if !self.panes.terminal(&id).is_some_and(|t| t.read(cx).focus_handle().is_focused(window)) {
            return false;
        }
        let program = self.shown_machine().and_then(|m| m.model.captions.get(&id)).and_then(|c| c.program.clone());
        if !crate::keys::sends_image(key, self.block_is_here(&id), program.as_deref()) {
            return false;
        }
        let Some(item) = cx.read_from_clipboard() else { return false };
        let Some(image) = item.entries().iter().find_map(|e| match e {
            ClipboardEntry::Image(i) => Some(i.clone()),
            _ => None,
        }) else {
            return false;
        };
        if item.text().is_some_and(|t| !t.is_empty()) {
            return false;
        }
        let Some(block) = self.block_ref(&id) else { return false };
        let name = format!("pasted-image.{}", image.format.extension());
        let sent = cx.background_executor().spawn(async move { upload(&block, &name, &image.bytes) });
        self.tasks.push(cx.spawn_in(window, async move |this, cx| {
            if let Err(e) = sent.await {
                let _ = this.update_in(cx, |this, _, cx| {
                    this.notices.push(format!("{} {e}", t("The image couldn't be pasted:", "图片粘贴失败:")));
                    cx.notify();
                });
            }
        }));
        true
    }

    /// Whether the block's programs run on this computer.
    fn block_is_here(&self, block: &str) -> bool {
        let (Some(m), Some(sid)) = (self.shown_machine(), self.sid()) else { return false };
        let host = self.layout.panes.iter().find(|p| p.block_id == block).map(|p| p.host_id.clone()).filter(|h| !h.is_empty());
        matches!(source_for_block(host.as_deref(), self.local_host_id().as_deref(), &m.spec, m.host_id.as_deref(), &sid, block), Source::Local)
    }

    /// Runs what a shortcut is bound to.
    fn run_action(&mut self, a: Action, window: &mut Window, cx: &mut Context<Self>) {
        match a.command() {
            Some(cmd) => self.run(cmd, window, cx),
            None => match a {
                Action::SessionSwitcher => self.open_switcher(window, cx),
                Action::Session(n) => {
                    let ids: Vec<(&str, Vec<&str>)> = self.machines.iter().map(|m| (m.spec.key.as_str(), m.model.sessions.iter().map(|s| s.id.as_str()).collect())).collect();
                    let refs: Vec<(&str, &[&str])> = ids.iter().map(|(k, v)| (*k, v.as_slice())).collect();
                    if let Some((m, s)) = crate::palette::session_order(&refs).into_iter().nth(n.saturating_sub(1) as usize) {
                        self.open(m, s, window, cx);
                    }
                }
                _ => {}
            },
        }
    }

    // ---- dialogs ----------------------------------------------------------------------

    /// Asks, then ends session `sid` on machine `machine` (from the sidebar or the palette).
    fn close_session(&mut self, machine: String, sid: String, window: &mut Window, cx: &mut Context<Self>) {
        let label = self
            .machine(&machine)
            .and_then(|m| m.model.sessions.iter().find(|s| s.id == sid))
            .map(|s| session_name(&s.id, &s.label))
            .unwrap_or_default();
        self.confirm(
            t("Close this session?", "关闭这个 session?"),
            &format!("{label} — {}", t("every tab and program in it will end.", "其中所有 tab 和程序都会结束。")),
            t("Close", "关闭"),
            move |this, _, _| {
                if let Some(c) = this.machine(&machine).and_then(|m| m.control.clone()) {
                    c.send("session.destroy", json!({"session_id": sid}));
                }
            },
            window,
            cx,
        );
    }

    fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette_level = None;
        self.palette_query_empty = true;
        self.palette.update(cx, |p, cx| p.set_query("", window, cx));
        self.rebuild_palette(cx);
        self.set_modal(Modal::Palette, cx);
        cx.notify();
    }

    /// Fills the palette for its level and query.
    fn rebuild_palette(&mut self, cx: &mut Context<Self>) {
        let mut sessions = Vec::new();
        let mut connected = Vec::new();
        for m in &self.machines {
            if m.conn == ConnState::Connected {
                connected.push((m.spec.key.as_str(), m.spec.name.as_str()));
            }
            let shown = self.shown.as_deref() == Some(m.spec.key.as_str());
            for s in &m.model.sessions {
                sessions.push(PaletteSession {
                    machine_key: &m.spec.key,
                    machine_name: &m.spec.name,
                    id: &s.id,
                    label: &s.label,
                    current: shown && m.model.current.as_deref() == Some(s.id.as_str()),
                });
            }
        }
        let tabs: Vec<String> = self.tabs.read(cx).tabs().iter().map(|t| t.label().to_string()).collect();
        let themes: Vec<(String, bool)> = crate::theme::load_all(self.config.as_deref()).0.into_iter().map(|t| (t.name, t.dark)).collect();
        let ctx = PaletteContext { sessions: &sessions, machines: &connected, tabs: &tabs, themes: &themes, has_session: self.sid().is_some(), keymap: &self.keymap };
        let entries = palette_entries(&ctx, self.palette_level, self.palette_query_empty);
        let items: Vec<CommandItem> = entries
            .iter()
            .map(|e| {
                let (label, hint, icon, submenu) = (SharedString::from(e.label.clone()), e.hint.clone(), e.icon, e.submenu);
                CommandItem::new(e.key.clone(), e.label.clone()).render(move |row, _, _| {
                    let p = crate::style::palette();
                    let on = row.is_highlighted();
                    // The highlighted row is an accent pill, as in the sidebar and the switcher;
                    // it reaches over the row's own padding to cover its frame.
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .h(px(28.))
                        .items_center()
                        .gap_2p5()
                        .when(on, |d| d.mx(px(-8.)).px(px(8.)).my(px(-6.)).py(px(6.)).h(px(40.)).rounded_md().bg(rgb(p.selected_bg)).text_color(rgb(p.selected_fg)))
                        .child(gpui_component::Icon::new(icon).size(px(15.)).text_color(rgb(if on { p.selected_fg } else { p.muted })))
                        .child(div().flex_1().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().child(label.clone()))
                        .children(hint.clone().map(|h| crate::style::kbd_chips(&h)))
                        .when(submenu, |d| d.child(gpui_component::Icon::new(IconName::ChevronRight).size(px(14.)).text_color(rgb(p.muted))))
                })
            })
            .collect();
        self.palette_entries = entries;
        self.palette.update(cx, |p, cx| p.set_entries(items, cx));
        cx.notify();
    }

    fn palette_chosen(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(action) = self.palette_entries.iter().find(|e| e.key == key).map(|e| e.action.clone()) else { return };
        if let PaletteAction::Enter(sub) = action {
            self.palette_level = Some(sub);
            self.palette_query_empty = true;
            self.rebuild_palette(cx);
            return;
        }
        self.modal = Modal::None;
        // After the palette has closed and handed focus back.
        self.tasks.push(cx.spawn_in(window, async move |this, cx| {
            let _ = this.update_in(cx, |this, window, cx| match action {
                PaletteAction::Run(cmd) => this.run(cmd, window, cx),
                PaletteAction::Open { machine, session } => this.open(machine, session, window, cx),
                PaletteAction::NewSession(machine) => this.new_session(machine, window, cx),
                PaletteAction::Tab(i) => this.run(Command::Tab(i.min(255) as u8), window, cx),
                PaletteAction::Theme(name) => {
                    let mut s = this.settings.clone();
                    s.theme = Some(name);
                    if let Err(e) = this.apply_settings(s, window, cx) {
                        this.banner = Some(e);
                    }
                    cx.notify();
                }
                PaletteAction::MovePanel(p, side) => {
                    let was_open = this.docks.is_open(p);
                    this.docks.move_to(p, side);
                    if !was_open {
                        this.panel_opened(p, window, cx);
                    }
                    this.save_state(window, cx);
                    cx.notify();
                }
                PaletteAction::Act(a) => this.run_action(a, window, cx),
                PaletteAction::Enter(_) => {}
            });
        }));
        cx.notify();
    }

    /// Palette keys the list doesn't handle: Ctrl-Enter (Cmd-Enter) changes the highlighted
    /// command's shortcut; Backspace or Left in an empty field goes back from a submenu.
    fn palette_key(&mut self, ks: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let m = &ks.modifiers;
        let main = if cfg!(target_os = "macos") { m.platform && !m.control } else { m.control && !m.platform };
        if ks.key == "enter" && main && !m.alt && !m.shift {
            let highlighted = self.palette.read(cx).highlighted();
            let action = highlighted.and_then(|k| self.palette_entries.iter().find(|e| e.key == k.as_ref()).and_then(|e| e.action_id));
            if let Some(a) = action {
                self.modal = Modal::None;
                self.open_settings_at(crate::settings_view::Page::Shortcuts, Some(crate::keys::Target::Action(a)), window, cx);
            }
            return true;
        }
        let plain = !(m.control || m.alt || m.shift || m.platform);
        if plain && matches!(ks.key.as_str(), "backspace" | "left") && self.palette_level.is_some() && self.palette.read(cx).query(cx).is_empty() {
            self.palette_level = None;
            self.palette_query_empty = true;
            self.rebuild_palette(cx);
            return true;
        }
        false
    }

    // ---- session switcher --------------------------------------------------------

    fn open_switcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(t("Filter or create…", "筛选或新建…")));
        let sub = cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, _, cx| {
            if let InputEvent::Change = ev {
                let first = crate::switcher::selectable(&this.switcher_rows(cx)).first().copied().unwrap_or(0);
                if let Modal::Switcher { selected, .. } = &mut this.modal {
                    *selected = first;
                }
                cx.notify();
            }
        });
        input.update(cx, |i, cx| i.focus(window, cx));
        let rows = self.switcher_rows_for("");
        // Start on the current session, else the first row.
        let selected = rows
            .iter()
            .position(|r| matches!(r, crate::switcher::Row::Session { current: true, .. }))
            .or_else(|| crate::switcher::selectable(&rows).first().copied())
            .unwrap_or(0);
        self.set_modal(Modal::Switcher { input, selected, _sub: sub }, cx);
        cx.notify();
    }

    fn switcher_rows_for(&self, query: &str) -> Vec<crate::switcher::Row> {
        let ms: Vec<crate::switcher::SwitchMachine> = self
            .machines
            .iter()
            .map(|m| crate::switcher::SwitchMachine {
                key: &m.spec.key,
                name: &m.spec.name,
                local: m.spec.local,
                connected: m.conn == ConnState::Connected,
                sessions: m.model.sessions.iter().map(|s| (s.id.as_str(), session_name(&s.id, &s.label))).collect(),
            })
            .collect();
        let current = self.shown.as_deref().and_then(|k| self.machine(k).and_then(|m| m.model.current.as_deref().map(|s| (k, s))));
        crate::switcher::rows(&ms, current, query, self.shown.as_deref())
    }

    fn switcher_rows(&self, cx: &App) -> Vec<crate::switcher::Row> {
        let query = match &self.modal {
            Modal::Switcher { input, .. } => input.read(cx).value().to_string(),
            _ => String::new(),
        };
        self.switcher_rows_for(&query)
    }

    /// Up, Down, Enter and Escape in the switcher.
    fn switcher_key(&mut self, ks: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if ks.modifiers.control || ks.modifiers.alt || ks.modifiers.platform {
            return false;
        }
        let rows = self.switcher_rows(cx);
        let sel = crate::switcher::selectable(&rows);
        let Modal::Switcher { selected, .. } = &mut self.modal else { return false };
        let at = sel.iter().position(|i| i == selected);
        match ks.key.as_str() {
            "down" => *selected = sel.get(at.map_or(0, |a| (a + 1).min(sel.len().saturating_sub(1)))).copied().unwrap_or(0),
            "up" => *selected = sel.get(at.map_or(0, |a| a.saturating_sub(1))).copied().unwrap_or(0),
            "enter" => {
                let chosen = rows.get(*selected).cloned();
                if let Some(row) = chosen {
                    self.switcher_choose(row, window, cx);
                }
            }
            "escape" => {
                self.modal = Modal::None;
                self.focus_terminal(window, cx);
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    fn switcher_choose(&mut self, row: crate::switcher::Row, window: &mut Window, cx: &mut Context<Self>) {
        use crate::switcher::Row;
        let rows = self.switcher_rows(cx);
        let Some(row) = crate::switcher::resolve(&rows, &row).cloned() else { return };
        if matches!(row, Row::Header { .. }) {
            return;
        }
        self.modal = Modal::None;
        match row {
            Row::Session { machine, id, .. } => self.open(machine, id, window, cx),
            Row::Create { machine, label } => self.new_session_named(machine, Some(label), window, cx),
            Row::NewSession => {
                if let Some(k) = self.shown.clone() {
                    self.new_session(k, window, cx);
                }
            }
            Row::AddHost => self.add_remote_host(window, cx),
            Row::Header { .. } => {}
        }
        cx.notify();
    }

    /// Settings, at the form that adds a remote host.
    fn add_remote_host(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_settings_at(crate::settings_view::Page::Hosts, None, window, cx);
        if let Modal::Settings { view, .. } = &self.modal {
            view.update(cx, |v, cx| v.start_add_host(cx));
        }
    }

    /// The chip at the left of the tab strip: the shown session and its machine.
    fn render_session_chip(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = crate::style::palette();
        let (session, machine) = match self.shown_machine() {
            Some(m) => (
                m.model.current.as_deref().and_then(|id| m.model.sessions.iter().find(|s| s.id == id)).map(|s| session_name(&s.id, &s.label)).unwrap_or_else(|| t("No session", "无 session").into()),
                m.spec.name.clone(),
            ),
            None => (t("No session", "无 session").into(), String::new()),
        };
        let local = self.shown_machine().is_none_or(|m| m.spec.local);
        let (icon, tint) = if local { (IconName::SquareTerminal, crate::theme::tile::TERMINAL) } else { (IconName::Globe, crate::theme::tile::HOSTS) };
        let bounds = self.chip_bounds.clone();
        let open = matches!(self.modal, Modal::Switcher { .. });
        let tip = match self.keymap.hint(Action::SessionSwitcher) {
            Some(h) => format!("{} ({h})", t("Switch session", "切换 session")),
            None => t("Switch session", "切换 session").into(),
        };
        div()
            .id("session-chip")
            .flex_none()
            .relative()
            .ml_2()
            .h(px(28.))
            .max_w(px(300.))
            .pl_1p5()
            .pr_2()
            .flex()
            .items_center()
            .gap_1p5()
            .rounded_md()
            .border_1()
            .border_color(rgb(p.chip_line))
            .bg(rgb(if open { p.chip_hover } else { p.chip }))
            .hover(move |s| s.bg(rgb(p.chip_hover)))
            .cursor_pointer()
            .text_sm()
            .tooltip(move |window, cx| gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx))
            .on_click(cx.listener(|this, _, window, cx| {
                if matches!(this.modal, Modal::Switcher { .. }) {
                    this.modal = Modal::None;
                    cx.notify();
                } else {
                    this.open_switcher(window, cx);
                }
            }))
            .child(canvas(move |b, _, _| bounds.set(b), |_, _, _, _| {}).absolute().size_full())
            .child(crate::style::tile(icon, tint, 18.))
            .child(div().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().font_weight(gpui_kit::FontWeight::SEMIBOLD).text_color(rgb(p.text)).child(session))
            .when(!machine.is_empty(), |d| d.child(div().flex_none().text_xs().text_color(rgb(p.text)).opacity(0.7).child(format!("/ {machine}"))))
            .child(gpui_component::Icon::new(IconName::ChevronsUpDown).size(px(14.)).text_color(rgb(p.text)))
    }

    /// The switcher popover, under the chip, over a backdrop that closes it.
    fn render_switcher(&self, input: &Entity<InputState>, selected: usize, cx: &mut Context<Self>) -> AnyElement {
        use crate::switcher::Row;
        let p = crate::style::palette();
        let rows = self.switcher_rows(cx);
        let b = self.chip_bounds.get();
        let inset = self.frame_insets.get();
        let (left, top) = (f32::from(b.origin.x) - inset[0], f32::from(b.origin.y + b.size.height) - inset[1] + 4.);
        let new_hint = self.keymap.hint(Action::NewSession);
        let mut list = div().id("switcher-list").flex().flex_col().gap_0p5().px_1p5().pb_1p5().max_h(px(420.)).overflow_y_scroll();
        for (i, row) in rows.iter().enumerate() {
            let r = row.clone();
            let click = cx.listener(move |this, _, window, cx| this.switcher_choose(r.clone(), window, cx));
            let el = match row {
                Row::Header { name, local } => {
                    let (icon, tint) = if *local { (IconName::SquareTerminal, crate::theme::tile::TERMINAL) } else { (IconName::Globe, crate::theme::tile::HOSTS) };
                    crate::style::group_header(icon, tint, name.clone()).into_any_element()
                }
                Row::Session { name, current, n, .. } => crate::style::pill(i == selected)
                    .id(SharedString::from(format!("sw-{i}")))
                    .h(px(30.))
                    .text_sm()
                    .cursor_pointer()
                    .on_click(click)
                    .child(div().flex_1().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().child(name.clone()))
                    .when(*current, |d| d.child(gpui_component::Icon::new(IconName::Check).size(px(13.))))
                    .children(n.and_then(|n| self.keymap.hint(Action::Session(n))).map(|h| div().flex_none().text_xs().opacity(0.6).child(h)))
                    .into_any_element(),
                Row::Create { label, machine } => {
                    let mname = self.machine(machine).map(|m| m.spec.name.clone()).unwrap_or_default();
                    crate::style::pill(i == selected)
                        .id(SharedString::from(format!("sw-{i}")))
                        .h(px(30.))
                        .text_sm()
                        .cursor_pointer()
                        .on_click(click)
                        .child(gpui_component::Icon::new(IconName::Plus).size(px(13.)))
                        .child(div().flex_1().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().child(format!("{} \"{label}\" {} {mname}", t("Create session", "新建 session"), t("on", "于"))))
                        .into_any_element()
                }
                Row::NewSession => div()
                    .flex()
                    .flex_col()
                    .child(div().h(px(1.)).mx_1().my_1().bg(rgb(p.line)))
                    .child(
                        crate::style::pill(i == selected)
                            .id(SharedString::from(format!("sw-{i}")))
                            .h(px(30.))
                            .text_sm()
                            .cursor_pointer()
                            .on_click(click)
                            .child(gpui_component::Icon::new(IconName::Plus).size(px(13.)))
                            .child(div().flex_1().child(t("New Session", "新建 session")))
                            .children(new_hint.clone().map(|h| div().flex_none().text_xs().opacity(0.6).child(h))),
                    )
                    .into_any_element(),
                Row::AddHost => crate::style::pill(i == selected)
                    .id(SharedString::from(format!("sw-{i}")))
                    .h(px(30.))
                    .text_sm()
                    .cursor_pointer()
                    .on_click(click)
                    .child(gpui_component::Icon::new(IconName::Globe).size(px(13.)))
                    .child(div().flex_1().child(t("Add Remote Host…", "添加远程主机…")))
                    .into_any_element(),
            };
            list = list.child(el);
        }
        div()
            .id("switcher-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.modal = Modal::None;
                    this.focus_terminal(window, cx);
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id("switcher")
                    .absolute()
                    .left(px(left.max(4.)))
                    .top(px(top.max(4.)))
                    .w(px(360.))
                    .flex()
                    .flex_col()
                    .rounded_xl()
                    .border_1()
                    .border_color(rgb(p.line))
                    .bg(rgb(p.card))
                    .shadow_xl()
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(div().p_1p5().child(Input::new(input).cleanable(false)))
                    .child(list),
            )
            .into_any_element()
    }

    /// Edits a session's name in its row.
    fn rename_in_list(&mut self, machine: String, session: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = self.machine(&machine).filter(|m| m.conn == ConnState::Connected) else { return };
        let Some(was) = m.model.sessions.iter().find(|s| s.id == session).map(|s| session_name(&s.id, &s.label)) else { return };
        let input = cx.new(|cx| InputState::new(window, cx).default_value(was.clone()));
        input.update(cx, |i, cx| {
            i.focus(window, cx);
            i.select_all(window, cx);
        });
        let sub = cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, window, cx| match ev {
            InputEvent::PressEnter { .. } | InputEvent::Blur => this.end_rename(true, window, cx),
            InputEvent::Change | InputEvent::Focus => {}
        });
        self.renaming = Some(Renaming { machine, session, was, input, _sub: sub });
        cx.notify();
    }

    /// Ends the edit in the list; `apply` keeps the new name.
    fn end_rename(&mut self, apply: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = self.renaming.take() else { return };
        let name = crate::sidebar::new_name(&r.input.read(cx).value(), &r.was);
        if let (true, Some(label)) = (apply, name)
            && let Some(c) = self.machine(&r.machine).and_then(|m| m.control.clone())
        {
            c.send("session.set_label", json!({"session_id": r.session, "label": label}));
        }
        // Elsewhere already, after a click: the focus stays there.
        if r.input.read(cx).focus_handle(cx).is_focused(window) {
            self.focus_terminal(window, cx);
        }
        cx.notify();
    }

    /// The right-click menu of the session it was opened on.
    fn session_menu_items(&mut self, cx: &mut Context<Self>) -> Vec<MenuEntry> {
        let Some((machine, session)) = self.menu_session.take() else { return Vec::new() };
        if self.machine(&machine).is_none_or(|m| m.conn != ConnState::Connected) {
            return Vec::new();
        }
        let this = cx.weak_entity();
        let act = move |f: fn(&mut Self, String, String, &mut Window, &mut Context<Self>)| {
            let (this, machine, session) = (this.clone(), machine.clone(), session.clone());
            move |window: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |this, cx| f(this, machine.clone(), session.clone(), window, cx));
            }
        };
        vec![
            MenuItem::new("rename-session", t("Rename", "重命名")).icon(IconName::Pencil).on_select(act(Self::rename_in_list)).into(),
            MenuEntry::Separator,
            MenuItem::new("close-session", t("Close session", "关闭 session")).icon(IconName::X).destructive().on_select(act(Self::close_session)).into(),
        ]
    }

    fn open_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(machine), Some(session)) = (self.shown.clone(), self.sid()) else { return };
        let current = self.shown_machine().and_then(|m| m.model.sessions.iter().find(|s| s.id == session)).map(|s| s.label.clone()).unwrap_or_default();
        let input = cx.new(|cx| InputState::new(window, cx).default_value(current));
        let sub = cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = ev {
                this.finish_rename(true, window, cx);
            }
        });
        input.update(cx, |i, cx| i.focus(window, cx));
        self.set_modal(Modal::Rename { machine, session, input, _sub: sub }, cx);
        cx.notify();
    }

    fn finish_rename(&mut self, apply: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Modal::Rename { machine, session, input, .. } = std::mem::replace(&mut self.modal, Modal::None) else { return };
        let label = input.read(cx).value().trim().to_string();
        if apply
            && !label.is_empty()
            && let Some(c) = self.machine(&machine).and_then(|m| m.control.clone())
        {
            c.send("session.set_label", json!({"session_id": session, "label": label}));
        }
        self.focus_terminal(window, cx);
        cx.notify();
    }

    fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(block) = self.focused_block.clone() else { return };
        let Some(term) = self.panes.terminal(&block).cloned() else { return };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(t("Search", "搜索")));
        let sub = cx.subscribe_in(&input, window, move |_, input, ev: &InputEvent, _, cx| match ev {
            InputEvent::Change => {
                let text = input.read(cx).value().to_string();
                term.update(cx, |t, cx| t.search((!text.is_empty()).then_some(text), cx));
            }
            // Enter: older matches (up the scrollback); Shift-Enter: newer.
            InputEvent::PressEnter { shift, .. } => term.update(cx, |t, cx| t.search_step(!shift, cx)),
            InputEvent::Blur | InputEvent::Focus => {}
        });
        self.set_modal(Modal::Search { block, input: input.clone(), _sub: sub }, cx);
        input.update(cx, |i, cx| i.focus(window, cx));
        cx.notify();
    }

    /// Puts up another dialog; a search bar it replaces stops searching (no highlights left).
    fn set_modal(&mut self, modal: Modal, cx: &mut Context<Self>) {
        if let Modal::Search { block, .. } = &self.modal
            && let Some(term) = self.panes.terminal(block).cloned()
        {
            term.update(cx, |t, cx| t.search(None, cx));
        }
        self.modal = modal;
        cx.notify();
    }

    fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Modal::Search { block, .. } = std::mem::replace(&mut self.modal, Modal::None) else { return };
        if let Some(term) = self.panes.terminal(&block) {
            term.update(cx, |t, cx| t.search(None, cx));
        }
        self.focus_terminal(window, cx);
        cx.notify();
    }

    /// The search bar for the pane it belongs to.
    fn search_bar(&self, block: &str, cx: &mut Context<Self>) -> Option<Div> {
        let Modal::Search { block: b, input, .. } = &self.modal else { return None };
        if b != block {
            return None;
        }
        let info = self.panes.terminal(block).and_then(|t| t.read(cx).search_info().cloned());
        let count = match &info {
            Some(s) if s.total > 0 => format!("{}/{}", s.selected.map_or(0, |i| i + 1), s.total),
            Some(_) => t("no matches", "没有匹配").to_string(),
            None => String::new(),
        };
        let step = |id: &'static str, label: &'static str, older: bool, cx: &mut Context<Self>| {
            let block = block.to_string();
            Button::new(id).ghost().label(label).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(term) = this.panes.terminal(&block).cloned() {
                    term.update(cx, |t, cx| t.search_step(older, cx));
                }
            }))
        };
        Some(
            div()
                .absolute()
                .top(px(4.))
                .right(px(12.))
                .w(px(380.))
                .flex()
                .items_center()
                .gap_1()
                .p_1()
                .bg(rgb(crate::style::palette().card))
                .border_1()
                .border_color(rgb(crate::style::palette().line))
                .rounded_xl()
                .shadow_lg()
                .occlude()
                .child(div().flex_1().child(Input::new(input)))
                .child(div().w(px(80.)).text_sm().text_color(rgb(crate::theme::ui().muted)).child(count))
                .child(step("search-older", "↑", true, cx))
                .child(step("search-newer", "↓", false, cx))
                .child(Button::new("search-close").ghost().label("✕").on_click(cx.listener(|this, _, window, cx| this.close_search(window, cx)))),
        )
    }

    fn open_server_info(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        let connected = self.machine(&key).is_some_and(|m| m.control.is_some() && m.conn == ConnState::Connected);
        let message = (!connected).then(|| t("This machine isn't connected.", "这台机器没有连接。").to_string());
        self.set_modal(Modal::ServerInfo { machine: key.clone(), rows: if connected { None } else { Some(Vec::new()) }, message }, cx);
        if connected {
            self.load_server_info(key, window, cx);
        }
        cx.notify();
    }

    fn load_server_info(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(control) = self.machine(&key).filter(|m| m.conn == ConnState::Connected).and_then(|m| m.control.clone()) else { return };
        if let Modal::ServerInfo { rows, .. } = &mut self.modal {
            *rows = None;
        }
        self.tasks.push(cx.spawn_in(window, async move |this, cx| {
            let rows = cx
                .background_spawn(async move {
                    let call = |m: &str| control.call(m, json!({})).map_err(|e| e.to_string());
                    crate::server_info::rows_or_error(call("server.version"), call("server.status"), call("client.list"))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Modal::ServerInfo { machine, rows: slot, message } = &mut this.modal
                    && *machine == key
                {
                    match rows {
                        Ok(rows) => *slot = Some(rows),
                        Err(e) => {
                            *slot = Some(Vec::new());
                            *message = Some(format!("{}{e}", t("Can't ask the server: ", "无法读取服务端信息:")));
                        }
                    }
                    cx.notify();
                }
            });
        }));
    }

    fn reload_config(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(control) = self.machine(&key).and_then(|m| m.control.clone()) else { return };
        self.tasks.push(cx.spawn_in(window, async move |this, cx| {
            let result = cx.background_spawn(async move { control.call("server.config_reload", json!({})) }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                let text = match result {
                    Ok(v) => crate::server_info::reload_text(&v),
                    Err(e) => format!("{}{e}", t("Can't reload the config: ", "无法重新加载配置:")),
                };
                if let Modal::ServerInfo { machine, message, .. } = &mut this.modal
                    && *machine == key
                {
                    *message = Some(text);
                    this.load_server_info(key, window, cx);
                    cx.notify();
                }
            });
        }));
    }

    // ---- file panel -------------------------------------------------------------------

    /// The host_id of this computer's files: the local server's, or a socket server's here.
    fn local_host_id(&self) -> Option<String> {
        self.machines
            .iter()
            .find(|m| m.spec.local)
            .or_else(|| self.machines.iter().find(|m| m.spec.parent.is_none() && (m.spec.address.starts_with("unix://") || m.spec.address.starts_with('/'))))
            .and_then(|m| m.host_id.clone())
    }

    fn refresh_file_machines(&mut self, cx: &mut Context<Self>) {
        let list: Vec<(String, String)> = self.machines.iter().map(|m| (m.spec.key.clone(), m.spec.name.clone())).collect();
        self.files.update(cx, |f, cx| f.set_machines(list, cx));
    }

    /// Where the focused terminal's files are, and its folder.
    fn focused_source(&self, cx: &App) -> Option<(String, String, Source, Option<String>)> {
        let m = self.shown_machine()?;
        let sid = m.model.current.clone()?;
        let block = self.focused_block.clone()?;
        let block_host = self.layout.panes.iter().find(|p| p.block_id == block).map(|p| p.host_id.clone()).filter(|h| !h.is_empty());
        let local = self.local_host_id();
        let source = source_for_block(block_host.as_deref(), local.as_deref(), &m.spec, m.host_id.as_deref(), &sid, &block);
        let reported = self.panes.terminal(&block).and_then(|t| t.read(cx).cwd().map(|p| p.to_string_lossy().into_owned()));
        let dir = reported.or_else(|| self.process_cwd.get(&block).cloned());
        Some((m.spec.key.clone(), m.spec.name.clone(), source, dir))
    }

    /// Moves a following file panel to the focused terminal's machine and folder.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ask_cwd(window, cx);
        self.follow_now(window, cx);
    }

    /// Asks the server for the focused program's folder when its terminal hasn't reported one
    /// (OSC 7: zsh on macOS doesn't by itself). At most one question at a time.
    fn ask_cwd(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.docks.is_open(Panel::Files) || self.files.read(cx).pinned() {
            return;
        }
        if self.cwd_asking {
            self.cwd_again = true;
            return;
        }
        let Some(block) = self.focused_block.clone() else { return };
        if self.panes.terminal(&block).is_none_or(|t| t.read(cx).cwd().is_some()) {
            return;
        }
        let Some((control, sid)) = self.shown_machine().and_then(|m| Some((m.control.clone()?, m.model.current.clone()?))) else { return };
        self.cwd_asking = true;
        cx.spawn_in(window, async move |this, cx| {
            // A cd is done a moment after its line is typed; output comes in bursts.
            cx.background_executor().timer(Duration::from_millis(400)).await;
            let ids = json!({"session_id": sid, "block_id": block});
            let got = cx.background_spawn(async move { control.call("com.superlogical.terminal.process", ids).ok() }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.cwd_asking = false;
                if let Some(dir) = got.as_ref().and_then(process_cwd) {
                    this.process_cwd.insert(block, dir);
                    this.follow_now(window, cx);
                }
                if std::mem::take(&mut this.cwd_again) {
                    this.ask_cwd(window, cx);
                }
            });
        })
        .detach();
    }

    fn follow_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.docks.is_open(Panel::Files) || self.files.read(cx).pinned() {
            return;
        }
        let Some((key, name, source, dir)) = self.focused_source(cx) else { return };
        let now = (key.clone(), source.clone(), dir.clone());
        if self.last_follow.as_ref() == Some(&now) {
            return;
        }
        self.last_follow = Some(now);
        self.show_files(key, name, source, dir, window, cx);
    }

    fn show_files(&mut self, key: String, name: String, source: Source, dir: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.files_source = Some(source.clone());
        self.files_seq += 1;
        let seq = self.files_seq;
        let ready: Option<Result<Arc<dyn files::FileSystem>, String>> = match &source {
            Source::Local => Some(Ok(self.local_fs.clone())),
            Source::Sftp { address } => self.sftp.get(address).cloned().map(Ok),
            Source::Rex { machine, session, block } => Some(
                self.machine(machine)
                    .and_then(|m| Some((m.spec.endpoint.clone(), m.control.clone()?)))
                    .map(|(ep, c)| Arc::new(files::rex::RexFs::new(ep, c, session.clone(), block.clone())) as Arc<dyn files::FileSystem>)
                    .ok_or_else(|| t("This machine isn't connected.", "这台机器没有连接。").to_string()),
            ),
            Source::Unavailable(why) => Some(Err(why.clone())),
        };
        if let Some(fs) = ready {
            self.files.update(cx, |f, cx| f.set_location(key, name, fs, dir, cx));
            return;
        }
        // A new SFTP connection: opened off the UI thread (ssh can take a while).
        let Source::Sftp { address } = source else { return };
        self.files.update(cx, |f, cx| f.set_location(key.clone(), name.clone(), Err(t("Connecting…", "正在连接…").into()), None, cx));
        self.tasks.push(cx.spawn_in(window, async move |this, cx| {
            let a = address.clone();
            let opened = cx
                .background_spawn(async move {
                    let argv = rex_proto::transport::sftp_command(&a).ok_or_else(|| "not an ssh address".to_string())?;
                    files::sftp::SftpFs::spawn(argv).map_err(|e| crate::file_panel::fs_error_text(&e))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let fs = opened.map(|s| {
                    let fs: Arc<dyn files::FileSystem> = Arc::new(s);
                    this.sftp.insert(address.clone(), fs.clone());
                    fs
                });
                // The panel moved on while this connected: keep the connection, not the place.
                if this.files_seq != seq {
                    return;
                }
                this.files.update(cx, |f, cx| f.set_location(key, name, fs, dir, cx));
            });
        }));
    }

    fn on_files_event(&mut self, _: &Entity<FilePanel>, ev: &PanelEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            PanelEvent::OpenFile { path } => self.open_preview(path.clone(), window, cx),
            PanelEvent::OpenExternal { path } => self.open_external(path.clone(), window, cx),
            PanelEvent::NewFile { path } => {
                let panel = self.files.read(cx);
                let (Some(machine), Some(fs)) = (panel.machine().map(str::to_string), panel.fs()) else { return };
                let tag = self.files_source.as_ref().and_then(source_tag);
                self.preview.update(cx, |p, cx| p.open_new(machine, tag, path.clone(), fs, window, cx));
                self.docks.set_open(Panel::Preview, true);
                cx.notify();
            }
            PanelEvent::Upload { dir } => {
                let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: true, multiple: true, prompt: Some(t("Upload", "上传").into()) });
                let dir = dir.clone();
                self.tasks.push(cx.spawn_in(window, async move |this, cx| {
                    if let Ok(Ok(Some(paths))) = picked.await {
                        let _ = this.update_in(cx, |this, window, cx| this.open_upload(paths, dir, window, cx));
                    }
                }));
            }
            PanelEvent::Dropped { paths, dir } => self.open_upload(paths.clone(), dir.clone(), window, cx),
            PanelEvent::CopyTo { paths } => self.open_relocate(XferDirection::Copy, paths.clone(), window, cx),
            PanelEvent::MoveTo { paths } => self.open_relocate(XferDirection::Move, paths.clone(), window, cx),
            PanelEvent::Download { paths } => {
                let panel = self.files.read(cx);
                let (Some(machine), Some(fs)) = (panel.machine().map(str::to_string), panel.fs()) else { return };
                let req = TransferReq { direction: XferDirection::Download, sources: paths.clone(), src_machine: machine, src_fs: fs };
                let dir = config::download_dir(&self.settings, |k| std::env::var(k).ok()).unwrap_or_default();
                self.open_transfer(req, dir, None, window, cx);
            }
            PanelEvent::Retry => {
                self.last_follow = None;
                let pinned = self.files.read(cx).pinned();
                match self.files.read(cx).machine().map(str::to_string) {
                    Some(key) if pinned => self.on_files_event(&self.files.clone(), &PanelEvent::PickMachine(key), window, cx),
                    _ => self.follow(window, cx),
                }
            }
            PanelEvent::CdHere { path } => {
                let here = self.focused_source(cx).map(|(_, _, s, _)| s);
                let same = match (&here, &self.files_source) {
                    (Some(Source::Rex { machine: a, .. }), Some(Source::Rex { machine: b, .. })) => a == b,
                    (Some(a), Some(b)) => a == b,
                    _ => false,
                };
                let (Some(sid), Some(block)) = (self.sid(), self.focused_block.clone()) else { return };
                if !same {
                    self.banner = Some(t("The focused terminal is on another machine.", "当前终端在另一台机器上。").into());
                    cx.notify();
                    return;
                }
                self.send("client.key", json!({"session_id": sid, "block_id": block, "key": rexterm::rex::keys::text_key(&cd_command(path))}));
                if let Some(enter) = to_rex_key(&KeyInput::new("enter")) {
                    self.send("client.key", json!({"session_id": sid, "block_id": block, "key": enter}));
                }
                self.focus_terminal(window, cx);
            }
            PanelEvent::PickMachine(key) => {
                let Some(m) = self.machine(key) else { return };
                let source = source_for_machine(&m.spec, m.host_id.as_deref(), self.local_host_id().as_deref());
                let (key, name) = (m.spec.key.clone(), m.spec.name.clone());
                self.last_follow = None;
                self.pending_pin = None;
                self.pin_target = None;
                self.show_files(key, name, source, None, window, cx);
                self.save_state(window, cx);
            }
            PanelEvent::Follow => {
                self.last_follow = None;
                self.pending_pin = None;
                self.pin_target = None;
                self.follow(window, cx);
                self.save_state(window, cx);
            }
        }
    }

    fn open_preview(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let panel = self.files.read(cx);
        let (Some(machine), Some(fs)) = (panel.machine().map(str::to_string), panel.fs()) else { return };
        let tag = self.files_source.as_ref().and_then(source_tag);
        self.preview.update(cx, |p, cx| p.open(machine, tag, path, fs, window, cx));
        // Shown even when it was hidden by hand with tabs still in it (the tab count needn't grow).
        self.docks.set_open(Panel::Preview, true);
        self.save_state(window, cx);
        cx.notify();
    }

    /// After `key` connects: the pinned folder and the previews that were open on it.
    fn restore_files_for(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = self.machine(key) else { return };
        let source = source_for_machine(&m.spec, m.host_id.as_deref(), self.local_host_id().as_deref());
        let name = m.spec.name.clone();
        if let Some((pm, dir)) = self.pending_pin.clone()
            && pm == key
        {
            self.pending_pin = None;
            self.pin_target = Some((pm, dir.clone()));
            self.files.update(cx, |f, cx| f.set_pinned(true, cx));
            self.show_files(key.to_string(), name, source.clone(), Some(dir), window, cx);
        }
        let (mine, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.pending_previews).into_iter().partition(|p| p.machine == key);
        self.pending_previews = rest;
        for saved in mine {
            // Read the same way as before, or not at all (another host behind the same server).
            if !restorable(&saved.source, &source) {
                continue;
            }
            let (path, tag) = (saved.path, Some(saved.source));
            match &source {
                Source::Local => {
                    let fs = self.local_fs.clone();
                    self.preview.update(cx, |p, cx| p.open(key.to_string(), tag, path, fs, window, cx));
                }
                Source::Sftp { address } => {
                    let (address, key) = (address.clone(), key.to_string());
                    let cached = self.sftp.get(&address).cloned();
                    self.tasks.push(cx.spawn_in(window, async move |this, cx| {
                        let fs = match cached {
                            Some(fs) => Ok(fs),
                            None => {
                                let a = address.clone();
                                cx.background_spawn(async move {
                                    let argv = rex_proto::transport::sftp_command(&a).ok_or(files::FsError::NotFound)?;
                                    files::sftp::SftpFs::spawn(argv).map(|s| Arc::new(s) as Arc<dyn files::FileSystem>)
                                })
                                .await
                            }
                        };
                        let _ = this.update_in(cx, |this, window, cx| {
                            if let Ok(fs) = fs {
                                this.sftp.entry(address).or_insert_with(|| fs.clone());
                                this.preview.update(cx, |p, cx| p.open(key, tag, path, fs, window, cx));
                            }
                        });
                    }));
                }
                // Previews read through a terminal can't come back without one.
                _ => {}
            }
        }
    }

    // ---- other apps -----------------------------------------------------------------

    /// Opens a file with this computer's default app: one of this computer as it is, one from
    /// elsewhere as a read-only copy, once that arrived.
    fn open_external(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let panel = self.files.read(cx);
        let (Some(machine), Some(fs)) = (panel.machine().map(str::to_string), panel.fs()) else { return };
        let name = files::relocate::base_name(&path).to_string();
        if Arc::ptr_eq(&fs, &self.local_fs) {
            self.tasks.push(cx.spawn_in(window, async move |this, cx| {
                let p = path.clone();
                let ok = cx.background_spawn(async move { crate::open_external::check_file(&*fs, &p) }).await;
                let _ = this.update_in(cx, |this, window, cx| match ok {
                    Ok(_) => this.launch(path, window, cx),
                    Err(e) => this.open_failed(&name, &crate::file_panel::fs_error_text(&e), cx),
                });
            }));
            return;
        }
        let Some(base) = config::open_dir(|k| std::env::var(k).ok()) else {
            self.open_failed(&name, t("there is no cache folder.", "没有缓存目录。"), cx);
            return;
        };
        let job = NewTransfer {
            direction: XferDirection::Open,
            src_machine: machine,
            src_path: path,
            dst_machine: self.machines.iter().find(|m| m.spec.local).map(|m| m.spec.key.clone()).unwrap_or_else(|| "local".into()),
            dst_dir: crate::open_external::copy_dir(&base).to_string_lossy().into_owned(),
            dst_name: name,
            overwrite: false,
        };
        let id = self.transfers.add(job);
        self.transfer_fs.insert(id, (fs, self.local_fs.clone()));
        self.pump_transfers(window, cx);
        cx.notify();
    }

    fn launch(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let name = files::relocate::base_name(&path).to_string();
        let child = match crate::open_external::launch(&path) {
            Ok(c) => c,
            Err(e) => {
                self.open_failed(&name, &e.to_string(), cx);
                return;
            }
        };
        let (tx, rx) = async_channel::bounded::<Option<String>>(1);
        crate::open_external::watch(child, move |why| {
            let _ = tx.try_send(why);
        });
        self.tasks.push(cx.spawn_in(window, async move |this, cx| {
            if let Ok(Some(why)) = rx.recv().await {
                let _ = this.update(cx, |this, cx| this.open_failed(&name, &why, cx));
            }
        }));
    }

    fn open_failed(&mut self, name: &str, why: &str, cx: &mut Context<Self>) {
        self.banner = Some(format!("{} {name}: {why}", t("Can't open", "无法打开")));
        cx.notify();
    }

    // ---- transfers ------------------------------------------------------------------

    fn open_upload(&mut self, paths: Vec<std::path::PathBuf>, dir: String, window: &mut Window, cx: &mut Context<Self>) {
        let src_machine = self.machines.iter().find(|m| m.spec.local).map(|m| m.spec.key.clone()).unwrap_or_else(|| "local".into());
        let sources = paths.iter().map(|p| p.to_string_lossy().into_owned()).collect();
        let req = TransferReq { direction: XferDirection::Upload, sources, src_machine, src_fs: self.local_fs.clone() };
        let target = self.files.read(cx).machine().map(str::to_string);
        self.open_transfer(req, dir, target, window, cx);
    }

    fn open_transfer(&mut self, req: TransferReq, dir: String, target: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let folder = cx.new(|cx| InputState::new(window, cx).default_value(dir));
        self.set_modal(Modal::Transfer { req, folder, target }, cx);
    }

    fn open_relocate(&mut self, direction: XferDirection, paths: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        let panel = self.files.read(cx);
        let (Some(machine), Some(fs)) = (panel.machine().map(str::to_string), panel.fs()) else { return };
        if paths.is_empty() {
            return;
        }
        let targets = self.upload_targets(cx);
        // Where they are, when that machine can be written.
        let target = targets.iter().find(|(k, _)| *k == machine).or(targets.first()).map(|(k, _)| k.clone());
        let dir = if target.as_deref() == Some(machine.as_str()) { files::parent(&paths[0]) } else { None };
        let req = TransferReq { direction, sources: paths, src_machine: machine, src_fs: fs };
        let picker = cx.new(|cx| FolderPicker::new(window, cx));
        self.set_modal(Modal::Relocate { req, picker, target }, cx);
        self.load_picker(dir, window, cx);
    }

    /// Lists the folders of the machine chosen in the dialog.
    fn load_picker(&mut self, dir: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let Modal::Relocate { picker, target: Some(key), .. } = &self.modal else { return };
        let (picker, key) = (picker.clone(), key.clone());
        match self.writable_fs(&key, cx) {
            Some(Ok(fs)) => picker.update(cx, |p, cx| p.set_fs(fs, dir, cx)),
            None => picker.update(cx, |p, cx| p.set_message(t("Files on that machine can't be written from here.", "无法从这里写入该机器上的文件。").into(), cx)),
            Some(Err((address, argv))) => {
                picker.update(cx, |p, cx| p.set_message(t("Connecting…", "正在连接…").into(), cx));
                self.tasks.push(cx.spawn_in(window, async move |this, cx| {
                    let made = cx
                        .background_spawn(async move { files::sftp::SftpFs::spawn(argv).map(|s| Arc::new(s) as Arc<dyn files::FileSystem>) })
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        let made = made.map(|fs| this.sftp.entry(address).or_insert(fs).clone());
                        // Another machine was chosen, or the dialog closed, while this connected.
                        if !matches!(&this.modal, Modal::Relocate { picker: p, target: Some(k), .. } if *p == picker && *k == key) {
                            return;
                        }
                        picker.update(cx, |p, cx| match made {
                            Ok(fs) => p.set_fs(fs, dir, cx),
                            Err(e) => p.set_message(crate::file_panel::fs_error_text(&e), cx),
                        });
                    });
                }));
            }
        }
    }

    /// Machines an upload can go to: ones whose files are writable from here.
    fn upload_targets(&self, cx: &App) -> Vec<(String, String)> {
        let local = self.local_host_id();
        let panel = self.files.read(cx);
        self.machines
            .iter()
            .filter(|m| {
                let writable = matches!(source_for_machine(&m.spec, m.host_id.as_deref(), local.as_deref()), Source::Local | Source::Sftp { .. });
                writable || (panel.machine() == Some(m.spec.key.as_str()) && matches!(self.files_source, Some(Source::Local | Source::Sftp { .. })))
            })
            .map(|m| (m.spec.key.clone(), m.spec.name.clone()))
            .collect()
    }

    /// The file system for writing to machine `key`: the panel's if it shows that machine
    /// writably, else this computer's or an ssh machine's (connected or to connect: the
    /// address and the ssh command, run off the UI thread by the caller).
    fn writable_fs(&mut self, key: &str, cx: &App) -> Option<Result<Arc<dyn files::FileSystem>, (String, Vec<String>)>> {
        let panel = self.files.read(cx);
        if panel.machine() == Some(key)
            && matches!(self.files_source, Some(Source::Local | Source::Sftp { .. }))
            && let Some(fs) = panel.fs()
        {
            return Some(Ok(fs));
        }
        let m = self.machine(key)?;
        match source_for_machine(&m.spec, m.host_id.as_deref(), self.local_host_id().as_deref()) {
            Source::Local => Some(Ok(self.local_fs.clone())),
            Source::Sftp { address } => self.sftp.get(&address).cloned().map(Ok).or_else(|| {
                let argv = rex_proto::transport::sftp_command(&address)?;
                Some(Err((address, argv)))
            }),
            _ => None,
        }
    }

    /// The dialog's Start: resolve the target, look for names already there, ask, queue.
    fn start_transfer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (req, mut dir, target) = match std::mem::replace(&mut self.modal, Modal::None) {
            Modal::Transfer { req, folder, target } => (req, folder.read(cx).value().trim().to_string(), target),
            Modal::Relocate { req, picker, target } => {
                self.focus_terminal(window, cx);
                (req, picker.read(cx).value(cx), target)
            }
            other => {
                self.modal = other;
                return;
            }
        };
        cx.notify();
        if req.direction == XferDirection::Download
            && let Some(rest) = dir.strip_prefix('~')
            && (rest.is_empty() || rest.starts_with('/'))
            && let Ok(home) = std::env::var("HOME")
        {
            dir = format!("{home}{rest}");
        }
        if !dir.starts_with('/') {
            self.banner = Some(t("The target folder has to be a full path, starting with /.", "目标目录需要是以 / 开头的完整路径。").into());
            return;
        }
        // (machine, ready file system or the ssh connection to make)
        let (dst_machine, dst) = match req.direction {
            XferDirection::Upload | XferDirection::Copy | XferDirection::Move => {
                let Some(key) = target else { return };
                match self.writable_fs(&key, cx) {
                    Some(r) => (key, r),
                    None => {
                        self.banner = Some(t("Files on that machine can't be written from here.", "无法从这里写入该机器上的文件。").into());
                        return;
                    }
                }
            }
            XferDirection::Download | XferDirection::Open => {
                let key = self.machines.iter().find(|m| m.spec.local).map(|m| m.spec.key.clone()).unwrap_or_else(|| "local".into());
                (key, Ok(self.local_fs.clone()))
            }
        };
        let download = req.direction == XferDirection::Download;
        let (src_fs, sources) = (req.src_fs.clone(), req.sources.clone());
        let d2 = dir.clone();
        self.tasks.push(cx.spawn_in(window, async move |this, cx| {
            let dst_fs = match dst {
                Ok(fs) => fs,
                Err((address, argv)) => {
                    let made = cx
                        .background_spawn(async move { files::sftp::SftpFs::spawn(argv).map(|s| Arc::new(s) as Arc<dyn files::FileSystem>) })
                        .await;
                    let Ok(ok) = this.update(cx, |this, cx| match made {
                        Ok(fs) => Some(this.sftp.entry(address).or_insert(fs).clone()),
                        Err(e) => {
                            this.banner = Some(crate::file_panel::fs_error_text(&e));
                            cx.notify();
                            None
                        }
                    }) else {
                        return;
                    };
                    let Some(fs) = ok else { return };
                    fs
                }
            };
            let check_fs = dst_fs.clone();
            let same_fs = Arc::ptr_eq(&src_fs, &dst_fs);
            let direction = req.direction;
            // (what, a part left by an earlier copy, copied next to itself)
            let found = cx
                .background_spawn(async move {
                    // A download folder that isn't there yet is made.
                    if download && check_fs.stat(&d2).is_err() {
                        let _ = std::fs::create_dir_all(&d2);
                    }
                    let here = |s: &str| same_fs && same_folder(&*check_fs, s, &d2);
                    // Moving something to where it is: nothing to do.
                    let sources: Vec<String> = sources.into_iter().filter(|s| direction != XferDirection::Move || !here(s)).collect();
                    let there = |n: &str| check_fs.stat(&files::join(&d2, n)).is_ok();
                    target_names(&sources, there)
                        .into_iter()
                        .map(|x| {
                            let part = direction != XferDirection::Move && there(&files::transfer::part_path(&x.name));
                            let beside = direction == XferDirection::Copy && here(&x.src);
                            (x, part, beside)
                        })
                        .collect::<Vec<(Target, bool, bool)>>()
                })
                .await;
            if found.is_empty() {
                let _ = this.update(cx, |this, cx| {
                    this.banner = Some(t("Already in that folder: nothing to move.", "已经在那个文件夹里,无需移动。").into());
                    cx.notify();
                });
                return;
            }
            let asked: Vec<String> = found.iter().filter(|(x, _, beside)| x.exists && !beside).map(|(x, ..)| x.name.clone()).collect();
            let parts = found.iter().filter(|(x, part, _)| *part && !x.exists).count();
            let mut policy = OnConflict::Skip;
            if !asked.is_empty() {
                // Between machines that may be one under two names, replacing a file with
                // itself and then removing it would lose it.
                let may_overwrite = direction != XferDirection::Move || same_fs;
                let Ok(answer) = this.update_in(cx, |_, window, cx| {
                    let mut buttons = Vec::new();
                    if may_overwrite {
                        buttons.push(PromptButton::Ok(t("Overwrite", "覆盖").into()));
                        buttons.push(PromptButton::Other(t("Keep both", "保留两者").into()));
                    } else {
                        buttons.push(PromptButton::Ok(t("Keep both", "保留两者").into()));
                    }
                    buttons.push(PromptButton::Other(t("Skip them", "跳过这些").into()));
                    buttons.push(PromptButton::Cancel(t("Cancel", "取消").into()));
                    window.prompt(PromptLevel::Critical, t("Already there at the target:", "目标位置已有同名项:"), Some(&crate::preview::unsaved_summary(&asked)), &buttons, cx)
                }) else {
                    return;
                };
                policy = match answer.await.map(|n| if may_overwrite { n } else { n + 1 }) {
                    Ok(0) => OnConflict::Overwrite,
                    Ok(1) => OnConflict::KeepBoth,
                    Ok(2) => OnConflict::Skip,
                    _ => return,
                };
            }
            let mut resume = true;
            if parts > 0 {
                let Ok(answer) = this.update_in(cx, |_, window, cx| {
                    window.prompt(
                        PromptLevel::Info,
                        t("An unfinished copy was found at the target.", "目标位置有未完成的传输。"),
                        None,
                        &[PromptButton::Ok(t("Resume", "续传").into()), PromptButton::Other(t("Start over", "重新开始").into())],
                        cx,
                    )
                }) else {
                    return;
                };
                resume = answer.await == Ok(0);
            }
            let _ = this.update_in(cx, |this, window, cx| {
                for (Target { src, name, exists, free }, part, beside) in found {
                    let policy = if beside { OnConflict::KeepBoth } else { policy };
                    if exists && policy == OnConflict::Skip {
                        continue;
                    }
                    let dst_name = if exists && policy == OnConflict::KeepBoth { free } else { name };
                    let job = NewTransfer {
                        direction: req.direction,
                        src_machine: req.src_machine.clone(),
                        src_path: src,
                        dst_machine: dst_machine.clone(),
                        dst_dir: dir.clone(),
                        dst_name,
                        overwrite: exists && policy == OnConflict::Overwrite,
                    };
                    let id = this.transfers.add(job);
                    this.transfers.set_resume(id, part && resume && !exists);
                    this.transfer_fs.insert(id, (src_fs.clone(), dst_fs.clone()));
                }
                this.docks.set_open(Panel::Transfers, true);
                this.pump_transfers(window, cx);
                cx.notify();
            });
        }));
    }

    /// Starts what may start, and the progress ticker while anything runs.
    fn pump_transfers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        while let Some(id) = self.transfers.next_to_start() {
            let (Some(job), Some((src, dst))) = (self.transfers.get(id).cloned(), self.transfer_fs.get(&id).cloned()) else {
                self.transfers.finished(id, Err(t("Lost its machine.", "找不到机器。").into()));
                continue;
            };
            let progress = Arc::new(Mutex::new((0u64, 0u64)));
            let stop = Arc::new(AtomicU8::new(RUN_GO));
            self.transfer_runs.insert(id, (progress.clone(), stop.clone()));
            let (job, resume) = (job.job.clone(), job.resume);
            let same_fs = Arc::ptr_eq(&src, &dst);
            self.tasks.push(cx.spawn_in(window, async move |this, cx| {
                let result = cx.background_spawn(async move { run_transfer(&*src, &*dst, &job, resume, &progress, &stop, same_fs) }).await;
                let _ = this.update_in(cx, |this, window, cx| {
                    // The last progress, even when the run was quicker than the ticker.
                    if let Some((p, _)) = this.transfer_runs.remove(&id) {
                        let (done, total) = *p.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                        this.transfers.progress(id, done, total, Instant::now());
                    }
                    if let Ok(n) = result
                        && n > 0
                    {
                        this.transfers.set_note(id, format!("{n} {}", t("links or special files skipped", "个链接或特殊文件已跳过")));
                    }
                    this.transfers.finished(id, result.map(|_| ()));
                    this.after_transfer(id, window, cx);
                    this.pump_transfers(window, cx);
                    cx.notify();
                });
            }));
        }
        if self.transfer_tick.is_none() && !self.transfer_runs.is_empty() {
            self.transfer_tick = Some(cx.spawn_in(window, async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_millis(250)).await;
                    let more = this
                        .update(cx, |this, cx| {
                            let now = Instant::now();
                            let snap: Vec<(TransferId, (u64, u64))> = this
                                .transfer_runs
                                .iter()
                                .map(|(id, (p, _))| (*id, *p.lock().unwrap_or_else(std::sync::PoisonError::into_inner)))
                                .collect();
                            for (id, (done, total)) in snap {
                                this.transfers.progress(id, done, total, now);
                            }
                            cx.notify();
                            let more = !this.transfer_runs.is_empty();
                            if !more {
                                this.transfer_tick = None;
                            }
                            more
                        })
                        .unwrap_or(false);
                    if !more {
                        break;
                    }
                }
            }));
        }
    }

    /// What arrived, or was moved away, shows in the file panel.
    fn after_transfer(&mut self, id: TransferId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = self.transfers.get(id) else { return };
        if t.job.direction == XferDirection::Open {
            match t.state.clone() {
                XferState::Done => self.launch(files::join(&t.job.dst_dir, &t.job.dst_name), window, cx),
                XferState::Failed(why) => self.open_failed(&t.job.dst_name.clone(), &why, cx),
                _ => {}
            }
            return;
        }
        let moved = t.job.direction == XferDirection::Move;
        if t.state != XferState::Done && !moved {
            return;
        }
        let panel = self.files.read(cx);
        if panel.machine() == Some(t.job.dst_machine.as_str()) || (moved && panel.machine() == Some(t.job.src_machine.as_str())) {
            self.files.update(cx, |f, cx| f.refresh(cx));
        }
    }

    fn cancel_transfer(&mut self, id: TransferId, cx: &mut Context<Self>) {
        if self.transfers.cancel(id)
            && let Some((_, stop)) = self.transfer_runs.get(&id)
        {
            stop.store(RUN_CANCEL, Ordering::SeqCst);
        }
        cx.notify();
    }

    /// Quitting: running copies stop and keep their parts.
    fn abort_transfers(&self) {
        for (_, stop) in self.transfer_runs.values() {
            stop.store(RUN_ABORT, Ordering::SeqCst);
        }
    }

    fn machine_name(&self, key: &str) -> String {
        self.machine(key).map(|m| m.spec.name.clone()).unwrap_or_else(|| key.to_string())
    }

    fn render_transfers(&self, cx: &mut Context<Self>) -> Div {
        let mut list = div().flex().flex_col().gap_0p5().overflow_hidden();
        for x in self.transfers.items().iter().rev() {
            let t_ = t;
            let t = x;
            let id = t.id;
            let arrow = match t.job.direction {
                XferDirection::Upload => "↑",
                XferDirection::Download => "↓",
                XferDirection::Copy => "+",
                XferDirection::Move => "→",
                XferDirection::Open => "↗",
            };
            let from = format!("{}:{}", self.machine_name(&t.job.src_machine), t.job.src_path);
            let to = format!("{}:{}", self.machine_name(&t.job.dst_machine), files::join(&t.job.dst_dir, &t.job.dst_name));
            let pct = (t.total > 0).then(|| t.done as f32 * 100.0 / t.total as f32);
            let status = match &t.state {
                XferState::Queued => t_("Waiting", "等待中").to_string(),
                XferState::Running => format!("{} / {} · {}/s", human(t.done), human(t.total), human(t.speed as u64)),
                // A rename copies nothing.
                XferState::Done if t.job.direction == XferDirection::Move && t.total == 0 => t_("Done", "完成").to_string(),
                XferState::Done => match &t.note {
                    Some(n) => format!("{} · {} · {n}", t_("Done", "完成"), human(t.total)),
                    None => format!("{} · {}", t_("Done", "完成"), human(t.total)),
                },
                XferState::Failed(why) => format!("{} {why}", t_("Failed:", "失败:")),
                XferState::Canceled => t_("Canceled", "已取消").to_string(),
            };
            let mut row = div()
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .text_xs()
                .child(div().w(px(12.)).child(arrow))
                .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(format!("{from}  →  {to}")))
                .child(div().w(px(120.)).child(match (&t.state, pct) {
                    (XferState::Running, p) => gpui_cn::Progress::new(SharedString::from(format!("xfer-{id}"))).value(p).into_any_element(),
                    (XferState::Done, _) => gpui_cn::Progress::new(SharedString::from(format!("xfer-{id}"))).value(100.0).into_any_element(),
                    _ => div().into_any_element(),
                }))
                .child(div().w(px(220.)).overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(rgb(crate::theme::ui().muted)).child(status));
            row = match t.state {
                XferState::Queued | XferState::Running => row.child(
                    Button::new(SharedString::from(format!("xfer-cancel-{id}"))).ghost().size(ButtonSize::Xs).icon(IconName::X).tooltip(t_("Cancel", "取消")).on_click(cx.listener(move |this, _, _, cx| this.cancel_transfer(id, cx))),
                ),
                XferState::Failed(_) | XferState::Canceled => row.child(
                    Button::new(SharedString::from(format!("xfer-retry-{id}"))).ghost().size(ButtonSize::Xs).icon(IconName::RotateCcw).tooltip(t_("Retry", "重试")).on_click(cx.listener(move |this, _, window, cx| {
                        this.transfers.retry(id);
                        this.pump_transfers(window, cx);
                        cx.notify();
                    })),
                ),
                XferState::Done => row.child(div().w(px(20.))),
            };
            list = list.child(row);
        }
        let header = div()
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .text_xs()
            .text_color(rgb(crate::theme::ui().muted))
            .child(format!("{} · {} {}", t("Transfers", "传输"), self.transfers.active(), t("active", "进行中")))
            .child(div().flex_1())
            .child(Button::new("xfer-clear").ghost().size(ButtonSize::Xs).label(t("Clear finished", "清除已完成")).on_click(cx.listener(|this, _, _, cx| {
                this.transfers.clear_finished();
                let left: std::collections::HashSet<TransferId> = this.transfers.items().iter().map(|t| t.id).collect();
                this.transfer_fs.retain(|id, _| left.contains(id));
                cx.notify();
            })))
            .child(Button::new("xfer-hide").ghost().size(ButtonSize::Xs).icon(IconName::X).tooltip(t("Hide", "隐藏")).on_click(cx.listener(|this, _, window, cx| {
                this.toggle_panel(Panel::Transfers, window, cx);
            })));
        if self.transfers.items().is_empty() {
            list = list.child(div().px_2().text_xs().text_color(rgb(crate::theme::ui().muted)).child(t("No transfers yet. Upload or download from the file panel.", "还没有传输。可在文件栏上传或下载。")));
        }
        div().size_full().py_1().flex().flex_col().gap_1().overflow_hidden().child(header).child(list)
    }

    fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pinned = self.machines.first().is_some_and(|m| m.spec.key == "cli");
        let settings = self.settings.clone();
        let groups: Vec<HostGroup> = self
            .machines
            .iter()
            .filter(|m| m.spec.parent.is_none() && m.conn == ConnState::Connected && !m.hosts.is_empty())
            .map(|m| HostGroup {
                server: m.spec.key.clone(),
                name: m.spec.name.clone(),
                labels: m.hosts.iter().map(|h| h.label.clone()).collect(),
                default_visible: shown_by_default(&m.spec),
            })
            .collect();
        let servers: Vec<ServerMachine> = self
            .machines
            .iter()
            .map(|m| ServerMachine { key: m.spec.key.clone(), name: m.spec.name.clone(), connected: m.conn == ConnState::Connected })
            .collect();
        let view = cx.new(|cx| SettingsView::new(&settings, pinned, groups, servers, window, cx));
        let sub = cx.subscribe_in(&view, window, |this, view, ev: &SettingsEvent, window, cx| match ev {
            SettingsEvent::Close => this.close_settings(window, cx),
            SettingsEvent::Save(s) => match this.apply_settings(s.clone(), window, cx) {
                Err(e) => view.update(cx, |v, cx| v.set_error(e, cx)),
                Ok(()) => view.update(cx, |v, cx| v.saved(s.clone(), cx)),
            },
            SettingsEvent::LoadServer(key) => this.load_settings_server(view.clone(), key.clone(), window, cx),
            SettingsEvent::ReloadConfig(key) => this.settings_reload_config(view.clone(), key.clone(), window, cx),
        });
        if let Some(key) = view.read(cx).server_key() {
            self.load_settings_server(view.clone(), key, window, cx);
        }
        view.read(cx).focus_handle(cx).focus(window, cx);
        self.set_modal(Modal::Settings { view, _sub: sub }, cx);
        cx.notify();
    }

    /// Opens the settings at `page`, recording a new shortcut for `record` if given.
    fn open_settings_at(&mut self, page: crate::settings_view::Page, record: Option<crate::keys::Target>, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.modal, Modal::Settings { .. }) {
            self.open_settings(window, cx);
        }
        if let Modal::Settings { view, .. } = &self.modal {
            view.update(cx, |v, cx| {
                v.go(page, cx);
                if let Some(target) = record {
                    v.record(target, window, cx);
                }
            });
        }
    }

    /// Asks a machine's server about itself for the settings' Server page.
    fn load_settings_server(&mut self, view: Entity<SettingsView>, key: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(control) = self.machine(&key).filter(|m| m.conn == ConnState::Connected).and_then(|m| m.control.clone()) else {
            view.update(cx, |v, cx| v.set_server_info(&key, SettingsServer::NotConnected, cx));
            return;
        };
        self.tasks.push(cx.spawn_in(window, async move |_, cx| {
            let info = cx
                .background_spawn(async move {
                    let call = |m: &str| control.call(m, json!({})).map_err(|e| e.to_string());
                    match (call("server.version"), call("server.status"), call("client.list")) {
                        (Ok(version), Ok(status), Ok(clients)) => SettingsServer::Ready { version, status, clients },
                        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => SettingsServer::Failed(e),
                    }
                })
                .await;
            let _ = view.update(cx, |v, cx| v.set_server_info(&key, info, cx));
        }));
    }

    fn settings_reload_config(&mut self, view: Entity<SettingsView>, key: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(control) = self.machine(&key).and_then(|m| m.control.clone()) else { return };
        self.tasks.push(cx.spawn_in(window, async move |this, cx| {
            let result = cx.background_spawn(async move { control.call("server.config_reload", json!({})) }).await;
            let text = match result {
                Ok(v) => crate::server_info::reload_text(&v),
                Err(e) => format!("{}{e}", t("Can't reload the config: ", "无法重新加载配置:")),
            };
            let _ = view.update(cx, |v, cx| v.set_server_message(&key, text, cx));
            let _ = this.update_in(cx, |this, window, cx| this.load_settings_server(view.clone(), key.clone(), window, cx));
        }));
    }

    fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.modal, Modal::Settings { .. }) {
            self.modal = Modal::None;
            self.focus_terminal(window, cx);
            cx.notify();
        }
    }

    /// Saves the settings and applies them now: language, terminal font, machines.
    fn apply_settings(&mut self, s: Settings, window: &mut Window, cx: &mut Context<Self>) -> Result<(), String> {
        if let Some(dir) = &self.config {
            config::save_settings(dir, &s, self.settings_broken).map_err(|e| format!("{}{e}", t("Can't save the settings: ", "无法保存设置:")))?;
        }
        self.settings_broken = false;
        self.notices.clear();
        crate::i18n::set_language(s.language);
        #[cfg(target_os = "macos")]
        crate::macos::set_menus(cx);
        rexterm::terminal::set_option_as_alt(!s.option_types);
        let font_changed = s.font != self.settings.font;
        let theme_changed = s.theme != self.settings.theme;
        let (old_opacity, old_blur) = (self.settings.window_opacity, self.settings.window_blur);
        #[cfg(target_os = "linux")]
        if s.icon != self.settings.icon
            && let (Some(home), Ok(exe)) = (crate::desktop::data_home(|k| std::env::var(k).ok()), std::env::current_exe())
        {
            let problems = crate::desktop::install(&home, &exe, s.icon.as_deref().map(std::path::Path::new));
            if let Some(e) = problems.first() {
                self.banner = Some(format!("{} {e}", t("The app icon can't be used:", "程序图标无法使用:")));
            }
        }
        self.settings = s;
        let rules = self.settings.open_files.clone();
        self.files.update(cx, |f, _| f.set_open_rules(rules));
        self.keymap = Keymap::from_settings(&self.settings.shortcuts).0;
        if theme_changed {
            let (all, _) = crate::theme::load_all(self.config.as_deref());
            let th = crate::theme::find(&all, self.settings.theme.as_deref()).clone();
            crate::theme::apply(&th, cx);
            let colors = crate::theme::terminal_colors(&th);
            for b in self.panes.blocks() {
                if let Some(term) = self.panes.terminal(&b) {
                    term.update(cx, |t, cx| t.set_colors(colors.clone(), cx));
                }
            }
        }
        if self.settings.window_opacity != old_opacity || self.settings.window_blur != old_blur {
            apply_window_look(&self.settings, window, cx);
        }
        if font_changed {
            let appearance = terminal_config(&self.settings.font).appearance().clone();
            for b in self.panes.blocks() {
                if let Some(term) = self.panes.terminal(&b) {
                    term.update(cx, |t, cx| t.set_appearance(appearance.clone(), cx));
                }
            }
        }
        let pinned = self.machines.first().is_some_and(|m| m.spec.key == "cli");
        if !pinned && let Some(local) = self.machines.iter().find(|m| m.spec.local).map(|m| m.spec.endpoint.clone()) {
            let (specs, _) = machine_specs(None, &self.settings, local);
            let all = self.with_hosts(specs);
            self.set_machines(all, window, cx);
        } else {
            self.sync_hosts(window, cx);
        }
        cx.refresh_windows();
        Ok(())
    }

    /// `base` with each server's shown Rex hosts after it (from the hosts it last listed).
    fn with_hosts(&self, base: Vec<MachineSpec>) -> Vec<MachineSpec> {
        let known: Vec<String> = self.machines.iter().filter(|m| m.spec.parent.is_none()).filter_map(|m| m.host_id.clone()).collect();
        machines_with_hosts(base, |k| self.machine(k).map(|m| m.hosts.clone()).unwrap_or_default(), &self.settings.shown_hosts, known)
    }

    /// Brings the Rex host machines in line with what the servers list and the settings show.
    fn sync_hosts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let base: Vec<MachineSpec> = self.machines.iter().filter(|m| m.spec.parent.is_none()).map(|m| m.spec.clone()).collect();
        let all = self.with_hosts(base);
        let same = all.len() == self.machines.len() && all.iter().zip(&self.machines).all(|(a, m)| a.key == m.spec.key && a.address == m.spec.address);
        if !same {
            self.set_machines(all, window, cx);
        }
    }

    /// Follows a new machine list: connects the new ones, drops the removed ones (showing
    /// another session when the shown one goes), reconnects one whose address changed.
    fn set_machines(&mut self, specs: Vec<MachineSpec>, window: &mut Window, cx: &mut Context<Self>) {
        let same = |a: &MachineSpec, b: &MachineSpec| format!("{:?}", a.endpoint) == format!("{:?}", b.endpoint);
        let gone_shown = self.shown.as_ref().is_some_and(|k| !specs.iter().any(|s| &s.key == k && self.machine(k).is_some_and(|m| same(&m.spec, s))));
        if gone_shown {
            self.leave(window, cx);
            self.shown = None;
            self.tabs.update(cx, |tabs, cx| {
                for id in tabs.tabs().iter().map(|t| t.id().to_string()).collect::<Vec<_>>() {
                    tabs.remove(id, cx);
                }
            });
        }
        let mut old: Vec<Machine> = std::mem::take(&mut self.machines);
        let mut reconnect = Vec::new();
        for spec in specs {
            match old.iter().position(|m| m.spec.key == spec.key) {
                Some(i) if same(&old[i].spec, &spec) => {
                    let mut m = old.remove(i);
                    m.spec.name = spec.name;
                    self.machines.push(m);
                }
                _ => {
                    reconnect.push(spec.key.clone());
                    self.machines.push(Machine::new(spec));
                }
            }
        }
        for m in old {
            if let Some(c) = m.control {
                c.close();
            }
        }
        for k in reconnect {
            self.connect_machine(k, window, cx);
        }
        if self.shown.is_none() {
            // Keep a start target still waiting for its machine (a restore, a -S session).
            if self.start.is_none() {
                self.start = Some(Start { machine: None, session: None, strict: false });
            }
            if let Some(k) = self.machines.iter().find(|m| m.conn == ConnState::Connected).map(|m| m.spec.key.clone()) {
                self.maybe_start(&k, window, cx);
            }
            self.save_state(window, cx);
        }
    }

    fn render_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let this = cx.weak_entity();
        match &self.modal {
            Modal::None | Modal::Search { .. } => None,
            Modal::Switcher { input, selected, .. } => Some(self.render_switcher(input, *selected, cx)),
            Modal::Palette => Some({
                let p = crate::style::palette();
                let highlighted = self.palette.read(cx).highlighted();
                let can_change = highlighted.is_some_and(|k| self.palette_entries.iter().any(|e| e.key == k.as_ref() && e.action_id.is_some()));
                let (change_keys, run_keys) = if cfg!(target_os = "macos") { ("⌘↩", "↩") } else { ("Ctrl-Enter", "Enter") };
                let crumb = self.palette_level.map(|sub| {
                    div()
                        .id("palette-back")
                        .flex()
                        .items_center()
                        .gap_1()
                        .px_3()
                        .pt_2()
                        .text_xs()
                        .text_color(rgb(p.muted))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.palette_level = None;
                            this.palette_query_empty = true;
                            this.rebuild_palette(cx);
                        }))
                        .child(gpui_component::Icon::new(IconName::ChevronLeft).size(px(12.)))
                        .child(sub.label())
                });
                let footer = div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_4()
                    .px_3()
                    .py_2()
                    .border_t_1()
                    .border_color(rgb(p.line))
                    .text_xs()
                    .text_color(rgb(p.muted))
                    .child(div().flex().items_center().gap_1p5().when(!can_change, |d| d.opacity(0.4)).child(t("Change shortcut", "修改快捷键")).child(crate::style::kbd_chips(change_keys)))
                    .child(div().flex().items_center().gap_1p5().child(t("Run", "执行")).child(crate::style::kbd_chips(run_keys)));
                let focus = self.palette.read(cx).focus_handle(cx);
                Dialog::new("palette")
                    .open(true)
                    .show_close_button(false)
                    .top(px(80.))
                    .w(px(640.))
                    .p_0()
                    .overflow_hidden()
                    .track_focus(&focus)
                    .children(crumb)
                    .child(CommandList::new("palette-list", &self.palette).bordered(false).w_full().max_w_full().h(px(400.)).empty(t("Nothing matches.", "没有匹配项。")))
                    .child(footer)
                    .on_open_change(move |open, window, cx| {
                        if !open {
                            let _ = this.update(cx, |this, cx| {
                                if matches!(this.modal, Modal::Palette) {
                                    this.modal = Modal::None;
                                    this.focus_terminal(window, cx);
                                    cx.notify();
                                }
                            });
                        }
                    })
                    .into_any_element()
            }),
            Modal::Settings { view, .. } => Some(
                // A window-like sheet over a dimmed backdrop; a click outside closes it.
                div()
                    .id("settings-backdrop")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .bg(gpui_kit::hsla(0., 0., 0., 0.45))
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        let _ = this.update(cx, |this, cx| this.close_settings(window, cx));
                    })
                    .child(
                        div()
                            .id("settings-sheet")
                            .w(relative(0.92))
                            .max_w(px(1100.))
                            .h(relative(0.9))
                            .max_h(px(820.))
                            .rounded_xl()
                            .overflow_hidden()
                            .border_1()
                            .border_color(rgb(crate::style::palette().line))
                            .shadow_2xl()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(view.clone()),
                    )
                    .into_any_element(),
            ),
            Modal::ServerInfo { machine, rows, message } => {
                let name = self.machine(machine).map(|m| m.spec.name.clone()).unwrap_or_default();
                let mut body = div().flex().flex_col().gap_1().min_w(px(520.));
                match rows {
                    None => body = body.child(div().text_sm().text_color(rgb(crate::theme::ui().muted)).child(t("Loading…", "正在读取…"))),
                    Some(rows) => {
                        for (label, value) in rows {
                            body = body.child(
                                div()
                                    .flex()
                                    .gap_2()
                                    .text_sm()
                                    .child(div().w(px(100.)).text_color(rgb(crate::theme::ui().muted)).child(label.clone()))
                                    .child(div().flex_1().child(value.clone())),
                            );
                        }
                    }
                }
                if let Some(m) = message {
                    body = body.child(div().pt_2().text_sm().child(m.clone()));
                }
                let connected = self.machine(machine).is_some_and(|m| m.control.is_some() && m.conn == ConnState::Connected);
                let (k1, k2) = (machine.clone(), machine.clone());
                let mut footer = div().flex().gap_2();
                if connected {
                    footer = footer
                        .child(Button::new("info-refresh").outline().label(t("Refresh", "刷新")).on_click(cx.listener(move |this, _, window, cx| this.load_server_info(k1.clone(), window, cx))))
                        .child(Button::new("info-reload").outline().label(t("Reload config", "重新加载配置")).on_click(cx.listener(move |this, _, window, cx| this.reload_config(k2.clone(), window, cx))));
                }
                footer = footer.child(Button::new("info-close").primary().label(t("Close", "关闭")).on_click(cx.listener(|this, _, window, cx| {
                    this.modal = Modal::None;
                    this.focus_terminal(window, cx);
                    cx.notify();
                })));
                Some(
                    Dialog::new("server-info")
                        .open(true)
                        .title(format!("{} — {name}", t("Rex server", "Rex 服务端")))
                        .w(px(600.))
                        .on_open_change(move |open, window, cx| {
                            if !open {
                                let _ = this.update(cx, |this, cx| {
                                    if matches!(this.modal, Modal::ServerInfo { .. }) {
                                        this.modal = Modal::None;
                                        this.focus_terminal(window, cx);
                                        cx.notify();
                                    }
                                });
                            }
                        })
                        .footer(footer)
                        .child(body)
                        .into_any_element(),
                )
            }
            Modal::Transfer { req, folder, target } => {
                let upload = req.direction == XferDirection::Upload;
                let names: Vec<String> = req.sources.iter().map(|s| s.trim_end_matches('/').rsplit('/').next().unwrap_or(s).to_string()).collect();
                let mut body = div().flex().flex_col().gap_2().min_w(px(520.)).text_sm();
                body = body.child(div().text_color(rgb(crate::theme::ui().muted)).child(format!(
                    "{} {}: {}",
                    names.len(),
                    t("item(s)", "项"),
                    crate::preview::unsaved_summary(&names)
                )));
                if upload {
                    let mut row = div().flex().flex_wrap().gap_1().items_center().child(div().w(px(90.)).child(t("To machine", "目标机器")));
                    for (key, name) in self.upload_targets(cx) {
                        let k = key.clone();
                        let b = Button::new(SharedString::from(format!("xfer-target-{key}")))
                            .size(ButtonSize::Xs)
                            .label(name)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Modal::Transfer { target, .. } = &mut this.modal {
                                    *target = Some(k.clone());
                                }
                                cx.notify();
                            }));
                        row = row.child(if target.as_deref() == Some(key.as_str()) { b.primary() } else { b.outline() });
                    }
                    body = body.child(row);
                }
                let label = if upload { t("Folder there", "目标目录") } else { t("Save to", "保存到") };
                let mut folder_row = div().flex().items_center().gap_1().child(div().w(px(90.)).child(label)).child(
                    // Enter starts it, rather than only closing the dialog.
                    div()
                        .flex_1()
                        .on_action(cx.listener(|this, _: &gpui_kit::base::actions::Confirm, window, cx| {
                            if !matches!(&this.modal, Modal::Transfer { req, target: None, .. } if req.direction == XferDirection::Upload) {
                                this.start_transfer(window, cx);
                            }
                        }))
                        .child(Input::new(folder)),
                );
                if !upload {
                    folder_row = folder_row.child(Button::new("xfer-browse").outline().size(ButtonSize::Xs).label(t("Browse…", "浏览…")).on_click(cx.listener(|this, _, window, cx| {
                        let picked = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: None });
                        this.tasks.push(cx.spawn_in(window, async move |this, cx| {
                            if let Ok(Ok(Some(mut paths))) = picked.await
                                && let Some(p) = paths.pop()
                            {
                                let _ = this.update_in(cx, |this, window, cx| {
                                    if let Modal::Transfer { folder, .. } = &this.modal {
                                        let f = folder.clone();
                                        f.update(cx, |i, cx| i.set_value(p.to_string_lossy().into_owned(), window, cx));
                                    }
                                });
                            }
                        }));
                    })));
                }
                body = body.child(folder_row);
                let footer = div()
                    .flex()
                    .gap_2()
                    .child(Button::new("xfer-cancel").outline().label(t("Cancel", "取消")).on_click(cx.listener(|this, _, window, cx| {
                        this.modal = Modal::None;
                        this.focus_terminal(window, cx);
                        cx.notify();
                    })))
                    .child(
                        Button::new("xfer-start")
                            .primary()
                            .label(if upload { t("Upload", "上传") } else { t("Download", "下载") })
                            .disabled(upload && target.is_none())
                            .on_click(cx.listener(|this, _, window, cx| this.start_transfer(window, cx))),
                    );
                Some(
                    Dialog::new("transfer")
                        .open(true)
                        .title(if upload { t("Upload", "上传") } else { t("Download", "下载") })
                        .w(px(620.))
                        .on_open_change(move |open, window, cx| {
                            if !open {
                                let _ = this.update(cx, |this, cx| {
                                    if matches!(this.modal, Modal::Transfer { .. }) {
                                        this.modal = Modal::None;
                                        this.focus_terminal(window, cx);
                                        cx.notify();
                                    }
                                });
                            }
                        })
                        .footer(footer)
                        .child(body)
                        .into_any_element(),
                )
            }
            Modal::Relocate { req, picker, target } => {
                let moving = req.direction == XferDirection::Move;
                let names: Vec<String> = req.sources.iter().map(|s| files::relocate::base_name(s).to_string()).collect();
                let muted = rgb(crate::theme::ui().muted);
                let mut machines = div().flex().flex_wrap().gap_1().items_center().child(div().w(px(90.)).child(t("To machine", "目标机器")));
                for (key, name) in self.upload_targets(cx) {
                    let k = key.clone();
                    let b = Button::new(SharedString::from(format!("move-target-{key}"))).size(ButtonSize::Xs).label(name).on_click(cx.listener(move |this, _, window, cx| {
                        let mut dir = None;
                        if let Modal::Relocate { target, req, .. } = &mut this.modal {
                            if target.as_deref() == Some(k.as_str()) {
                                return;
                            }
                            *target = Some(k.clone());
                            if req.src_machine == k {
                                dir = files::parent(&req.sources[0]);
                            }
                        }
                        this.load_picker(dir, window, cx);
                        cx.notify();
                    }));
                    machines = machines.child(if target.as_deref() == Some(key.as_str()) { b.primary() } else { b.outline() });
                }
                let body = div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .min_w(px(520.))
                    .text_sm()
                    .child(div().text_color(muted).child(format!("{} {}: {}", names.len(), t("item(s)", "项"), crate::preview::unsaved_summary(&names))))
                    .child(machines)
                    .child(picker.clone());
                let title = if moving { t("Move to", "移动到") } else { t("Copy to", "复制到") };
                let footer = div()
                    .flex()
                    .gap_2()
                    .child(Button::new("move-cancel").outline().label(t("Cancel", "取消")).on_click(cx.listener(|this, _, window, cx| {
                        this.modal = Modal::None;
                        this.focus_terminal(window, cx);
                        cx.notify();
                    })))
                    .child(
                        Button::new("move-start")
                            .primary()
                            .label(if moving { t("Move here", "移动到这里") } else { t("Copy here", "复制到这里") })
                            .disabled(target.is_none())
                            .on_click(cx.listener(|this, _, window, cx| this.start_transfer(window, cx))),
                    );
                Some(
                    Dialog::new("relocate")
                        .open(true)
                        .title(title)
                        .w(px(620.))
                        .on_open_change(move |open, window, cx| {
                            if !open {
                                let _ = this.update(cx, |this, cx| {
                                    if matches!(this.modal, Modal::Relocate { .. }) {
                                        this.modal = Modal::None;
                                        this.focus_terminal(window, cx);
                                        cx.notify();
                                    }
                                });
                            }
                        })
                        .footer(footer)
                        .child(body)
                        .into_any_element(),
                )
            }
            Modal::Rename { input, .. } => Some(
                Dialog::new("rename-session")
                    .open(true)
                    .title(t("Rename session", "重命名 session"))
                    .track_focus(&input.read(cx).focus_handle(cx))
                    .on_open_change(move |open, window, cx| {
                        if !open {
                            let _ = this.update(cx, |this, cx| this.finish_rename(false, window, cx));
                        }
                    })
                    .footer(
                        div()
                            .flex()
                            .gap_2()
                            .child(Button::new("rename-cancel").outline().label(t("Cancel", "取消")).on_click(cx.listener(|this, _, window, cx| this.finish_rename(false, window, cx))))
                            .child(
                                Button::new("rename-ok")
                                    .primary()
                                    .label(t("Rename", "重命名"))
                                    .on_click(cx.listener(|this, _, window, cx| this.finish_rename(true, window, cx))),
                            ),
                    )
                    .child(Input::new(input))
                    .into_any_element(),
            ),
        }
    }

    // ---- drawing ----------------------------------------------------------------------

    /// Alt-1…9 (or as set) for the sessions in sidebar order.
    fn session_hints(&self) -> std::collections::HashMap<(String, String), String> {
        let ids: Vec<(&str, Vec<&str>)> = self.machines.iter().map(|m| (m.spec.key.as_str(), m.model.sessions.iter().map(|s| s.id.as_str()).collect())).collect();
        let refs: Vec<(&str, &[&str])> = ids.iter().map(|(k, v)| (*k, v.as_slice())).collect();
        crate::palette::session_order(&refs)
            .into_iter()
            .take(9)
            .enumerate()
            .filter_map(|(i, key)| self.keymap.hint(Action::Session(i as u8 + 1)).map(|h| (key, h)))
            .collect()
    }

    /// The session list: machines that fold, their sessions indented under them.
    fn render_sidebar(&self, cx: &mut Context<Self>) -> ContextMenu {
        let p = crate::style::palette();
        let hints = self.session_hints();
        let mut list = div().id("sessions-list").size_full().overflow_y_scroll().flex().flex_col().gap_0p5().px_2().pb_2();
        for m in &self.machines {
            let key = m.spec.key.clone();
            let via = m
                .spec
                .parent
                .as_deref()
                .and_then(|p| self.machine(p))
                .filter(|p| !p.spec.local)
                .map(|p| format!(" ({} {})", t("via", "经"), p.spec.name))
                .unwrap_or_default();
            let (icon, tint) = if m.spec.local { (IconName::SquareTerminal, crate::theme::tile::TERMINAL) } else { (IconName::Globe, crate::theme::tile::HOSTS) };
            let dot = match (&m.conn, m.unresponsive) {
                (ConnState::Connected, false) => p.success,
                (ConnState::Failed(_), _) => p.error,
                _ => p.warning,
            };
            let folded = self.folded.contains(&key);
            let shown = self.shown.as_deref() == Some(key.as_str());
            let group = SharedString::from(format!("machine-row-{key}"));
            let k = key.clone();
            let mut header = div()
                .id(group.clone())
                .group(group.clone())
                .relative()
                .mt_2()
                .h(px(28.))
                .pl_1()
                .pr_1()
                .flex()
                .flex_none()
                .items_center()
                .gap_2()
                .rounded_md()
                .cursor_pointer()
                .hover(move |s| s.bg(rgb(p.hover_bg)))
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                // Folded with the session on screen inside: the heading stands for it.
                .text_color(rgb(if folded && shown && m.model.current.is_some() { p.accent } else { p.muted }))
                .on_click(cx.listener(move |this, _, window, cx| {
                    crate::sidebar::toggle(&mut this.folded, &k);
                    this.save_state(window, cx);
                    cx.notify();
                }))
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap_1()
                        .child(gpui_component::Icon::new(if folded { IconName::ChevronRight } else { IconName::ChevronDown }).size(px(12.)))
                        .child(crate::style::tile(icon, tint, 16.)),
                )
                .child(div().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().child(format!("{}{via}", m.spec.name)))
                .child(div().flex_none().size(px(6.)).rounded_full().bg(rgb(dot)))
                .child(div().flex_1())
                .when(folded && !m.model.sessions.is_empty(), |d| {
                    d.child(div().flex_none().text_xs().font_weight(FontWeight::NORMAL).group_hover(group.clone(), |s| s.invisible()).child(m.model.sessions.len().to_string()))
                });
            if m.conn == ConnState::Connected {
                let (k, k2) = (key.clone(), key.clone());
                header = header
                    // Over the heading's end while the pointer is on it, taking no room otherwise.
                    .child(
                        div().absolute().right(px(30.)).rounded_md().bg(rgb(p.hover_bg)).invisible().group_hover(group, |s| s.visible()).child(
                            Button::new(SharedString::from(format!("info-{key}")))
                                .ghost()
                                .size(ButtonSize::Xs)
                                .icon(IconName::Info)
                                .tooltip(t("Server info", "服务端信息"))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.open_server_info(k.clone(), window, cx);
                                })),
                        ),
                    )
                    .child(
                        Button::new(SharedString::from(format!("new-session-{key}")))
                            .ghost()
                            .size(ButtonSize::Xs)
                            .icon(IconName::Plus)
                            .tooltip(format!("{} {}", t("New session on", "新建 session:"), m.spec.name))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                // What is made here is to be seen here.
                                this.folded.remove(&k2);
                                this.new_session(k2.clone(), window, cx);
                            })),
                    );
            }
            list = list.child(header);
            if let Some(s) = m.status() {
                let tip = SharedString::from(s.clone());
                let row = div().id(SharedString::from(format!("machine-status-{key}"))).tooltip(move |window, cx| gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx));
                list = list.child(row.pl(px(NAME_INDENT)).pr_2().pb_1().text_xs().text_color(rgb(p.muted)).overflow_hidden().text_ellipsis().whitespace_nowrap().child(s));
            }
            if let Some(b) = self.offer_button(m, "retry", cx) {
                list = list.child(div().pl(px(NAME_INDENT)).pb_1().child(b));
            }
            for s in m.model.sessions.iter().filter(|_| !folded) {
                if let Some(r) = self.renaming.as_ref().filter(|r| r.machine == key && r.session == s.id) {
                    list = list.child(
                        div().flex_none().h(px(30.)).pl(px(NAME_INDENT - 8.)).flex().items_center().child(Input::new(&r.input).cleanable(false).h(px(26.)).w_full()),
                    );
                    continue;
                }
                let (k, id) = (key.clone(), s.id.clone());
                let (rk, rid) = (key.clone(), s.id.clone());
                let selected = shown && m.model.current.as_deref() == Some(s.id.as_str());
                let group = SharedString::from(format!("session-row-{key}-{}", s.id));
                let status = match m.model.session_status(&s.id) {
                    Status::Idle => None,
                    Status::Working => Some(p.accent),
                    Status::Blocked => Some(p.warning),
                    Status::Error => Some(p.error),
                    Status::Done => Some(p.success),
                };
                let hint = hints.get(&(key.clone(), s.id.clone())).cloned();
                let mark = match crate::sidebar::mark(status, selected, p.selected_bg, p.selected_fg) {
                    crate::sidebar::Mark::Nothing => None,
                    crate::sidebar::Mark::Check => Some(gpui_component::Icon::new(IconName::Check).size(px(14.)).into_any_element()),
                    crate::sidebar::Mark::Dot(c) => Some(div().size(px(7.)).rounded_full().bg(rgb(c)).into_any_element()),
                };
                let mut row = crate::style::pill(selected)
                    .pl(px(NAME_INDENT - 24.))
                    .flex_none()
                    .id(SharedString::from(format!("session-{key}-{}", s.id)))
                    .group(group.clone())
                    .relative()
                    .h(px(30.))
                    .text_sm()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                        if ev.click_count() == 2 {
                            this.rename_in_list(k.clone(), id.clone(), window, cx);
                        } else if ev.click_count() < 2 {
                            this.open(k.clone(), id.clone(), window, cx);
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, _, _, _| this.menu_session = Some((rk.clone(), rid.clone()))),
                    )
                    // The mark sits under the machine's icon, the name under its name.
                    .child(div().flex_none().size(px(16.)).flex().items_center().justify_center().children(mark))
                    .child(div().flex_1().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().child(session_name(&s.id, &s.label)))
                    .children(hint.map(|h| div().flex_none().text_xs().opacity(0.6).group_hover(group.clone(), |s| s.invisible()).child(h)));
                if m.conn == ConnState::Connected {
                    let (k, id) = (key.clone(), s.id.clone());
                    row = row.child(
                        div().absolute().right(px(6.)).rounded_md().bg(rgb(if selected { p.selected_bg } else { p.hover_bg })).invisible().group_hover(group, |s| s.visible()).child(
                            Button::new(SharedString::from(format!("close-session-{key}-{}", s.id)))
                                .ghost()
                                .size(ButtonSize::Xs)
                                .icon(IconName::X)
                                .tooltip(t("Close session", "关闭 session"))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.close_session(k.clone(), id.clone(), window, cx);
                                })),
                        ),
                    );
                }
                list = list.child(row);
            }
        }
        let action = |id: &'static str, icon: IconName, label: &'static str, hint: Option<String>| {
            crate::style::pill(false)
                .id(id)
                .flex_none()
                .h(px(30.))
                .pl(px(NAME_INDENT - 24.))
                .text_sm()
                .cursor_pointer()
                .child(div().flex_none().size(px(16.)).flex().items_center().justify_center().child(gpui_component::Icon::new(icon).size(px(13.))))
                .child(div().flex_1().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().child(label))
                .children(hint.map(|h| div().flex_none().text_xs().opacity(0.6).child(h)))
        };
        list = list.child(div().flex_none().h(px(1.)).mx_1().my_2().bg(rgb(p.hairline)));
        if let Some(k) = self.shown_machine().filter(|m| m.conn == ConnState::Connected).map(|m| m.spec.key.clone()) {
            list = list.child(
                action("sidebar-new-session", IconName::Plus, t("New session", "新建 session"), self.keymap.hint(Action::NewSession)).on_click(cx.listener(move |this, _, window, cx| {
                    this.folded.remove(&k);
                    this.new_session(k.clone(), window, cx);
                })),
            );
        }
        list = list.child(action("sidebar-add-host", IconName::Globe, t("Add Remote Host…", "添加远程主机…"), None).on_click(cx.listener(|this, _, window, cx| this.add_remote_host(window, cx))));
        let this = cx.weak_entity();
        ContextMenu::new("session-menu", &self.session_menu)
            .size_full()
            .items(move |_, cx| this.update(cx, |this, cx| this.session_menu_items(cx)).unwrap_or_default())
            .child(list)
    }

    /// The top of the window: window buttons (when the app draws its own decorations), the
    /// session chip, the tabs (whose empty end moves the window) and the toolbar.
    fn render_top_bar(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let p = crate::style::palette();
        let b = crate::chrome::buttons(matches!(window.window_decorations(), Decorations::Client { .. }), cfg!(target_os = "macos"));
        div()
            .flex_none()
            .h(px(40.))
            .w_full()
            .flex()
            .items_center()
            .border_b_1()
            .border_color(rgb(p.hairline))
            .when(b.leading_inset > 0.0 && !window.is_fullscreen(), |d| d.pl(px(b.leading_inset)))
            .when(b.draw, |d| d.child(self.render_window_buttons(cx)))
            .child(self.render_session_chip(cx))
            // The tabs start here.
            .child(div().flex_none().ml_2().w(px(1.)).h(px(18.)).bg(rgb(p.hairline)))
            .child(div().flex_1().min_w_0().h_full().overflow_hidden().child(Tabs::new("tabs", &self.tabs).bg(gpui_kit::hsla(0., 0., 0., 0.)).pill(true).renamable(true).confirm_close(true).addable(true).window_drag(b.draw || cfg!(target_os = "macos"))))
            .child(self.render_toolbar(cx))
    }

    /// Close, minimize and zoom, drawn by the app; their glyphs show while the pointer is over them.
    fn render_window_buttons(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        use crate::theme::window_button as wb;
        let button = |id: &'static str, color: u32, icon: IconName| {
            div()
                .id(id)
                .size(px(12.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgb(color))
                .cursor_pointer()
                .text_color(rgb(color))
                .group_hover("window-buttons", |s| s.text_color(rgb(wb::GLYPH)))
                // The press is the button's, not the start of a window drag.
                .on_mouse_down(MouseButton::Left, |_, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                })
                .child(gpui_component::Icon::new(icon).size(px(8.)))
        };
        div()
            .id("window-buttons")
            .group("window-buttons")
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.))
            .pl(px(14.))
            .pr(px(6.))
            .h_full()
            .child(button("wb-close", wb::CLOSE, IconName::Close).on_click(cx.listener(|this, _, window, cx| {
                if this.request_close(window, cx) {
                    window.remove_window();
                }
            })))
            .child(button("wb-minimize", wb::MINIMIZE, IconName::Minus).on_click(|_, window, _| window.minimize_window()))
            .child(button("wb-zoom", wb::ZOOM, IconName::Plus).on_click(|_, window, _| window.zoom_window()))
    }

    /// Buttons for what otherwise only has a shortcut, at the right of the tab strip.
    fn render_toolbar(&self, cx: &mut Context<Self>) -> Div {
        let tip = |label: &str, a: Action| match self.keymap.hint(a) {
            Some(h) => format!("{label} ({h})"),
            None => label.to_string(),
        };
        let tool = |id: &'static str, icon: IconName, tip: String, cmd: Command, on: bool, cx: &mut Context<Self>| {
            let b = Button::new(id).ghost().size(ButtonSize::Xs).icon(icon).tooltip(tip).on_click(cx.listener(move |this, _, window, cx| this.run(cmd, window, cx)));
            if on { b.selected(true) } else { b }
        };
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap_0p5()
            .px_2()
            .child(tool("tb-search", IconName::Search, tip(t("Search scrollback", "搜索回滚内容"), Action::Search), Command::Search, false, cx))
            .child(tool("tb-palette", IconName::Command, tip(t("Command palette", "命令面板"), Action::Palette), Command::Palette, false, cx))
            .child(tool("tb-settings", IconName::Settings, tip(t("Settings", "设置"), Action::Settings), Command::Settings, false, cx))
    }

    fn pane_cell(&self, p: &rex_client::layout::Pane, cx: &mut Context<Self>) -> Div {
        let r = p.rect;
        let focused = self.focused_block.as_deref() == Some(p.block_id.as_str());
        let bid = p.block_id.clone();
        let st = crate::style::palette();
        let titled = !p.floating && crate::panes::pane_titles_shown(self.layout.panes.iter().filter(|p| !p.floating).count());
        let cell = div()
            .absolute()
            .left(relative(r.x))
            .top(relative(r.y))
            .w(relative(r.w))
            .h(relative(r.h))
            .p(px(1.))
            .flex()
            .flex_col()
            .rounded_md()
            .overflow_hidden()
            .border_1()
            .border_color(if focused && titled { rgb(st.ring) } else if p.floating { rgb(st.line) } else { gpui_kit::transparent_black().into() })
            .when(p.floating, |d| d.bg(rgb(crate::theme::ui().elevated)).occlude())
            // Capture phase: a program that takes the mouse stops the click in the terminal.
            .capture_any_mouse_down(cx.listener(move |this, _, _, _| {
                if this.focused_block.as_deref() != Some(bid.as_str())
                    && let Some(sid) = this.sid()
                {
                    this.send("session.focus_block", json!({"session_id": sid, "block_id": bid}));
                }
            }));
        let cell = if titled {
            let caption = self
                .shown_machine()
                .and_then(|m| m.model.captions.get(&p.block_id).and_then(|c| c.text(m.model.home.as_deref())))
                .unwrap_or_else(|| p.label.clone());
            cell.child(
                div()
                    .flex_none()
                    .h(px(PANE_TITLE_H))
                    .px_2()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .text_color(rgb(if focused { st.accent } else { st.muted }))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(caption),
            )
        } else {
            cell
        };
        match (p.terminal, self.panes.terminal(&p.block_id)) {
            (true, Some(term)) => {
                let mut c = cell.child(div().flex_1().min_h_0().relative().child(Terminal::new(SharedString::from(format!("t-{}", p.block_id)), term).bg(gpui_kit::hsla(0., 0., 0., 0.))));
                if let Some(bar) = self.search_bar(&p.block_id, cx) {
                    c = c.child(bar);
                }
                if let Some(text) = self.panes.status(&p.block_id).text() {
                    c = c.child(
                        div()
                            .absolute()
                            .bottom_0()
                            .left_0()
                            .right_0()
                            .px_2()
                            .flex()
                            .items_center()
                            .gap_2()
                            .bg(rgb(crate::theme::ui().elevated))
                            .text_sm()
                            .text_color(rgb(crate::theme::ui().text))
                            .child(text)
                            .children(self.pane_retry(&p.block_id, cx)),
                    );
                }
                c
            }
            (true, None) => cell.child(
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .items_center()
                    .justify_center()
                    .text_color(rgb(crate::theme::ui().muted))
                    .child(self.panes.status(&p.block_id).text().unwrap_or_default())
                    .children(self.pane_retry(&p.block_id, cx)),
            ),
            (false, _) => cell.child(
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(rgb(crate::theme::ui().muted))
                    .child(format!("{} {}", p.label, t("(not a terminal)", "(不是终端)"))),
            ),
        }
    }

    /// A button to try a pane's stream again, for a pane that gave up or is waiting.
    fn pane_retry(&self, block_id: &str, cx: &mut Context<Self>) -> Option<Button> {
        if !matches!(self.panes.status(block_id), PaneStatus::Failed(_) | PaneStatus::Reconnecting) {
            return None;
        }
        let b = block_id.to_string();
        Some(Button::new(SharedString::from(format!("pane-retry-{block_id}"))).ghost().size(ButtonSize::Xs).label(t("Retry", "重试")).on_click(cx.listener(
            move |this, _, window, cx| {
                // The way to the server is down: hurry that first; the panes follow it.
                let down = this.shown_machine().filter(|m| m.conn != ConnState::Connected).map(|m| m.spec.key.clone());
                if let Some(k) = down {
                    this.reconnect_machine(k, window, cx);
                } else if let Some(e) = this.panes.entries.get_mut(&b) {
                    e.status = PaneStatus::Reconnecting;
                    e.recovering = false;
                    e.tasks.clear();
                    this.start_pane(b.clone(), true, window, cx);
                }
                cx.notify();
            },
        )))
    }

    /// Over the terminals while the shown machine's connection is down: says so, with a button.
    fn connection_banner(&self, cx: &mut Context<Self>) -> Option<Div> {
        let m = self.shown_machine()?;
        let text = match &m.conn {
            ConnState::Connected => return None,
            _ if matches!(m.offer(), Offer::Start | Offer::Starting) => m.status()?,
            ConnState::Reconnecting => t("Connection lost. Reconnecting…", "连接已断开,正在重连…").to_string(),
            other => other.text()?,
        };
        let button = self.offer_button(m, "banner", cx);
        let ui = crate::theme::ui();
        Some(
            div()
                .absolute()
                .top_2()
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .px_3()
                        .py_1()
                        .rounded_xl()
                        .border_1()
                        .border_color(rgb(crate::style::palette().line))
                        .bg(rgb(ui.elevated))
                        .text_sm()
                        .text_color(rgb(ui.text))
                        .shadow_lg()
                        .max_w(px(720.))
                        .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(format!("{} — {text}", m.spec.name)))
                        .children(button.map(|b| b.flex_none().primary())),
                ),
        )
    }

    fn render_panes(&self, cx: &mut Context<Self>) -> Div {
        let area = self.area.clone();
        let mut root = div()
            .flex_1()
            .min_h_0()
            .relative()
            .child(canvas(move |bounds, _, _| area.set(bounds), |_, _, _, _| {}).absolute().size_full());
        for p in self.layout.panes.iter().filter(|p| !p.floating) {
            root = root.child(self.pane_cell(p, cx));
        }
        for s in &self.layout.separators {
            let dragging = self.drag.as_ref().filter(|(b, a, d, _)| *b == s.before_block && *a == s.after_block && *d == s.direction);
            let at = dragging.map_or(s.ratio, |(_, _, _, r)| *r);
            let hit = match s.direction {
                Direction::Horizontal => div()
                    .absolute()
                    .left(relative(s.rect.x + s.rect.w * at))
                    .ml(px(-3.))
                    .top(relative(s.rect.y))
                    .w(px(6.))
                    .h(relative(s.rect.h))
                    .cursor(CursorStyle::ResizeLeftRight),
                Direction::Vertical => div()
                    .absolute()
                    .top(relative(s.rect.y + s.rect.h * at))
                    .mt(px(-3.))
                    .left(relative(s.rect.x))
                    .h(px(6.))
                    .w(relative(s.rect.w))
                    .cursor(CursorStyle::ResizeUpDown),
            };
            let key = (s.before_block.clone(), s.after_block.clone(), s.direction, s.ratio);
            let hit = hit.when(dragging.is_some(), |d| d.bg(rgb(crate::theme::ui().accent))).on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.drag = Some(key.clone());
                    cx.stop_propagation();
                    cx.notify();
                }),
            );
            root = root.child(hit);
        }
        for p in self.layout.panes.iter().filter(|p| p.floating) {
            root = root.child(self.pane_cell(p, cx));
        }
        if let Some(b) = self.connection_banner(cx) {
            root = root.child(b);
        }
        root
    }

    /// While a border is dragged: a layer over the whole window that follows the pointer and
    /// ends the drag wherever the button is released.
    fn drag_overlay(&self, cx: &mut Context<Self>) -> Option<Div> {
        let (_, _, direction, _) = self.drag.as_ref()?;
        let cursor = if *direction == Direction::Horizontal { CursorStyle::ResizeLeftRight } else { CursorStyle::ResizeUpDown };
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .cursor(cursor)
                .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                    let b = this.area.get();
                    if b.size.width <= px(0.) || b.size.height <= px(0.) {
                        return;
                    }
                    let fx = (ev.position.x - b.origin.x) / b.size.width;
                    let fy = (ev.position.y - b.origin.y) / b.size.height;
                    let Some((before, after, dir, _)) = this.drag.clone() else { return };
                    if let Some(s) = this.layout.separators.iter().find(|s| s.before_block == before && s.after_block == after && s.direction == dir) {
                        this.drag = Some((before, after, dir, s.ratio_at(fx, fy)));
                        cx.notify();
                    }
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        let Some((before, after, dir, ratio)) = this.drag.take() else { return };
                        let still = this.layout.separators.iter().any(|s| s.before_block == before && s.after_block == after && s.direction == dir);
                        if still && let Some(sid) = this.sid() {
                            let direction = if dir == Direction::Horizontal { "horizontal" } else { "vertical" };
                            this.send(
                                "session.resize_pane",
                                json!({"session_id": sid, "direction": direction, "before_block_id": before, "after_block_id": after, "ratio": ratio}),
                            );
                        }
                        cx.notify();
                    }),
                ),
        )
    }
}

impl Workspace {
    fn panel_name(p: Panel) -> &'static str {
        match p {
            Panel::Sessions => t("Sessions", "会话列表"),
            Panel::Files => t("Files", "文件栏"),
            Panel::Preview => t("Preview", "预览"),
            Panel::Transfers => t("Transfers", "传输列表"),
        }
    }

    fn panel_tint(p: Panel) -> u32 {
        match p {
            Panel::Sessions => crate::theme::tile::TERMINAL,
            Panel::Files => crate::theme::tile::FILES,
            Panel::Preview => crate::theme::tile::PREVIEW,
            Panel::Transfers => crate::theme::tile::TRANSFERS,
        }
    }

    fn panel_icon(p: Panel) -> IconName {
        match p {
            Panel::Sessions => IconName::SquareTerminal,
            Panel::Files => IconName::FolderTree,
            Panel::Preview => IconName::FileText,
            Panel::Transfers => IconName::ArrowUpDown,
        }
    }

    fn toggle_panel(&mut self, p: Panel, window: &mut Window, cx: &mut Context<Self>) {
        self.docks.toggle(p);
        if self.docks.is_open(p) {
            self.panel_opened(p, window, cx);
        }
        self.save_state(window, cx);
        cx.notify();
    }

    /// A panel that was hidden shows: the file panel catches up with the focused terminal.
    fn panel_opened(&mut self, p: Panel, window: &mut Window, cx: &mut Context<Self>) {
        if p == Panel::Files {
            self.last_follow = None;
            self.refresh_file_machines(cx);
            self.follow(window, cx);
        }
    }

    /// The preview shows when a file is opened in it and hides with its last tab.
    fn sync_preview_dock(&mut self, cx: &mut Context<Self>) {
        let n = self.preview.read(cx).tab_count();
        if n > self.preview_tabs {
            self.docks.set_open(Panel::Preview, true);
        } else if n == 0 && self.preview_tabs > 0 {
            self.docks.set_open(Panel::Preview, false);
        }
        self.preview_tabs = n;
    }

    fn panel_view(&self, p: Panel, cx: &mut Context<Self>) -> AnyElement {
        match p {
            Panel::Sessions => div().size_full().overflow_hidden().child(self.render_sidebar(cx)).into_any_element(),
            Panel::Files => self.files.clone().into_any_element(),
            Panel::Preview if self.preview.read(cx).is_empty() => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(rgb(crate::theme::ui().muted))
                .child(t("Open a file from the file panel to preview it here.", "在文件栏里打开文件,会在这里预览。"))
                .into_any_element(),
            Panel::Preview => self.preview.clone().into_any_element(),
            Panel::Transfers => self.render_transfers(cx).into_any_element(),
        }
    }

    /// Where the app sits in the window, for reading pointer positions.
    fn frame(&self, window: &Window) -> Frame {
        let v = window.viewport_size();
        Frame::from_insets((f32::from(v.width), f32::from(v.height)), self.frame_insets.get())
    }

    /// A panel's thin title bar: its name, a button that hides it, and the grip to drag it by.
    fn panel_title(&self, p: Panel, cx: &mut Context<Self>) -> Stateful<Div> {
        let ui = crate::theme::ui();
        div()
            .id(SharedString::from(format!("dock-title-{p:?}")))
            .flex_none()
            .h(px(crate::dock::TITLE_H))
            .px_2()
            .flex()
            .items_center()
            .gap_1p5()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(ui.muted))
            .cursor_grab()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                    let at = this.frame(window).local(f32::from(e.position.x), f32::from(e.position.y));
                    this.dock_drag = Some(DockDrag::Move { panel: p, from: at, at, moved: false, from_bar: false });
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .child(crate::style::tile(Self::panel_icon(p), Self::panel_tint(p), 16.))
            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().child(Self::panel_name(p)))
            .child(
                div()
                    // The button is no grip.
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        Button::new(SharedString::from(format!("dock-hide-{p:?}")))
                            .ghost()
                            .size(ButtonSize::Xs)
                            .icon(IconName::Minus)
                            .tooltip(t("Hide", "收起"))
                            .on_click(cx.listener(move |this, _, window, cx| this.toggle_panel(p, window, cx))),
                    ),
            )
    }

    /// The open panels of one side: stacked (left, right) or side by side (bottom), each under
    /// its title bar, with dividers between them and a handle on the dock's inner edge.
    fn render_dock(&self, side: Side, lay: &Layout, cx: &mut Context<Self>) -> Option<Div> {
        let shown: Vec<(Panel, Rect)> = lay.panels.iter().filter(|x| x.1 == side).map(|x| (x.0, x.2)).collect();
        if shown.is_empty() {
            return None;
        }
        let vertical = side != Side::Bottom;
        let pal = crate::style::palette();
        let mut dock = div().relative().flex_none().flex();
        dock = match side {
            Side::Left => dock.flex_col().h_full().w(px(lay.left)).border_r_1().border_color(rgb(pal.hairline)),
            Side::Right => dock.flex_col().h_full().w(px(lay.right)).border_l_1().border_color(rgb(pal.hairline)),
            Side::Bottom => dock.w_full().h(px(lay.bottom)).border_t_1().border_color(rgb(pal.hairline)),
        };
        // Along the dock: where it starts and how long it is, for the dividers.
        let (origin, length) = if vertical { (0.0, lay.body_h) } else { (lay.left, (lay.w - lay.left - lay.right).max(1.0)) };
        let last = shown.len() - 1;
        for (i, (p, r)) in shown.iter().copied().enumerate() {
            let mut cell = div().relative().flex().flex_col().min_w_0().min_h_0().overflow_hidden();
            cell = match (vertical, i == last) {
                (_, true) => cell.flex_1(),
                (true, false) => cell.flex_none().h(px(r.h)),
                (false, false) => cell.flex_none().w(px(r.w)),
            };
            cell = match vertical {
                true => cell.w_full(),
                false => cell.h_full(),
            };
            if i > 0 {
                cell = if vertical { cell.border_t_1() } else { cell.border_l_1() }.border_color(rgb(pal.hairline));
            }
            cell = cell.child(self.panel_title(p, cx)).child(div().flex_1().min_h_0().w_full().overflow_hidden().child(self.panel_view(p, cx)));
            dock = dock.child(cell);
        }
        // The dividers go over the cells (which clip what reaches past them), in dock pixels.
        let (ox, oy) = match side {
            Side::Left => (0.0, 0.0),
            Side::Right => (lay.w - lay.right, 0.0),
            Side::Bottom => (lay.left, lay.body_h - lay.bottom),
        };
        for (i, g) in self.docks.dividers(lay, side) {
            let divider = div()
                .id(SharedString::from(format!("dock-split-{side:?}-{i}")))
                .absolute()
                .left(px(g.x - ox))
                .top(px(g.y - oy))
                .w(px(g.w))
                .h(px(g.h))
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.dock_drag = Some(DockDrag::Split(side, i, origin, length));
                        cx.stop_propagation();
                        cx.notify();
                    }),
                );
            dock = dock.child(if vertical { divider.cursor_row_resize() } else { divider.cursor_col_resize() });
        }
        let size = match side {
            Side::Left => lay.left,
            Side::Right => lay.right,
            Side::Bottom => lay.bottom,
        };
        let handle = div()
            .id(SharedString::from(format!("dock-handle-{side:?}")))
            .absolute()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    let at = if side == Side::Bottom { f32::from(e.position.y) } else { f32::from(e.position.x) };
                    this.dock_drag = Some(DockDrag::Edge(side, at, size));
                    cx.stop_propagation();
                    cx.notify();
                }),
            );
        let handle = match side {
            Side::Left => handle.top_0().bottom_0().right(px(-3.)).w(px(6.)).cursor_col_resize(),
            Side::Right => handle.top_0().bottom_0().left(px(-3.)).w(px(6.)).cursor_col_resize(),
            Side::Bottom => handle.left_0().right_0().top(px(-3.)).h(px(6.)).cursor_row_resize(),
        };
        Some(dock.child(handle))
    }

    /// The bottom bar: panel toggles at the edges their panels sit on, the status in the middle.
    /// A toggle is clicked to show or hide its panel, dragged to move it, right-clicked for a menu.
    fn render_status_bar(&self, status: Option<String>, cx: &mut Context<Self>) -> Div {
        let ui = crate::theme::ui();
        let toggle = |p: Panel, this: &Self, cx: &mut Context<Self>| {
            let open = this.docks.is_open(p);
            div()
                .id(SharedString::from(format!("dock-toggle-{p:?}")))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _, _, cx| {
                        this.dock_menu = if this.dock_menu == Some(p) { None } else { Some(p) };
                        cx.stop_propagation();
                        cx.notify();
                    }),
                )
                // The click itself is read by the drag layer (a release without a move).
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                        let at = this.frame(window).local(f32::from(e.position.x), f32::from(e.position.y));
                        this.dock_menu = None;
                        this.dock_drag = Some(DockDrag::Move { panel: p, from: at, at, moved: false, from_bar: true });
                        cx.stop_propagation();
                        cx.notify();
                    }),
                )
                // A quick tap can be let go before the drag layer is drawn.
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        if matches!(this.dock_drag, Some(DockDrag::Move { panel, moved: false, from_bar: true, .. }) if panel == p) {
                            this.finish_dock_drag(true, window, cx);
                        }
                    }),
                )
                .child(
                    Button::new(SharedString::from(format!("dock-btn-{p:?}")))
                        .ghost()
                        .size(ButtonSize::Xs)
                        .icon(Self::panel_icon(p))
                        .selected(open)
                        .tooltip(format!("{} — {}", Self::panel_name(p), t("drag to move, right-click for more", "拖动可移动位置,右键更多"))),
                )
        };
        let mut bar = div()
            .flex_none()
            .h(px(crate::dock::STATUS_H))
            .px_1()
            .flex()
            .items_center()
            .gap_0p5()
            .border_t_1()
            .border_color(rgb(crate::style::palette().hairline))
            .text_xs()
            .text_color(rgb(ui.muted));
        for p in self.docks.on(Side::Left) {
            bar = bar.child(toggle(p, self, cx));
        }
        bar = bar.child(
            div()
                .id("status-line")
                .flex_1()
                .min_w_0()
                .px_2()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .children(status)
                // A click puts the standing notices away.
                .on_click(cx.listener(|this, _, _, cx| {
                    this.notices.clear();
                    cx.notify();
                })),
        );
        let active = self.transfers.active();
        if active > 0 {
            bar = bar.child(div().px_2().text_color(rgb(ui.accent)).child(format!("↑↓ {active} {}", t("transferring", "个传输中"))));
        }
        for p in self.docks.on(Side::Bottom).into_iter().chain(self.docks.on(Side::Right)) {
            bar = bar.child(toggle(p, self, cx));
        }
        bar
    }

    /// Ends a drag: a moved panel lands where it was let go (or stays, off any target); a
    /// status bar button let go where it was pressed was a click.
    fn finish_dock_drag(&mut self, drop: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.dock_drag.take() else { return };
        if let (true, DockDrag::Move { panel, at, moved, from_bar, .. }) = (drop, drag) {
            if moved {
                let f = self.frame(window);
                let lay = self.docks.layout(f.w, f.h);
                if let Some(d) = self.docks.drop_at(&lay, panel, at.0, at.1) {
                    let was_open = self.docks.is_open(panel);
                    self.docks.place(panel, d);
                    if !was_open {
                        self.panel_opened(panel, window, cx);
                    }
                }
            } else if from_bar {
                self.toggle_panel(panel, window, cx);
            }
        }
        self.save_state(window, cx);
        cx.notify();
    }

    /// While a dock edge, a divider or a panel is dragged: a layer over the whole window that
    /// takes the pointer, so nothing under it swallows the move or the release. A moved panel
    /// shows where it would land.
    fn dock_drag_overlay(&self, window: &Window, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let drag = self.dock_drag?;
        let ui = crate::theme::ui();
        let mut layer = div()
            .id("dock-drag-layer")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, window, cx| {
                let Some(drag) = this.dock_drag else { return };
                // The button came up somewhere we didn't hear it (outside the window).
                if e.pressed_button != Some(MouseButton::Left) {
                    this.finish_dock_drag(false, window, cx);
                    return;
                }
                let (x, y) = (f32::from(e.position.x), f32::from(e.position.y));
                let (lx, ly) = this.frame(window).local(x, y);
                match drag {
                    DockDrag::Edge(side, start, size) => {
                        let next = match side {
                            Side::Left => size + (x - start),
                            Side::Right => size - (x - start),
                            Side::Bottom => size - (y - start),
                        };
                        this.docks.resize_side(side, next);
                    }
                    DockDrag::Split(side, i, origin, length) => {
                        let along = if side == Side::Bottom { lx } else { ly };
                        this.docks.set_split(side, i, (along - origin) / length);
                    }
                    DockDrag::Move { panel, from, moved, from_bar, .. } => {
                        let moved = moved || (lx - from.0).abs() + (ly - from.1).abs() > 4.0;
                        this.dock_drag = Some(DockDrag::Move { panel, from, at: (lx, ly), moved, from_bar });
                    }
                }
                cx.notify();
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, window, cx| this.finish_dock_drag(true, window, cx)));
        layer = match drag {
            DockDrag::Edge(Side::Bottom, ..) | DockDrag::Split(Side::Left | Side::Right, ..) => layer.cursor_row_resize(),
            DockDrag::Edge(..) | DockDrag::Split(..) => layer.cursor_col_resize(),
            DockDrag::Move { moved: false, .. } => layer,
            DockDrag::Move { panel, at, .. } => {
                let f = self.frame(window);
                let lay = self.docks.layout(f.w, f.h);
                let target = self.docks.drop_at(&lay, panel, at.0, at.1);
                let tint = |c: u32, a: u32| rgba((c << 8) | a);
                layer = layer.cursor_grabbing();
                if let Some(d) = target {
                    let r = self.docks.hint(&lay, panel, d);
                    layer = layer.child(
                        div()
                            .absolute()
                            .left(px(r.x))
                            .top(px(r.y))
                            .w(px(r.w))
                            .h(px(r.h))
                            .bg(tint(ui.accent, 0x33))
                            .border_2()
                            .border_color(tint(ui.accent, 0xcc))
                            .rounded_md(),
                    );
                }
                layer.child(
                    div()
                        .absolute()
                        .left(px(at.0 + 12.))
                        .top(px(at.1 + 12.))
                        .px_2()
                        .py_0p5()
                        .rounded_sm()
                        .bg(rgb(ui.elevated))
                        .border_1()
                        .border_color(rgb(ui.border))
                        .text_xs()
                        .text_color(rgb(if target.is_some() { ui.text } else { ui.muted }))
                        .child(format!(
                            "{} {}",
                            Self::panel_name(panel),
                            if target.is_some() { "" } else { t("(let go to cancel)", "(松开即取消)") }
                        )),
                )
            }
        };
        Some(layer)
    }

    /// The menu a right-click on a status bar toggle opens.
    fn render_dock_menu(&self, cx: &mut Context<Self>) -> Option<Div> {
        let p = self.dock_menu?;
        let ui = crate::theme::ui();
        let current = self.docks.get(p).side;
        let item = |id: &str, label: String, on: bool, cx: &mut Context<Self>, act: Box<dyn Fn(&mut Self, &mut Window, &mut Context<Self>)>| {
            div()
                .id(SharedString::from(id.to_string()))
                .px_2()
                .py_1()
                .rounded_sm()
                .text_sm()
                .text_color(rgb(if on { ui.accent } else { ui.text }))
                .hover(|s| s.bg(rgb(crate::style::palette().card_hover)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        act(this, window, cx);
                        this.dock_menu = None;
                        this.save_state(window, cx);
                        cx.stop_propagation();
                        cx.notify();
                    }),
                )
                .child(label)
        };
        let mut menu = crate::style::floating()
            .absolute()
            .bottom(px(30.))
            .w(px(200.))
            .p_1()
            .occlude()
            .child(div().px_2().py_0p5().text_xs().text_color(rgb(ui.muted)).child(Self::panel_name(p)));
        menu = if current == Side::Left { menu.left(px(4.)) } else { menu.right(px(4.)) };
        for (side, label) in [(Side::Left, t("Dock left", "停靠到左侧")), (Side::Right, t("Dock right", "停靠到右侧")), (Side::Bottom, t("Dock bottom", "停靠到底部"))] {
            let on = current == side;
            menu = menu.child(item(&format!("dock-to-{side:?}"), format!("{}{label}", if on { "✓ " } else { "   " }), on, cx, Box::new(move |this, window, cx| {
                    let was_open = this.docks.is_open(p);
                    this.docks.move_to(p, side);
                    if !was_open {
                        this.panel_opened(p, window, cx);
                    }
                })));
        }
        let open = self.docks.is_open(p);
        menu = menu.child(item(
            "dock-hide",
            if open { t("Hide", "隐藏").to_string() } else { t("Show", "显示").to_string() },
            false,
            cx,
            Box::new(move |this, window, cx| this.toggle_panel(p, window, cx)),
        ));
        Some(menu)
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_preview_dock(cx);
        #[cfg(target_os = "macos")]
        crate::macos::set_busy(self.transfers.active() > 0 || !self.preview.read(cx).dirty_names().is_empty());
        // The row whose name is edited is gone from the list: so is the edit.
        if let Some(r) = &self.renaming
            && (self.folded.contains(&r.machine)
                || !self.docks.is_open(Panel::Sessions)
                || !self.machine(&r.machine).is_some_and(|m| m.model.sessions.iter().any(|s| s.id == r.session)))
        {
            self.end_rename(false, window, cx);
        }
        let f = self.frame(window);
        let lay = self.docks.layout(f.w, f.h);
        let insets = self.frame_insets.clone();
        // Measures where the app sits in the window (for pointer positions and layout).
        let measure = canvas(
            move |b, window, _| {
                let v = window.viewport_size();
                let (x, y, w, h) = (f32::from(b.origin.x), f32::from(b.origin.y), f32::from(b.size.width), f32::from(b.size.height));
                let next = [x, y, (f32::from(v.width) - x - w).max(0.0), (f32::from(v.height) - y - h).max(0.0)];
                if insets.get() != next {
                    insets.set(next);
                    window.refresh();
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        let prefix_text = format!("{} {}", self.keymap.prefix().display(), t("… (press a key: c new tab, % split, z zoom, : palette)", "…(再按一个键:c 新 tab、% 分屏、z 放大、: 命令面板)"));
        let prefix = self.prefix.then_some(prefix_text.as_str());
        let conn = self.shown_machine().and_then(|m| m.status().map(|s| format!("{}: {s}", m.spec.name)));
        let status = status_line(prefix, self.banner.as_deref(), conn.as_deref(), &self.notices);
        let ui = crate::theme::ui();
        let center = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .child(self.render_panes(cx))
            .children(self.render_dock(Side::Bottom, &lay, cx));
        let body = div().flex_1().min_h_0().w_full().flex().children(self.render_dock(Side::Left, &lay, cx)).child(center).children(self.render_dock(Side::Right, &lay, cx));
        let top = self.render_top_bar(window, cx);
        // One see-through surface; everything on it leaves its own background off.
        let root = div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(crate::style::chrome_fill())
            .text_color(rgb(ui.text))
            .track_focus(&self.focus)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.dock_menu.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .child(measure)
            .child(top)
            .child(body)
            .child(self.render_status_bar(status, cx))
            .children(self.render_dock_menu(cx))
            .children(self.dock_drag_overlay(window, cx))
            .children(self.drag_overlay(cx))
            .children(self.render_modal(cx));
        // The window's frame (shadow, resize edges) comes from gpui-component's root.
        root
    }
}

#[cfg(test)]
mod tests {
    use super::process_cwd;
    use serde_json::json;

    #[test]
    fn folder_of_the_program_in_front() {
        // macOS: login (no folder, another user's) with zsh in front.
        let v = json!({"child": {"name": "login"}, "foreground": {"name": "zsh", "cwd": "/private/tmp"}});
        assert_eq!(process_cwd(&v).as_deref(), Some("/private/tmp"));
        let v = json!({"child": {"cwd": "/a"}, "foreground": {"name": "sudo"}});
        assert_eq!(process_cwd(&v).as_deref(), Some("/a"));
        assert_eq!(process_cwd(&json!({"child": null, "foreground": null})), None);
        assert_eq!(process_cwd(&json!({"foreground": {"cwd": "C:\\x"}})), None);
    }
}
