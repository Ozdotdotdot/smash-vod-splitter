//! Right sidebar: sets and their games.

use gpui::{
    AnyElement, Context, FontWeight, ObjectFit, SharedString, canvas, div, img, prelude::*, px,
};
use std::rc::Rc;
use vod_core::model::Selection;
use vod_core::types::{Game, VodSet, format_hms};

use crate::theme::Theme;
use crate::widgets::{
    action_grid, count, figures, key_hint, mini_button, pill, row_approve_button, row_button,
    segment, segment_group, tinted_button,
};
use crate::{Tone, VodSplitterApp};

/// Splits a Start.gg set title into its round and matchup. Other titles stay whole.
fn split_title(label: &str) -> (Option<&str>, &str) {
    match label.split_once(" - ") {
        Some((round, matchup)) if matchup.contains(" vs ") => (Some(round), matchup),
        _ => (None, label),
    }
}

fn wants_review(g: &Game) -> bool {
    g.needs_check() || (g.included && g.recommended_split.is_some())
}

fn status_mark(t: &Theme, included: bool, checked: bool, needs_check: bool) -> Option<AnyElement> {
    let mark = if !included {
        pill(t.text_secondary, t.bg_tile, "Skipped")
    } else if needs_check {
        pill(t.warn_text, t.warn_soft, "Review")
    } else if checked {
        div().text_xs().text_color(t.ok_text).child("✓")
    } else {
        return None;
    };
    Some(mark.into_any_element())
}

fn flag_line(t: &Theme, text: String) -> gpui::Div {
    div()
        .w_full()
        .px_2()
        .py(px(3.0))
        .rounded_md()
        .bg(t.warn_soft)
        .text_xs()
        .text_color(t.warn_text)
        .child(text)
}

impl VodSplitterApp {
    fn start_set_at(&mut self, game_id: &str, cx: &mut Context<Self>) {
        let split = self.model.as_mut().and_then(|m| m.break_set_at(game_id));
        if split.is_some() {
            self.after_edit(cx);
        }
    }

    fn add_game_at_playhead(&mut self, cx: &mut Context<Self>) {
        let at = self
            .player
            .as_ref()
            .map(|p| p.current_time())
            .unwrap_or(0.0);
        if let Some(m) = &mut self.model {
            let id = m.add_game(at, at + 120.0);
            self.selected = Some(Selection::Game(id));
            self.after_edit(cx);
        }
    }

    fn split_at_playhead(&mut self, game_id: &str, cx: &mut Context<Self>) {
        let at = self
            .player
            .as_ref()
            .map(|p| p.current_time())
            .unwrap_or(0.0);
        let Some(m) = &mut self.model else { return };
        match m.split_game(game_id, at) {
            Some(new_id) => {
                self.selected = Some(Selection::Game(new_id));
                self.after_edit(cx);
            }
            None => {
                self.set_status(Tone::Info, "Playhead is outside this game");
                cx.notify();
            }
        }
    }

    pub(crate) fn render_sidebar(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(model) = &self.model else {
            return div().into_any_element();
        };
        let proj = &model.project;
        let only_review = self.sidebar_review_only;
        let to_review = proj.games.iter().filter(|g| g.needs_check()).count()
            + proj.sets.iter().filter(|s| s.needs_check()).count();

        let mut cards: Vec<AnyElement> = Vec::new();
        for (index, set) in proj.sets.iter().enumerate() {
            let games: Vec<&Game> = proj
                .games
                .iter()
                .filter(|g| g.set_id.as_deref() == Some(set.id.as_str()))
                .collect();
            if only_review && !set.needs_check() && !games.iter().any(|g| wants_review(g)) {
                continue;
            }
            cards.push(self.render_set_card(t, index, set, &games, cx));
        }

        // Numbered by position among all loose games, also when the filter hides some.
        let loose: Vec<(usize, &Game)> = proj
            .games
            .iter()
            .filter(|g| g.set_id.is_none())
            .enumerate()
            .filter(|(_, g)| !only_review || wants_review(g))
            .collect();
        if !loose.is_empty() {
            let last = loose.len() - 1;
            let rows: Vec<AnyElement> = loose
                .iter()
                .enumerate()
                .map(|(row, (i, g))| self.render_game_row(t, g, i + 1, false, row == last, cx))
                .collect();
            cards.push(
                div()
                    .w_full()
                    .flex_shrink_0()
                    .rounded_xl()
                    .bg(t.bg_surface)
                    .border_1()
                    .border_color(t.hairline)
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .px_3()
                            .py(px(10.0))
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.text_secondary)
                            .child("No set"),
                    )
                    .children(rows)
                    .into_any_element(),
            );
        }
        if cards.is_empty() {
            cards.push(
                div()
                    .w_full()
                    .flex_shrink_0()
                    .py_8()
                    .flex()
                    .justify_center()
                    .text_xs()
                    .text_color(t.text_muted)
                    .child(if only_review {
                        "Nothing to review"
                    } else {
                        "No games"
                    })
                    .into_any_element(),
            );
        }

        div()
            .w(px(360.0))
            .flex_shrink_0()
            .h_full()
            .bg(t.bg_app)
            .border_l_1()
            .border_color(t.hairline)
            .flex()
            .flex_col()
            .child(self.render_sidebar_header(t, to_review, cx))
            .when(!proj.warnings.is_empty(), |d| {
                d.child(
                    div()
                        .flex_shrink_0()
                        .px_3()
                        .pt_3()
                        .child(flag_line(t, proj.warnings.join(" "))),
                )
            })
            .child(
                div()
                    .id("sidebar-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.sidebar_scroll)
                    .p_3()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .children(cards),
            )
            .into_any_element()
    }

    fn render_sidebar_header(
        &self,
        t: &Theme,
        to_review: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (sets, games) = self
            .model
            .as_ref()
            .map(|m| (m.project.sets.len(), m.project.games.len()))
            .unwrap_or_default();

        div()
            .w_full()
            .flex_shrink_0()
            .px_3()
            .py(px(10.0))
            .bg(t.bg_surface)
            .border_b_1()
            .border_color(t.hairline)
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .h(px(22.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        figures(format!("{} · {}", count(sets, "set"), count(games, "game")))
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.text_primary),
                    )
                    .when(to_review > 0, |d| {
                        d.child(
                            tinted_button(
                                "next-review-btn",
                                format!("{to_review} to review"),
                                t.warn_text,
                                t.warn_soft,
                            )
                            .h(px(22.0))
                            .px_2()
                            .rounded_md()
                            .child(key_hint("N"))
                            .on_click(
                                cx.listener(|this, _, _, cx| this.jump_next_to_check(cx)),
                            ),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(segment_group(t).children(
                        [("All", false), ("Review", true)].map(|(label, only)| {
                            segment(
                                t,
                                format!("filter-{label}"),
                                label,
                                self.sidebar_review_only == only,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.sidebar_review_only = only;
                                cx.notify();
                            }))
                        }),
                    ))
                    .child(div().flex_1())
                    .child(
                        mini_button(t, "paste-names", "Names").on_click(
                            cx.listener(|this, _, w, cx| this.open_paste_sets_prompt(w, cx)),
                        ),
                    )
                    .child(
                        mini_button(t, "add-game", "+ Game")
                            .on_click(cx.listener(|this, _, _, cx| this.add_game_at_playhead(cx))),
                    ),
            )
            .into_any_element()
    }

    fn render_set_card(
        &self,
        t: &Theme,
        index: usize,
        s: &VodSet,
        games: &[&Game],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let sid = s.id.clone();
        let selected = matches!(&self.selected, Some(Selection::Set(id)) if id == &s.id);
        let fallback = format!("Set {}", index + 1);
        let (round, title) = if s.label.is_empty() {
            (None, fallback.as_str())
        } else {
            split_title(&s.label)
        };

        let shown: Vec<(usize, &&Game)> = games
            .iter()
            .enumerate()
            .filter(|(_, g)| {
                !self.sidebar_review_only || s.needs_check() || wants_review(g)
            })
            .collect();
        let last = shown.len().saturating_sub(1);
        let rows: Vec<AnyElement> = shown
            .iter()
            .enumerate()
            .map(|(row, (i, g))| self.render_game_row(t, g, i + 1, *i > 0, row == last, cx))
            .collect();

        let marks = div()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(6.0))
            .children(status_mark(t, s.included, s.checked, s.needs_check()))
            .child(pill(
                t.text_secondary,
                t.bg_tile,
                count(games.len(), "game"),
            ));
        let title_line = div()
            .flex_1()
            .min_w_0()
            .text_sm()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(t.text_primary)
            .child(title.to_string());

        let sid_click = sid.clone();
        let header = div()
            .id(SharedString::from(format!("set-hdr-{sid}")))
            .pl(px(14.0))
            .pr_3()
            .py(px(10.0))
            .rounded_t(px(11.0))
            .when(rows.is_empty(), |d| d.rounded_b(px(11.0)))
            .when(selected, |d| d.bg(t.accent_soft))
            .flex()
            .flex_col()
            .gap(px(3.0))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select_item(Some(Selection::Set(sid_click.clone())), true, cx);
            }))
            .map(|d| match round {
                Some(round) => d
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .text_color(t.text_secondary)
                                    .child(round.to_string()),
                            )
                            .child(marks),
                    )
                    .child(div().flex().child(title_line)),
                None => d.child(
                    div()
                        .flex()
                        .items_start()
                        .gap_2()
                        .child(title_line)
                        .child(marks),
                ),
            })
            .child(
                div()
                    .flex()
                    .justify_between()
                    .text_xs()
                    .text_color(t.text_secondary)
                    .child(figures(format!(
                        "{} – {}",
                        format_hms(s.start),
                        format_hms(s.end)
                    )))
                    .child(figures(format_hms(s.end - s.start))),
            )
            .children(s.flags.iter().map(|f| flag_line(t, f.message.clone()).mt_1()))
            .when(selected, |d| {
                d.child(self.render_set_actions(t, index, s, cx))
                    .relative()
                    .child(self.reveal_marker())
            });

        div()
            .id(SharedString::from(format!("set-card-{sid}")))
            .w_full()
            .flex_shrink_0()
            .relative()
            .rounded_xl()
            .bg(t.bg_surface)
            .border_1()
            .border_color(if selected { t.accent } else { t.hairline })
            .when(!s.included, |d| d.opacity(0.5))
            .flex()
            .flex_col()
            .child(header)
            .children(rows)
            // Last, so a selected row's tint does not cover the set colour.
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(10.0))
                    .bottom(px(10.0))
                    .w(px(3.0))
                    .rounded_r(px(3.0))
                    .bg(t.set_color(index)),
            )
            .into_any_element()
    }

    fn render_set_actions(
        &self,
        t: &Theme,
        index: usize,
        s: &VodSet,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let has_next = self
            .model
            .as_ref()
            .is_some_and(|m| index + 1 < m.project.sets.len());
        let sid = &s.id;
        let (rename, join, include, unapprove) =
            (sid.clone(), sid.clone(), sid.clone(), sid.clone());
        // These sit inside the clickable header, so each click stops here.
        let approve = if s.checked {
            row_button(t, format!("chk-{sid}"), "Unapprove").on_click(cx.listener(
                move |this, _, _, cx| {
                    cx.stop_propagation();
                    if let Some(m) = &mut this.model {
                        m.set_set_checked(&unapprove, false);
                        this.save_now();
                        cx.notify();
                    }
                },
            ))
        } else {
            row_approve_button(t, format!("chk-{sid}")).on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.approve_and_next(cx);
            }))
        };
        let skip = row_button(
            t,
            format!("inc-{sid}"),
            if s.included { "Skip" } else { "Include" },
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            cx.stop_propagation();
            if let Some(m) = &mut this.model {
                m.toggle_set_included(&include);
                this.save_now();
                cx.notify();
            }
        }));
        let rename = row_button(t, format!("ren-{sid}"), "Rename").on_click(cx.listener(
            move |this, _, w, cx| {
                cx.stop_propagation();
                this.open_rename_prompt(Selection::Set(rename.clone()), w, cx);
            },
        ));
        let mut cells = vec![
            approve.into_any_element(),
            skip.into_any_element(),
            rename.into_any_element(),
        ];
        if has_next {
            let join = row_button(t, format!("join-{sid}"), "Join Next").on_click(cx.listener(
                move |this, _, _, cx| {
                    cx.stop_propagation();
                    if this
                        .model
                        .as_mut()
                        .is_some_and(|m| m.join_set_with_next(&join))
                    {
                        this.after_edit(cx);
                    }
                },
            ));
            cells.push(join.into_any_element());
        }
        action_grid(cells).pt(px(6.0)).into_any_element()
    }

    fn render_game_row(
        &self,
        t: &Theme,
        g: &Game,
        num: usize,
        can_break_set: bool,
        last: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let gid = g.id.clone();
        let selected = matches!(&self.selected, Some(Selection::Game(id)) if id == &g.id);
        let title = if g.label.is_empty() {
            format!("Game {num}")
        } else {
            format!("Game {num} · {}", g.label)
        };
        let hover = if selected { t.accent_soft } else { t.bg_tile };
        let gid_select = gid.clone();
        let gid_split = gid.clone();

        div()
            .id(SharedString::from(format!("game-row-{gid}")))
            .w_full()
            .flex_shrink_0()
            .relative()
            .pl(px(14.0))
            .pr_3()
            .py_2()
            .border_t_1()
            .border_color(t.hairline)
            .when(last, |d| d.rounded_b(px(11.0)))
            .when(selected, |d| d.bg(t.accent_soft))
            .hover(|s| s.bg(hover))
            .when(!g.included, |d| d.opacity(0.5))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select_item(Some(Selection::Game(gid_select.clone())), true, cx);
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex_shrink_0()
                            .w(px(72.0))
                            .h(px(41.0))
                            .rounded_md()
                            .bg(t.bg_media)
                            .overflow_hidden()
                            .when_some(self.textures.get_thumb(&g.id), |d, thumb| {
                                d.child(
                                    img(thumb)
                                        .size_full()
                                        .rounded_md()
                                        .object_fit(ObjectFit::Cover),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_sm()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(t.text_primary)
                                            .child(title),
                                    )
                                    .children(status_mark(
                                        t,
                                        g.included,
                                        g.checked,
                                        g.needs_check(),
                                    )),
                            )
                            .when_some(g.ocr_players.clone(), |d, players| {
                                d.child(
                                    div()
                                        .truncate()
                                        .text_xs()
                                        .text_color(t.text_secondary)
                                        .child(players),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .flex_col()
                            .items_end()
                            .gap(px(2.0))
                            .text_xs()
                            .child(figures(format_hms(g.start)).text_color(t.text_primary))
                            .child(figures(format_hms(g.end - g.start)).text_color(t.text_secondary)),
                    ),
            )
            .when_some(g.recommended_split.clone(), |d, reason| {
                d.child(
                    div()
                        .pl_2()
                        .pr(px(4.0))
                        .py(px(4.0))
                        .rounded_lg()
                        .bg(t.warn_soft)
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .text_color(t.warn_text)
                                .child(reason),
                        )
                        .child(
                            tinted_button(
                                format!("rec-split-{gid_split}"),
                                "Split Set",
                                t.on_status,
                                t.warn,
                            )
                            .h(px(22.0))
                            .px_2()
                            .rounded_md()
                            .font_weight(FontWeight::SEMIBOLD)
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.start_set_at(&gid_split, cx);
                                },
                            )),
                        ),
                )
            })
            .when(selected, |d| {
                d.children(g.flags.iter().map(|f| flag_line(t, f.message.clone())))
                    .child(self.render_game_actions(t, g, can_break_set, cx))
                    .child(self.reveal_marker())
            })
            .into_any_element()
    }

    fn render_game_actions(
        &self,
        t: &Theme,
        g: &Game,
        can_break_set: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let gid = &g.id;
        let [rename, split, merge, new_set, include, unapprove] =
            std::array::from_fn(|_| gid.clone());
        let can_merge = self
            .model
            .as_ref()
            .is_some_and(|m| m.can_merge_with_next(gid));
        // These sit inside the clickable row, so each click stops here.
        let approve = if g.checked {
            row_button(t, format!("gchk-{gid}"), "Unapprove").on_click(cx.listener(
                move |this, _, _, cx| {
                    cx.stop_propagation();
                    if let Some(m) = &mut this.model {
                        m.set_game_checked(&unapprove, false);
                        this.save_now();
                        cx.notify();
                    }
                },
            ))
        } else {
            row_approve_button(t, format!("gchk-{gid}")).on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.approve_and_next(cx);
            }))
        };
        let skip = row_button(
            t,
            format!("ginc-{gid}"),
            if g.included { "Skip" } else { "Include" },
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            cx.stop_propagation();
            if let Some(m) = &mut this.model {
                m.toggle_game_included(&include);
                this.save_now();
                cx.notify();
            }
        }));
        let rename = row_button(t, format!("gren-{gid}"), "Rename").on_click(cx.listener(
            move |this, _, w, cx| {
                cx.stop_propagation();
                this.open_rename_prompt(Selection::Game(rename.clone()), w, cx);
            },
        ));
        let split = row_button(t, format!("gsplit-{gid}"), "Split Here").on_click(cx.listener(
            move |this, _, _, cx| {
                cx.stop_propagation();
                this.split_at_playhead(&split, cx);
            },
        ));
        let mut cells = vec![
            approve.into_any_element(),
            skip.into_any_element(),
            rename.into_any_element(),
            split.into_any_element(),
        ];
        if can_merge {
            let merge = row_button(t, format!("gmerge-{gid}"), "Merge Next").on_click(cx.listener(
                move |this, _, _, cx| {
                    cx.stop_propagation();
                    if this
                        .model
                        .as_mut()
                        .is_some_and(|m| m.merge_with_next(&merge))
                    {
                        this.after_edit(cx);
                    }
                },
            ));
            cells.push(merge.into_any_element());
        }
        if can_break_set {
            let new_set = row_button(t, format!("gbrk-{gid}"), "New Set").on_click(cx.listener(
                move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.start_set_at(&new_set, cx);
                },
            ));
            cells.push(new_set.into_any_element());
        }
        action_grid(cells).into_any_element()
    }

    /// Invisible layer over the selected row. After a selection change it scrolls the row into view.
    fn reveal_marker(&self) -> impl IntoElement {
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
                    (f32::from(row.top()), f32::from(row.bottom())),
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

/// How far the content must move to show `row` inside `view`, with a margin. A row taller than the
/// view shows its top.
fn reveal_shift(row: (f32, f32), view: (f32, f32)) -> f32 {
    const MARGIN: f32 = 12.0;
    let to_top = view.0 + MARGIN - row.0;
    let to_bottom = view.1 - MARGIN - row.1;
    if to_top > 0.0 {
        to_top
    } else {
        to_bottom.min(0.0).max(to_top)
    }
}

#[cfg(test)]
mod tests {
    use super::{reveal_shift, split_title};

    #[test]
    fn reveal_moves_only_as_far_as_needed() {
        let view = (100.0, 500.0);
        assert_eq!(reveal_shift((150.0, 250.0), view), 0.0);
        assert_eq!(reveal_shift((40.0, 140.0), view), 72.0);
        assert_eq!(reveal_shift((450.0, 550.0), view), -62.0);
        assert_eq!(reveal_shift((300.0, 900.0), view), -188.0, "tall row shows its top");
    }

    #[test]
    fn titles_split_only_when_they_are_round_and_matchup() {
        assert_eq!(
            split_title("Winners Final - Light vs Tweek"),
            (Some("Winners Final"), "Light vs Tweek")
        );
        assert_eq!(split_title("Light vs Tweek"), (None, "Light vs Tweek"));
        assert_eq!(split_title("Day 1 - Friendlies"), (None, "Day 1 - Friendlies"));
    }
}
