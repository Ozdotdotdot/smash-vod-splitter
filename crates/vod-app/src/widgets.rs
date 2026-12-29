//! Small themed building blocks shared by every view.

use gpui::{
    Animation, AnimationExt, AnyElement, Bounds, Context, Div, FontWeight, HighlightStyle, Hsla,
    IntoElement, Pixels, SharedString, Stateful, StyledText, canvas, div, prelude::*,
    pulsating_between, px,
};
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use crate::VodSplitterApp;
use crate::icons::{self, icon};
use crate::theme::{CONTROL, LEAD, Theme, ThemeMode, TypeExt, tabular};

pub fn count(n: usize, noun: &str) -> String {
    format!("{n} {noun}{}", if n == 1 { "" } else { "s" })
}

/// `6.8 GB`, `625 MB`, `4.2 MB`
pub fn format_bytes(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 999.5e6 {
        format!("{:.1} GB", b / 1e9)
    } else if b >= 9.95e6 {
        format!("{:.0} MB", b / 1e6)
    } else {
        format!("{:.1} MB", b / 1e6)
    }
}

/// `28:52.4`
pub fn format_tenths(secs: f64) -> String {
    let tenths = (secs.max(0.0) * 10.0).round() as u64;
    let (total, frac) = (tenths / 10, tenths % 10);
    let (h, m, s) = (total / 3600, total / 60 % 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}.{frac}")
    } else {
        format!("{m}:{s:02}.{frac}")
    }
}

pub fn dot(color: Hsla, size: f32) -> Div {
    div().flex_shrink_0().size(px(size)).rounded_full().bg(color)
}

pub fn pulsing_dot(id: &'static str, color: Hsla) -> impl IntoElement {
    dot(color, 6.0).with_animation(
        id,
        Animation::new(Duration::from_millis(1400))
            .repeat()
            .with_easing(pulsating_between(0.25, 1.0)),
        |d, v| d.opacity(v),
    )
}

pub fn hairline(t: &Theme) -> Div {
    div().w_full().flex_shrink_0().h(px(1.0)).bg(t.hairline)
}

/// Text with fixed-width digits.
pub fn figures(text: impl Into<SharedString>) -> Div {
    div()
        .flex_shrink_0()
        .whitespace_nowrap()
        .font_features(tabular())
        .child(text.into())
}

/// One run of text from parts, each in its own colour and optionally bold.
pub fn runs(parts: &[(&str, Hsla, Option<FontWeight>)]) -> StyledText {
    let mut text = String::new();
    let mut styles = Vec::new();
    for (part, color, weight) in parts {
        let from = text.len();
        text.push_str(part);
        let style = HighlightStyle {
            color: Some(*color),
            font_weight: *weight,
            ..Default::default()
        };
        styles.push((from..text.len(), style));
    }
    StyledText::new(text).with_highlights(styles)
}

/// Sentence whose figures stand out: `(text, strong)`.
pub fn lead(t: &Theme, parts: &[(&str, bool)]) -> Div {
    let parts: Vec<_> = parts
        .iter()
        .map(|&(text, strong)| match strong {
            true => (text, t.ink, Some(FontWeight::BOLD)),
            false => (text, t.ink_2, None),
        })
        .collect();
    div().typ(LEAD).font_features(tabular()).child(runs(&parts))
}

/// Player names in ink with a quieter `vs` between them. Other titles stay plain.
pub fn matchup(t: &Theme, title: &str) -> StyledText {
    match title.split_once(" vs ") {
        Some((a, b)) => runs(&[(a, t.ink, None), (" vs ", t.ink_2, None), (b, t.ink, None)]),
        None => runs(&[(title, t.ink, None)]),
    }
}

/// Plain text that acts as a button. The padding is only there to be clicked.
pub fn text_action(
    t: &Theme,
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
) -> Stateful<Div> {
    colored_action(id, label, t.ink_2, t.ink)
}

/// Text action in the link colour.
pub fn link_action(
    t: &Theme,
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
) -> Stateful<Div> {
    colored_action(id, label, t.link, t.ink)
}

pub fn colored_action(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    color: Hsla,
    hover: Hsla,
) -> Stateful<Div> {
    div()
        .id(id.into())
        .flex_shrink_0()
        .h(px(28.0))
        .flex()
        .items_center()
        .gap(px(6.0))
        .whitespace_nowrap()
        .typ(CONTROL)
        .text_color(color)
        .hover(move |s| s.text_color(hover))
        .cursor_pointer()
        .child(label.into())
}

/// Ink button. One per view.
pub fn primary_button(
    t: &Theme,
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    height: f32,
    enabled: bool,
) -> Stateful<Div> {
    let base = div()
        .id(id.into())
        .flex_shrink_0()
        .h(px(height))
        .px(px(if height > 30.0 { 18.0 } else { 14.0 }))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.0))
        .whitespace_nowrap()
        .typ(CONTROL)
        .font_weight(FontWeight::SEMIBOLD)
        .font_features(tabular())
        .child(label.into());
    if enabled {
        base.bg(t.primary_fill)
            .text_color(t.primary_text)
            .hover(|s| s.opacity(0.86))
            .cursor_pointer()
    } else {
        base.bg(t.row_selected).text_color(t.ink_2)
    }
}

/// 28 px icon with no surface. Hover only brings the icon up to ink.
pub fn icon_button(t: &Theme, id: &'static str, source: &'static str) -> Stateful<Div> {
    let ink = t.ink;
    div()
        .id(id)
        .group(id)
        .flex_shrink_0()
        .size(px(28.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .child(icon(source, t.ink_2).group_hover(id, move |s| s.text_color(ink)))
}

/// Tab with an ink underline. `trailing` sits after the label, for a count.
pub fn text_tab(
    t: &Theme,
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    height: f32,
    active: bool,
    trailing: Option<AnyElement>,
) -> Stateful<Div> {
    let ink = t.ink;
    div()
        .id(id.into())
        .relative()
        .flex_shrink_0()
        .h(px(height))
        .flex()
        .items_center()
        .gap(px(6.0))
        .whitespace_nowrap()
        .typ(CONTROL)
        .text_color(if active { t.ink } else { t.ink_2 })
        .hover(move |s| s.text_color(ink))
        .cursor_pointer()
        .child(label.into())
        .children(trailing)
        .when(active, |d| {
            d.child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(px(2.0))
                    .bg(t.ink),
            )
        })
}

/// Two pixel progress line.
pub fn progress_line(t: &Theme, fraction: f64) -> Div {
    div()
        .w_full()
        .flex_shrink_0()
        .h(px(2.0))
        .bg(t.hairline)
        .child(
            div()
                .h_full()
                .w(gpui::relative(fraction.clamp(0.0, 1.0) as f32))
                .bg(t.ink),
        )
}

/// Floating surface: hairline, light top rim and ambient shadow. Only GPUI primitives, so it is the
/// same on Metal, DirectX and Vulkan. The rim is on an inner layer, or the hairline would cover it.
pub fn glass(t: &Theme, content: Div) -> Div {
    div()
        .bg(t.sheet)
        .border_1()
        .border_color(t.hairline_strong)
        .rounded(px(12.0))
        .shadow(t.float_shadow())
        .text_color(t.ink)
        .child(content.w_full().rounded(px(11.0)).shadow(t.rim_shadow()))
}

/// Window position of an element, for anchoring a popover to it.
pub type Anchor = Rc<Cell<Bounds<Pixels>>>;

/// Invisible layer that keeps `anchor` up to date with its parent's bounds.
pub fn anchor_probe(anchor: &Anchor) -> impl IntoElement + use<> {
    let anchor = Rc::clone(anchor);
    canvas(
        move |bounds, window, _| {
            if anchor.replace(bounds) != bounds {
                // Whatever hangs off this was laid out from the old position.
                window.on_next_frame(|window, _| window.refresh());
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

impl VodSplitterApp {
    /// Shows the appearance a click switches to.
    pub(crate) fn theme_toggle(&self, t: &Theme, cx: &mut Context<Self>) -> Stateful<Div> {
        let source = match t.mode {
            ThemeMode::Light => icons::MOON,
            ThemeMode::Dark => icons::SUN,
        };
        icon_button(t, "theme-toggle", source)
            .on_click(cx.listener(|this, _, _, cx| this.toggle_theme(cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_and_sizes() {
        assert_eq!(count(1, "set"), "1 set");
        assert_eq!(count(37, "game"), "37 games");
        assert_eq!(format_bytes(6_840_000_000), "6.8 GB");
        assert_eq!(format_bytes(999_900_000), "1.0 GB");
        assert_eq!(format_bytes(625_400_000), "625 MB");
        assert_eq!(format_bytes(4_230_000), "4.2 MB");
    }

    #[test]
    fn timecodes_show_tenths() {
        assert_eq!(format_tenths(1732.41), "28:52.4");
        assert_eq!(format_tenths(59.97), "1:00.0");
        assert_eq!(format_tenths(3661.0), "1:01:01.0");
        assert_eq!(format_tenths(-1.0), "0:00.0");
    }
}
