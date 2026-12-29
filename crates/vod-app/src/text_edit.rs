use gpui::{
    App, Context, FocusHandle, Focusable, KeyDownEvent, SharedString, Window, div, prelude::*, px,
    rgb,
};

use crate::theme;

/// Lightweight, reliable single-line text editor modal/field for GPUI 0.3.
pub struct InlinePrompt {
    pub title: SharedString,
    pub subtitle: SharedString,
    pub value: String,
    pub multiline: bool,
    focus_handle: FocusHandle,
    on_commit: Option<Box<dyn FnOnce(String, &mut Window, &mut App)>>,
    on_cancel: Option<Box<dyn FnOnce(&mut Window, &mut App)>>,
}

impl InlinePrompt {
    pub fn new(
        title: impl Into<SharedString>,
        subtitle: impl Into<SharedString>,
        initial: String,
        multiline: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
        on_commit: impl FnOnce(String, &mut Window, &mut App) + 'static,
        on_cancel: impl FnOnce(&mut Window, &mut App) + 'static,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);
        Self {
            title: title.into(),
            subtitle: subtitle.into(),
            value: initial,
            multiline,
            focus_handle,
            on_commit: Some(Box::new(on_commit)),
            on_cancel: Some(Box::new(on_cancel)),
        }
    }

    fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(cb) = self.on_commit.take() {
            let val = self.value.clone();
            cb(val, window, cx);
        }
    }

    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(cb) = self.on_cancel.take() {
            cb(window, cx);
        }
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let ks = &ev.keystroke;
        let cmd = ks.modifiers.platform || ks.modifiers.control;
        match ks.key.as_str() {
            "escape" => {
                self.cancel(window, cx);
                cx.stop_propagation();
            }
            "enter" => {
                if self.multiline && !cmd {
                    self.value.push('\n');
                    cx.notify();
                } else {
                    self.commit(window, cx);
                }
                cx.stop_propagation();
            }
            "backspace" => {
                self.value.pop();
                cx.notify();
                cx.stop_propagation();
            }
            "v" if cmd => {
                if let Some(item) = cx.read_from_clipboard() {
                    if let Some(text) = item.text() {
                        if self.multiline {
                            self.value.push_str(&text);
                        } else {
                            let line = text.lines().next().unwrap_or("");
                            self.value.push_str(line);
                        }
                        cx.notify();
                    }
                }
                cx.stop_propagation();
            }
            "a" if cmd => {
                // Quick clear-all shortcut via Ctrl/Cmd+A + Backspace -> or Ctrl+U
                cx.stop_propagation();
            }
            "u" if cmd => {
                self.value.clear();
                cx.notify();
                cx.stop_propagation();
            }
            _ => {
                if !cmd && !ks.modifiers.alt {
                    if let Some(ch) = &ks.key_char {
                        if !ch.chars().any(|c| c.is_control()) {
                            self.value.push_str(ch);
                            cx.notify();
                            cx.stop_propagation();
                        }
                    }
                }
            }
        }
    }
}

impl Focusable for InlinePrompt {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for InlinePrompt {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let display = if self.value.is_empty() {
            "Type here…".to_string()
        } else {
            format!("{}|", self.value)
        };
        let text_color = if self.value.is_empty() {
            rgb(theme::TEXT_MUTED)
        } else {
            rgb(theme::TEXT_PRIMARY)
        };
        let hint = if self.multiline {
            "Cmd/Ctrl+Enter apply · Esc cancel"
        } else {
            "Enter save · Cmd/Ctrl+V paste · Cmd/Ctrl+U clear · Esc cancel"
        };

        div()
            .absolute()
            .inset_0()
            .bg(theme::hsla_from_rgb(0x000000, 0.65))
            .flex()
            .items_center()
            .justify_center()
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .child(
                div()
                    .w(px(500.0))
                    .bg(rgb(theme::BG_PANEL))
                    .border_1()
                    .border_color(rgb(theme::BORDER_STRONG))
                    .rounded_lg()
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .shadow_lg()
                    .child(
                        div()
                            .text_base()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::TEXT_PRIMARY))
                            .child(self.title.clone()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme::TEXT_SECONDARY))
                            .child(self.subtitle.clone()),
                    )
                    .child(
                        div()
                            .w_full()
                            .min_h(if self.multiline { px(140.0) } else { px(38.0) })
                            .max_h(px(260.0))
                            .bg(rgb(theme::BG_APP))
                            .border_1()
                            .border_color(rgb(theme::ACCENT))
                            .rounded_md()
                            .px_3()
                            .py_2()
                            .text_sm()
                            .text_color(text_color)
                            .child(display),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme::TEXT_MUTED))
                            .child(hint),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .pt_1()
                            .child(
                                div()
                                    .id("prompt-cancel")
                                    .px_3()
                                    .py_1()
                                    .rounded_md()
                                    .bg(rgb(theme::BG_ELEVATED))
                                    .hover(|s| s.bg(rgb(theme::BG_HOVER)))
                                    .text_sm()
                                    .text_color(rgb(theme::TEXT_SECONDARY))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, w, cx| this.cancel(w, cx)))
                                    .child("Cancel"),
                            )
                            .child(
                                div()
                                    .id("prompt-save")
                                    .px_4()
                                    .py_1()
                                    .rounded_md()
                                    .bg(rgb(theme::ACCENT))
                                    .hover(|s| s.bg(rgb(theme::ACCENT_HOVER)))
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(rgb(0xFFFFFF))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, w, cx| this.commit(w, cx)))
                                    .child("Save"),
                            ),
                    ),
            )
    }
}
