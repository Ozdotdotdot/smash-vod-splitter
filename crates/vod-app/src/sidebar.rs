//! Right pane: the sets, the games of the selected one, and everything that needs a look.

use gpui::{AnyElement, Context, FontWeight, SharedString, Stateful, canvas, div, prelude::*, px};
use std::rc::Rc;
use vod_core::model::Selection;
use vod_core::types::{Game, VodSet, format_hms};

use crate::VodSplitterApp;
use crate::editor::PANE_W;
use crate::labels::{game_reasons, game_title, set_reasons, set_title};
use crate::theme::{CONTROL, META, ROW, Theme, TypeExt, tabular};
use crate::widgets::{count, dot, figures, matchup, text_tab};

const GAME_ROW_H: f32 = 32.0;

/// Everything a 56 px row shows.
struct Row {
    selection: Selection,
    swatch: gpui::Hsla,
    title: AnyElement,
    detail: String,
    warn: bool,
    dot: bool,
    length: f64,
    included: bool,
}

impl VodSplitterApp {
    /// Sets and games that still need a look.
    pub(crate) fn flagged_count(&self) -> usize {
        self.model.as_ref().map_or(0, |m| {
            let games = m.project.games.iter().filter(|g| g.needs_check()).count();
            games + m.project.sets.iter().filter(|s| s.needs_check()).count()
        })
    }

    pub(crate) fn render_set_list(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(model) = &self.model else {
            return div().into_any_element();
        };
        let proj = &model.project;
        let flagged = self.flagged_count();
        // The tab goes away with its last item.
        let review = self.pane_review && flagged > 0;
        let rows = if review {
            self.review_rows(t, cx)
        } else {
            self.set_rows(t, cx)
        };
        let number = |n: usize, color| {
            figures(n.to_string())
                .font_weight(FontWeight::NORMAL)
                .text_color(color)
                .into_any_element()
        };
        let tabs = div()
            .w_full()
            .flex_shrink_0()
            .h(px(44.0))
            .px(px(16.0))
            .border_b_1()
            .border_color(t.hairline)
            .flex()
            .gap(px(20.0))
            .child(
                text_tab(t, "tab-sets", "Sets", 43.0, !review, Some(number(proj.sets.len(), t.ink_2)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.pane_review = false;
                        this.sidebar_reveal.set(true);
                        cx.notify();
                    })),
            )
            .when(flagged > 0, |d| {
                let n = number(flagged, t.warn_text);
                d.child(
                    text_tab(t, "tab-review", "Needs a look", 43.0, review, Some(n)).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.pane_review = true;
                            this.sidebar_reveal.set(true);
                            cx.notify();
                        }),
                    ),
                )
            });

        div()
            .w(px(PANE_W))
            .flex_shrink_0()
            .h_full()
            .bg(t.pane)
            .border_l_1()
            .border_color(t.hairline)
            .flex()
            .flex_col()
            .child(tabs)
            .when(!proj.warnings.is_empty(), |d| {
                d.child(
                    div()
                        .flex_shrink_0()
                        .px(px(16.0))
                        .py(px(10.0))
                        .border_b_1()
                        .border_color(t.hairline)
                        .typ(META)
                        .text_color(t.warn_text)
                        .child(proj.warnings.join(" ")),
                )
            })
            .child(
                div()
                    .id("set-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.sidebar_scroll)
                    .flex()
                    .flex_col()
                    .children(rows),
            )
            .into_any_element()
    }

    fn set_rows(&self, t: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(model) = &self.model else {
            return Vec::new();
        };
        let open = self.selected_set_id();
        let mut rows = Vec::new();
        for (i, set) in model.project.sets.iter().enumerate() {
            let games = self.games_of(Some(&set.id));
            let is_open = open.as_ref() == Some(&set.id);
            let below = if is_open { games.len() } else { 0 };
            rows.push(self.render_row(t, self.set_row(t, i, set, &games), below, cx));
            if is_open {
                let games = games.iter().enumerate();
                rows.extend(games.map(|(n, g)| self.render_game_row(t, set, g, n + 1, cx)));
            }
        }
        let loose = self.games_of(None);
        if !loose.is_empty() && !model.project.sets.is_empty() {
            rows.push(
                div()
                    .flex_shrink_0()
                    .px(px(16.0))
                    .pt(px(20.0))
                    .pb(px(8.0))
                    .border_b_1()
                    .border_color(t.hairline)
                    .typ(META)
                    .text_color(t.ink_2)
                    .child("Not in a set")
                    .into_any_element(),
            );
        }
        for (n, g) in loose.iter().enumerate() {
            rows.push(self.render_row(t, self.game_row(t, None, g, n + 1), 0, cx));
        }
        if rows.is_empty() {
            rows.push(
                div()
                    .flex_shrink_0()
                    .p(px(16.0))
                    .typ(CONTROL)
                    .text_color(t.ink_2)
                    .child("No games found. Add one at the playhead from the ••• menu.")
                    .into_any_element(),
            );
        }
        rows
    }

    /// Every flagged set and game in VOD order, each with its reason.
    fn review_rows(&self, t: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(model) = &self.model else {
            return Vec::new();
        };
        let mut rows = Vec::new();
        for (i, set) in model.project.sets.iter().enumerate() {
            let games = self.games_of(Some(&set.id));
            if set.needs_check() {
                rows.push(self.set_row(t, i, set, &games));
            }
            for (n, g) in games.iter().enumerate().filter(|(_, g)| g.needs_check()) {
                rows.push(self.game_row(t, Some((i, set)), g, n + 1));
            }
        }
        let loose = self.games_of(None);
        for (n, g) in loose.iter().enumerate().filter(|(_, g)| g.needs_check()) {
            rows.push(self.game_row(t, None, g, n + 1));
        }
        // Every row here states its reason in amber. A dot would say it twice.
        rows.into_iter()
            .map(|r| self.render_row(t, Row { dot: false, ..r }, 0, cx))
            .collect()
    }

    fn set_row(&self, t: &Theme, index: usize, set: &VodSet, games: &[&Game]) -> Row {
        let (round, title) = set_title(index, set);
        let reason = set_reasons(set, games).into_iter().next();
        let detail = match (&reason, round) {
            (Some(reason), _) => reason.clone(),
            (None, Some(round)) => format!("{round} · {}", count(games.len(), "game")),
            (None, None) => count(games.len(), "game"),
        };
        Row {
            selection: Selection::Set(set.id.clone()),
            swatch: t.set_color(index),
            title: matchup(t, &title).into_any_element(),
            detail,
            warn: reason.is_some(),
            // The accordion is shut, so the set speaks for its games.
            dot: reason.is_some() || games.iter().any(|g| g.needs_check()),
            length: set.end - set.start,
            included: set.included,
        }
    }

    fn game_row(&self, t: &Theme, set: Option<(usize, &VodSet)>, g: &Game, n: usize) -> Row {
        let name = game_title(n, g);
        let reason = game_reasons(g).into_iter().next();
        let title = match set {
            Some((i, s)) => {
                let whose = format!("  {}", set_title(i, s).1);
                crate::widgets::runs(&[
                    (name.as_str(), t.ink, None),
                    (whose.as_str(), t.ink_2, Some(FontWeight::NORMAL)),
                ])
            }
            None => matchup(t, &name),
        };
        Row {
            selection: Selection::Game(g.id.clone()),
            swatch: set.map_or(t.ink_2, |(i, _)| t.set_color(i)),
            title: title.into_any_element(),
            warn: reason.is_some(),
            dot: false,
            detail: reason.unwrap_or_else(|| format!("Starts at {}", format_hms(g.start))),
            length: g.end - g.start,
            included: g.included,
        }
    }

    /// `below` is how many game rows are open under it, which are scrolled into view with it.
    fn render_row(
        &self,
        t: &Theme,
        row: Row,
        below: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = self.selected.as_ref() == Some(&row.selection);
        let detail = if row.included {
            row.detail
        } else {
            format!("Skipped · {}", row.detail)
        };
        let below = below as f32 * GAME_ROW_H;
        self.row_shell(t, row.selection, selected, (56.0, below), cx)
            .px(px(16.0))
            .when(!row.included, |d| d.opacity(0.5))
            .gap(px(12.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex_shrink_0()
                            .mt(px(6.0))
                            .size(px(8.0))
                            .rounded(px(2.0))
                            .bg(row.swatch),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(7.0))
                                    .child(div().min_w_0().truncate().typ(ROW).child(row.title))
                                    .when(row.dot, |d| d.child(dot(t.warn_dot, 5.0))),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .typ(META)
                                    .font_features(tabular())
                                    .text_color(if row.warn { t.warn_text } else { t.ink_2 })
                                    .child(detail),
                            ),
                    ),
            )
            .child(
                figures(format_hms(row.length))
                    .typ(CONTROL)
                    .text_color(t.ink_2),
            )
            .into_any_element()
    }

    /// Compact row under the selected set.
    fn render_game_row(
        &self,
        t: &Theme,
        set: &VodSet,
        g: &Game,
        n: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selection = Selection::Game(g.id.clone());
        let selected = self.selected.as_ref() == Some(&selection);
        // Player tags only help while the set has no matchup of its own.
        let players = g.ocr_players.clone().filter(|_| set.label.is_empty());
        let note = match (g.included, players) {
            (false, _) => Some("Skipped".to_string()),
            (true, players) => players,
        };
        self.row_shell(t, selection, selected, (GAME_ROW_H, 0.0), cx)
            .pl(px(36.0))
            .pr(px(16.0))
            .gap(px(12.0))
            .when(!g.included, |d| d.opacity(0.5))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .typ(CONTROL)
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(if selected { t.ink } else { t.ink_2 })
                            .child(game_title(n, g)),
                    )
                    .when(g.needs_check(), |d| d.child(dot(t.warn_dot, 5.0)))
                    .children(note.map(|text| {
                        div()
                            .min_w_0()
                            .truncate()
                            .typ(META)
                            .text_color(t.ink_2)
                            .child(text)
                    })),
            )
            .child(
                figures(format_hms(g.end - g.start))
                    .typ(CONTROL)
                    .text_color(t.ink_2),
            )
            .into_any_element()
    }

    /// Clickable full-width row with a hairline under it.
    fn row_shell(
        &self,
        t: &Theme,
        selection: Selection,
        selected: bool,
        (height, below): (f32, f32),
        cx: &mut Context<Self>,
    ) -> Stateful<gpui::Div> {
        let hover = if selected { t.row_selected } else { t.row_hover };
        let id = match &selection {
            Selection::Set(id) => format!("set-{id}"),
            Selection::Game(id) => format!("game-{id}"),
        };
        div()
            .id(SharedString::from(id))
            .w_full()
            .flex_shrink_0()
            .h(px(height))
            .relative()
            .border_b_1()
            .border_color(t.hairline)
            .when(selected, |d| d.bg(t.row_selected))
            .hover(move |s| s.bg(hover))
            .flex()
            .items_center()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select_item(Some(selection.clone()), true, cx);
            }))
            .when(selected, |d| d.child(self.reveal_marker(below)))
    }

    /// Invisible layer over the selected row. After a selection change it scrolls the row into view.
    fn reveal_marker(&self, below: f32) -> impl IntoElement + use<> {
        let scroll = self.sidebar_scroll.clone();
        let pending = Rc::clone(&self.sidebar_reveal);
        canvas(
            move |row, window, _| {
                let view = scroll.bounds();
                if !pending.get() || view.size.height <= px(0.0) {
                    return;
                }
                pending.set(false);
                let by = reveal_shift(
                    (f32::from(row.top()), f32::from(row.bottom()) + below),
                    (f32::from(view.top()), f32::from(view.bottom())),
                );
                if by != 0.0 {
                    let mut offset = scroll.offset();
                    offset.y = (offset.y + px(by)).min(px(0.0));
                    scroll.set_offset(offset);
                    window.on_next_frame(|window, _| window.refresh());
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }
}

/// How far the content must move to show `row` inside `view`. A row taller than the view shows its
/// top.
fn reveal_shift(row: (f32, f32), view: (f32, f32)) -> f32 {
    let to_top = view.0 - row.0;
    let to_bottom = view.1 - row.1;
    if to_top > 0.0 {
        to_top
    } else {
        to_bottom.min(0.0).max(to_top)
    }
}

#[cfg(test)]
mod tests {
    use super::reveal_shift;

    #[test]
    fn reveal_moves_only_as_far_as_needed() {
        let view = (100.0, 500.0);
        assert_eq!(reveal_shift((150.0, 250.0), view), 0.0);
        assert_eq!(reveal_shift((40.0, 140.0), view), 60.0);
        assert_eq!(reveal_shift((450.0, 550.0), view), -50.0);
        assert_eq!(reveal_shift((300.0, 900.0), view), -200.0, "tall row shows its top");
    }
}
