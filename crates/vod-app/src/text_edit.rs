use gpui::{
    App, Bounds, ClipboardItem, Context, FocusHandle, Focusable, FontWeight, KeyDownEvent,
    Keystroke, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, ScrollHandle,
    ShapedLine, SharedString, TextAlign, TextRun, Window, canvas, div, fill, point, prelude::*, px,
    size,
};
use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use crate::theme::{Theme, with_alpha};

/// What a keystroke did to a `TextInput`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InputKey {
    Edited,
    /// Consumed, text unchanged.
    Handled,
    /// Text to put on the clipboard, after a copy or a cut.
    Copy(String),
    /// Not a text key.
    Ignored,
}

/// One painted line, kept to turn a click into a text position.
struct LineLayout {
    /// Byte offset of the line in the value.
    start: usize,
    bounds: Bounds<Pixels>,
    /// How far the line is scrolled to the left.
    scroll: Pixels,
    shaped: ShapedLine,
}

/// Text buffer with a caret and a selection. Offsets are bytes and always on a char boundary.
#[derive(Clone, Default)]
pub struct TextInput {
    value: String,
    cursor: usize,
    /// Other end of the selection. Equal to `cursor` when nothing is selected.
    anchor: usize,
    layout: Rc<RefCell<Vec<LineLayout>>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Unit {
    Char,
    Word,
    Line,
}

impl TextInput {
    /// Holds `value` with all of it selected, so typing or pasting replaces it.
    pub fn new(value: impl Into<String>) -> Self {
        let mut input = Self {
            value: value.into(),
            ..Self::default()
        };
        input.select_all();
        input
    }

    pub fn value(&self) -> &str {
        &self.value
    }

    pub fn clear(&mut self) {
        self.value.clear();
        self.cursor = 0;
        self.anchor = 0;
    }

    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.cursor = self.value.len();
    }

    /// Drops the selection and leaves the caret where it is.
    pub fn deselect(&mut self) {
        self.anchor = self.cursor;
    }

    pub fn selection(&self) -> Option<Range<usize>> {
        (self.cursor != self.anchor)
            .then(|| self.cursor.min(self.anchor)..self.cursor.max(self.anchor))
    }

    /// Types `text` at the caret, over the selection if there is one.
    pub fn insert(&mut self, text: &str) {
        let range = self.selection().unwrap_or(self.cursor..self.cursor);
        self.cursor = range.start + text.len();
        self.anchor = self.cursor;
        self.value.replace_range(range, text);
    }

    fn move_to(&mut self, at: usize, extend: bool) {
        self.cursor = at;
        if !extend {
            self.anchor = at;
        }
    }

    fn before(&self, unit: Unit) -> usize {
        let text = &self.value[..self.cursor];
        match unit {
            Unit::Char => text.char_indices().next_back().map_or(0, |(i, _)| i),
            Unit::Word => {
                let text = text.trim_end_matches(|c| !is_word(c));
                text.trim_end_matches(is_word).len()
            }
            Unit::Line => text.rfind('\n').map_or(0, |i| i + 1),
        }
    }

    fn after(&self, unit: Unit) -> usize {
        let text = &self.value[self.cursor..];
        let end = self.value.len();
        match unit {
            Unit::Char => text.chars().next().map_or(end, |c| self.cursor + c.len_utf8()),
            Unit::Word => {
                let rest = text.trim_start_matches(|c| !is_word(c));
                end - rest.trim_start_matches(is_word).len()
            }
            Unit::Line => text.find('\n').map_or(end, |i| self.cursor + i),
        }
    }

    /// Caret position one line up or down, in the same column. Ends of the text at the ends.
    fn line_step(&self, down: bool) -> usize {
        let line = self.before(Unit::Line);
        let column = self.value[line..self.cursor].chars().count();
        let target = if down {
            let end = self.after(Unit::Line);
            if end == self.value.len() {
                return end;
            }
            end + 1
        } else {
            if line == 0 {
                return 0;
            }
            self.value[..line - 1].rfind('\n').map_or(0, |i| i + 1)
        };
        let text = self.value[target..].split('\n').next().unwrap_or("");
        target + text.char_indices().nth(column).map_or(text.len(), |(i, _)| i)
    }

    fn delete_to(&mut self, at: usize) -> InputKey {
        if self.selection().is_none() {
            self.anchor = at;
        }
        self.insert("");
        InputKey::Edited
    }

    /// Applies one keystroke. `clipboard` is only read for a paste.
    pub fn key(
        &mut self,
        ks: &Keystroke,
        multiline: bool,
        clipboard: impl FnOnce() -> Option<String>,
    ) -> InputKey {
        let m = &ks.modifiers;
        // `control + alt` is AltGr on Windows and types a character.
        let alt_gr = m.control && m.alt;
        let cmd = (m.platform || m.control) && !alt_gr;
        // Cmd jumps to the line end. Alt, or Ctrl off the Mac, jumps by word.
        let unit = if m.platform {
            Unit::Line
        } else if (m.alt || m.control) && !alt_gr {
            Unit::Word
        } else {
            Unit::Char
        };
        match ks.key.as_str() {
            "left" => {
                let at = match self.selection() {
                    Some(sel) if !m.shift && unit == Unit::Char => sel.start,
                    _ => self.before(unit),
                };
                self.move_to(at, m.shift);
            }
            "right" => {
                let at = match self.selection() {
                    Some(sel) if !m.shift && unit == Unit::Char => sel.end,
                    _ => self.after(unit),
                };
                self.move_to(at, m.shift);
            }
            "up" if m.platform => self.move_to(0, m.shift),
            "down" if m.platform => self.move_to(self.value.len(), m.shift),
            "up" => self.move_to(self.line_step(false), m.shift),
            "down" => self.move_to(self.line_step(true), m.shift),
            "home" => self.move_to(self.before(Unit::Line), m.shift),
            "end" => self.move_to(self.after(Unit::Line), m.shift),
            "backspace" => return self.delete_to(self.before(unit)),
            "delete" => return self.delete_to(self.after(unit)),
            "a" if cmd => self.select_all(),
            "u" if cmd => return self.delete_to(self.before(Unit::Line)),
            "c" | "x" if cmd => {
                let Some(sel) = self.selection() else {
                    return InputKey::Handled;
                };
                let text = self.value[sel].to_string();
                if ks.key == "x" {
                    self.insert("");
                }
                return InputKey::Copy(text);
            }
            "v" if cmd => {
                let Some(text) = clipboard() else {
                    return InputKey::Handled;
                };
                if multiline {
                    self.insert(&text.replace("\r\n", "\n").replace('\r', "\n"));
                } else {
                    let line = text.lines().map(str::trim).find(|l| !l.is_empty());
                    let Some(line) = line else {
                        return InputKey::Handled;
                    };
                    self.insert(line);
                }
                return InputKey::Edited;
            }
            _ if cmd => return InputKey::Ignored,
            _ => {
                return match &ks.key_char {
                    Some(ch) if !ch.is_empty() && !ch.chars().any(char::is_control) => {
                        self.insert(ch);
                        InputKey::Edited
                    }
                    _ => InputKey::Ignored,
                };
            }
        }
        InputKey::Handled
    }

    /// `key` for a live view: also reads and writes the clipboard. `false` for other keys.
    pub fn handle_key(&mut self, ks: &Keystroke, multiline: bool, cx: &mut App) -> bool {
        match self.key(ks, multiline, || {
            cx.read_from_clipboard().and_then(|i| i.text())
        }) {
            InputKey::Ignored => false,
            InputKey::Copy(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                true
            }
            InputKey::Edited | InputKey::Handled => true,
        }
    }

    fn offset_at(&self, pos: Point<Pixels>) -> Option<usize> {
        let layout = self.layout.borrow();
        let line = layout
            .iter()
            .find(|l| pos.y < l.bounds.bottom())
            .or(layout.last())?;
        let x = pos.x - line.bounds.left() + line.scroll;
        let mut at = (line.start + line.shaped.closest_index_for_x(x)).min(self.value.len());
        while !self.value.is_char_boundary(at) {
            at -= 1;
        }
        Some(at)
    }

    /// A click puts the caret, shift-click extends, double-click takes the word and a third the lot.
    pub fn mouse_down(&mut self, ev: &MouseDownEvent) {
        let Some(at) = self.offset_at(ev.position) else {
            return;
        };
        self.move_to(at, ev.modifiers.shift);
        match ev.click_count {
            2 => {
                let on_word = self.value[at..].starts_with(is_word);
                self.anchor = if on_word || self.value[..at].ends_with(is_word) {
                    self.value[..at].trim_end_matches(is_word).len()
                } else {
                    self.before(Unit::Char)
                };
                if on_word {
                    self.cursor = self.after(Unit::Word);
                }
            }
            3.. => self.select_all(),
            _ => {}
        }
    }

    /// Extends the selection while the button is held. `true` when it changed.
    pub fn mouse_drag(&mut self, ev: &MouseMoveEvent) -> bool {
        if ev.pressed_button != Some(MouseButton::Left) {
            return false;
        }
        match self.offset_at(ev.position) {
            Some(at) if at != self.cursor => {
                self.cursor = at;
                true
            }
            _ => false,
        }
    }

    /// Lines of the value with their byte offsets.
    fn lines(&self) -> Vec<(usize, String)> {
        let mut start = 0;
        self.value
            .split('\n')
            .map(|l| {
                let at = start;
                start += l.len() + 1;
                (at, l.to_string())
            })
            .collect()
    }

    fn caret_line(&self) -> usize {
        self.value[..self.cursor].matches('\n').count()
    }

    /// Single-line contents with caret, selection and placeholder. A value wider than the field
    /// scrolls to keep the caret in view.
    pub fn render_line(&self, t: &Theme, focused: bool, placeholder: &str) -> gpui::Div {
        self.layout.borrow_mut().clear();
        self.line(t, focused, 0, self.value.clone(), placeholder)
    }

    /// One row per line, for a scroller to hold as direct children.
    fn render_lines(&self, t: &Theme, placeholder: &str) -> Vec<gpui::Div> {
        self.layout.borrow_mut().clear();
        self.lines()
            .into_iter()
            .map(|(start, text)| self.line(t, true, start, text, placeholder))
            .collect()
    }

    fn line(
        &self,
        t: &Theme,
        focused: bool,
        start: usize,
        text: String,
        placeholder: &str,
    ) -> gpui::Div {
        let t = *t;
        let empty = self.value.is_empty();
        let end = start + text.len();
        let caret = (focused && (start..=end).contains(&self.cursor)).then(|| self.cursor - start);
        let selected = self.selection().filter(|_| focused).and_then(|sel| {
            let (a, b) = (sel.start.max(start), sel.end.min(end));
            // A selected line break shows as a sliver, so blank lines are visibly included.
            let newline = sel.start <= end && sel.end > end;
            (a < b || newline).then(|| (a.max(start) - start, b.max(start) - start, newline))
        });
        let shown: SharedString = if empty {
            placeholder.to_string().into()
        } else {
            text.into()
        };
        let color = if empty { t.text_muted } else { t.text_primary };
        let layout = Rc::clone(&self.layout);

        div()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .h(px(20.0))
            .overflow_hidden()
            .text_sm()
            .child(
                canvas(
                    move |bounds, window, _| {
                        let style = window.text_style();
                        let run = TextRun {
                            len: shown.len(),
                            font: style.font(),
                            color,
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        };
                        let font_size = style.font_size.to_pixels(window.rem_size());
                        let shaped =
                            window
                                .text_system()
                                .shape_line(shown, font_size, &[run], None);
                        // Room for the caret after the last character.
                        let room = bounds.size.width - px(2.0);
                        let scroll = match caret {
                            Some(at) if !empty && shaped.width() > room => {
                                let x = shaped.x_for_index(at);
                                (x - room * 0.75).max(px(0.0)).min(shaped.width() - room)
                            }
                            _ => px(0.0),
                        };
                        (shaped, scroll)
                    },
                    move |bounds, (shaped, scroll), window, cx| {
                        let x_at = |i: usize| bounds.left() - scroll + shaped.x_for_index(i);
                        let bar = |x: Pixels, w: Pixels| {
                            Bounds::new(
                                point(x, bounds.top() + px(1.0)),
                                size(w, bounds.size.height - px(2.0)),
                            )
                        };
                        if let Some((a, b, newline)) = selected {
                            let tail = px(if newline { 5.0 } else { 0.0 });
                            window.paint_quad(fill(
                                bar(x_at(a), x_at(b) - x_at(a) + tail),
                                with_alpha(t.accent, 0.32),
                            ));
                        }
                        let origin = point(bounds.left() - scroll, bounds.top());
                        let _ = shaped.paint(
                            origin,
                            bounds.size.height,
                            TextAlign::Left,
                            None,
                            window,
                            cx,
                        );
                        if let Some(at) = caret {
                            let x = if empty { bounds.left() } else { x_at(at) };
                            window.paint_quad(fill(bar(x, px(1.5)), t.accent));
                        }
                        if !empty {
                            layout.borrow_mut().push(LineLayout {
                                start,
                                bounds,
                                scroll,
                                shaped,
                            });
                        }
                    },
                )
                .size_full(),
            )
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

pub struct PromptSpec {
    pub title: SharedString,
    pub placeholder: SharedString,
    pub action: SharedString,
    pub initial: String,
    pub multiline: bool,
}

type CommitFn = Box<dyn FnOnce(String, &mut Window, &mut App)>;
type CancelFn = Box<dyn FnOnce(&mut Window, &mut App)>;

/// Modal text prompt for renames, pasted set names and the Start.gg URL.
pub struct InlinePrompt {
    spec: PromptSpec,
    input: TextInput,
    theme: Theme,
    focus_handle: FocusHandle,
    scroll: ScrollHandle,
    on_commit: Option<CommitFn>,
    on_cancel: Option<CancelFn>,
}

impl InlinePrompt {
    pub fn new(
        mut spec: PromptSpec,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
        on_commit: impl FnOnce(String, &mut Window, &mut App) + 'static,
        on_cancel: impl FnOnce(&mut Window, &mut App) + 'static,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);
        let input = TextInput::new(std::mem::take(&mut spec.initial));
        Self {
            spec,
            input,
            theme,
            focus_handle,
            scroll: ScrollHandle::new(),
            on_commit: Some(Box::new(on_commit)),
            on_cancel: Some(Box::new(on_cancel)),
        }
    }

    fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(cb) = self.on_commit.take() {
            cb(self.input.value().to_string(), window, cx);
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
            "escape" => self.cancel(window, cx),
            "enter" if self.spec.multiline && !cmd => self.input.insert("\n"),
            "enter" if ev.is_held => {}
            "enter" => self.commit(window, cx),
            _ => {
                let multiline = self.spec.multiline;
                if !self.input.handle_key(ks, multiline, cx) {
                    return;
                }
            }
        }
        if self.spec.multiline {
            self.scroll.scroll_to_item(self.input.caret_line());
        }
        cx.notify();
        cx.stop_propagation();
    }
}

impl Focusable for InlinePrompt {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for InlinePrompt {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let commit_hint = if cfg!(target_os = "macos") {
            "Cmd+Enter"
        } else {
            "Ctrl+Enter"
        };

        let field = div()
            .w_full()
            .px_3()
            .bg(t.bg_app)
            .border_1()
            .border_color(t.accent)
            .rounded_lg();
        let field = field
            .id("prompt-text")
            .cursor_text()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                    this.focus_handle.focus(window, cx);
                    this.input.mouse_down(ev);
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                if this.input.mouse_drag(ev) {
                    cx.notify();
                }
            }));
        let field = if self.spec.multiline {
            field
                .py_2()
                .h(px(180.0))
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .flex()
                .flex_col()
                .children(self.input.render_lines(&t, &self.spec.placeholder))
        } else {
            field
                .h(px(38.0))
                .flex()
                .items_center()
                .child(self.input.render_line(&t, true, &self.spec.placeholder))
        };

        div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(t.backdrop)
            .flex()
            .items_center()
            .justify_center()
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .child(
                div()
                    .w(px(500.0))
                    .bg(t.bg_panel)
                    .border_1()
                    .border_color(t.hairline_strong)
                    .rounded_xl()
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .shadow_lg()
                    .child(
                        div()
                            .text_base()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.text_primary)
                            .child(self.spec.title.clone()),
                    )
                    .child(field)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .text_xs()
                                    .text_color(t.text_muted)
                                    .when(self.spec.multiline, |d| d.child(commit_hint)),
                            )
                            .child(
                                div()
                                    .id("prompt-cancel")
                                    .px_3()
                                    .py(px(5.0))
                                    .rounded_lg()
                                    .bg(t.bg_elevated)
                                    .hover(|s| s.bg(t.bg_hover))
                                    .text_sm()
                                    .text_color(t.text_primary)
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, w, cx| this.cancel(w, cx)))
                                    .child("Cancel"),
                            )
                            .child(
                                div()
                                    .id("prompt-save")
                                    .px_4()
                                    .py(px(5.0))
                                    .rounded_lg()
                                    .bg(t.accent_fill)
                                    .hover(|s| s.bg(t.accent_fill_hover))
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.on_accent)
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, w, cx| this.commit(w, cx)))
                                    .child(self.spec.action.clone()),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(input: &mut TextInput, key: &'static str) -> InputKey {
        // `->` sets key_char in GPUI's parser.
        let mut ks = Keystroke::parse(key).unwrap();
        let plain = !ks.modifiers.platform && !ks.modifiers.control;
        if ks.key_char.is_none() && ks.key.chars().count() == 1 && plain {
            ks.key_char = Some(ks.key.clone());
        }
        input.key(&ks, false, || {
            Some("\n https://www.start.gg/x \nrest".into())
        })
    }

    fn at_end(value: &str) -> TextInput {
        let mut i = TextInput::default();
        i.insert(value);
        i
    }

    /// Value with `|` at the caret and `[` at the other end of the selection.
    fn show(i: &TextInput) -> String {
        let mut s = i.value.clone();
        let mut marks = vec![(i.cursor, '|')];
        if i.anchor != i.cursor {
            marks.push((i.anchor, '['));
        }
        marks.sort_by(|a, b| b.0.cmp(&a.0));
        for (at, c) in marks {
            s.insert(at, c);
        }
        s
    }

    #[test]
    fn types_and_deletes_at_the_caret() {
        let mut i = TextInput::default();
        for k in ["t", "o", "i"] {
            assert_eq!(press(&mut i, k), InputKey::Edited);
        }
        assert_eq!(press(&mut i, "left"), InputKey::Handled);
        press(&mut i, "x");
        assert_eq!(show(&i), "tox|i");
        press(&mut i, "backspace");
        press(&mut i, "delete");
        assert_eq!(show(&i), "to|");
        press(&mut i, "delete");
        press(&mut i, "right");
        assert_eq!(show(&i), "to|");
        assert_eq!(press(&mut i, "cmd-o"), InputKey::Ignored);
        assert_eq!(i.value(), "to");
    }

    #[test]
    fn caret_steps_over_whole_characters() {
        let mut i = at_end("é🎮漢");
        press(&mut i, "left");
        press(&mut i, "left");
        assert_eq!(show(&i), "é|🎮漢");
        press(&mut i, "delete");
        assert_eq!(show(&i), "é|漢");
        press(&mut i, "backspace");
        press(&mut i, "backspace");
        assert_eq!(show(&i), "|漢");
    }

    #[test]
    fn jumps_by_word_and_line() {
        let mut i = at_end("Grand Final - Light");
        press(&mut i, "alt-left");
        assert_eq!(show(&i), "Grand Final - |Light");
        press(&mut i, "alt-left");
        assert_eq!(show(&i), "Grand |Final - Light");
        press(&mut i, "alt-right");
        assert_eq!(show(&i), "Grand Final| - Light");
        press(&mut i, "cmd-left");
        assert_eq!(show(&i), "|Grand Final - Light");
        press(&mut i, "cmd-right");
        press(&mut i, "home");
        press(&mut i, "end");
        assert_eq!(show(&i), "Grand Final - Light|");
        press(&mut i, "alt-backspace");
        assert_eq!(show(&i), "Grand Final - |");
        press(&mut i, "alt-backspace");
        assert_eq!(show(&i), "Grand |");
    }

    #[test]
    fn selects_copies_and_cuts() {
        let mut i = at_end("abcd");
        press(&mut i, "shift-left");
        press(&mut i, "shift-left");
        assert_eq!(show(&i), "ab|cd[");
        assert_eq!(press(&mut i, "cmd-c"), InputKey::Copy("cd".into()));
        assert_eq!(show(&i), "ab|cd[");
        assert_eq!(press(&mut i, "cmd-x"), InputKey::Copy("cd".into()));
        assert_eq!(show(&i), "ab|");
        assert_eq!(press(&mut i, "cmd-c"), InputKey::Handled);
        press(&mut i, "cmd-a");
        press(&mut i, "left");
        assert_eq!(show(&i), "|ab");
        press(&mut i, "cmd-a");
        press(&mut i, "right");
        assert_eq!(show(&i), "ab|");
    }

    #[test]
    fn prefilled_text_is_replaced_by_a_paste() {
        let mut i = TextInput::new("old");
        assert_eq!(i.selection(), Some(0..3));
        assert_eq!(press(&mut i, "cmd-v"), InputKey::Edited);
        assert_eq!(show(&i), "https://www.start.gg/x|");
        press(&mut i, "home");
        press(&mut i, "cmd-v");
        assert_eq!(show(&i), "https://www.start.gg/x|https://www.start.gg/x");
    }

    #[test]
    fn clear_shortcuts() {
        let mut i = TextInput::new("abc");
        press(&mut i, "backspace");
        assert_eq!(i.value(), "");
        i.insert("abc");
        press(&mut i, "cmd-u");
        assert_eq!(i.value(), "");
        press(&mut i, "cmd-a");
        assert_eq!(i.selection(), None);
    }

    #[test]
    fn moves_between_lines() {
        let mut i = at_end("alpha\nbé\ngamma");
        press(&mut i, "up");
        assert_eq!(show(&i), "alpha\nbé|\ngamma");
        press(&mut i, "up");
        assert_eq!(show(&i), "al|pha\nbé\ngamma");
        press(&mut i, "up");
        press(&mut i, "down");
        assert_eq!(show(&i), "alpha\n|bé\ngamma");
        assert_eq!(i.caret_line(), 1);
        press(&mut i, "end");
        press(&mut i, "down");
        press(&mut i, "down");
        assert_eq!(show(&i), "alpha\nbé\ngamma|");
        let lines = i.lines();
        assert_eq!(lines[2], (10, "gamma".to_string()));
    }

    /// Any run of keys keeps both ends of the selection on char boundaries.
    #[test]
    fn random_keys_never_break_utf8() {
        const KEYS: [&str; 22] = [
            "left", "right", "shift-left", "shift-right", "alt-left", "alt-right", "cmd-left",
            "shift-cmd-right", "backspace", "delete", "alt-backspace", "up", "shift-down", "home",
            "end", "cmd-a", "cmd-x", "a", "space", "x", "alt-delete", "shift-alt-left",
        ];
        let mut i = at_end("Süß 🎮\n漢字 vs Ñandú_7\n");
        let mut state = 0x2545_F491u32;
        for n in 0..20_000 {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            if n % 17 == 0 {
                i.insert("é漢🎮\n");
            }
            press(&mut i, KEYS[state as usize % KEYS.len()]);
            assert!(i.value.is_char_boundary(i.cursor) && i.value.is_char_boundary(i.anchor));
        }
    }
}
