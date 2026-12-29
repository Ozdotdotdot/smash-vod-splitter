//! Editor: top bar, video stage, transport, timelines and cut panel.

use gpui::{
    AnyElement, Context, FontWeight, ObjectFit, SharedString, div, img, prelude::*, px,
};
use std::rc::Rc;
use vod_core::model::{Edge, SAME_TIME, Selection};
use vod_core::types::{ExportState, Media, format_hms, format_timecode};

use crate::theme::{Theme, tabular};
use crate::timeline::{
    TimelineData, TimelineDrag, ZoomRange, render_overview_timeline, render_zoomed_timeline,
};
use crate::widgets::{
    button, dot, figures, ghost_button, key_hint, mini_button, primary_button, pulsing_dot,
    section_label, segment, segment_group, tinted_button,
};
use crate::{Tone, VodSplitterApp};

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

fn media_summary(m: &Media) -> String {
    format!(
        "{}p · {:.0}fps · {}",
        m.height,
        m.fps,
        format_hms(m.duration)
    )
}

impl VodSplitterApp {
    pub(crate) fn render_editor(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(model) = &self.model else {
            return div().into_any_element();
        };
        let proj = &model.project;
        let playhead = self
            .player
            .as_ref()
            .map(|p| p.current_time())
            .unwrap_or(0.0);

        let weak = cx.entity().downgrade();
        let overview = render_overview_timeline(
            t,
            TimelineData {
                duration: proj.media.duration,
                playhead,
                signal: proj.signal.clone(),
                sets: proj.sets.clone(),
                games: proj.games.clone(),
                selected: self.selected.clone(),
            },
            Rc::clone(&self.overview_bounds),
            move |x, cx| {
                let _ = weak.update(cx, |app, cx| {
                    app.grab_timeline(TimelineDrag::Overview, x, cx);
                });
            },
        );

        div()
            .size_full()
            .flex()
            .flex_col()
            .child(self.render_top_bar(t, cx))
            .when_some(
                self.status.clone().filter(|s| s.tone == Tone::Error),
                |d, s| {
                    d.child(
                        div()
                            .w_full()
                            .flex_shrink_0()
                            .px_4()
                            .py(px(6.0))
                            .bg(t.danger_soft)
                            .border_b_1()
                            .border_color(t.hairline)
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_xs()
                                    .text_color(t.danger_text)
                                    .child(s.text),
                            )
                            .child(mini_button(t, "dismiss-status", "Dismiss").on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.status = None;
                                    cx.notify();
                                }),
                            )),
                    )
                },
            )
            .when(self.confirm_rescan, |d| {
                d.child(self.render_rescan_bar(t, cx))
            })
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .p_3()
                            .flex()
                            .flex_col()
                            .gap(px(10.0))
                            .child(self.render_stage(t, cx))
                            .child(self.render_transport(t, playhead, cx))
                            .child(overview)
                            .child(self.render_cut_panel(t, playhead, cx)),
                    )
                    .child(self.render_sidebar(t, cx)),
            )
            .into_any_element()
    }

    fn render_rescan_bar(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        div()
            .w_full()
            .flex_shrink_0()
            .px_4()
            .py(px(6.0))
            .bg(t.warn_soft)
            .border_b_1()
            .border_color(t.hairline)
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t.text_primary)
                    .child("Rescan VOD? Existing trims and set names will be replaced."),
            )
            .child(
                button(t, "rescan-cancel", "Cancel")
                    .h(px(24.0))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.confirm_rescan = false;
                        cx.notify();
                    })),
            )
            .child(
                primary_button(t, "rescan-confirm", "Rescan")
                    .h(px(24.0))
                    .on_click(cx.listener(|this, _, _, cx| this.rescan(cx))),
            )
            .into_any_element()
    }

    /// Export progress or result while the sheet is closed. Opens the sheet.
    fn render_export_pill(&self, t: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let job = self
            .export_job
            .as_ref()
            .filter(|_| self.export_unseen && !self.export_open)?;
        let (label, text, soft) = match job.state {
            ExportState::Queued | ExportState::Running => (
                format!("Exporting {:.0}%", job.progress * 100.0),
                t.text_primary,
                t.accent_soft,
            ),
            ExportState::Done => ("Export done".into(), t.ok_text, t.ok_soft),
            ExportState::Failed => ("Export failed".into(), t.danger_text, t.danger_soft),
            ExportState::Canceled => ("Export canceled".into(), t.text_secondary, t.bg_tile),
        };
        Some(
            tinted_button("export-pill", label, text, soft)
                .h(px(26.0))
                .rounded_full()
                .font_features(tabular())
                .on_click(cx.listener(|this, _, _, cx| this.open_export_sheet(cx)))
                .into_any_element(),
        )
    }

    fn render_top_bar(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(model) = &self.model else {
            return div().into_any_element();
        };
        let proj = &model.project;
        let name = proj
            .path
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "video".into());
        let matching = self.startgg_task.is_some();
        let matched = self.bracket_matched();

        div()
            .w_full()
            .flex_shrink_0()
            .h(px(48.0))
            .px_3()
            .bg(t.bg_surface)
            .border_b_1()
            .border_color(t.hairline)
            .flex()
            .items_center()
            .gap_3()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        ghost_button(t, "back-btn", "←")
                            .text_base()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_project();
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.text_primary)
                            .child(name),
                    )
                    .child(
                        figures(media_summary(&proj.media))
                            .text_xs()
                            .text_color(t.text_secondary),
                    ),
            )
            .child(self.render_status_pill(t))
            .children(self.render_export_pill(t, cx))
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        ghost_button(t, "undo-btn", "Undo")
                            .when(!model.can_undo(), |s| s.opacity(0.4))
                            .on_click(cx.listener(|this, _, _, cx| this.undo(cx))),
                    )
                    .child(
                        ghost_button(t, "redo-btn", "Redo")
                            .when(!model.can_redo(), |s| s.opacity(0.4))
                            .on_click(cx.listener(|this, _, _, cx| this.redo(cx))),
                    )
                    .child(ghost_button(t, "rescan-btn", "Rescan").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.confirm_rescan = true;
                            cx.notify();
                        },
                    ))),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        button(t, "startgg-btn", "Start.gg")
                            .when(matched, |d| d.child(dot(t.ok)))
                            .when(matching, |d| d.opacity(0.5))
                            .on_click(cx.listener(|this, _, w, cx| {
                                if this.startgg_task.is_none() {
                                    this.open_startgg_prompt(w, cx);
                                }
                            })),
                    )
                    .child(self.theme_toggle(t, cx))
                    .child(primary_button(t, "open-export-btn", "Export").on_click(
                        cx.listener(|this, _, _, cx| this.open_export_sheet(cx)),
                    )),
            )
            .into_any_element()
    }

    /// Match progress, or the latest short-lived message.
    fn render_status_pill(&self, t: &Theme) -> AnyElement {
        let shell = div()
            .flex_shrink_0()
            .max_w(px(300.0))
            .h(px(26.0))
            .px(px(10.0))
            .rounded_full()
            .flex()
            .items_center()
            .gap(px(7.0))
            .text_xs()
            .font_weight(FontWeight::MEDIUM);
        if self.startgg_task.is_some() {
            return shell
                .bg(t.accent_soft)
                .text_color(t.text_primary)
                .child(pulsing_dot("match-dot", t.accent))
                .child("Start.gg matching…")
                .into_any_element();
        }
        match &self.status {
            Some(s) if s.tone != Tone::Error => {
                let (color, soft) = match s.tone {
                    Tone::Ok => (t.ok_text, t.ok_soft),
                    _ => (t.text_secondary, t.bg_tile),
                };
                shell
                    .bg(soft)
                    .text_color(color)
                    .child(figures(s.text.clone()).flex_shrink(1.0).min_w_0().truncate())
                    .into_any_element()
            }
            _ => div().into_any_element(),
        }
    }

    fn render_stage(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let banner = self.active_selection_banner();
        div()
            .id("video-viewport")
            .flex_1()
            .min_h(px(200.0))
            .w_full()
            .rounded_xl()
            .bg(t.bg_media)
            .border_1()
            .border_color(t.hairline)
            .overflow_hidden()
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| this.toggle_play(cx)))
            .map(|d| match self.textures.video_frame() {
                Some(frame) => d.child(
                    img(frame)
                        .size_full()
                        .rounded(px(11.0))
                        .object_fit(ObjectFit::Contain),
                ),
                None => d.child(
                    div()
                        .text_xs()
                        .text_color(t.on_media_muted)
                        .child("Loading"),
                ),
            })
            .when(!banner.is_empty(), |d| {
                d.child(
                    div()
                        .absolute()
                        .top_3()
                        .left_3()
                        .max_w(gpui::relative(0.8))
                        .px(px(10.0))
                        .py(px(4.0))
                        .rounded_full()
                        .bg(t.scrim)
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.on_media)
                        .child(div().truncate().child(banner)),
                )
            })
            .into_any_element()
    }

    fn render_transport(
        &self,
        t: &Theme,
        playhead: f64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (playing, rate, muted) = self
            .player
            .as_ref()
            .map(|p| (p.is_playing(), p.rate(), p.is_muted()))
            .unwrap_or((false, 1.0, false));
        let duration = self
            .model
            .as_ref()
            .map(|m| m.project.media.duration)
            .unwrap_or(0.0);
        let length = self.shown_range().map(|(s, e)| {
            let what = match self.selected {
                Some(Selection::Set(_)) => "Set",
                _ => "Game",
            };
            (what, format_hms(e - s))
        });

        div()
            .w_full()
            .flex_shrink_0()
            .px_2()
            .py(px(7.0))
            .rounded_xl()
            .bg(t.bg_panel)
            .border_1()
            .border_color(t.hairline)
            .flex()
            .items_center()
            .gap_2()
            .child(
                primary_button(t, "play-pause-btn", if playing { "Pause" } else { "Play" })
                    .w(px(66.0))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_play(cx))),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        button(t, "back-5s", "-5s")
                            .on_click(cx.listener(|this, _, _, _| this.seek_by(-5.0))),
                    )
                    .child(
                        button(t, "back-1f", "-1f")
                            .on_click(cx.listener(|this, _, _, _| this.seek_frames(-1.0))),
                    )
                    .child(
                        button(t, "fwd-1f", "+1f")
                            .on_click(cx.listener(|this, _, _, _| this.seek_frames(1.0))),
                    )
                    .child(
                        button(t, "fwd-5s", "+5s")
                            .on_click(cx.listener(|this, _, _, _| this.seek_by(5.0))),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .px_2()
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        figures(format_timecode(playhead))
                            .text_base()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.text_primary),
                    )
                    .child(
                        figures(format!("/ {}", format_hms(duration)))
                            .text_xs()
                            .text_color(t.text_muted),
                    ),
            )
            .when_some(length, |d, (what, len)| {
                d.child(
                    div()
                        .flex_shrink_0()
                        .pr_2()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(div().text_xs().text_color(t.text_secondary).child(what))
                        .child(
                            figures(len)
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.text_primary),
                        ),
                )
            })
            .child(segment_group(t).children([0.5f64, 1.0, 1.5, 2.0].map(|r| {
                segment(
                    t,
                    format!("rate-{r}"),
                    format!("{r}x"),
                    (rate - r).abs() < 0.05,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(p) = &this.player {
                        p.set_rate(r);
                        cx.notify();
                    }
                }))
            })))
            .child(
                button(t, "mute-btn", if muted { "Unmute" } else { "Mute" })
                    .w(px(66.0))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_mute(cx))),
            )
            .into_any_element()
    }

    fn render_cut_panel(
        &self,
        t: &Theme,
        playhead: f64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (Some((start, end)), Some((win_start, win_end))) =
            (self.shown_range(), self.zoom_window())
        else {
            return div().into_any_element();
        };
        let weak = cx.entity().downgrade();
        let zoom_bar = render_zoomed_timeline(
            t,
            ZoomRange {
                win_start,
                win_end,
                cut_start: start,
                cut_end: end,
            },
            playhead,
            Rc::clone(&self.zoom_bounds),
            move |drag, x, cx| {
                let _ = weak.update(cx, |app, cx| app.grab_timeline(drag, x, cx));
            },
        );

        let spacing = self.edge_spacing_s;
        let steps = [("1f", 0.0), ("0.5s", 0.5), ("2s", 2.0), ("10s", 10.0)].map(|(label, val)| {
            segment(
                t,
                format!("step-{label}"),
                label,
                (spacing - val).abs() < 0.01,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.edge_spacing_s = val;
                this.refresh_edge_frames();
                cx.notify();
            }))
        });

        div()
            .w_full()
            .flex_shrink_0()
            .p_3()
            .rounded_xl()
            .bg(t.bg_panel)
            .border_1()
            .border_color(t.hairline)
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.text_primary)
                            .child("Trim"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(section_label(t, "Frame step"))
                            .child(segment_group(t).children(steps)),
                    ),
            )
            .child(zoom_bar)
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .gap_4()
                    .child(self.render_edge_strip(t, Edge::Start, start, cx))
                    .child(self.render_edge_strip(t, Edge::End, end, cx)),
            )
            .into_any_element()
    }

    fn render_edge_strip(
        &self,
        t: &Theme,
        edge: Edge,
        cut: f64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (label, color, first, set_key, preview_key) = match edge {
            Edge::Start => ("Start", t.ok, 0, "I", "Q"),
            Edge::End => ("End", t.warn, 3, "O", "W"),
        };
        // Where a cut dragged to `at` would land. Elsewhere than `at` means the frame is out of reach.
        let lands_at = |at: f64| {
            let (m, sel) = (self.model.as_ref()?, self.selected.as_ref()?);
            m.clamp_trim(sel, edge, at)
        };
        let spacing = self.edge_spacing_s;

        let header = div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .child(dot(color))
            .child(
                div()
                    .pl(px(2.0))
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.text_primary)
                    .child(label),
            )
            .child(
                figures(format_timecode(cut))
                    .pl(px(2.0))
                    .text_xs()
                    .text_color(t.text_secondary),
            )
            .child(div().flex_1())
            .children([("‹", -1.0), ("›", 1.0)].map(|(glyph, way)| {
                mini_button(t, format!("nudge-{label}-{glyph}"), glyph)
                    .w(px(24.0))
                    .px_0()
                    .text_sm()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.nudge_selected(edge, way * this.edge_step(), cx);
                    }))
            }))
            .child(
                mini_button(t, format!("set-{label}"), "Set")
                    .px(px(6.0))
                    .gap(px(4.0))
                    .child(key_hint(set_key))
                    .on_click(cx.listener(move |this, _, _, cx| this.cut_at_playhead(edge, cx))),
            )
            .child(
                mini_button(t, format!("preview-{label}"), "Preview")
                    .px(px(6.0))
                    .gap(px(4.0))
                    .child(key_hint(preview_key))
                    .on_click(cx.listener(move |this, _, _, _| this.preview_cut(edge))),
            );

        let wells = EDGE_STEPS.into_iter().enumerate().map(|(k, step)| {
            let idx = first + k;
            let at = self.edge_times.get(idx).copied().unwrap_or(cut);
            let is_cut = step == 0;
            let reachable = is_cut
                || ((at - cut).abs() > SAME_TIME
                    && lands_at(at).is_some_and(|to| (to - at).abs() < SAME_TIME));
            let ring = if is_cut { color } else { t.hairline };
            let hover = if is_cut {
                color
            } else if reachable {
                t.accent
            } else {
                t.hairline
            };
            let frame_opacity = match (reachable, self.edge_loading) {
                (false, _) => 0.25,
                (_, true) => 0.4,
                _ => 1.0,
            };
            div()
                .id(SharedString::from(format!("edge-{label}-{k}")))
                .flex_1()
                .min_w_0()
                .h(px(80.0))
                .rounded_lg()
                .bg(t.bg_media)
                .border_2()
                .border_color(ring)
                .hover(|s| s.border_color(hover))
                .overflow_hidden()
                .relative()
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
                .when_some(self.textures.edge_frame(idx), |d, frame| {
                    d.child(
                        img(frame)
                            .size_full()
                            .rounded(px(6.0))
                            .opacity(frame_opacity)
                            .object_fit(ObjectFit::Cover),
                    )
                })
                .child(
                    div()
                        .absolute()
                        .bottom(px(3.0))
                        .left(px(3.0))
                        .px(px(5.0))
                        .rounded_sm()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .map(|d| {
                            if is_cut {
                                d.bg(color).text_color(t.on_status)
                            } else {
                                d.bg(t.scrim).text_color(if reachable {
                                    t.on_media
                                } else {
                                    t.on_media_muted
                                })
                            }
                        })
                        .child(edge_label(edge, step, spacing)),
                )
        });

        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_2()
            .child(header)
            .child(div().flex().flex_row().gap(px(6.0)).children(wells))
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
}
