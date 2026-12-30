//! Editor: top bar, video stage, set ribbon, transport, caption and the trim drawer.

use gpui::{
    AnyElement, Context, FontWeight, ObjectFit, Pixels, SharedString, Size, div, img, prelude::*,
    px,
};
use std::rc::Rc;
use std::time::Instant;
use vod_core::model::{Edge, SAME_TIME, Selection};
use vod_core::types::{ExportState, Game, Media, VodSet, format_hms};

use crate::icons;
use crate::labels::{game_reasons, game_title, set_reasons, set_title};
use crate::popover::{Field, Popover};
use crate::theme::{
    CAPTION_TITLE, CONTROL, META, RIBBON_NUM, ROW, Theme, TypeExt, on_media, tabular,
};
use crate::timeline::{
    CutDelta, GHOST_DURATION, Ribbon, TimelineDrag, ZOOM_H, ZoomStrip, render_ribbon,
    render_zoomed_timeline,
};
use crate::widgets::{
    anchor_probe, colored_action, count, dot, figures, format_tenths, icon_button, matchup,
    primary_button, pulsing_dot, text_action,
};
use crate::{Tone, VodSplitterApp, file_name};

pub const PANE_W: f32 = 380.0;
const TOP_BAR_H: f32 = 44.0;
const TRANSPORT_H: f32 = 44.0;
const CAPTION_H: f32 = 60.0;
const FRAMES_TRAY_H: f32 = 120.0;
/// Top bar, ribbon, zoomed trim bar, transport and caption: what the stage leaves room for.
const FIXED_H: f32 = TOP_BAR_H + 52.0 + ZOOM_H + TRANSPORT_H + CAPTION_H;

/// Frame-step sizes cycled by the compact `±1s` pill in the Edge frames tray.
const EDGE_STEP_OPTIONS: [f64; 5] = [0.0, 0.5, 1.0, 2.0, 10.0];

fn next_edge_spacing(cur: f64) -> f64 {
    let at = EDGE_STEP_OPTIONS
        .iter()
        .position(|v| (v - cur).abs() < 0.01);
    EDGE_STEP_OPTIONS[at.map_or(2, |i| (i + 1) % EDGE_STEP_OPTIONS.len())]
}

fn edge_step_pill_label(spacing: f64) -> String {
    if spacing <= 0.0 {
        "±1f".into()
    } else if (spacing.fract()).abs() < 0.01 {
        format!("±{spacing:.0}s")
    } else {
        format!("±{spacing:.1}s")
    }
}

/// Speeds the transport cycles through.
const RATES: [f64; 4] = [1.0, 1.5, 2.0, 0.5];

fn next_rate(rate: f64) -> f64 {
    let at = RATES.iter().position(|r| (r - rate).abs() < 0.05);
    RATES[at.map_or(0, |i| (i + 1) % RATES.len())]
}

/// Stage height: the video at full column width, or what is left of the window if that is less.
fn stage_height(col_w: f32, win_h: f32, media: &Media, frames_open: bool) -> f32 {
    let ratio = if media.width > 0 && media.height > 0 {
        media.height as f32 / media.width as f32
    } else {
        9.0 / 16.0
    };
    let room = win_h - FIXED_H - if frames_open { FRAMES_TRAY_H } else { 0.0 };
    (col_w * ratio).min(room).max(200.0).floor()
}

/// Label for an edge frame `steps` away from its cut. A `spacing` of zero means single frames.
fn edge_label(edge: Edge, steps: i32, spacing: f64) -> String {
    match (steps, edge) {
        (0, Edge::Start) => "Start".into(),
        (0, Edge::End) => "End".into(),
        _ if spacing <= 0.0 => format!("{steps:+}f"),
        _ => format!("{:+}s", steps as f64 * spacing),
    }
}

/// Times of the six edge frames: one step either side of the start cut, then of the end cut.
pub fn edge_times(start: f64, end: f64, step: f64, duration: f64) -> [f64; 6] {
    [
        start - step,
        start,
        start + step,
        end - step,
        end,
        end + step,
    ]
    .map(|t| t.clamp(0.0, duration.max(0.0)))
}

/// Steps from the cut for each edge frame.
const EDGE_STEPS: [i32; 3] = [-1, 0, 1];

/// What the caption says about the selection.
struct Caption {
    title: String,
    /// Shown in the empty field while renaming.
    placeholder: String,
    context: Vec<String>,
    reasons: Vec<String>,
    included: bool,
    /// The scan recommends that a new set starts inside this one.
    split: bool,
}

// Actions on the selected set or game
impl VodSplitterApp {
    pub(crate) fn selected_set(&self) -> Option<(usize, &VodSet)> {
        let id = self.selected_set_id()?;
        let sets = &self.model.as_ref()?.project.sets;
        let i = sets.iter().position(|s| s.id == id)?;
        Some((i, &sets[i]))
    }

    /// The selected set, or the one the selected game is in.
    pub(crate) fn selected_set_id(&self) -> Option<String> {
        match self.selected.as_ref()? {
            Selection::Set(id) => Some(id.clone()),
            Selection::Game(_) => self.selected_game()?.set_id.clone(),
        }
    }

    fn selected_game(&self) -> Option<&Game> {
        let Some(Selection::Game(id)) = &self.selected else {
            return None;
        };
        let games = &self.model.as_ref()?.project.games;
        games.iter().find(|g| &g.id == id)
    }

    pub(crate) fn games_of(&self, set_id: Option<&str>) -> Vec<&Game> {
        let games = self.model.iter().flat_map(|m| &m.project.games);
        games.filter(|g| g.set_id.as_deref() == set_id).collect()
    }

    pub(crate) fn selection_needs_check(&self) -> bool {
        match &self.selected {
            Some(Selection::Game(_)) => self.selected_game().is_some_and(Game::needs_check),
            Some(Selection::Set(_)) => self.selected_set().is_some_and(|(_, s)| s.needs_check()),
            None => false,
        }
    }

    pub(crate) fn can_join_next(&self) -> bool {
        let sets = self.model.as_ref().map_or(0, |m| m.project.sets.len());
        self.selected_set().is_some_and(|(i, _)| i + 1 < sets)
    }

    /// A set can start at any of its games but the first.
    pub(crate) fn can_start_set(&self, game_id: &str) -> bool {
        self.selected_game().is_some_and(|g| {
            g.set_id.is_some()
                && self.games_of(g.set_id.as_deref()).first().map(|g| g.id.as_str())
                    != Some(game_id)
        })
    }

    /// Game where the scan recommends that a new set starts: the selected one, or the first in the
    /// selected set.
    fn recommended_split(&self) -> Option<String> {
        let candidates = match self.selected.as_ref()? {
            Selection::Game(_) => vec![self.selected_game()?],
            Selection::Set(id) => {
                let (_, set) = self.selected_set()?;
                if set.checked {
                    return None;
                }
                self.games_of(Some(id)).into_iter().skip(1).collect()
            }
        };
        let hit = candidates.into_iter().find(|g| g.recommended_split.is_some());
        hit.map(|g| g.id.clone())
    }

    fn start_set_at(&mut self, game_id: &str, cx: &mut Context<Self>) {
        let split = self.model.as_mut().and_then(|m| m.break_set_at(game_id));
        if split.is_some() {
            self.after_edit(cx);
        }
    }

    pub(crate) fn start_set_here(&mut self, cx: &mut Context<Self>) {
        if let Some(Selection::Game(id)) = self.selected.clone() {
            self.start_set_at(&id, cx);
        }
    }

    pub(crate) fn join_with_next(&mut self, cx: &mut Context<Self>) {
        if let (Some(Selection::Set(id)), Some(m)) = (&self.selected, &mut self.model) {
            if m.join_set_with_next(id) {
                self.after_edit(cx);
            }
        }
    }

    pub(crate) fn merge_with_next(&mut self, cx: &mut Context<Self>) {
        if let (Some(Selection::Game(id)), Some(m)) = (&self.selected, &mut self.model) {
            if m.merge_with_next(id) {
                self.after_edit(cx);
            }
        }
    }

    fn playhead(&self) -> f64 {
        self.player.as_ref().map_or(0.0, |p| p.current_time())
    }

    pub(crate) fn add_game_at_playhead(&mut self, cx: &mut Context<Self>) {
        let at = self.playhead();
        if let Some(m) = &mut self.model {
            let id = m.add_game(at, at + 120.0);
            self.save_now();
            self.select_item(Some(Selection::Game(id)), false, cx);
            // A new game has made-up cuts, so they are what comes next.
            self.open_trim(cx);
        }
    }

    fn split_here(&mut self, cx: &mut Context<Self>) {
        let at = self.playhead();
        let (Some(Selection::Game(id)), Some(m)) = (&self.selected, &mut self.model) else {
            return;
        };
        match m.split_game(id, at) {
            Some(new_id) => {
                self.save_now();
                self.select_item(Some(Selection::Game(new_id)), false, cx);
            }
            None => {
                self.set_status(Tone::Info, "Move the playhead inside this game to split it");
                cx.notify();
            }
        }
    }

    fn toggle_included(&mut self, cx: &mut Context<Self>) {
        let (Some(sel), Some(m)) = (&self.selected, &mut self.model) else {
            return;
        };
        match sel {
            Selection::Game(id) => m.toggle_game_included(id),
            Selection::Set(id) => m.toggle_set_included(id),
        };
        self.save_now();
        cx.notify();
    }

    fn caption(&self) -> Option<Caption> {
        let numbered = self.selected_set().map(|(i, s)| set_title(i, s));
        let split = self.recommended_split().is_some();
        match self.selected.as_ref()? {
            Selection::Set(_) => {
                let (i, set) = self.selected_set()?;
                let (round, title) = numbered?;
                let games = self.games_of(Some(&set.id));
                let mut context: Vec<String> = round.map(str::to_string).into_iter().collect();
                context.push(count(games.len(), "game"));
                context.push(format_hms(self.shown_length()));
                Some(Caption {
                    title,
                    placeholder: format!("Set {}", i + 1),
                    context,
                    reasons: set_reasons(set, &games),
                    included: set.included,
                    split,
                })
            }
            Selection::Game(id) => {
                let game = self.selected_game()?;
                let siblings = self.games_of(game.set_id.as_deref());
                let n = siblings.iter().position(|g| &g.id == id)? + 1;
                let name = game_title(n, game);
                let length = format_hms(self.shown_length());
                let (title, context) = match numbered {
                    Some((round, title)) => {
                        let round = round.map(str::to_string);
                        (title, round.into_iter().chain([name, length]).collect())
                    }
                    None => (name, vec!["Not in a set".into(), length]),
                };
                Some(Caption {
                    title,
                    placeholder: format!("Game {n}"),
                    context,
                    reasons: game_reasons(game),
                    included: game.included,
                    split,
                })
            }
        }
    }

    fn shown_length(&self) -> f64 {
        self.shown_range().map_or(0.0, |(s, e)| e - s)
    }
}

// Views
impl VodSplitterApp {
    pub(crate) fn render_editor(
        &self,
        t: &Theme,
        view: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(model) = &self.model else {
            return div().into_any_element();
        };
        let playhead = self.playhead();
        let weak = cx.entity().downgrade();
        let ribbon = render_ribbon(
            t,
            Ribbon::new(t, &model.project, self.selected.as_ref(), playhead),
            Rc::clone(&self.overview_bounds),
            move |x, click_count, cx| {
                let _ = weak.update(cx, |app, cx| {
                    app.grab_timeline(TimelineDrag::Overview, x, click_count, cx);
                });
            },
        );
        let stage_h = stage_height(
            f32::from(view.width) - PANE_W,
            f32::from(view.height),
            &model.project.media,
            self.trim_open,
        );

        div()
            .size_full()
            .flex()
            .flex_col()
            .child(self.render_top_bar(t, cx))
            .children(self.render_error_row(t, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .child(self.render_stage(t, stage_h, cx))
                            .child(ribbon)
                            .children(self.render_zoomed_bar(t, playhead, cx))
                            .child(self.render_transport(t, playhead, cx))
                            .children(self.render_caption(t, cx))
                            .when(self.trim_open, |d| {
                                d.children(self.render_edge_frames_tray(t, cx))
                            }),
                    )
                    .child(self.render_set_list(t, cx)),
            )
            .into_any_element()
    }

    /// Errors stay until closed. Everything else shows briefly in the top bar.
    fn render_error_row(&self, t: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let status = self.status.as_ref().filter(|s| s.tone == Tone::Error)?;
        Some(
            div()
                .w_full()
                .flex_shrink_0()
                .min_h(px(36.0))
                .py(px(4.0))
                .pl(px(20.0))
                .pr(px(16.0))
                .border_b_1()
                .border_color(t.hairline)
                .flex()
                .items_center()
                .gap(px(12.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .typ(CONTROL)
                        .text_color(t.danger)
                        .child(status.text.clone()),
                )
                .child(
                    icon_button(t, "dismiss-status", icons::CLOSE).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.status = None;
                            cx.notify();
                        },
                    )),
                )
                .into_any_element(),
        )
    }

    fn render_top_bar(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(model) = &self.model else {
            return div().into_any_element();
        };
        let proj = &model.project;
        let title = proj
            .tournament_name
            .clone()
            .unwrap_or_else(|| file_name(&proj.path));
        let meta = format!(
            "{} · {}",
            count(proj.sets.len(), "set"),
            format_hms(proj.media.duration)
        );
        let matching = self.startgg_task.is_some();

        div()
            .w_full()
            .flex_shrink_0()
            .h(px(TOP_BAR_H))
            .px(px(16.0))
            .bg(t.pane)
            .border_b_1()
            .border_color(t.hairline)
            .flex()
            .items_center()
            .gap(px(24.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .child(
                        icon_button(t, "back", icons::CHEVRON_LEFT)
                            .ml(px(-6.0))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_project();
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .ml(px(6.0))
                            .min_w_0()
                            .truncate()
                            .typ(ROW)
                            .font_weight(FontWeight::BOLD)
                            .child(title),
                    )
                    .child(
                        figures(meta)
                            .ml(px(12.0))
                            .typ(META)
                            .text_color(t.ink_2),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .children(self.render_status(t, cx))
                    .child(
                        text_action(t, "startgg", "Start.gg")
                            .relative()
                            .when(self.bracket_matched(), |d| d.child(dot(t.ok, 6.0)))
                            .when(matching, |d| d.opacity(0.4))
                            .child(anchor_probe(&self.startgg_anchor))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.startgg_task.is_none() {
                                    this.open_popover(Popover::StartGg, cx);
                                }
                            })),
                    )
                    .child(
                        icon_button(t, "more", icons::ELLIPSIS)
                            .relative()
                            .child(anchor_probe(&self.more_anchor))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open_popover(Popover::More, cx);
                            })),
                    )
                    .child(self.theme_toggle(t, cx))
                    .child(
                        primary_button(t, "open-export", "Export", 28.0, true)
                            .on_click(cx.listener(|this, _, _, cx| this.open_export_sheet(cx))),
                    ),
            )
            .into_any_element()
    }

    /// Running match, running or finished export, or the latest short-lived message.
    fn render_status(&self, t: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let quiet = || {
            div()
                .flex()
                .items_center()
                .gap(px(7.0))
                .typ(CONTROL)
                .text_color(t.ink_2)
        };
        if self.startgg_task.is_some() {
            let row = quiet().child(pulsing_dot("match-dot", t.ink_2));
            return Some(row.child("Matching bracket…").into_any_element());
        }
        let export = self
            .export_job
            .as_ref()
            .filter(|_| self.export_unseen && !self.export_open);
        if let Some(job) = export {
            let running = matches!(job.state, ExportState::Queued | ExportState::Running);
            let (label, color) = match job.state {
                ExportState::Done => ("Export done".to_string(), t.ok),
                ExportState::Failed => ("Export failed".to_string(), t.danger),
                ExportState::Canceled => ("Export canceled".to_string(), t.ink_2),
                _ => (format!("Exporting {:.0}%", job.progress * 100.0), t.ink_2),
            };
            return Some(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .when(running, |d| d.child(pulsing_dot("export-dot", t.ink_2)))
                    .child(
                        colored_action("export-status", label, color, t.ink)
                            .font_features(tabular())
                            .on_click(cx.listener(|this, _, _, cx| this.open_export_sheet(cx))),
                    )
                    .into_any_element(),
            );
        }
        let status = self.status.as_ref().filter(|s| s.tone != Tone::Error)?;
        Some(
            quiet()
                .max_w(px(340.0))
                .child(figures(status.text.clone()).flex_shrink(1.0).min_w_0().truncate())
                .into_any_element(),
        )
    }

    fn render_stage(&self, t: &Theme, height: f32, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("video-stage")
            .w_full()
            .h(px(height))
            .min_h(px(200.0))
            .bg(t.media)
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| this.toggle_play(cx)))
            .children(self.textures.video_frame().map(|frame| {
                img(frame).size_full().object_fit(ObjectFit::Contain)
            }))
            .into_any_element()
    }

    fn render_transport(
        &self,
        t: &Theme,
        playhead: f64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let player = self.player.as_ref();
        let playing = player.is_some_and(|p| p.is_playing());
        let muted = player.is_some_and(|p| p.is_muted());
        let rate = player.map_or(1.0, |p| p.rate());
        let duration = self.model.as_ref().map_or(0.0, |m| m.project.media.duration);

        div()
            .w_full()
            .flex_shrink_0()
            .h(px(TRANSPORT_H))
            .px(px(20.0))
            .border_b_1()
            .border_color(t.hairline)
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(
                        icon_button(t, "play", if playing { icons::PAUSE } else { icons::PLAY })
                            .ml(px(-6.0))
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_play(cx))),
                    )
                    .child(
                        figures(format_tenths(playhead))
                            .ml(px(8.0))
                            .typ(CONTROL)
                            .text_color(t.ink),
                    )
                    .child(
                        figures(format!("/ {}", format_hms(duration)))
                            .ml(px(6.0))
                            .typ(CONTROL)
                            .text_color(t.ink_2),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .child(
                        text_action(t, "rate", format!("{rate}×"))
                            .min_w(px(28.0))
                            .justify_end()
                            .font_features(tabular())
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(p) = &this.player {
                                    p.set_rate(next_rate(p.rate()));
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        icon_button(
                            t,
                            "mute",
                            if muted { icons::VOLUME_OFF } else { icons::VOLUME },
                        )
                        .mr(px(-6.0))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_mute(cx))),
                    ),
            )
            .into_any_element()
    }

    fn render_caption(&self, t: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let c = self.caption()?;
        let title = if self.active_field == Some(Field::Rename) {
            self.render_rename_field(t, &c.placeholder, cx)
        } else {
            div()
                .truncate()
                .typ(CAPTION_TITLE)
                .child(matchup(t, &c.title))
                .into_any_element()
        };
        let mut context = c.context.join(" · ");
        if !c.included {
            context.push_str(" · Skipped");
        }
        let reason = (!c.reasons.is_empty()).then(|| c.reasons.join(" · "));
        let actions = self.render_item_actions(t, &c, cx);

        Some(
            div()
                .w_full()
                .flex_shrink_0()
                .h(px(CAPTION_H))
                .px(px(20.0))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(24.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(title)
                        .child(
                            div()
                                .flex()
                                .typ(META)
                                .font_features(tabular())
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .whitespace_nowrap()
                                        .text_color(t.ink_2)
                                        .child(context),
                                )
                                .children(reason.map(|text| {
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_color(t.warn_text)
                                        .child(format!("\u{a0}· {text}"))
                                })),
                        ),
                )
                .child(actions)
                .into_any_element(),
        )
    }

    fn render_item_actions(&self, t: &Theme, c: &Caption, cx: &mut Context<Self>) -> AnyElement {
        let is_game = matches!(self.selected, Some(Selection::Game(_)));
        let skip = if c.included { "Skip" } else { "Include" };
        let second = if is_game {
            text_action(t, "split-here", "Split here")
                .on_click(cx.listener(|this, _, _, cx| this.split_here(cx)))
        } else {
            text_action(t, "rename", "Rename")
                .on_click(cx.listener(|this, _, _, cx| this.start_rename(cx)))
        };
        let open = self.trim_open;
        let frames_toggle = div()
            .id("edge-frames-toggle")
            .h(px(26.0))
            .px(px(9.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(if open { t.hairline_strong } else { t.hairline })
            .bg(if open { t.row_selected } else { t.row_hover })
            .flex()
            .items_center()
            .gap(px(5.0))
            .typ(CONTROL)
            .text_color(t.ink)
            .cursor_pointer()
            .hover(move |s| s.bg(t.row_selected).border_color(t.hairline_strong))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_trim(cx)))
            .child("Edge frames")
            .child(
                icons::icon(
                    if open {
                        icons::CHEVRON_UP
                    } else {
                        icons::CHEVRON_DOWN
                    },
                    t.ink_2,
                )
                .size(px(12.0)),
            );

        div()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(16.0))
            .when(!c.reasons.is_empty(), |d| {
                d.child(
                    colored_action("looks-right", "Looks right ↩", t.ok, t.ink)
                        .font_weight(FontWeight::SEMIBOLD)
                        .on_click(cx.listener(|this, _, _, cx| this.approve_and_next(cx))),
                )
            })
            .when(c.split, |d| {
                d.child(
                    colored_action("start-set", "Start new set", t.warn_text, t.ink).on_click(
                        cx.listener(|this, _, _, cx| {
                            if let Some(id) = this.recommended_split() {
                                this.start_set_at(&id, cx);
                            }
                        }),
                    ),
                )
            })
            .child(frames_toggle)
            .child(second)
            .child(
                text_action(t, "skip", skip)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_included(cx))),
            )
            .child(
                icon_button(t, "item-more", icons::ELLIPSIS)
                    .relative()
                    .mr(px(-6.0))
                    .ml(px(-6.0))
                    .child(anchor_probe(&self.item_anchor))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.open_popover(Popover::Item, cx);
                    })),
            )
            .into_any_element()
    }

    /// Always-visible zoomed trim bar right beneath the whole-VOD ribbon.
    fn render_zoomed_bar(
        &self,
        t: &Theme,
        playhead: f64,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (orig_start, orig_end) = self.selected_range()?;
        let (start, end) = self.shown_range()?;
        let (win_start, win_end) = self.zoom_window()?;
        let m = self.model.as_ref()?;
        let sel = self.selected.as_ref()?;

        let accent = match sel {
            Selection::Set(id) => m
                .project
                .sets
                .iter()
                .position(|s| &s.id == id)
                .map_or(t.ink_2, |i| t.set_color(i)),
            Selection::Game(id) => m
                .project
                .games
                .iter()
                .find(|g| &g.id == id)
                .and_then(|g| g.set_id.as_ref())
                .and_then(|sid| m.project.sets.iter().position(|s| &s.id == sid))
                .map_or(t.ink_2, |i| t.set_color(i)),
        };

        let mut inner_cuts = Vec::new();
        let mut neighbors = Vec::new();
        match sel {
            Selection::Set(id) => {
                for g in &m.project.games {
                    if g.set_id.as_deref() == Some(id.as_str()) {
                        if g.start > start + 0.2 && g.start < end - 0.2 {
                            inner_cuts.push(g.start);
                        }
                        if g.end > start + 0.2 && g.end < end - 0.2 {
                            inner_cuts.push(g.end);
                        }
                    } else if g.end > win_start && g.start < win_end {
                        neighbors.push((g.start, g.end));
                    }
                }
            }
            Selection::Game(id) => {
                for g in &m.project.games {
                    if &g.id != id && g.end > win_start && g.start < win_end {
                        neighbors.push((g.start, g.end));
                    }
                }
            }
        }

        let delta = if let Some((edge, live_t)) = self.drag_cut {
            let from = match edge {
                Edge::Start => orig_start,
                Edge::End => orig_end,
            };
            let removed = match edge {
                Edge::Start => live_t > from,
                Edge::End => live_t < from,
            };
            Some(CutDelta {
                from,
                to: live_t,
                edge,
                removed,
                strength: 1.0,
                live: true,
            })
        } else if let Some((mut ghost, at)) = self.cut_ghost {
            let u = (Instant::now().saturating_duration_since(at).as_secs_f32()
                / GHOST_DURATION.as_secs_f32())
            .clamp(0.0, 1.0);
            ghost.strength = (1.0 - u * u).max(0.0);
            ghost.live = false;
            (ghost.strength > 0.01).then_some(ghost)
        } else {
            None
        };

        let weak = cx.entity().downgrade();
        Some(
            render_zoomed_timeline(
                t,
                ZoomStrip {
                    win_start,
                    win_end,
                    cut_start: start,
                    cut_end: end,
                    playhead,
                    accent,
                    active_drag: self.drag,
                    delta,
                    inner_cuts,
                    neighbors,
                },
                Rc::clone(&self.zoom_bounds),
                move |drag, x, cx| {
                    let _ = weak.update(cx, |app, cx| app.grab_timeline(drag, x, 1, cx));
                },
            )
            .into_any_element(),
        )
    }

    /// Opt-in Start/End edge-frame thumbnail tray below the caption.
    fn render_edge_frames_tray(&self, t: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (start, end) = self.shown_range()?;
        Some(
            div()
                .w_full()
                .flex_shrink_0()
                .h(px(FRAMES_TRAY_H))
                .border_t_1()
                .border_color(t.hairline)
                .px(px(20.0))
                .py(px(12.0))
                .flex()
                .justify_between()
                .gap(px(40.0))
                .child(self.render_edge_group(t, Edge::Start, start, cx))
                .child(self.render_edge_group(t, Edge::End, end, cx))
                .into_any_element(),
        )
    }

    fn render_edge_group(
        &self,
        t: &Theme,
        edge: Edge,
        cut: f64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (label, color, first, set_label, preview_label) = match edge {
            Edge::Start => ("Start", t.ok, 0, "Set I", "Preview Q"),
            Edge::End => ("End", t.warn_dot, 3, "Set O", "Preview W"),
        };
        let nudge = |id: &'static str, source, way: f64| {
            icon_button(t, id, source)
                .size(px(18.0))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.nudge_selected(edge, way * this.edge_step(), cx);
                }))
        };
        let (back, forward) = match edge {
            Edge::Start => ("start-back", "start-forward"),
            Edge::End => ("end-back", "end-forward"),
        };
        let header = div()
            .h(px(18.0))
            .flex()
            .items_center()
            .child(dot(color, 6.0))
            .child(
                div()
                    .ml(px(7.0))
                    .typ(CONTROL)
                    .child(label),
            )
            .child(
                figures(format_tenths(cut))
                    .ml(px(8.0))
                    .typ(CONTROL)
                    .text_color(t.ink_2),
            )
            .child(nudge(back, icons::CHEVRON_LEFT, -1.0).ml(px(6.0)))
            .child(nudge(forward, icons::CHEVRON_RIGHT, 1.0))
            .child(div().flex_1())
            .when(edge == Edge::Start, |d| {
                d.child(
                    div()
                        .id("edge-step-cycle")
                        .h(px(18.0))
                        .px(px(6.0))
                        .mr(px(10.0))
                        .rounded(px(4.0))
                        .border_1()
                        .border_color(t.hairline)
                        .bg(t.row_hover)
                        .flex()
                        .items_center()
                        .typ(RIBBON_NUM)
                        .font_features(tabular())
                        .text_color(t.ink)
                        .cursor_pointer()
                        .hover(move |s| s.bg(t.row_selected).border_color(t.hairline_strong))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.edge_spacing_s = next_edge_spacing(this.edge_spacing_s);
                            this.refresh_edge_frames();
                            cx.notify();
                        }))
                        .child(SharedString::from(edge_step_pill_label(self.edge_spacing_s))),
                )
            })
            .child(
                text_action(t, format!("set-{label}"), set_label)
                    .h(px(18.0))
                    .on_click(cx.listener(move |this, _, _, cx| this.cut_at_playhead(edge, cx))),
            )
            .child(
                text_action(t, format!("preview-{label}"), preview_label)
                    .h(px(18.0))
                    .ml(px(14.0))
                    .on_click(cx.listener(move |this, _, _, _| this.preview_cut(edge))),
            );

        let frames = EDGE_STEPS.into_iter().enumerate().map(|(k, step)| {
            self.render_edge_frame(t, edge, first + k, step, cut, cx)
        });
        div()
            .w(px(396.0))
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(header)
            .child(div().w_full().flex().gap(px(6.0)).children(frames))
            .into_any_element()
    }

    fn render_edge_frame(
        &self,
        t: &Theme,
        edge: Edge,
        idx: usize,
        step: i32,
        cut: f64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // Where a cut moved to `at` would land. Elsewhere than `at` means the frame is out of reach.
        let lands_at = |at: f64| {
            let (m, sel) = (self.model.as_ref()?, self.selected.as_ref()?);
            m.clamp_trim(sel, edge, at)
        };
        let at = self.edge_times.get(idx).copied().unwrap_or(cut);
        let is_cut = step == 0;
        let reachable = is_cut
            || ((at - cut).abs() > SAME_TIME
                && lands_at(at).is_some_and(|to| (to - at).abs() < SAME_TIME));
        let opacity = match (reachable, self.edge_loading) {
            (false, _) => 0.25,
            (_, true) => 0.4,
            _ => 1.0,
        };
        let cut_color = match edge {
            Edge::Start => t.ok,
            Edge::End => t.warn_dot,
        };
        let (text, plate) = on_media();
        div()
            .id(("edge-frame", idx))
            .flex_1()
            .min_w_0()
            .h(px(72.0))
            .relative()
            .overflow_hidden()
            .bg(t.media)
            .when(reachable, |d| {
                d.cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if is_cut {
                            this.seek(at);
                        } else {
                            this.trim_selected(edge, at, cx);
                        }
                    }))
            })
            .children(self.textures.edge_frame(idx).map(|frame| {
                img(frame)
                    .size_full()
                    .opacity(opacity)
                    .object_fit(ObjectFit::Cover)
            }))
            .child(
                div()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .px(px(5.0))
                    .py(px(1.0))
                    .bg(plate)
                    .typ(RIBBON_NUM)
                    .font_features(tabular())
                    .text_color(text)
                    .child(SharedString::from(edge_label(edge, step, self.edge_spacing_s))),
            )
            .when(is_cut, |d| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .border_2()
                        .border_color(cut_color),
                )
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edge_labels_follow_the_frame_step() {
        let start = EDGE_STEPS.map(|k| edge_label(Edge::Start, k, 0.5));
        assert_eq!(start, ["-0.5s", "Start", "+0.5s"]);
        let end = EDGE_STEPS.map(|k| edge_label(Edge::End, k, 0.5));
        assert_eq!(end, ["-0.5s", "End", "+0.5s"]);
        assert_eq!(edge_label(Edge::End, 1, 0.0), "+1f");
        assert_eq!(edge_label(Edge::Start, -1, 10.0), "-10s");
    }

    #[test]
    fn edge_frames_sit_on_both_sides_of_each_cut() {
        assert_eq!(
            edge_times(100.0, 200.0, 0.5, 900.0),
            [99.5, 100.0, 100.5, 199.5, 200.0, 200.5]
        );
        assert_eq!(
            edge_times(1.0, 899.0, 2.0, 900.0),
            [0.0, 1.0, 3.0, 897.0, 899.0, 900.0]
        );
    }

    #[test]
    fn the_stage_keeps_the_video_shape_until_the_window_is_short() {
        let hd = Media {
            width: 1280,
            height: 720,
            ..Default::default()
        };
        assert_eq!(stage_height(1000.0, 860.0, &hd, false), 562.0);
        assert_eq!(stage_height(1000.0, 860.0, &hd, true), 494.0);
        assert_eq!(stage_height(1000.0, 300.0, &hd, true), 200.0);
        assert_eq!(stage_height(1000.0, 860.0, &Media::default(), false), 562.0);
    }

    #[test]
    fn the_speed_control_cycles() {
        let mut rate = 1.0;
        let seen: Vec<f64> = (0..4)
            .map(|_| {
                rate = next_rate(rate);
                rate
            })
            .collect();
        assert_eq!(seen, [1.5, 2.0, 0.5, 1.0]);
    }
}
