//! Welcome form (VOD + optional bracket) and scan progress.

use gpui::{
    AnyElement, Context, ExternalPaths, FontWeight, MouseButton, MouseDownEvent, MouseMoveEvent,
    SharedString, div, prelude::*, px,
};
use vod_core::startgg::parse_startgg_url;
use vod_core::types::format_hms;

use crate::theme::Theme;
use crate::widgets::{
    button, count, divider, dot, figures, format_bytes, ghost_button, pill, progress_bar,
    pulsing_dot, section_label,
};
use crate::{Tone, VodSplitterApp, file_name};

pub const URL_PLACEHOLDER: &str = "https://www.start.gg/tournament/.../brackets/...";
const CARD_W: f32 = 560.0;
/// Same height empty and filled, so the form does not move when a file lands.
const VIDEO_FIELD_H: f32 = 76.0;

/// A Start.gg link that names an event or a bracket, which is what a match needs.
pub fn link_ready(url: &str) -> bool {
    url.contains("start.gg/") && parse_startgg_url(url).is_ok()
}

impl VodSplitterApp {
    pub(crate) fn render_welcome(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let (engine_color, engine) = match &self.ff {
            Ok(_) => (t.ok, self.encoder_label().to_string()),
            Err(_) => (t.danger, "FFmpeg not found".to_string()),
        };

        let header = div()
            .w(px(CARD_W))
            .flex_shrink_0()
            .px_1()
            .flex()
            .items_end()
            .justify_between()
            .child(
                div()
                    .text_2xl()
                    .font_weight(FontWeight::BOLD)
                    .text_color(t.text_primary)
                    .child("Smash VOD Splitter"),
            )
            .child(
                div()
                    .pb_1()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_xs()
                    .text_color(t.text_secondary)
                    .child(dot(engine_color))
                    .child(engine),
            );

        let card = div()
            .w(px(CARD_W))
            .flex_shrink_0()
            .p_6()
            .rounded_xl()
            .bg(t.bg_surface)
            .border_1()
            .border_color(t.hairline)
            .flex()
            .flex_col()
            .gap_5()
            // The window takes a drop anywhere. The card shows that it will.
            .drag_over::<ExternalPaths>({
                let (accent, soft) = (t.accent, t.accent_soft);
                move |s, _, _, _| s.border_color(accent).bg(soft)
            })
            .child(self.render_video_field(t, cx))
            .child(divider(t))
            .child(self.render_url_field(t, cx))
            .when_some(
                self.status.clone().filter(|s| s.tone == Tone::Error),
                |d, s| {
                    d.child(
                        div()
                            .w_full()
                            .px_3()
                            .py_2()
                            .rounded_lg()
                            .bg(t.danger_soft)
                            .text_sm()
                            .text_color(t.danger_text)
                            .child(s.text),
                    )
                },
            )
            .child(self.render_scan_button(t, cx))
            .when(!self.recents.is_empty(), |d| {
                d.child(divider(t)).child(self.render_recents(t, cx))
            });

        div()
            .size_full()
            .relative()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.onboarding_url_focused {
                        this.blur_url_field(cx);
                    }
                }),
            )
            .child(
                div()
                    .id("welcome-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .child(
                        div()
                            .w_full()
                            .min_h_full()
                            .flex_shrink_0()
                            .py_12()
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .gap_4()
                            .child(header)
                            .child(card),
                    ),
            )
            .child(
                div()
                    .absolute()
                    .top_4()
                    .right_4()
                    .child(self.theme_toggle(t, cx)),
            )
            .into_any_element()
    }

    fn render_video_field(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let field = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(section_label(t, "Tournament VOD"));
        let accent = t.accent;

        let Some(path) = &self.onboarding_video else {
            return field
                .child(
                    div()
                        .id("welcome-drop-zone")
                        .w_full()
                        .h(px(VIDEO_FIELD_H))
                        .rounded_lg()
                        .bg(t.bg_app)
                        .border_1()
                        .border_dashed()
                        .border_color(t.hairline_strong)
                        .hover(|s| s.border_color(accent))
                        .drag_over::<ExternalPaths>(move |s, _, _, _| s.border_color(accent))
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap_1()
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| this.open_file_dialog(cx)))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.accent)
                                .child("Choose or drop a VOD"),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(t.text_muted)
                                .child("MP4 · MKV · MOV · TS · WebM"),
                        ),
                )
                .into_any_element();
        };

        field
            .child(
                div()
                    .w_full()
                    .h(px(VIDEO_FIELD_H))
                    .pl_4()
                    .pr_3()
                    .rounded_lg()
                    .bg(t.bg_app)
                    .border_1()
                    .border_color(t.hairline)
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .truncate()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.text_primary)
                                    .child(file_name(path)),
                            )
                            .child(
                                figures(format_bytes(self.onboarding_size))
                                    .text_xs()
                                    .text_color(t.text_secondary),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                button(t, "change-video", "Change")
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.open_file_dialog(cx)),
                                    ),
                            )
                            .child(ghost_button(t, "clear-video", "Clear").on_click(
                                cx.listener(|this, _, _, cx| this.clear_onboarding_video(cx)),
                            )),
                    ),
            )
            .into_any_element()
    }

    fn render_url_field(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let url = self.onboarding_url.value().trim();
        let focused = self.onboarding_url_focused;
        let hover = t.hairline_strong;

        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .h(px(20.0))
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(section_label(t, "Start.gg URL"))
                    .child(pill(t.text_secondary, t.bg_tile, "Optional"))
                    .child(div().flex_1())
                    .when(link_ready(url), |d| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .text_xs()
                                .text_color(t.ok_text)
                                .child(dot(t.ok))
                                .child("Bracket link ready"),
                        )
                    })
                    .when(!url.is_empty() && !link_ready(url), |d| {
                        d.child(
                            div()
                                .text_xs()
                                .text_color(t.warn_text)
                                .child("Paste an event or bracket URL, or clear"),
                        )
                    }),
            )
            .child(
                div()
                    .id("startgg-url-field")
                    .w_full()
                    .h(px(40.0))
                    .pl_4()
                    .pr_2()
                    .rounded_lg()
                    .bg(t.bg_app)
                    .border_1()
                    .border_color(if focused { t.accent } else { t.hairline })
                    .when(!focused, |d| d.hover(|s| s.border_color(hover)))
                    .flex()
                    .items_center()
                    .gap_2()
                    .cursor_text()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                            // The click that focuses selects all, so a paste replaces the old link.
                            this.onboarding_url_dragging = this.onboarding_url_focused;
                            if this.onboarding_url_focused {
                                this.onboarding_url.mouse_down(ev);
                            } else {
                                this.onboarding_url_focused = true;
                                this.onboarding_url.select_all();
                            }
                            // Stops here, so the form's own handler does not blur the field again.
                            this.focus_handle.focus(window, cx);
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
                    .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                        // Only once the field has focus: the focusing click keeps its select-all.
                        if this.onboarding_url_dragging && this.onboarding_url.mouse_drag(ev) {
                            cx.notify();
                        }
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(self.onboarding_url.render_line(t, focused, URL_PLACEHOLDER)),
                    )
                    .when(!self.onboarding_url.value().is_empty(), |d| {
                        d.child(ghost_button(t, "clear-url", "Clear").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.onboarding_url.clear();
                                cx.notify();
                            },
                        )))
                    }),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(t.text_muted)
                    .child("Auto-splits & titles sets"),
            )
            .into_any_element()
    }

    fn render_scan_button(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let ready = self.onboarding_video.is_some() && !self.onboarding_url_blocks();
        let label = if self.onboarding_url.value().trim().is_empty() {
            "Scan VOD"
        } else {
            "Scan & Match"
        };
        let hover = t.accent_fill_hover;
        div()
            .id("scan-btn")
            .w_full()
            .h(px(42.0))
            .rounded_lg()
            .flex()
            .items_center()
            .justify_center()
            .text_sm()
            .font_weight(FontWeight::SEMIBOLD)
            .map(|d| {
                if ready {
                    d.bg(t.accent_fill)
                        .hover(|s| s.bg(hover))
                        .text_color(t.on_accent)
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| this.start_onboarding(cx)))
                } else {
                    d.bg(t.bg_tile).text_color(t.text_muted)
                }
            })
            .child(label)
            .into_any_element()
    }

    fn render_recents(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let hover = t.bg_tile;
        div()
            .flex()
            .flex_col()
            .child(section_label(t, "Recent").pb_1())
            .children(self.recents.iter().take(5).enumerate().map(|(i, r)| {
                let path = r.path.clone();
                div()
                    .when(i > 0, |d| d.border_t_1().border_color(t.hairline))
                    .child(
                        div()
                            .id(("recent", i))
                            .mx(px(-8.0))
                            .px_2()
                            .h(px(40.0))
                            .rounded_md()
                            .hover(|s| s.bg(hover))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .gap_4()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_recent(path.clone(), cx);
                            }))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_sm()
                                    .text_color(t.text_primary)
                                    .child(r.name.clone()),
                            )
                            .children(
                                [
                                    (56.0, count(r.set_count, "set")),
                                    (64.0, count(r.game_count, "game")),
                                    (56.0, format_hms(r.duration)),
                                ]
                                .map(|(w, text)| {
                                    figures(text)
                                        .w(px(w))
                                        .flex()
                                        .justify_end()
                                        .text_xs()
                                        .text_color(t.text_secondary)
                                }),
                            ),
                    )
            }))
            .into_any_element()
    }

    pub(crate) fn render_scanning(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let name = self
            .scanning_path
            .as_deref()
            .map(file_name)
            .unwrap_or_default();
        let (phase, overall, speed, eta, elapsed) = match &self.scan_progress {
            Some(p) => (
                p.phase.clone(),
                p.overall,
                p.speed,
                p.eta_seconds,
                p.elapsed_seconds,
            ),
            None => ("Starting".into(), 0.0, 0.0, None, 0.0),
        };
        let stat = |label: &'static str, value: SharedString| {
            div()
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    figures(value)
                        .text_lg()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.text_primary),
                )
                .child(div().text_xs().text_color(t.text_secondary).child(label))
        };

        div()
            .size_full()
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .w(px(CARD_W))
                    .p_6()
                    .rounded_xl()
                    .bg(t.bg_surface)
                    .border_1()
                    .border_color(t.hairline)
                    .flex()
                    .flex_col()
                    .gap_5()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_base()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.text_primary)
                                    .child(name),
                            )
                            .child(
                                button(t, "cancel-scan-btn", "Cancel").on_click(cx.listener(
                                    |this, _, _, cx| this.cancel_scan(cx),
                                )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .text_xs()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .text_color(t.text_primary)
                                            .child(pulsing_dot("scan-dot", t.accent))
                                            .child(phase),
                                    )
                                    .when(self.pending_startgg_url.is_some(), |d| {
                                        d.child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(6.0))
                                                .text_color(t.text_secondary)
                                                .child(
                                                    div()
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(t.text_primary)
                                                        .child("1 Scan"),
                                                )
                                                .child("→")
                                                .child("2 Start.gg"),
                                        )
                                    }),
                            )
                            .child(progress_bar(t, overall.max(0.01), t.accent)),
                    )
                    .child(
                        div()
                            .flex()
                            .child(stat("Complete", format!("{:.0}%", overall * 100.0).into()))
                            .child(stat(
                                "Speed",
                                if speed > 1.0 {
                                    format!("{speed:.0}x").into()
                                } else {
                                    "–".into()
                                },
                            ))
                            .child(stat("Elapsed", format_hms(elapsed).into()))
                            .child(stat(
                                "Left",
                                eta.map(|e| format_hms(e).into())
                                    .unwrap_or_else(|| "–".into()),
                            )),
                    ),
            )
            .child(
                div()
                    .absolute()
                    .top_4()
                    .right_4()
                    .child(self.theme_toggle(t, cx)),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::link_ready;

    #[test]
    fn only_event_or_bracket_links_are_ready() {
        assert!(link_ready(
            "https://www.start.gg/tournament/x/event/ultimate-singles"
        ));
        assert!(link_ready(
            "https://www.start.gg/tournament/x/events/ultimate/brackets/12/345"
        ));
        assert!(!link_ready("https://www.start.gg/tournament/x"));
        assert!(!link_ready("https://example.com/tournament/x/event/y"));
        assert!(!link_ready(""));
    }
}
