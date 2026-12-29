//! Welcome form (VOD and optional bracket) and scan progress.

use gpui::{
    AnyElement, Context, ExternalPaths, FontWeight, MouseButton, MouseDownEvent, div, prelude::*,
    px, transparent_black,
};
use vod_core::startgg::parse_startgg_url;
use vod_core::types::{RecentItem, ScanProgress, format_hms};

use crate::icons::{self, icon};
use crate::popover::Field;
use crate::theme::{CONTROL, DISPLAY, LEAD, META, ROW, SHEET_TITLE, Theme, TypeExt};
use crate::widgets::{
    count, figures, format_bytes, hairline, icon_button, lead, primary_button, progress_line,
    text_action,
};
use crate::{Tone, VodSplitterApp, file_name};

pub const BAD_LINK: &str = "That isn't an event or bracket link.";
const COLUMN_W: f32 = 560.0;
const LABEL_W: f32 = 96.0;

/// A Start.gg link that names an event or a bracket, which is what a match needs.
pub fn link_ready(url: &str) -> bool {
    url.contains("start.gg/") && parse_startgg_url(url).is_ok()
}

fn ffmpeg_missing() -> &'static str {
    if cfg!(target_os = "macos") {
        "FFmpeg is missing. Run brew install ffmpeg, then reopen the app."
    } else if cfg!(target_os = "windows") {
        "FFmpeg is missing. Run winget install ffmpeg, then reopen the app."
    } else {
        "FFmpeg is missing. Install it with your package manager, then reopen the app."
    }
}

fn recent_summary(r: &RecentItem) -> String {
    format!(
        "{} · {} · {}",
        count(r.set_count, "set"),
        count(r.game_count, "game"),
        format_hms(r.duration)
    )
}

/// Progress as one sentence, its figures marked strong.
fn scan_sentence(p: &ScanProgress) -> Vec<(String, bool)> {
    let plain = |s: &str| (s.to_string(), false);
    let mut out = vec![(format!("{}. ", p.phase), false)];
    let speed = (p.speed >= 1.5).then(|| format!("{:.0}×", p.speed));
    match (p.eta_seconds, speed) {
        (Some(eta), Some(speed)) => out.extend([
            (format_hms(eta), true),
            plain(" left at "),
            (speed, true),
            plain("."),
        ]),
        (Some(eta), None) => out.extend([(format_hms(eta), true), plain(" left.")]),
        _ if p.elapsed_seconds >= 1.0 => {
            out.extend([(format_hms(p.elapsed_seconds), true), plain(" so far.")])
        }
        _ => {}
    }
    out
}

impl VodSplitterApp {
    /// Open canvas with one centred column, shared by the form and the scan.
    fn open_page(&self, t: &Theme, column: gpui::Div, cx: &mut Context<Self>) -> gpui::Div {
        div()
            .size_full()
            .relative()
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
                            .py(px(64.0))
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .child(column.w(px(COLUMN_W)).flex_shrink_0().flex().flex_col()),
                    ),
            )
            .child(
                div()
                    .absolute()
                    .top(px(16.0))
                    .right(px(16.0))
                    .child(self.theme_toggle(t, cx)),
            )
    }

    pub(crate) fn render_welcome(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let problem = match &self.ff {
            Err(_) => Some(ffmpeg_missing().to_string()),
            Ok(_) => self
                .status
                .as_ref()
                .filter(|s| s.tone == Tone::Error)
                .map(|s| s.text.clone()),
        };
        let focused = self.active_field == Some(Field::Welcome);
        let column = div()
            .child(div().typ(DISPLAY).child("Smash VOD Splitter"))
            .map(|d| match problem {
                Some(text) => d.child(
                    div()
                        .mt(px(12.0))
                        .mb(px(24.0))
                        .typ(CONTROL)
                        .text_color(t.danger)
                        .child(text),
                ),
                None => d.child(div().h(px(40.0))),
            })
            .child(hairline(t))
            .child(self.render_video_row(t, cx))
            .child(hairline(t))
            .child(self.render_link_row(t, focused, cx))
            .child(hairline(t).when(focused, |d| d.bg(t.focus)))
            .child(self.render_start_row(t, cx))
            .when(!self.recents.is_empty(), |d| {
                d.child(self.render_recents(t, cx))
            });

        let rim = t.focus;
        self.open_page(t, column, cx)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.active_field.is_some() {
                        this.blur_field();
                        cx.notify();
                    }
                }),
            )
            .border_2()
            .border_color(transparent_black())
            // The window takes a drop anywhere. The rim shows that it will.
            .drag_over::<ExternalPaths>(move |s, _, _, _| s.border_color(rim))
            .into_any_element()
    }

    fn render_video_row(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let link = t.link;
        let row = form_row(t, "Video")
            .id("video-row")
            .group("video-row")
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| this.open_file_dialog(cx)));
        let Some(path) = &self.onboarding_video else {
            return row
                .child(
                    div()
                        .typ(LEAD)
                        .group_hover("video-row", move |s| s.text_color(link))
                        .child("Choose or drop a file"),
                )
                .into_any_element();
        };
        let ink = t.ink;
        row.child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(12.0))
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis_middle()
                        .typ(ROW)
                        .font_weight(FontWeight::BOLD)
                        .child(file_name(path)),
                )
                .child(
                    figures(format_bytes(self.onboarding_size))
                        .typ(CONTROL)
                        .text_color(t.ink_2),
                ),
        )
        .child(
            div()
                .flex_shrink_0()
                .pl(px(16.0))
                .typ(CONTROL)
                .text_color(t.ink_2)
                .group_hover("video-row", move |s| s.text_color(ink))
                .child("Change"),
        )
        .into_any_element()
    }

    fn render_link_row(&self, t: &Theme, focused: bool, cx: &mut Context<Self>) -> AnyElement {
        let value = self.onboarding_url.value();
        let hint = "Paste a bracket link (optional)";
        form_row(t, "Start.gg")
            .id("link-row")
            .cursor_text()
            // The whole row focuses the field, not only its line of text.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    if focused {
                        cx.stop_propagation();
                    } else {
                        this.press_field(Field::Welcome, ev, cx);
                    }
                }),
            )
            .child(self.text_field(t, Field::Welcome, ROW, hint, cx))
            .when(link_ready(value.trim()), |d| {
                d.child(icon(icons::CHECK, t.ok).ml(px(12.0)))
            })
            .when(!value.is_empty(), |d| {
                d.child(
                    icon_button(t, "clear-link", icons::CLOSE)
                        .ml(px(4.0))
                        .mr(px(-6.0))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.onboarding_url.clear();
                            cx.notify();
                        })),
                )
            })
            .into_any_element()
    }

    /// Start button. Its room is kept before there is a VOD, so nothing moves when one lands.
    fn render_start_row(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let blocked = self.onboarding_url_blocks();
        let label = if self.onboarding_link().is_some() {
            "Split & match"
        } else {
            "Split into sets"
        };
        div()
            .relative()
            .h(px(60.0))
            .pt(px(24.0))
            .flex()
            .when(blocked, |d| {
                d.child(
                    div()
                        .absolute()
                        .top(px(4.0))
                        .left(px(LABEL_W))
                        .typ(META)
                        .text_color(t.warn_text)
                        .child(BAD_LINK),
                )
            })
            .when(self.onboarding_video.is_some(), |d| {
                let enabled = !blocked && self.ff.is_ok();
                d.child(
                    primary_button(t, "start-scan", label, 36.0, enabled).when(enabled, |d| {
                        d.on_click(cx.listener(|this, _, _, cx| this.start_onboarding(cx)))
                    }),
                )
            })
            .into_any_element()
    }

    fn render_recents(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let rows = self.recents.iter().take(4).enumerate().map(|(i, r)| {
            let path = r.path.clone();
            let (group, link) = (format!("recent-{i}"), t.link);
            div()
                .id(("recent", i))
                .group(group.clone())
                .w_full()
                .h(px(52.0))
                .border_t_1()
                .border_color(t.hairline)
                .flex()
                .items_center()
                .gap(px(24.0))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_recent(path.clone(), cx);
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis_middle()
                        .typ(ROW)
                        .group_hover(group, move |s| s.text_color(link))
                        .child(r.name.clone()),
                )
                .child(
                    figures(recent_summary(r))
                        .typ(CONTROL)
                        .text_color(t.ink_2),
                )
        });
        div()
            .mt(px(56.0))
            .flex()
            .flex_col()
            .child(
                div()
                    .pb(px(10.0))
                    .typ(META)
                    .text_color(t.ink_2)
                    .child("Recent"),
            )
            .children(rows)
            .into_any_element()
    }

    pub(crate) fn render_scanning(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let name = self.scanning_path.as_deref().map(file_name);
        let sentence = self.scan_progress.as_ref().map(scan_sentence);
        let sentence = sentence.unwrap_or_else(|| vec![("Starting.".into(), false)]);
        let parts: Vec<(&str, bool)> = sentence.iter().map(|(s, b)| (s.as_str(), *b)).collect();
        let overall = self.scan_progress.as_ref().map_or(0.0, |p| p.overall);

        let column = div()
            .child(
                div()
                    .typ(SHEET_TITLE)
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis_middle()
                    .child(name.unwrap_or_default()),
            )
            .child(lead(t, &parts).mt(px(8.0)))
            .child(progress_line(t, overall).mt(px(28.0)))
            .child(
                div()
                    .mt(px(16.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .typ(META)
                            .text_color(t.ink_2)
                            .when(self.pending_startgg_url.is_some(), |d| {
                                d.child("Then matching Start.gg bracket")
                            }),
                    )
                    .child(
                        text_action(t, "cancel-scan", "Cancel")
                            .on_click(cx.listener(|this, _, _, cx| this.cancel_scan(cx))),
                    ),
            );
        self.open_page(t, column, cx).into_any_element()
    }
}

/// 64 px row with a quiet label on the left.
fn form_row(t: &Theme, label: &'static str) -> gpui::Div {
    div()
        .w_full()
        .h(px(64.0))
        .flex_shrink_0()
        .flex()
        .items_center()
        .child(
            div()
                .w(px(LABEL_W))
                .flex_shrink_0()
                .typ(CONTROL)
                .text_color(t.ink_2)
                .child(label),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn the_scan_sentence_grows_as_figures_come_in() {
        let mut p = ScanProgress {
            phase: "Reading the match timer".into(),
            overall: 0.0,
            phase_progress: 0.0,
            scanned_to: 0.0,
            speed: 0.0,
            eta_seconds: None,
            elapsed_seconds: 0.2,
        };
        let text = |p: &ScanProgress| -> String {
            scan_sentence(p).iter().map(|(s, _)| s.as_str()).collect()
        };
        assert_eq!(text(&p), "Reading the match timer. ");
        p.elapsed_seconds = 5.0;
        assert_eq!(text(&p), "Reading the match timer. 0:05 so far.");
        p.eta_seconds = Some(130.0);
        p.speed = 41.3;
        assert_eq!(text(&p), "Reading the match timer. 2:10 left at 41×.");
        let strong: Vec<_> = scan_sentence(&p).into_iter().filter(|x| x.1).collect();
        assert_eq!(strong.len(), 2);
    }
}
