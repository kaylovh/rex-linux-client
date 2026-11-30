//! What only macOS needs: the menu bar, quitting from outside the app (Dock, log out), the
//! preferred language and a PATH that finds command-line tools.

use std::cell::{Cell, OnceCell};
use std::ffi::{CStr, c_char, c_void};
use std::path::Path;

use gpui_kit::*;
use objc2::ffi::class_addMethod;
use objc2::rc::autoreleasepool;
use objc2::runtime::{AnyObject, Imp, Sel};
use objc2::{class, msg_send, sel};

use crate::i18n::t;
use crate::keys::Action as Shortcut;
use crate::workspace::Workspace;

actions!(
    rexa,
    [
        About, OpenSettings, HideApp, HideOthers, ShowAll, Quit, NewTab, NewSession, SplitRight, SplitDown, ClosePane, Cut, Copy, Paste, SelectAll, Find,
        ToggleSidebar, ToggleFiles, CommandPalette, SwitchSession, Minimize, Zoom, FullScreen
    ]
);

thread_local! {
    /// The app's own quit, whose questions are answered.
    static QUITTING: Cell<bool> = const { Cell::new(false) };
    /// Quitting now would lose something.
    static BUSY: Cell<bool> = const { Cell::new(false) };
    static ASK: OnceCell<async_channel::Sender<()>> = const { OnceCell::new() };
}

/// Whether quitting has to ask first (unsaved files, running transfers).
pub fn set_busy(busy: bool) {
    BUSY.set(busy);
}

/// The next quit goes through without asking.
pub fn allow_quit() {
    QUITTING.set(true);
}

/// `applicationShouldTerminate:`: the Dock's Quit and logging out come here, not through the
/// menu. With something to lose the app stays and asks in its window.
extern "C-unwind" fn should_terminate(_: *mut AnyObject, _: Sel, _: *mut AnyObject) -> usize {
    if QUITTING.get() || !BUSY.get() {
        return 1; // NSTerminateNow
    }
    ASK.with(|a| a.get().map(|tx| tx.try_send(())));
    0 // NSTerminateCancel
}

/// Sets up the menu bar and quitting for the one window.
pub fn install(ws: &Entity<Workspace>, window: AnyWindowHandle, cx: &mut App) {
    let (tx, rx) = async_channel::unbounded();
    let _ = ASK.with(|a| a.set(tx));
    // SAFETY: the delegate GPUI installed lives as long as the app; its class has no
    // applicationShouldTerminate: of its own (addMethod would then leave it), and the
    // signature and type encoding are the method's.
    unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let delegate: *mut AnyObject = msg_send![app, delegate];
        if let Some(d) = delegate.as_ref() {
            let imp: Imp = std::mem::transmute::<extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject) -> usize, Imp>(should_terminate);
            class_addMethod(std::ptr::from_ref(d.class()).cast_mut(), sel!(applicationShouldTerminate:), imp, c"Q@:@".as_ptr());
        }
    }
    cx.spawn({
        let ws = ws.downgrade();
        async move |cx| {
            while rx.recv().await.is_ok() {
                let _ = cx.update_window(window, |_, window, cx| {
                    window.activate_window();
                    let _ = ws.update(cx, |w, cx| w.quit(window, cx));
                });
            }
        }
    })
    .detach();

    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-h", HideApp, None),
        KeyBinding::new("alt-cmd-h", HideOthers, None),
        KeyBinding::new("cmd-m", Minimize, None),
        KeyBinding::new("ctrl-cmd-f", FullScreen, None),
    ]);
    cx.on_action(|_: &HideApp, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    on::<Quit>(ws, window, cx, |w, window, cx| w.quit(window, cx));
    on::<About>(ws, window, cx, |_, window, cx| {
        // The answer says nothing.
        drop(window.prompt(PromptLevel::Info, "Rexa Desktop", Some(env!("CARGO_PKG_VERSION")), &[PromptButton::Ok(t("OK", "好").into())], cx));
    });
    on::<Minimize>(ws, window, cx, |_, window, _| window.minimize_window());
    on::<Zoom>(ws, window, cx, |_, window, _| window.zoom_window());
    on::<FullScreen>(ws, window, cx, |_, window, _| window.toggle_fullscreen());
    // The focused field or terminal knows these as keys.
    on::<Cut>(ws, window, cx, |_, window, cx| press("cmd-x", window, cx));
    on::<Copy>(ws, window, cx, |_, window, cx| press("cmd-c", window, cx));
    on::<Paste>(ws, window, cx, |_, window, cx| press("cmd-v", window, cx));
    on::<SelectAll>(ws, window, cx, |_, window, cx| press("cmd-a", window, cx));
    on::<OpenSettings>(ws, window, cx, |w, window, cx| w.menu_action(Shortcut::Settings, window, cx));
    on::<NewTab>(ws, window, cx, |w, window, cx| w.menu_action(Shortcut::NewTab, window, cx));
    on::<NewSession>(ws, window, cx, |w, window, cx| w.menu_action(Shortcut::NewSession, window, cx));
    on::<SplitRight>(ws, window, cx, |w, window, cx| w.menu_action(Shortcut::SplitRight, window, cx));
    on::<SplitDown>(ws, window, cx, |w, window, cx| w.menu_action(Shortcut::SplitDown, window, cx));
    on::<ClosePane>(ws, window, cx, |w, window, cx| w.menu_action(Shortcut::ClosePane, window, cx));
    on::<Find>(ws, window, cx, |w, window, cx| w.menu_action(Shortcut::Search, window, cx));
    on::<ToggleSidebar>(ws, window, cx, |w, window, cx| w.menu_action(Shortcut::ToggleSidebar, window, cx));
    on::<ToggleFiles>(ws, window, cx, |w, window, cx| w.menu_action(Shortcut::ToggleFiles, window, cx));
    on::<CommandPalette>(ws, window, cx, |w, window, cx| w.menu_action(Shortcut::Palette, window, cx));
    on::<SwitchSession>(ws, window, cx, |w, window, cx| w.menu_action(Shortcut::SessionSwitcher, window, cx));
    set_menus(cx);
}

/// Runs `f` on the workspace when the menu sends `A`.
fn on<A: gpui_kit::Action>(
    ws: &Entity<Workspace>,
    window: AnyWindowHandle,
    cx: &mut App,
    f: impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) + std::marker::Copy + 'static,
) {
    let ws = ws.downgrade();
    cx.on_action(move |_: &A, cx| {
        let ws = ws.clone();
        // The window may be in the middle of handling this very action.
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| {
                let _ = ws.update(cx, |w, cx| f(w, window, cx));
            });
        });
    });
}

fn press(key: &'static str, window: &mut Window, cx: &mut Context<Workspace>) {
    let Ok(ks) = Keystroke::parse(key) else { return };
    window.defer(cx, move |window, cx| {
        window.dispatch_keystroke(ks, cx);
    });
}

/// The menu bar, in the app's language.
pub fn set_menus(cx: &mut App) {
    let menu = |name: &'static str, items: Vec<MenuItem>| Menu::new(name).items(items);
    cx.set_menus([
        menu(
            "Rexa Desktop",
            vec![
                MenuItem::action(t("About Rexa Desktop", "关于 Rexa Desktop"), About),
                MenuItem::separator(),
                MenuItem::action(t("Settings…", "设置…"), OpenSettings),
                MenuItem::separator(),
                MenuItem::os_submenu(t("Services", "服务"), SystemMenuType::Services),
                MenuItem::separator(),
                MenuItem::action(t("Hide Rexa Desktop", "隐藏 Rexa Desktop"), HideApp),
                MenuItem::action(t("Hide Others", "隐藏其他"), HideOthers),
                MenuItem::action(t("Show All", "全部显示"), ShowAll),
                MenuItem::separator(),
                MenuItem::action(t("Quit Rexa Desktop", "退出 Rexa Desktop"), Quit),
            ],
        ),
        menu(
            t("Shell", "Shell"),
            vec![
                MenuItem::action(t("New Tab", "新建 tab"), NewTab),
                MenuItem::action(t("New Session", "新建 session"), NewSession),
                MenuItem::separator(),
                MenuItem::action(t("Split Right", "向右分屏"), SplitRight),
                MenuItem::action(t("Split Down", "向下分屏"), SplitDown),
                MenuItem::separator(),
                MenuItem::action(t("Close Pane", "关闭 pane"), ClosePane),
            ],
        ),
        menu(
            t("Edit", "编辑"),
            vec![
                MenuItem::os_action(t("Cut", "剪切"), Cut, OsAction::Cut),
                MenuItem::os_action(t("Copy", "拷贝"), Copy, OsAction::Copy),
                MenuItem::os_action(t("Paste", "粘贴"), Paste, OsAction::Paste),
                MenuItem::os_action(t("Select All", "全选"), SelectAll, OsAction::SelectAll),
                MenuItem::separator(),
                MenuItem::action(t("Find in Scrollback", "搜索回滚内容"), Find),
            ],
        ),
        menu(
            t("View", "显示"),
            vec![
                MenuItem::action(t("Sidebar", "侧栏"), ToggleSidebar),
                MenuItem::action(t("Files", "文件栏"), ToggleFiles),
                MenuItem::separator(),
                MenuItem::action(t("Command Palette", "命令面板"), CommandPalette),
                MenuItem::action(t("Switch Session…", "切换 session…"), SwitchSession),
                MenuItem::separator(),
                MenuItem::action(t("Enter Full Screen", "进入全屏幕"), FullScreen),
            ],
        ),
        menu(
            t("Window", "窗口"),
            vec![MenuItem::action(t("Minimize", "最小化"), Minimize), MenuItem::action(t("Zoom", "缩放"), Zoom)],
        ),
    ]);
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFDataCreate(allocator: *const c_void, bytes: *const u8, len: isize) -> *const c_void;
    fn CFRelease(cf: *const c_void);
}
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGDataProviderCreateWithCFData(data: *const c_void) -> *const c_void;
    fn CGFontCreateWithDataProvider(provider: *const c_void) -> *const c_void;
}
#[link(name = "CoreText", kind = "framework")]
unsafe extern "C" {
    fn CTFontManagerRegisterGraphicsFont(font: *const c_void, error: *mut *const c_void) -> bool;
}

/// Makes a font file's bytes a font of this process, so it can be a fallback: CoreText looks
/// fallbacks up by name and doesn't see the fonts GPUI keeps to itself. Whether it worked.
pub fn register_font(bytes: &[u8]) -> bool {
    // SAFETY: each object is made by the call before it, checked, and released once.
    unsafe {
        let data = CFDataCreate(std::ptr::null(), bytes.as_ptr(), bytes.len() as isize);
        if data.is_null() {
            return false;
        }
        let provider = CGDataProviderCreateWithCFData(data);
        CFRelease(data);
        if provider.is_null() {
            return false;
        }
        let font = CGFontCreateWithDataProvider(provider);
        CFRelease(provider);
        if font.is_null() {
            return false;
        }
        let mut error = std::ptr::null();
        let ok = CTFontManagerRegisterGraphicsFont(font, &mut error);
        if !error.is_null() {
            CFRelease(error);
        }
        CFRelease(font);
        ok
    }
}

/// Whether the first language in System Settings is Chinese (an app started from Finder has
/// no LANG).
pub fn prefers_chinese() -> bool {
    autoreleasepool(|_| {
        // SAFETY: plain Foundation getters; the string is copied before the pool ends.
        unsafe {
            let list: *mut AnyObject = msg_send![class!(NSLocale), preferredLanguages];
            if list.is_null() {
                return false;
            }
            let first: *mut AnyObject = msg_send![list, firstObject];
            if first.is_null() {
                return false;
            }
            let s: *const c_char = msg_send![first, UTF8String];
            !s.is_null() && CStr::from_ptr(s).to_bytes().starts_with(b"zh")
        }
    })
}

/// `path` with the usual tool folders and Rex.app's own CLI at its end: an app started from
/// Finder gets only the system's folders, so `rex` (or an ssh ProxyCommand) wouldn't be found.
pub fn tool_path(path: &str, home: &Path) -> String {
    let mut dirs: Vec<String> = path.split(':').filter(|d| !d.is_empty()).map(String::from).collect();
    let more = [
        home.join(".local/bin").to_string_lossy().into_owned(),
        "/opt/homebrew/bin".into(),
        "/usr/local/bin".into(),
        home.join(rex_proto::transport::MAC_REX_DIR).to_string_lossy().into_owned(),
    ];
    for d in more {
        if !dirs.contains(&d) {
            dirs.push(d);
        }
    }
    dirs.join(":")
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use objc2::sel;

    use super::{allow_quit, register_font, set_busy, should_terminate, tool_path};

    #[test]
    fn tool_path_adds_what_is_missing() {
        let p = tool_path("/usr/bin:/bin:/opt/homebrew/bin", Path::new("/Users/me"));
        assert!(p.starts_with("/usr/bin:/bin:/opt/homebrew/bin:/Users/me/.local/bin:/usr/local/bin:/Users/me/Library/"), "{p}");
        assert_eq!(p.matches("/opt/homebrew/bin").count(), 1);
        assert!(tool_path("", Path::new("/h")).starts_with("/h/.local/bin:"));
    }

    #[test]
    fn bundled_fonts_register() {
        for (family, bytes) in crate::fonts::EMBEDDED {
            assert!(register_font(bytes), "{family}");
        }
        assert!(!register_font(b"not a font"));
    }

    #[test]
    fn quitting_asks_only_when_busy() {
        let ask = || should_terminate(std::ptr::null_mut(), sel!(applicationShouldTerminate:), std::ptr::null_mut());
        assert_eq!(ask(), 1);
        set_busy(true);
        assert_eq!(ask(), 0);
        allow_quit();
        assert_eq!(ask(), 1);
    }
}
