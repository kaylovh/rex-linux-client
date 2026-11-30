//! The questions the app asks (close a session, overwrite a file…), drawn in the window's theme
//! in place of GPUI's own prompt.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// What a key does in a prompt.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Step {
    Select(usize),
    Answer(usize),
    Nothing,
}

/// The answer Enter gives at first. One that can destroy something and may come up by itself
/// (`Critical`) isn't given by an Enter meant for the terminal.
fn first(level: PromptLevel, cancel: Option<usize>) -> usize {
    match (level, cancel) {
        (PromptLevel::Critical, Some(c)) => c,
        _ => 0,
    }
}

/// The buttons stand in reverse: the first answer is the rightmost one.
fn step(key: &str, shift: bool, selected: usize, count: usize, cancel: Option<usize>) -> Step {
    let left = Step::Select((selected + 1) % count.max(1));
    let right = Step::Select((selected + count.max(1) - 1) % count.max(1));
    match (key, shift) {
        ("enter" | "space", _) => Step::Answer(selected),
        ("escape", _) => cancel.map_or(Step::Nothing, Step::Answer),
        ("left", _) | ("tab", true) => left,
        ("right", _) | ("tab", false) => right,
        _ => Step::Nothing,
    }
}

struct Confirm {
    message: SharedString,
    detail: Option<SharedString>,
    answers: Vec<PromptButton>,
    cancel: Option<usize>,
    selected: usize,
    focus: FocusHandle,
}

impl EventEmitter<PromptResponse> for Confirm {}

impl Focusable for Confirm {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Confirm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = crate::style::palette();
        // The frame's own margin (its shadow) is not the app's to dim.
        let frame = gpui_component::window_paddings(window);
        let buttons = self.answers.iter().enumerate().rev().map(|(i, a)| {
            let on = i == self.selected;
            div()
                .id(i)
                .px_3()
                .py_1()
                .rounded_md()
                .border_1()
                .cursor_pointer()
                .map(|d| {
                    if on {
                        d.bg(rgb(p.selected_bg)).border_color(rgb(p.selected_bg)).text_color(rgb(p.selected_fg))
                    } else {
                        d.border_color(rgb(p.line)).hover(move |s| s.bg(rgb(p.card_hover)))
                    }
                })
                .child(a.label().clone())
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.emit(PromptResponse(i));
                }))
        });
        let buttons = div().flex().flex_wrap().justify_end().gap_2().pt_2().children(buttons);
        let card = crate::style::floating()
            .w(px(440.))
            .max_w_full()
            .p_5()
            .gap_2()
            .text_sm()
            .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child(self.message.clone()))
            .children(self.detail.clone().map(|d| div().text_color(rgb(p.muted)).child(d)))
            .child(buttons);
        div()
            .size_full()
            .pl(frame.left)
            .pr(frame.right)
            .pt(frame.top)
            .pb(frame.bottom)
            .font_family(gpui_kit::component::Theme::global(cx).font_family.clone())
            .child(
                div()
                    .id("confirm")
                    .track_focus(&self.focus)
                    .size_full()
                    .occlude()
                    .cursor_default()
                    .bg(gpui_kit::hsla(0., 0., 0., 0.45))
                    .flex()
                    .items_center()
                    .justify_center()
                    .p_4()
                    .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                        cx.stop_propagation();
                        match step(&ev.keystroke.key, ev.keystroke.modifiers.shift, this.selected, this.answers.len(), this.cancel) {
                            Step::Select(i) => {
                                this.selected = i;
                                cx.notify();
                            }
                            // Held down, the Enter that brought it up doesn't answer it.
                            Step::Answer(i) if !ev.is_held => cx.emit(PromptResponse(i)),
                            Step::Answer(_) | Step::Nothing => {}
                        }
                    }))
                    .child(card),
            )
    }
}

/// Has every `Window::prompt` drawn here.
pub fn install(cx: &mut App) {
    cx.set_prompt_builder(|level, message, detail, answers, handle, window, cx| {
        let cancel = answers.iter().position(|a| a.is_cancel());
        let view = cx.new(|cx| Confirm {
            message: message.to_string().into(),
            detail: detail.filter(|d| !d.is_empty()).map(|d| d.to_string().into()),
            answers: answers.to_vec(),
            cancel,
            selected: first(level, cancel),
            focus: cx.focus_handle(),
        });
        handle.with_view(view, window, cx)
    });
}

#[cfg(test)]
mod tests {
    use super::{PromptLevel, Step, first, step};

    #[test]
    fn keys_move_and_answer() {
        // [Save] [Discard] [Cancel], drawn as Cancel, Discard, Save.
        assert_eq!(step("left", false, 0, 3, Some(2)), Step::Select(1));
        assert_eq!(step("right", false, 0, 3, Some(2)), Step::Select(2));
        assert_eq!(step("tab", true, 2, 3, Some(2)), Step::Select(0));
        assert_eq!(step("tab", false, 1, 3, Some(2)), Step::Select(0));
        assert_eq!(step("enter", false, 1, 3, Some(2)), Step::Answer(1));
        assert_eq!(step("escape", false, 0, 3, Some(2)), Step::Answer(2));
        // Nothing to cancel: the question stays.
        assert_eq!(step("escape", false, 0, 2, None), Step::Nothing);
        assert_eq!(step("y", false, 0, 2, Some(1)), Step::Nothing);
    }

    #[test]
    fn a_critical_question_starts_on_cancel() {
        assert_eq!(first(PromptLevel::Warning, Some(1)), 0);
        assert_eq!(first(PromptLevel::Critical, Some(3)), 3);
        assert_eq!(first(PromptLevel::Critical, None), 0);
    }
}
