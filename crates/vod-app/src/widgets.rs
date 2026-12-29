//! Small themed building blocks shared by every view.

use gpui::{
    Animation, AnimationExt, AnyElement, App, Context, Div, FontWeight, Hsla, SharedString, Stateful,
    WindowAppearance, div, prelude::*, pulsating_between, px,
};
use std::time::Duration;

use crate::VodSplitterApp;
use crate::theme::{Theme, ThemeMode, tabular, with_alpha};

/// Keeps the native title bar in step with the app's own appearance.
pub fn sync_window_appearance(mode: ThemeMode, cx: &App) {
    cx.set_window_appearance(Some(match mode {
        ThemeMode::Dark => WindowAppearance::Dark,
        ThemeMode::Light => WindowAppearance::Light,
    }));
}

pub fn count(n: usize, noun: &str) -> String {
    format!("{n} {noun}{}", if n == 1 { "" } else { "s" })
}

pub fn format_bytes(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1e9 {
        format!("{:.2} GB", b / 1e9)
    } else {
        format!("{:.1} MB", b / 1e6)
    }
}

pub fn dot(color: Hsla) -> Div {
    div().flex_shrink_0().size(px(7.0)).rounded_full().bg(color)
}

pub fn pulsing_dot(id: &'static str, color: Hsla) -> impl IntoElement {
    dot(color).with_animation(
        id,
        Animation::new(Duration::from_millis(1400))
            .repeat()
            .with_easing(pulsating_between(0.25, 1.0)),
        |d, v| d.opacity(v),
    )
}

pub fn divider(t: &Theme) -> Div {
    div().w_full().flex_shrink_0().h(px(1.0)).bg(t.hairline)
}

/// Quiet label above a group of controls.
pub fn section_label(t: &Theme, text: impl Into<SharedString>) -> Div {
    div()
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(t.text_secondary)
        .child(text.into())
}

/// Text with fixed-width digits.
pub fn figures(text: impl Into<SharedString>) -> Div {
    div()
        .flex_shrink_0()
        .whitespace_nowrap()
        .font_features(tabular())
        .child(text.into())
}

fn button_base(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id.into())
        .flex_shrink_0()
        .h(px(28.0))
        .px(px(11.0))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .rounded_lg()
        .whitespace_nowrap()
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .child(label.into())
}

pub fn button(
    t: &Theme,
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
) -> Stateful<Div> {
    let hover = t.bg_hover;
    button_base(id, label)
        .bg(t.bg_elevated)
        .hover(|s| s.bg(hover))
        .text_color(t.text_primary)
}

pub fn ghost_button(
    t: &Theme,
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
) -> Stateful<Div> {
    let (hover, text) = (t.bg_elevated, t.text_primary);
    button_base(id, label)
        .px_2()
        .hover(|s| s.bg(hover).text_color(text))
        .text_color(t.text_secondary)
}

pub fn primary_button(
    t: &Theme,
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
) -> Stateful<Div> {
    let hover = t.accent_fill_hover;
    button_base(id, label)
        .px_4()
        .bg(t.accent_fill)
        .hover(|s| s.bg(hover))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(t.on_accent)
}

/// Button in a status colour. GPUI allows one hover style per element, so this cannot be a
/// recoloured `button`.
pub fn tinted_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    text: Hsla,
    background: Hsla,
) -> Stateful<Div> {
    button_base(id, label)
        .bg(background)
        .hover(|s| s.opacity(0.82))
        .text_color(text)
}

/// Compact button for rows and strips.
pub fn mini_button(
    t: &Theme,
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
) -> Stateful<Div> {
    button(t, id, label)
        .h(px(22.0))
        .px_2()
        .rounded_md()
        .text_color(t.text_secondary)
}

/// Button inside a list row. Keeps its own surface and edge on the tinted selected row.
pub fn row_button(
    t: &Theme,
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
) -> Stateful<Div> {
    let (surface, hover) = match t.mode {
        ThemeMode::Dark => (t.bg_elevated, t.bg_hover),
        ThemeMode::Light => (t.bg_surface, t.bg_elevated),
    };
    row_button_base(id, label)
        .bg(surface)
        .hover(|s| s.bg(hover))
        .border_color(t.hairline_strong)
        .text_color(t.text_primary)
}

/// Green `row_button` for the approve action.
pub fn row_approve_button(t: &Theme, id: impl Into<SharedString>) -> Stateful<Div> {
    let (hover, soft) = (with_alpha(t.ok, 0.26), t.ok_soft);
    row_button_base(id, "Approve")
        .bg(soft)
        .hover(|s| s.bg(hover))
        .border_color(with_alpha(t.ok, 0.4))
        .text_color(t.ok_text)
        .child(key_hint("↩"))
}

fn row_button_base(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Stateful<Div> {
    button_base(id, label)
        .flex_1()
        .min_w_0()
        .h(px(24.0))
        .px_1()
        .rounded_md()
        .border_1()
}

/// Buttons in rows of three equal columns. A short last row keeps the column width.
pub fn action_grid(cells: Vec<AnyElement>) -> Div {
    let mut rows = Vec::new();
    let mut cells = cells.into_iter().peekable();
    while cells.peek().is_some() {
        let row: Vec<AnyElement> = cells.by_ref().take(3).collect();
        // Same padding and border as a button, which flex adds on top of the equal share.
        let gaps = (row.len()..3).map(|_| {
            let gap = div().flex_1().min_w_0().px_1().border_1();
            gap.border_color(gpui::transparent_black())
        });
        rows.push(div().flex().gap(px(5.0)).children(row).children(gaps));
    }
    div().w_full().flex().flex_col().gap(px(5.0)).children(rows)
}

/// Shortcut letter shown inside a button.
pub fn key_hint(key: &'static str) -> Div {
    div().child(key)
}

pub fn segment_group(t: &Theme) -> Div {
    div()
        .flex_shrink_0()
        .p(px(2.0))
        .rounded_lg()
        .bg(t.bg_tile)
        .flex()
        .items_center()
}

pub fn segment(
    t: &Theme,
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    active: bool,
) -> Stateful<Div> {
    let hover = t.text_primary;
    let selected = match t.mode {
        ThemeMode::Dark => t.bg_hover,
        ThemeMode::Light => t.bg_surface,
    };
    div()
        .id(id.into())
        .h(px(22.0))
        .px(px(9.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded_md()
        .whitespace_nowrap()
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .map(|d| {
            if active {
                d.bg(selected).text_color(t.text_primary)
            } else {
                d.text_color(t.text_secondary)
                    .hover(|s| s.text_color(hover))
            }
        })
        .child(label.into())
}

pub fn pill(color: Hsla, soft: Hsla, label: impl Into<SharedString>) -> Div {
    div()
        .flex_shrink_0()
        .px(px(7.0))
        .py(px(1.0))
        .rounded_full()
        .bg(soft)
        .whitespace_nowrap()
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(color)
        .child(label.into())
}

pub fn progress_bar(t: &Theme, fraction: f64, color: Hsla) -> Div {
    div()
        .w_full()
        .flex_shrink_0()
        .h(px(6.0))
        .rounded_full()
        .bg(t.bg_tile)
        .overflow_hidden()
        .child(
            div()
                .h_full()
                .w(gpui::relative(fraction.clamp(0.0, 1.0) as f32))
                .bg(color)
                .rounded_full(),
        )
}

impl VodSplitterApp {
    pub(crate) fn theme_toggle(&self, t: &Theme, cx: &mut Context<Self>) -> Div {
        segment_group(t).children(
            [
                ("theme-light", "Light", ThemeMode::Light),
                ("theme-dark", "Dark", ThemeMode::Dark),
            ]
            .map(|(id, label, mode)| {
                segment(t, id, label, self.theme_mode == mode)
                    .on_click(cx.listener(move |this, _, _, cx| this.set_theme(mode, cx)))
            }),
        )
    }

    pub(crate) fn encoder_label(&self) -> &str {
        match self.hw_encoder.as_str() {
            "h264_videotoolbox" => "VideoToolbox",
            "h264_nvenc" => "NVENC",
            "h264_qsv" => "QuickSync",
            "h264_amf" => "AMF",
            _ => "FFmpeg",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_and_sizes() {
        assert_eq!(count(1, "set"), "1 set");
        assert_eq!(count(37, "game"), "37 games");
        assert_eq!(format_bytes(8_420_000_000), "8.42 GB");
        assert_eq!(format_bytes(512_300_000), "512.3 MB");
    }
}
