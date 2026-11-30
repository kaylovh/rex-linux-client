//! Choosing a folder of one machine: a path field and the folders there, one click away.

use std::sync::Arc;

use files::{FileSystem, join, parent};
use gpui_cn::Input;
use gpui_kit::base::actions::Confirm;
use gpui_kit::base::input::{InputEvent, InputState};
use gpui_kit::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px, rgb,
};

use crate::file_panel::{fs_error_text, sort_entries};
use crate::i18n::t;

/// The most folders listed.
const CAP: usize = 500;

pub struct FolderPicker {
    input: Entity<InputState>,
    fs: Option<Arc<dyn FileSystem>>,
    /// The folder listed and the folders in it.
    shown: Option<(String, Vec<String>)>,
    message: Option<String>,
    /// Bumped by every move: answers for an older one are dropped.
    generation: u64,
    sync: bool,
    _sub: Subscription,
}

impl FolderPicker {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(t("Folder", "目录")));
        let sub = cx.subscribe_in(&input, window, |this, input, ev: &InputEvent, _, cx| {
            if let InputEvent::PressEnter { .. } = ev {
                let path = input.read(cx).value().trim().to_string();
                this.go(Some(path).filter(|p| !p.is_empty()), cx);
            }
        });
        FolderPicker { input, fs: None, shown: None, message: None, generation: 0, sync: false, _sub: sub }
    }

    /// The path in the field.
    pub fn value(&self, cx: &gpui_kit::App) -> String {
        self.input.read(cx).value().trim().to_string()
    }

    /// Another machine's folders, at `dir` (None: its home).
    pub fn set_fs(&mut self, fs: Arc<dyn FileSystem>, dir: Option<String>, cx: &mut Context<Self>) {
        self.fs = Some(fs);
        self.go(dir, cx);
    }

    /// Nothing to list, and why.
    pub fn set_message(&mut self, message: String, cx: &mut Context<Self>) {
        self.generation += 1;
        self.fs = None;
        self.shown = None;
        self.message = Some(message);
        cx.notify();
    }

    fn go(&mut self, dir: Option<String>, cx: &mut Context<Self>) {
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
                    Ok(l) => {
                        let mut dirs: Vec<String> = sort_entries(&l.entries, false).into_iter().filter(|e| e.is_dir()).map(|e| e.name).collect();
                        dirs.truncate(CAP);
                        this.shown = Some((l.path, dirs));
                        this.message = None;
                        this.sync = true;
                    }
                    Err(e) => this.message = Some(fs_error_text(&e)),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for FolderPicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = crate::theme::ui();
        if std::mem::take(&mut self.sync)
            && let Some((dir, _)) = &self.shown
        {
            let dir = dir.clone();
            self.input.update(cx, |i, cx| i.set_value(dir, window, cx));
        }
        let mut list = div().id("folder-list").h(px(220.)).overflow_y_scroll().flex().flex_col().border_1().border_color(rgb(ui.border)).rounded_md().py_1();
        if let Some((dir, dirs)) = &self.shown {
            let up = parent(dir).filter(|_| dir != "/");
            let rows = up.map(|p| ("↑ ..".to_string(), p)).into_iter().chain(dirs.iter().map(|n| (format!("▸ {n}"), join(dir, n))));
            for (label, path) in rows {
                list = list.child(
                    div()
                        .id(SharedString::from(format!("folder-{path}")))
                        .flex_none()
                        .px_2()
                        .h(px(24.))
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(ui.hover)))
                        .child(div().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().child(label))
                        .on_click(cx.listener(move |this, _, _, cx| this.go(Some(path.clone()), cx))),
                );
            }
            if dirs.is_empty() {
                list = list.child(div().px_2().text_color(rgb(ui.muted)).child(t("No folders in here.", "这里没有子文件夹。")));
            }
        }
        // Enter lists the folder typed; it would also close the dialog.
        let mut col = div().flex().flex_col().gap_1().child(div().on_action(|_: &Confirm, _, _| {}).child(Input::new(&self.input)));
        if let Some(m) = &self.message {
            col = col.child(div().text_color(rgb(ui.warning)).child(m.clone()));
        }
        col.child(list)
    }
}
