//! Export sheet.

use gpui::{AnyElement, Context, FontWeight, MouseButton, div, prelude::*, px};
use std::path::Path;
use std::sync::atomic::Ordering;
use vod_core::types::{ExportFile, ExportJob, ExportMode, ExportState, format_hms};

use crate::icons;
use crate::theme::{CONTROL, META, SHEET_TITLE, Theme, TypeExt, tabular};
use crate::widgets::{
    count, figures, format_bytes, glass, hairline, icon_button, lead, link_action, primary_button,
    progress_line, text_action, text_tab,
};
use crate::{ExportScope, VodSplitterApp};

const FILE_ROW_H: f32 = 36.0;
/// Rows shown before the file list scrolls (half row peeks out to show scrollability).
const FILE_ROWS: f32 = 5.5;

/// File name without its set folder, which repeats the set title.
fn clip_name(name: &str) -> &str {
    name.rsplit(['/', '\\']).next().unwrap_or(name)
}

/// Right-hand text of a file: its length while it waits, then how it went.
fn file_status(f: &ExportFile, job: Option<ExportState>) -> String {
    match (f.state, job) {
        (ExportState::Done, _) => {
            let size = format_bytes(f.size_bytes);
            match lead_in(f) {
                Some(lead) => format!("-{lead:.1}s · {size}"),
                None => size,
            }
        }
        (ExportState::Running, _) => format!("{:.0}%", f.progress * 100.0),
        (ExportState::Failed, _) => f.error.clone().unwrap_or_else(|| "Failed".into()),
        (ExportState::Canceled, _) => "Canceled".into(),
        // The export ended before it got to this file.
        (ExportState::Queued, Some(job)) if job != ExportState::Running => "Not exported".into(),
        (ExportState::Queued, _) => format_hms(f.end - f.start),
    }
}

/// Seconds a Fast file begins before its cut, at the keyframe it had to start from.
fn lead_in(f: &ExportFile) -> Option<f64> {
    f.actual_start
        .map(|at| f.start - at)
        .filter(|lead| *lead > 0.05)
}

/// `43% · 12s left · 976×`
fn job_progress(job: &ExportJob) -> String {
    let mut parts = vec![format!("{:.0}%", job.progress * 100.0)];
    if let Some(eta) = job.eta_seconds {
        parts.push(if eta < 59.5 {
            format!("{eta:.0}s left")
        } else {
            format!("{} left", format_hms(eta))
        });
    }
    if job.speed >= 0.5 {
        parts.push(format!("{:.0}×", job.speed));
    }
    parts.join(" · ")
}

fn show_folder() -> &'static str {
    if cfg!(target_os = "macos") {
        "Show in Finder"
    } else if cfg!(target_os = "windows") {
        "Show in Explorer"
    } else {
        "Open Folder"
    }
}

impl ExportScope {
    fn noun(self) -> &'static str {
        match self {
            Self::SetsOnly => "set",
            Self::GamesOnly => "game",
            Self::SetsAndGames => "file",
        }
    }
}

impl VodSplitterApp {
    /// A changed option leaves the finished export behind and plans the next one.
    fn change_export(&mut self, change: impl FnOnce(&mut Self), cx: &mut Context<Self>) {
        if self.export_shared.is_some() {
            return;
        }
        self.export_job = None;
        self.export_unseen = false;
        self.export_error = None;
        change(self);
        self.refresh_export_plan();
        cx.notify();
    }

    pub(crate) fn render_export_sheet(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .child(div().typ(SHEET_TITLE).child("Export"))
            .child(
                icon_button(t, "close-export", icons::CLOSE)
                    .mr(px(-6.0))
                    .on_click(cx.listener(|this, _, _, cx| this.close_export_sheet(cx))),
            );
        let sheet = div()
            .p(px(28.0))
            .flex()
            .flex_col()
            .child(header)
            .child(self.render_export_lead(t).mt(px(6.0)))
            .child(self.render_scope_tabs(t, cx).mt(px(14.0)))
            .child(hairline(t))
            .child(self.render_cuts_row(t, cx))
            .child(hairline(t))
            .child(self.render_folder_row(t, cx))
            .child(hairline(t))
            .children(self.render_files(t))
            .children(self.export_problem().map(|text| {
                div()
                    .mt(px(14.0))
                    .typ(CONTROL)
                    .text_color(t.danger)
                    .child(text)
            }))
            .child(self.render_export_footer(t, cx));

        div()
            .id("export-scrim")
            .absolute()
            .inset_0()
            .occlude()
            .bg(t.scrim)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.close_export_sheet(cx);
                }),
            )
            .flex()
            .items_center()
            .justify_center()
            .child(
                glass(t, sheet)
                    .w(px(560.0))
                    .occlude()
                    .on_any_mouse_down(|_, _, cx| cx.stop_propagation()),
            )
            .into_any_element()
    }

    fn export_problem(&self) -> Option<String> {
        let job = self.export_job.as_ref().and_then(|j| j.error.clone());
        self.export_error.clone().or(job)
    }

    fn render_export_lead(&self, t: &Theme) -> gpui::Div {
        // A finished export says what it wrote, anything else what it would write.
        let done = self.export_job.as_ref().filter(|j| j.state == ExportState::Done);
        if let Some(job) = done {
            let files = count(job.files.len(), "file");
            let size = format_bytes(job.files.iter().map(|f| f.size_bytes).sum());
            return lead(
                t,
                &[(&files, true), (" exported, ", false), (&size, true), (".", false)],
            );
        }
        match self.export_plan.as_ref().map(|p| (&p.files, p.bytes)) {
            Some((Ok(files), bytes)) => {
                let (files, size) = (count(files.len(), "file"), format_bytes(bytes));
                lead(
                    t,
                    &[(&files, true), (", about ", false), (&size, true), (".", false)],
                )
            }
            Some((Err(_), _)) => lead(t, &[("Nothing to export here.", false)]),
            None => lead(t, &[("Choose a folder first.", false)]),
        }
    }

    fn render_scope_tabs(&self, t: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let tabs = [
            (ExportScope::SetsOnly, "Sets"),
            (ExportScope::SetsAndGames, "Sets and games"),
            (ExportScope::GamesOnly, "Games"),
        ]
        .map(|(scope, label)| {
            let active = self.export_scope == scope;
            text_tab(t, format!("scope-{label}"), label, 36.0, active, None).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.change_export(|app| app.export_scope = scope, cx);
                },
            ))
        });
        div().flex().gap(px(20.0)).children(tabs)
    }

    fn render_cuts_row(&self, t: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let mode = self.model.as_ref().map(|m| m.project.export_mode);
        let tabs = [(ExportMode::Fast, "Fast"), (ExportMode::Exact, "Exact")].map(
            |(value, label)| {
                let active = mode == Some(value);
                text_tab(t, format!("cuts-{label}"), label, 26.0, active, None).on_click(
                    cx.listener(move |this, _, _, cx| {
                        let change = |app: &mut Self| {
                            if let Some(m) = &mut app.model {
                                m.project.export_mode = value;
                            }
                            app.save_now();
                        };
                        this.change_export(change, cx);
                    }),
                )
            },
        );
        let about = match mode {
            Some(ExportMode::Exact) => "Re-encodes. Starts on the exact frame, takes longer.",
            _ => "Copies the video. Clips may start a few seconds early.",
        };
        div()
            .py(px(12.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().typ(CONTROL).child("Cuts"))
                    .child(div().flex().gap(px(16.0)).children(tabs)),
            )
            .child(div().mt(px(4.0)).typ(META).text_color(t.ink_2).child(about))
    }

    fn render_folder_row(&self, t: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let dir = self.model.as_ref().and_then(|m| m.project.output_dir.as_ref());
        let path = dir.map_or("Not chosen".into(), |p| short_path(p));
        div()
            .h(px(48.0))
            .flex()
            .items_center()
            .gap(px(20.0))
            .child(div().flex_shrink_0().typ(CONTROL).child("Folder"))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .justify_end()
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis_middle()
                            .typ(META)
                            .child(path),
                    ),
            )
            .child(
                link_action(t, "change-folder", "Change").on_click(cx.listener(
                    |this, _, _, cx| {
                        if this.export_shared.is_none() {
                            this.choose_output_dir(cx);
                        }
                    },
                )),
            )
    }

    /// The running or finished export's files, or the ones the next export would write.
    fn render_files(&self, t: &Theme) -> Option<AnyElement> {
        let job = self.export_job.as_ref();
        let files = match (job, &self.export_plan) {
            (Some(job), _) => &job.files,
            (None, Some(plan)) => plan.files.as_ref().ok()?,
            _ => return None,
        };
        let foreign = job.is_some() && self.export_is_foreign();
        let state = job.map(|j| j.state);
        let rows = files.iter().enumerate().map(|(i, f)| {
            let color = match f.state {
                ExportState::Failed => t.danger,
                ExportState::Running => t.ink,
                _ => t.ink_2,
            };
            div()
                .w_full()
                .flex_shrink_0()
                .h(px(FILE_ROW_H))
                .when(i > 0, |d| d.border_t_1().border_color(t.hairline))
                .flex()
                .items_center()
                .gap(px(20.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis_middle()
                        .typ(CONTROL)
                        .child(clip_name(&f.name).to_string()),
                )
                .child(
                    figures(file_status(f, state))
                        .flex_shrink(1.0)
                        .max_w(px(260.0))
                        .truncate()
                        .typ(META)
                        .text_color(color),
                )
        });
        Some(
            div()
                .flex()
                .flex_col()
                .when(foreign, |d| {
                    d.child(
                        div()
                            .pt(px(12.0))
                            .typ(META)
                            .text_color(t.ink_2)
                            .truncate()
                            .child(format!("From {}", self.export_source)),
                    )
                })
                .child(
                    div()
                        .id("export-files")
                        .max_h(px(FILE_ROW_H * FILE_ROWS))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .children(rows),
                )
                .into_any_element(),
        )
    }

    fn render_export_footer(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let bar = div()
            .mt(px(16.0))
            .h(px(36.0))
            .flex()
            .items_center()
            .justify_end()
            .gap(px(20.0));

        if self.export_shared.is_some() {
            let (fraction, text) = self
                .export_job
                .as_ref()
                .map_or((0.0, String::new()), |j| (j.progress, job_progress(j)));
            let cancel = text_action(t, "cancel-export", "Cancel").on_click(cx.listener(
                |this, _, _, _| {
                    if let Some(c) = &this.export_cancel {
                        c.store(true, Ordering::SeqCst);
                    }
                },
            ));
            return div()
                .child(progress_line(t, fraction))
                .child(
                    bar.justify_between()
                        .child(cancel)
                        .child(figures(text).typ(CONTROL).text_color(t.ink_2)),
                )
                .into_any_element();
        }

        let foreign = self.export_job.is_some() && self.export_is_foreign();
        let job = self.export_job.as_ref();
        let wrote = job.is_some_and(|j| j.files.iter().any(|f| f.state == ExportState::Done));
        let done = job.is_some_and(|j| j.state == ExportState::Done);
        let planned = match self.export_plan.as_ref().map(|p| &p.files) {
            Some(Ok(files)) => files.len(),
            _ => 0,
        };
        let export = || cx.listener(|this: &mut Self, _: &gpui::ClickEvent, _, cx| this.start_export(cx));
        // Files are in the folder their export started with, whatever is chosen now.
        let reveal = job.filter(|_| wrote).map(|j| {
            let dir = j.output_dir.clone();
            move |_: &gpui::ClickEvent, _: &mut gpui::Window, cx: &mut gpui::App| {
                cx.reveal_path(&dir)
            }
        });

        div()
            .child(hairline(t))
            .child(
                bar.map(|d| match (reveal, done) {
                    // Once everything is written, looking at it comes before writing it again.
                    (Some(reveal), true) => d
                        .when(!foreign, |d| {
                            d.child(
                                text_action(t, "start-export", "Export again").on_click(export()),
                            )
                        })
                        .child(
                            primary_button(t, "show-folder", show_folder(), 36.0, true)
                                .on_click(reveal),
                        ),
                    (reveal, _) => {
                        let label = if job.is_some() && !foreign {
                            "Export again".to_string()
                        } else {
                            format!("Export {}", count(planned, self.export_scope.noun()))
                        };
                        d.child(match reveal {
                            Some(reveal) => {
                                text_action(t, "show-folder", show_folder()).on_click(reveal)
                            }
                            None => text_action(t, "cancel-sheet", "Cancel").on_click(
                                cx.listener(|this, _, _, cx| this.close_export_sheet(cx)),
                            ),
                        })
                        .child(
                            primary_button(t, "start-export", label, 36.0, planned > 0)
                                .when(planned > 0, |d| d.on_click(export())),
                        )
                    }
                })
                .font_weight(FontWeight::MEDIUM)
                .font_features(tabular()),
            )
            .into_any_element()
    }
}

/// The path as people write it: `~` for the home folder, except on Windows, which has no such habit.
fn short_path(path: &Path) -> String {
    let home = std::env::home_dir().filter(|h| !cfg!(windows) && h.parent().is_some());
    match home.as_deref().and_then(|h| path.strip_prefix(h).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".into(),
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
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
            size_bytes: 625_000_000,
            error: None,
        }
    }

    #[test]
    fn files_show_their_length_then_how_it_went() {
        let status = |f: &ExportFile, job| file_status(f, job);
        let waiting = file(ExportState::Queued, 0.0, None);
        assert_eq!(status(&waiting, None), "1:40");
        assert_eq!(status(&waiting, Some(ExportState::Running)), "1:40");
        assert_eq!(status(&waiting, Some(ExportState::Failed)), "Not exported");
        let running = file(ExportState::Running, 101.4, Some(100.0));
        assert_eq!(status(&running, Some(ExportState::Running)), "50%");
        let early = file(ExportState::Done, 101.4, Some(100.2));
        assert_eq!(status(&early, Some(ExportState::Done)), "-1.2s · 625 MB");
        let exact = file(ExportState::Done, 101.4, Some(101.4));
        assert_eq!(status(&exact, Some(ExportState::Done)), "625 MB");
        assert_eq!(clip_name(&exact.name), "Game 1.mp4");
    }

    #[test]
    fn progress_reads_percent_time_left_and_speed() {
        let mut job = ExportJob {
            id: "e".into(),
            state: ExportState::Running,
            output_dir: "/x".into(),
            mode: ExportMode::Fast,
            progress: 0.43,
            speed: 976.4,
            eta_seconds: Some(12.2),
            elapsed_seconds: 4.0,
            files: Vec::new(),
            error: None,
        };
        assert_eq!(job_progress(&job), "43% · 12s left · 976×");
        job.eta_seconds = Some(130.0);
        job.speed = 0.0;
        assert_eq!(job_progress(&job), "43% · 2:10 left");
    }
}
