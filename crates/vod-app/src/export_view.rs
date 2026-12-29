//! Export sheet.

use gpui::{AnyElement, Context, Div, FontWeight, SharedString, div, prelude::*, px};
use std::sync::atomic::Ordering;
use vod_core::types::{ExportFile, ExportJob, ExportMode, ExportState, format_hms};

use crate::theme::Theme;
use crate::widgets::{
    button, count, divider, figures, format_bytes, primary_button, progress_bar, section_label,
    segment, segment_group, tinted_button,
};
use crate::{ExportScope, VodSplitterApp};

fn state_label(state: ExportState) -> &'static str {
    match state {
        ExportState::Queued => "Queued",
        ExportState::Running => "Exporting",
        ExportState::Done => "Done",
        ExportState::Failed => "Failed",
        ExportState::Canceled => "Canceled",
    }
}

/// File name without its set folder, which repeats the set title.
fn clip_name(name: &str) -> &str {
    name.rsplit(['/', '\\']).next().unwrap_or(name)
}

fn file_status(f: &ExportFile, job: ExportState) -> String {
    match f.state {
        ExportState::Done => {
            let size = format_bytes(f.size_bytes);
            match lead_in(f) {
                Some(lead) => format!("-{lead:.1}s lead-in · {size}"),
                None => size,
            }
        }
        ExportState::Running => format!("{:.0}%", f.progress * 100.0),
        ExportState::Failed => f.error.clone().unwrap_or_else(|| "Failed".into()),
        // The export ended before it got to this file.
        ExportState::Queued if job != ExportState::Running => "Not exported".into(),
        other => state_label(other).into(),
    }
}

/// Seconds a Fast file begins before its cut, at the keyframe it had to start from.
fn lead_in(f: &ExportFile) -> Option<f64> {
    f.actual_start
        .map(|at| f.start - at)
        .filter(|lead| *lead > 0.05)
}

/// `3 / 12 files · 43% · 1213x · 0:18 left`
fn job_summary(job: &ExportJob) -> String {
    let done = job.files.iter().filter(|f| f.state == ExportState::Done);
    let mut parts = vec![format!(
        "{} / {}",
        done.count(),
        count(job.files.len(), "file")
    )];
    if job.state == ExportState::Running {
        parts.push(format!("{:.0}%", job.progress * 100.0));
    }
    if job.speed >= 0.5 {
        parts.push(format!("{:.0}x", job.speed));
    }
    if let (ExportState::Running, Some(eta)) = (job.state, job.eta_seconds) {
        parts.push(format!("{} left", format_hms(eta)));
    }
    parts.join(" · ")
}

fn error_box(t: &Theme, text: String) -> Div {
    div()
        .flex_shrink_0()
        .px_3()
        .py_2()
        .rounded_lg()
        .bg(t.danger_soft)
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(t.danger_text)
        .child(text)
}

impl VodSplitterApp {
    pub(crate) fn render_export_modal(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(model) = &self.model else {
            return div().into_any_element();
        };
        let proj = &model.project;
        let mode = proj.export_mode;
        let running = self.export_shared.is_some();
        let folder = proj
            .output_dir
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "Not chosen".into());

        let estimate = match self.export_plan.as_ref().map(|p| (&p.files, p.bytes)) {
            Some((Ok(files), bytes)) => {
                format!("{} · ~{}", count(files.len(), "file"), format_bytes(bytes))
            }
            Some((Err(_), _)) => "Nothing selected".into(),
            None => String::new(),
        };

        let scopes = [
            (ExportScope::SetsAndGames, "Sets + Games"),
            (ExportScope::SetsOnly, "Sets"),
            (ExportScope::GamesOnly, "Games"),
        ]
        .map(|(scope, label)| {
            segment(
                t,
                format!("scope-{label}"),
                label,
                self.export_scope == scope,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.export_shared.is_none() {
                    this.export_scope = scope;
                    this.export_error = None;
                    this.refresh_export_plan();
                    cx.notify();
                }
            }))
        });

        let hover = t.hairline_strong;
        let modes = [
            (
                ExportMode::Fast,
                "mode-fast",
                "Fast",
                "No re-encode · may start early".to_string(),
            ),
            (
                ExportMode::Exact,
                "mode-exact",
                "Exact",
                "Re-encodes · exact cuts".to_string(),
            ),
        ]
        .map(|(value, id, label, detail)| {
            let active = mode == value;
            div()
                .id(id)
                .flex_1()
                .min_w_0()
                .px_3()
                .py(px(10.0))
                .rounded_lg()
                .border_1()
                .map(|d| {
                    if active {
                        d.bg(t.accent_soft).border_color(t.accent)
                    } else {
                        d.border_color(t.hairline)
                            .hover(|s| s.border_color(hover))
                    }
                })
                .flex()
                .flex_col()
                .gap(px(2.0))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.export_shared.is_some() {
                        return;
                    }
                    if let Some(m) = &mut this.model {
                        m.project.export_mode = value;
                        this.save_now();
                        this.refresh_export_plan();
                        cx.notify();
                    }
                }))
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.text_primary)
                        .child(label),
                )
                .child(
                    div()
                        .truncate()
                        .text_xs()
                        .text_color(t.text_secondary)
                        .child(detail),
                )
        });

        let sheet = div()
            .w(px(580.0))
            .max_h(px(690.0))
            .bg(t.bg_panel)
            .border_1()
            .border_color(t.hairline_strong)
            .rounded_xl()
            .shadow_lg()
            .p_5()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::BOLD)
                            .text_color(t.text_primary)
                            .child("Export"),
                    )
                    .child(segment_group(t).children(scopes)),
            )
            .child(divider(t))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(section_label(t, "Mode"))
                    .child(div().flex().gap_2().children(modes)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(section_label(t, "Folder"))
                    .child(
                        div()
                            .h(px(40.0))
                            .pl_3()
                            .pr(px(6.0))
                            .rounded_lg()
                            .bg(t.bg_app)
                            .border_1()
                            .border_color(t.hairline)
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis_middle()
                                    .text_xs()
                                    .text_color(t.text_primary)
                                    .child(folder),
                            )
                            .child(
                                button(t, "choose-dir", "Choose…").on_click(
                                    cx.listener(|this, _, _, cx| this.choose_output_dir(cx)),
                                ),
                            ),
                    ),
            )
            .when_some(self.export_error.clone(), |d, err| {
                d.child(error_box(t, err))
            })
            .when_some(self.export_job.as_ref(), |d, job| {
                d.child(divider(t)).child(self.render_export_job(t, job))
            })
            .child(divider(t))
            .child(self.render_export_footer(t, estimate, running, cx));

        div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(t.backdrop)
            .flex()
            .items_center()
            .justify_center()
            .child(sheet)
            .into_any_element()
    }

    fn render_export_job(&self, t: &Theme, job: &ExportJob) -> AnyElement {
        let (color, text) = match job.state {
            ExportState::Done => (t.ok, t.ok_text),
            ExportState::Failed => (t.danger, t.danger_text),
            _ => (t.accent, t.text_primary),
        };
        let label = if self.export_is_foreign() {
            format!("{} · {}", state_label(job.state), self.export_source)
        } else {
            state_label(job.state).to_string()
        };
        let rows = job.files.iter().enumerate().map(|(i, f)| {
            let state_color = match f.state {
                ExportState::Done => t.ok_text,
                ExportState::Failed => t.danger_text,
                ExportState::Running => t.text_primary,
                _ => t.text_muted,
            };
            div()
                .w_full()
                .flex_shrink_0()
                .h(px(26.0))
                .when(i > 0, |d| d.border_t_1().border_color(t.hairline))
                .flex()
                .items_center()
                .gap_3()
                .text_xs()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis_middle()
                        .text_color(t.text_primary)
                        .child(clip_name(&f.name).to_string()),
                )
                .child(
                    figures(file_status(f, job.state))
                        .flex_shrink(1.0)
                        .max_w(px(260.0))
                        .truncate()
                        .text_color(state_color),
                )
        });

        div()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .text_xs()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(text)
                            .child(label),
                    )
                    .child(figures(job_summary(job)).text_color(t.text_secondary)),
            )
            .when_some(job.error.clone(), |d, err| d.child(error_box(t, err)))
            .child(progress_bar(t, job.progress, color))
            .child(
                div()
                    .id("export-files-list")
                    .max_h(px(160.0))
                    .overflow_y_scroll()
                    .child(
                        div()
                            .w_full()
                            .flex_shrink_0()
                            .flex()
                            .flex_col()
                            .children(rows),
                    ),
            )
            .into_any_element()
    }

    fn render_export_footer(
        &self,
        t: &Theme,
        estimate: String,
        running: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let reveal: SharedString = if cfg!(target_os = "macos") {
            "Reveal in Finder".into()
        } else {
            "Open Folder".into()
        };
        // Files of a listed export are in the folder it was started with, whatever is chosen now.
        let wrote = |j: &&ExportJob| j.files.iter().any(|f| f.state == ExportState::Done);
        let folder = match self.export_job.as_ref().filter(wrote) {
            Some(job) => Some(job.output_dir.clone()),
            None => self
                .model
                .as_ref()
                .filter(|_| self.export_plan.as_ref().is_some_and(|p| p.folder_exists))
                .and_then(|m| m.project.output_dir.clone()),
        };
        let own_job = self.export_job.as_ref().filter(|_| !self.export_is_foreign());
        let finished = !running && own_job.is_some();
        // Once everything is written, looking at it comes before writing it again.
        let reveal_first = finished && own_job.is_some_and(|j| j.state == ExportState::Done);
        let export_label = if finished { "Export Again" } else { "Export" };

        let reveal = folder.map(|dir| {
            if reveal_first {
                primary_button(t, "reveal-folder", reveal)
            } else {
                button(t, "reveal-folder", reveal)
            }
            .on_click(cx.listener(move |_, _, _, cx| cx.reveal_path(&dir)))
        });
        let action = if running {
            tinted_button("cancel-export-btn", "Cancel Export", t.danger_text, t.danger_soft)
                .on_click(cx.listener(|this, _, _, _| {
                    if let Some(c) = &this.export_cancel {
                        c.store(true, Ordering::SeqCst);
                    }
                }))
        } else {
            if reveal_first {
                button(t, "start-export-btn", export_label)
            } else {
                primary_button(t, "start-export-btn", export_label)
            }
            .on_click(cx.listener(|this, _, _, cx| this.start_export(cx)))
        };
        let close = button(t, "close-export", "Close")
            .on_click(cx.listener(|this, _, _, cx| this.close_export_sheet(cx)));

        div()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap_2()
            .child(
                figures(estimate)
                    .text_xs()
                    .text_color(t.text_secondary),
            )
            .child(div().flex_1())
            .child(close)
            // The primary button always sits last.
            .map(|d| {
                if reveal_first {
                    d.child(action).children(reveal)
                } else {
                    d.children(reveal).child(action)
                }
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vod_core::types::ExportKind;

    fn file(state: ExportState, start: f64, actual_start: Option<f64>) -> ExportFile {
        ExportFile {
            kind: ExportKind::Game,
            id: "g1".into(),
            name: "01 - Set/Game 1.mp4".into(),
            path: "/x".into(),
            start,
            end: start + 100.0,
            actual_start,
            state,
            progress: 0.5,
            size_bytes: 50_000_000,
            error: None,
        }
    }

    #[test]
    fn finished_fast_files_show_their_lead_in() {
        let early = file(ExportState::Done, 101.4, Some(100.0));
        assert_eq!(file_status(&early, ExportState::Done), "-1.4s lead-in · 50.0 MB");
        let exact = file(ExportState::Done, 101.4, Some(101.4));
        assert_eq!(file_status(&exact, ExportState::Done), "50.0 MB");
        let running = file(ExportState::Running, 101.4, Some(100.0));
        assert_eq!(file_status(&running, ExportState::Running), "50%");
        let waiting = file(ExportState::Queued, 0.0, None);
        assert_eq!(file_status(&waiting, ExportState::Running), "Queued");
        assert_eq!(file_status(&waiting, ExportState::Failed), "Not exported");
    }

    #[test]
    fn summary_shows_time_left_only_while_running() {
        let mut job = ExportJob {
            id: "e".into(),
            state: ExportState::Running,
            output_dir: "/x".into(),
            mode: ExportMode::Fast,
            progress: 0.43,
            speed: 1213.4,
            eta_seconds: Some(18.0),
            elapsed_seconds: 4.0,
            files: vec![
                file(ExportState::Done, 0.0, None),
                file(ExportState::Running, 0.0, None),
            ],
            error: None,
        };
        assert_eq!(job_summary(&job), "1 / 2 files · 43% · 1213x · 0:18 left");
        job.state = ExportState::Done;
        assert_eq!(job_summary(&job), "1 / 2 files · 1213x");
    }
}
