//! Text fields and the small anchored surfaces: Start.gg link, pasted set names and the menus.

use gpui::{
    AnyElement, Context, FontWeight, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    Pixels, SharedString, Size, Stateful, div, prelude::*, px,
};
use vod_core::model::Selection;

use crate::icons::{self, icon};
use crate::text_edit::TextInput;
use crate::theme::{CAPTION_TITLE, CONTROL, META, RIBBON_NUM, ROW, Theme, Type, TypeExt, tabular};
use crate::welcome::{BAD_LINK, link_ready};
use crate::widgets::{Anchor, count, glass, hairline, icon_button, primary_button, text_action};
use crate::{Tone, VodSplitterApp};

/// Every text field in the app. At most one has the keyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    /// Bracket link on the welcome screen.
    Welcome,
    /// Title in the caption, while it is being renamed.
    Rename,
    StartGg,
    SetNames,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Popover {
    StartGg,
    SetNames,
    /// The top bar's overflow menu.
    More,
    /// Asks before a rescan. In the app rather than an OS dialog, which GPUI lacks on Linux.
    Rescan,
    /// Rarer actions for the selected set or game.
    Item,
    /// Centred keyboard shortcuts reference (`?` or `Cmd/Ctrl+K`).
    Shortcuts,
}

#[derive(Clone, Copy)]
enum MenuAction {
    PasteNames,
    AddGame,
    Rescan,
    Shortcuts,
    Undo,
    Redo,
    JoinNext,
    Rename,
    MergeNext,
    StartSet,
}

struct MenuRow {
    label: &'static str,
    hint: &'static str,
    action: MenuAction,
    enabled: bool,
}

const MENU_ROW_H: f32 = 32.0;
const MENU_PAD: f32 = 6.0;

impl VodSplitterApp {
    pub(crate) fn input(&self, field: Field) -> &TextInput {
        match field {
            Field::Welcome => &self.onboarding_url,
            Field::Rename => &self.rename_input,
            Field::StartGg => &self.startgg_input,
            Field::SetNames => &self.names_input,
        }
    }

    pub(crate) fn input_mut(&mut self, field: Field) -> &mut TextInput {
        match field {
            Field::Welcome => &mut self.onboarding_url,
            Field::Rename => &mut self.rename_input,
            Field::StartGg => &mut self.startgg_input,
            Field::SetNames => &mut self.names_input,
        }
    }

    /// The text of `field`, clickable and selectable. It has no box of its own.
    pub(crate) fn text_field(
        &self,
        t: &Theme,
        field: Field,
        typ: Type,
        placeholder: &str,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui::Div> {
        let focused = self.active_field == Some(field);
        let input = self.input(field);
        let shell = div()
            .id(SharedString::from(format!("field-{field:?}")))
            .flex_1()
            .min_w_0()
            .cursor_text()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    this.press_field(field, ev, cx);
                }),
            )
            .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                // Only once the field has the keyboard: the click that gives it keeps select-all.
                if this.field_dragging == Some(field) && this.input_mut(field).mouse_drag(ev) {
                    cx.notify();
                }
            }));
        if field == Field::SetNames {
            shell
                .overflow_y_scroll()
                .track_scroll(&self.names_scroll)
                .flex()
                .flex_col()
                .children(input.render_lines(t, typ, placeholder))
        } else {
            shell.child(input.render_line(t, typ, focused, placeholder))
        }
    }

    pub(crate) fn press_field(
        &mut self,
        field: Field,
        ev: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) {
        if self.active_field == Some(field) {
            self.field_dragging = Some(field);
            self.input_mut(field).mouse_down(ev);
        } else {
            // The click that focuses selects all, so a paste replaces the old text.
            self.field_dragging = None;
            self.active_field = Some(field);
            self.input_mut(field).select_all();
        }
        // Stops here, so whatever is behind does not take the keyboard back.
        cx.stop_propagation();
        cx.notify();
    }

    /// A field with the keyboard takes every key, so typing never hits a shortcut.
    pub(crate) fn on_field_key(
        &mut self,
        field: Field,
        ev: &KeyDownEvent,
        cx: &mut Context<Self>,
    ) {
        let ks = &ev.keystroke;
        let cmd = ks.modifiers.platform || ks.modifiers.control;
        match (ks.key.as_str(), field) {
            ("escape", Field::Welcome) => self.blur_field(),
            ("escape", Field::Rename) => self.active_field = None,
            ("escape", _) => self.close_popover(cx),
            ("enter", Field::SetNames) if !cmd => self.names_input.insert("\n"),
            ("enter", _) if ev.is_held => {}
            ("enter", Field::Welcome) => self.start_onboarding(cx),
            ("enter", Field::Rename) => self.commit_rename(cx),
            ("enter", Field::StartGg) => self.submit_startgg(cx),
            ("enter", Field::SetNames) => self.submit_set_names(cx),
            (_, field) => {
                let multiline = field == Field::SetNames;
                self.input_mut(field).handle_key(ks, multiline, cx);
                if field == Field::Welcome {
                    self.sync_onboarding_bracket();
                }
            }
        }
        if self.active_field == Some(Field::SetNames) {
            self.names_scroll.scroll_to_item(self.names_input.caret_line());
        }
        cx.notify();
    }

    pub(crate) fn blur_field(&mut self) {
        if let Some(field) = self.active_field.take() {
            self.input_mut(field).deselect();
        }
    }

    pub(crate) fn open_popover(&mut self, popover: Popover, cx: &mut Context<Self>) {
        if popover == Popover::Shortcuts {
            self.field_dragging = None;
            self.active_field = None;
            self.popover = Some(Popover::Shortcuts);
            cx.notify();
            return;
        }
        let Some(m) = &self.model else { return };
        self.field_dragging = None;
        self.active_field = None;
        match popover {
            Popover::StartGg => {
                if self.startgg_input.value().is_empty() {
                    let url = m.project.startgg_url.clone().unwrap_or_default();
                    self.startgg_input = TextInput::new(url);
                }
                self.startgg_input.select_all();
                self.active_field = Some(Field::StartGg);
            }
            Popover::SetNames => {
                let first = || m.project.sets.first().map(|s| s.id.clone());
                let Some(from) = self.selected_set_id().or_else(first) else {
                    self.popover = None;
                    self.set_status(Tone::Info, "There are no sets to name");
                    cx.notify();
                    return;
                };
                self.names_from = from;
                self.names_input = TextInput::default();
                self.active_field = Some(Field::SetNames);
            }
            Popover::More | Popover::Rescan | Popover::Item | Popover::Shortcuts => {}
        }
        self.popover = Some(popover);
        cx.notify();
    }

    /// Text typed so far stays in its field.
    pub(crate) fn close_popover(&mut self, cx: &mut Context<Self>) {
        self.popover = None;
        self.active_field = None;
        self.field_dragging = None;
        cx.notify();
    }

    fn submit_startgg(&mut self, cx: &mut Context<Self>) {
        let url = self.startgg_input.value().trim().to_string();
        if link_ready(&url) {
            self.close_popover(cx);
            self.run_startgg_sync(url, cx);
        }
    }

    fn submit_set_names(&mut self, cx: &mut Context<Self>) {
        let text = self.names_input.value().to_string();
        self.close_popover(cx);
        let Some(m) = &mut self.model else { return };
        let n = m.paste_set_labels(&self.names_from, &text);
        if n > 0 && self.save_now() {
            self.set_status(Tone::Ok, format!("Named {}", count(n, "set")));
        }
    }

    /// Turns the caption's title into a field.
    pub(crate) fn start_rename(&mut self, cx: &mut Context<Self>) {
        let (Some(m), Some(sel)) = (&self.model, &self.selected) else {
            return;
        };
        let p = &m.project;
        let label = match sel {
            Selection::Game(id) => p.games.iter().find(|g| &g.id == id).map(|g| &g.label),
            Selection::Set(id) => p.sets.iter().find(|s| &s.id == id).map(|s| &s.label),
        };
        self.rename_input = TextInput::new(label.cloned().unwrap_or_default());
        self.rename_target = self.selected.clone();
        self.popover = None;
        self.field_dragging = None;
        self.active_field = Some(Field::Rename);
        cx.notify();
    }

    pub(crate) fn commit_rename(&mut self, cx: &mut Context<Self>) {
        if self.active_field != Some(Field::Rename) {
            return;
        }
        self.active_field = None;
        self.field_dragging = None;
        let name = self.rename_input.value().trim().to_string();
        if let (Some(m), Some(sel)) = (&mut self.model, self.rename_target.take()) {
            let renamed = match &sel {
                Selection::Game(id) => m.set_game_label(id, name),
                Selection::Set(id) => m.set_set_label(id, name),
            };
            if renamed {
                self.save_now();
            }
        }
        cx.notify();
    }

    fn run_menu_action(&mut self, action: MenuAction, cx: &mut Context<Self>) {
        self.close_popover(cx);
        match action {
            MenuAction::PasteNames => self.open_popover(Popover::SetNames, cx),
            MenuAction::Rescan => self.open_popover(Popover::Rescan, cx),
            MenuAction::Shortcuts => self.open_popover(Popover::Shortcuts, cx),
            MenuAction::AddGame => self.add_game_at_playhead(cx),
            MenuAction::Undo => self.undo(cx),
            MenuAction::Redo => self.redo(cx),
            MenuAction::JoinNext => self.join_with_next(cx),
            MenuAction::MergeNext => self.merge_with_next(cx),
            MenuAction::StartSet => self.start_set_here(cx),
            MenuAction::Rename => self.start_rename(cx),
        }
    }

    fn more_menu(&self) -> Vec<MenuRow> {
        let mac = cfg!(target_os = "macos");
        let on = |mac_keys, other_keys| if mac { mac_keys } else { other_keys };
        let row = |label, hint, action, enabled| MenuRow {
            label,
            hint,
            action,
            enabled,
        };
        let model = self.model.as_ref();
        let sets = model.is_some_and(|m| !m.project.sets.is_empty());
        let (undo, redo) = model.map_or((false, false), |m| (m.can_undo(), m.can_redo()));
        vec![
            row("Paste set names", "", MenuAction::PasteNames, sets),
            row("Add game", "", MenuAction::AddGame, true),
            row("Rescan VOD", "", MenuAction::Rescan, true),
            row("Keyboard shortcuts", "?", MenuAction::Shortcuts, true),
            row("Undo", on("⌘Z", "Ctrl+Z"), MenuAction::Undo, undo),
            row("Redo", on("⇧⌘Z", "Ctrl+Shift+Z"), MenuAction::Redo, redo),
        ]
    }

    fn item_menu(&self) -> Vec<MenuRow> {
        let row = |label, action, enabled| MenuRow {
            label,
            hint: "",
            action,
            enabled,
        };
        match &self.selected {
            Some(Selection::Set(_)) => vec![row(
                "Join with next set",
                MenuAction::JoinNext,
                self.can_join_next(),
            )],
            Some(Selection::Game(id)) => {
                let model = self.model.as_ref();
                let merge = model.is_some_and(|m| m.can_merge_with_next(id));
                vec![
                    row("Rename", MenuAction::Rename, true),
                    row("Merge with next", MenuAction::MergeNext, merge),
                    row("Start new set here", MenuAction::StartSet, self.can_start_set(id)),
                ]
            }
            None => Vec::new(),
        }
    }

    /// The open popover on a full-window layer that takes every mouse event, so a click outside
    /// closes it and never reaches the editor.
    pub(crate) fn render_popover(
        &self,
        t: &Theme,
        view: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let popover = self.popover?;
        if popover == Popover::Shortcuts {
            let sheet = glass(t, self.render_shortcuts(t, cx))
                .id("popover")
                .occlude()
                .w(px(540.0))
                .on_any_mouse_down(|_, _, cx| cx.stop_propagation());
            return Some(
                div()
                    .id("popover-backdrop")
                    .absolute()
                    .inset_0()
                    .bg(t.scrim)
                    .occlude()
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.close_popover(cx);
                        }),
                    )
                    .child(sheet)
                    .into_any_element(),
            );
        }
        let (anchor, width, content): (&Anchor, f32, gpui::Div) = match popover {
            Popover::StartGg => (&self.startgg_anchor, 400.0, self.render_startgg(t, cx)),
            Popover::SetNames => (&self.more_anchor, 400.0, self.render_set_names(t, cx)),
            Popover::Rescan => (&self.more_anchor, 320.0, self.render_rescan(t, cx)),
            Popover::More => {
                (&self.more_anchor, 220.0, self.render_menu(t, self.more_menu(), cx))
            }
            Popover::Item => {
                (&self.item_anchor, 200.0, self.render_menu(t, self.item_menu(), cx))
            }
            Popover::Shortcuts => unreachable!(),
        };
        let at = anchor.get();
        let right = (view.width - at.right()).max(px(8.0));
        let surface = glass(t, content)
            .id("popover")
            .absolute()
            .occlude()
            .w(px(width))
            .right(right)
            .map(|d| match popover {
                // The caption sits low in the window, so its menu opens upwards.
                Popover::Item => d.bottom(view.height - at.top() + px(6.0)),
                _ => d.top(at.bottom() + px(10.0)),
            })
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation());

        Some(
            div()
                .id("popover-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.close_popover(cx);
                    }),
                )
                .child(surface)
                .into_any_element(),
        )
    }

    fn render_menu(&self, t: &Theme, rows: Vec<MenuRow>, cx: &mut Context<Self>) -> gpui::Div {
        let hover = t.row_selected;
        div()
            .flex()
            .flex_col()
            .py(px(MENU_PAD))
            .children(rows.into_iter().map(|row| {
                let action = row.action;
                div()
                    .id(row.label)
                    .w_full()
                    .h(px(MENU_ROW_H))
                    .px(px(14.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .typ(CONTROL)
                    .child(row.label)
                    .child(
                        div()
                            .typ(META)
                            .text_color(t.ink_2)
                            .child(row.hint),
                    )
                    .map(|d| {
                        if row.enabled {
                            d.cursor_pointer()
                                .hover(move |s| s.bg(hover))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.run_menu_action(action, cx);
                                }))
                        } else {
                            d.opacity(0.4)
                        }
                    })
            }))
    }

    fn render_startgg(&self, t: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let url = self.startgg_input.value().trim();
        let ready = link_ready(url);
        let bad = !url.is_empty() && !ready;
        let field = self.text_field(t, Field::StartGg, ROW, "Paste a bracket link", cx);
        div()
            .p(px(20.0))
            .flex()
            .flex_col()
            .child(popover_title("Match a Start.gg bracket"))
            .child(
                div()
                    .mt(px(10.0))
                    .h(px(40.0))
                    .border_b_1()
                    .border_color(t.focus)
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(field)
                    .when(ready, |d| d.child(icon(icons::CHECK, t.ok))),
            )
            .child(
                div()
                    .mt(px(16.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .typ(META)
                            .text_color(if bad { t.warn_text } else { t.ink_2 })
                            .child(if bad { BAD_LINK } else { "Names and regroups the sets." }),
                    )
                    .child(
                        primary_button(t, "startgg-match", "Match", 28.0, ready)
                            .when(ready, |d| {
                                d.on_click(cx.listener(|this, _, _, cx| this.submit_startgg(cx)))
                            }),
                    ),
            )
    }

    fn render_set_names(&self, t: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let hint = if cfg!(target_os = "macos") {
            "⌘↩ applies"
        } else {
            "Ctrl+Enter applies"
        };
        let first = self.model.as_ref().and_then(|m| {
            let i = m.project.sets.iter().position(|s| s.id == self.names_from)?;
            Some(format!("One per line, from set {}. {hint}.", i + 1))
        });
        div()
            .p(px(20.0))
            .flex()
            .flex_col()
            .child(popover_title("Paste set names"))
            .child(
                div()
                    .mt(px(12.0))
                    .h(px(168.0))
                    .pb(px(8.0))
                    .border_b_1()
                    .border_color(t.focus)
                    .flex()
                    .child(
                        self.text_field(t, Field::SetNames, ROW, "Light vs Tweek", cx)
                            .h_full(),
                    ),
            )
            .child(
                div()
                    .mt(px(16.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .typ(META)
                            .text_color(t.ink_2)
                            .children(first),
                    )
                    .child(
                        primary_button(t, "names-apply", "Apply", 28.0, true)
                            .on_click(cx.listener(|this, _, _, cx| this.submit_set_names(cx))),
                    ),
            )
    }

    fn render_rescan(&self, t: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        div()
            .p(px(20.0))
            .flex()
            .flex_col()
            .child(popover_title("Rescan this VOD?"))
            .child(
                div()
                    .mt(px(4.0))
                    .typ(META)
                    .text_color(t.ink_2)
                    .child("Your trims and set names will be replaced."),
            )
            .child(hairline(t).mt(px(16.0)))
            .child(
                div()
                    .mt(px(12.0))
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(16.0))
                    .child(
                        text_action(t, "rescan-cancel", "Cancel")
                            .on_click(cx.listener(|this, _, _, cx| this.close_popover(cx))),
                    )
                    .child(
                        primary_button(t, "rescan-confirm", "Rescan", 28.0, true)
                            .on_click(cx.listener(|this, _, _, cx| this.rescan(cx))),
                    ),
            )
    }

    fn render_shortcuts(&self, t: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let mac = cfg!(target_os = "macos");
        let on = |m: &'static str, o: &'static str| if mac { m } else { o };

        let keycap = |label: &'static str| {
            div()
                .h(px(22.0))
                .min_w(px(24.0))
                .px(px(6.0))
                .rounded(px(4.0))
                .border_1()
                .border_color(t.hairline)
                .bg(t.row_hover)
                .flex()
                .items_center()
                .justify_center()
                .typ(RIBBON_NUM)
                .font_features(tabular())
                .text_color(t.ink)
                .child(label)
        };

        let row = |label: &'static str, keys: &[&'static str]| {
            div()
                .w_full()
                .h(px(30.0))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(div().typ(CONTROL).text_color(t.ink).child(label))
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .children(keys.iter().copied().map(keycap)),
                )
        };

        let group = |title: &'static str, items: Vec<(&'static str, Vec<&'static str>)>| {
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .typ(META)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.ink_2)
                        .mb(px(2.0))
                        .child(title),
                )
                .children(items.into_iter().map(|(l, k)| row(l, &k)))
        };

        let left = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(18.0))
            .child(group(
                "Playback",
                vec![
                    ("Play / pause", vec!["Space"]),
                    ("Skip 5 s", vec!["←", "→"]),
                    ("Skip 15 s", vec!["⇧←", "⇧→"]),
                    ("Step 1 frame", vec![",", "."]),
                    ("Mute", vec!["M"]),
                ],
            ))
            .child(group(
                "Review",
                vec![
                    ("Approve & next", vec!["↩"]),
                    ("Next to check", vec!["N"]),
                ],
            ));

        let right = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(18.0))
            .child(group(
                "Trimming",
                vec![
                    ("Set start here", vec!["I"]),
                    ("Set end here", vec!["O"]),
                    ("Nudge start ±0.5 s", vec!["[", "]"]),
                    ("Nudge start ±5 s", vec!["⇧[", "⇧]"]),
                    ("Preview start / end", vec!["Q", "W"]),
                ],
            ))
            .child(group(
                "App",
                vec![
                    ("Open VOD", vec![on("⌘O", "Ctrl+O")]),
                    ("Undo / Redo", vec![on("⌘Z", "Ctrl+Z"), on("⇧⌘Z", "Ctrl+Y")]),
                    ("Shortcuts", vec!["?", on("⌘K", "Ctrl+K")]),
                ],
            ));

        div()
            .p(px(22.0))
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().typ(CAPTION_TITLE).child("Keyboard shortcuts"))
                    .child(
                        icon_button(t, "shortcuts-close", icons::CLOSE)
                            .mr(px(-6.0))
                            .on_click(cx.listener(|this, _, _, cx| this.close_popover(cx))),
                    ),
            )
            .child(hairline(t))
            .child(div().w_full().flex().gap(px(28.0)).child(left).child(right))
    }

    /// The caption title as a field. Pressing anywhere else keeps the new name.
    pub(crate) fn render_rename_field(
        &self,
        t: &Theme,
        placeholder: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.text_field(t, Field::Rename, CAPTION_TITLE, placeholder, cx)
            .flex_none()
            .w_full()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.commit_rename(cx)))
            .into_any_element()
    }
}

fn popover_title(text: &'static str) -> gpui::Div {
    div().typ(ROW).font_weight(FontWeight::SEMIBOLD).child(text)
}
