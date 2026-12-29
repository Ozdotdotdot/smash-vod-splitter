use gpui::{
    App, BorderStyle, Bounds, FontWeight, IntoElement, MouseButton, MouseDownEvent, Pixels,
    SharedString, TextAlign, TextRun, Window, canvas, div, fill, point, prelude::*, px, quad,
    relative, size, transparent_black,
};
use std::cell::Cell;
use std::rc::Rc;
use vod_core::model::Selection;
use vod_core::types::{Game, Signal, VodSet};

use crate::theme::{Theme, with_alpha};

/// What the pointer grabbed on mouse-down. It keeps that until the button comes up, wherever the
/// pointer goes, and nothing else (a file drag, another strip) can move the timelines meanwhile.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TimelineDrag {
    #[default]
    None,
    Overview,
    ZoomScrub,
    ZoomStart,
    ZoomEnd,
}

/// Time under window position `x` on a strip that shows `from..to`. Clamped to the strip.
pub fn time_at(x: Pixels, strip: Bounds<Pixels>, (from, to): (f64, f64)) -> f64 {
    let w = f32::from(strip.size.width).max(1.0);
    let rel = ((f32::from(x) - f32::from(strip.origin.x)) / w).clamp(0.0, 1.0);
    from + rel as f64 * (to - from)
}

#[derive(Clone)]
pub struct TimelineData {
    pub duration: f64,
    pub playhead: f64,
    pub signal: Signal,
    pub sets: Vec<VodSet>,
    pub games: Vec<Game>,
    pub selected: Option<Selection>,
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
    Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
}

/// Playhead with a thin halo, so it stays visible over blocks of any colour.
fn paint_playhead(window: &mut Window, t: &Theme, x: f32, oy: f32, bh: f32) {
    window.paint_quad(fill(rect(x - 2.0, oy, 4.0, bh), with_alpha(t.bg_app, 0.55)));
    window.paint_quad(fill(rect(x - 1.0, oy, 2.0, bh), t.playhead));
    window.paint_quad(fill(rect(x - 4.0, oy, 8.0, 5.0), t.playhead).corner_radii(px(2.0)));
}

/// Seconds between tick marks: the smallest round step giving at most `max_ticks` over `span`.
fn tick_step(span: f64, max_ticks: f64) -> f64 {
    const STEPS: [f64; 11] = [
        1.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0, 1800.0, 3600.0,
    ];
    STEPS
        .into_iter()
        .find(|s| span / s <= max_ticks)
        .unwrap_or(3600.0 * (span / 3600.0 / max_ticks).ceil())
}

fn paint_ticks(
    window: &mut Window,
    t: &Theme,
    (from, to): (f64, f64),
    y: f32,
    h: f32,
    max_ticks: f64,
    t_to_x: impl Fn(f64) -> f32,
) {
    let step = tick_step(to - from, max_ticks);
    let mut at = (from / step).ceil() * step;
    while at < to {
        if at > from {
            window.paint_quad(fill(rect(t_to_x(at), y, 1.0, h), t.hairline_strong));
        }
        at += step;
    }
}

/// Set number centred over its bar. Left out when the set is too narrow for it.
fn paint_set_number(
    window: &mut Window,
    cx: &mut App,
    number: usize,
    (x, y, w): (f32, f32, f32),
    color: gpui::Hsla,
) {
    let text: SharedString = number.to_string().into();
    let mut font = window.text_style().font();
    font.weight = FontWeight::SEMIBOLD;
    let run = TextRun {
        len: text.len(),
        font,
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window
        .text_system()
        .shape_line(text, px(10.0), &[run], None);
    let text_w = f32::from(line.width());
    if text_w <= w {
        let at = point(px(x + (w - text_w) / 2.0), px(y));
        let _ = line.paint(at, px(12.0), TextAlign::Left, None, window, cx);
    }
}

/// Whole-VOD strip: scan signal, set bars, game blocks and a scrubbable playhead.
pub fn render_overview_timeline(
    theme: &Theme,
    data: TimelineData,
    bounds_ref: Rc<Cell<Bounds<Pixels>>>,
    on_grab: impl Fn(Pixels, &mut App) + 'static,
) -> impl IntoElement {
    let t = *theme;
    let dur = data.duration.max(1.0);

    div()
        .id("overview-timeline")
        .w_full()
        .flex_shrink_0()
        .h(px(68.0))
        .bg(t.bg_tile)
        .border_1()
        .border_color(t.hairline)
        .rounded_lg()
        .overflow_hidden()
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, _, cx| {
            on_grab(ev.position.x, cx);
        })
        .child(
            canvas(
                move |bounds, _window, _cx| {
                    bounds_ref.set(bounds);
                    bounds
                },
                move |bounds, _, window, cx| {
                    let ox = f32::from(bounds.origin.x);
                    let oy = f32::from(bounds.origin.y);
                    let bw = f32::from(bounds.size.width).max(1.0);
                    let bh = f32::from(bounds.size.height).max(1.0);
                    let t_to_x = |at: f64| -> f32 { ox + ((at / dur).clamp(0.0, 1.0) as f32) * bw };

                    // 1. Scan signal along the bottom
                    if !data.signal.values.is_empty() && data.signal.step > 0.0 {
                        let sig_h = 8.0f32;
                        let sig_y = oy + bh - sig_h - 2.0;
                        let n = data.signal.values.len();
                        let stride = (n / (bw as usize).max(1)).max(1);
                        for i in (0..n).step_by(stride) {
                            let peak = data.signal.values[i..(i + stride).min(n)]
                                .iter()
                                .copied()
                                .fold(0.0f32, f32::max);
                            if peak <= 0.05 {
                                continue;
                            }
                            let x0 = t_to_x(i as f64 * data.signal.step);
                            let x1 = t_to_x((i + stride) as f64 * data.signal.step);
                            let h = (peak * sig_h).clamp(2.0, sig_h);
                            window.paint_quad(fill(
                                rect(x0, sig_y + (sig_h - h), (x1 - x0).max(1.0), h),
                                with_alpha(t.text_secondary, 0.38 * peak.min(1.0)),
                            ));
                        }
                    }

                    // 2. Set numbers and bars along the top
                    for (idx, s) in data.sets.iter().enumerate() {
                        let x0 = t_to_x(s.start);
                        let w = (t_to_x(s.end) - x0 - 1.0).max(2.0);
                        let is_sel =
                            matches!(&data.selected, Some(Selection::Set(id)) if id == &s.id);
                        let alpha = if s.included { 1.0 } else { 0.25 };
                        let (y, h) = if is_sel { (14.0, 5.0) } else { (15.0, 3.0) };
                        let color = if is_sel { t.text_primary } else { t.text_secondary };
                        paint_set_number(window, cx, idx + 1, (x0, oy + 2.0, w), color);
                        window.paint_quad(
                            fill(
                                rect(x0, oy + y, w, h),
                                with_alpha(t.set_color(idx), alpha),
                            )
                            .corner_radii(px(h / 2.0)),
                        );
                    }

                    // 3. Game blocks. One pixel is held back on the right so neighbours never fuse.
                    let block_y = oy + 22.0;
                    let block_h = 24.0;
                    let mut selected_block = None;
                    for g in &data.games {
                        let x0 = t_to_x(g.start);
                        let w = (t_to_x(g.end) - x0 - 1.0).max(2.0);
                        let color = g
                            .set_id
                            .as_deref()
                            .and_then(|sid| data.sets.iter().position(|s| s.id == sid))
                            .map(|i| t.set_color(i))
                            .unwrap_or(t.text_muted);
                        let is_sel = match &data.selected {
                            Some(Selection::Game(id)) => id == &g.id,
                            Some(Selection::Set(id)) => g.set_id.as_ref() == Some(id),
                            None => false,
                        };
                        let alpha = if !g.included {
                            0.18
                        } else if is_sel {
                            1.0
                        } else {
                            0.68
                        };
                        window.paint_quad(
                            fill(rect(x0, block_y, w, block_h), with_alpha(color, alpha))
                                .corner_radii(px(2.0)),
                        );
                        if g.needs_check() {
                            // Outlined, so it does not read as part of an orange set.
                            window.paint_quad(quad(
                                rect(x0, block_y + block_h + 4.0, w.max(4.0), 5.0),
                                px(2.0),
                                t.warn,
                                px(1.0),
                                t.text_primary,
                                BorderStyle::default(),
                            ));
                        }
                        if is_sel && matches!(data.selected, Some(Selection::Game(_))) {
                            selected_block = Some((x0, w));
                        }
                    }
                    if let Some((x0, w)) = selected_block {
                        window.paint_quad(quad(
                            rect(x0 - 3.0, block_y - 3.0, w + 6.0, block_h + 6.0),
                            px(4.0),
                            transparent_black(),
                            px(2.0),
                            t.text_primary,
                            BorderStyle::default(),
                        ));
                    }

                    // 4. Playhead
                    paint_playhead(window, &t, t_to_x(data.playhead), oy, bh);
                },
            )
            .size_full(),
        )
}

#[derive(Clone, Copy)]
pub struct ZoomRange {
    pub win_start: f64,
    pub win_end: f64,
    pub cut_start: f64,
    pub cut_end: f64,
}

const HANDLE_W: f32 = 5.0;
/// Width of the invisible grab zone centred on each handle.
const GRAB_W: f32 = 12.0;

/// Strip around the current cut, with draggable green Start and amber End handles.
pub fn render_zoomed_timeline(
    theme: &Theme,
    range: ZoomRange,
    playhead: f64,
    bounds_ref: Rc<Cell<Bounds<Pixels>>>,
    on_grab: impl Fn(TimelineDrag, Pixels, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let t = *theme;
    let ZoomRange {
        win_start,
        win_end,
        cut_start,
        cut_end,
    } = range;
    let span = (win_end - win_start).max(1.0);
    let grab_strip = on_grab.clone();

    // Width as of the last frame. It only decides how a zone sits at the very ends of the strip.
    let strip_w = f32::from(bounds_ref.get().size.width).max(1.0);
    let zone = |id: &'static str, cut: f64, drag: TimelineDrag, outward: f32| {
        let at = ((cut - win_start) / span).clamp(0.0, 1.0) as f32;
        let x = at * strip_w;
        let left = x + outward * HANDLE_W / 2.0 - GRAB_W / 2.0;
        let shift = left.clamp(0.0, (strip_w - GRAB_W).max(0.0)) - x;
        let grab = on_grab.clone();
        div()
            .id(id)
            .absolute()
            .top_0()
            .bottom_0()
            .left(relative(at))
            .ml(px(shift))
            .w(px(GRAB_W))
            .cursor_col_resize()
            .on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                grab(drag, ev.position.x, cx);
            })
    };

    div()
        .id("zoomed-timeline")
        .w_full()
        .flex_shrink_0()
        .h(px(34.0))
        .bg(t.bg_tile)
        .border_1()
        .border_color(t.hairline)
        .rounded_lg()
        .overflow_hidden()
        .relative()
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, _, cx| {
            grab_strip(TimelineDrag::ZoomScrub, ev.position.x, cx);
        })
        .child(
            canvas(
                move |bounds, _window, _cx| {
                    bounds_ref.set(bounds);
                    bounds
                },
                move |bounds, _, window, _cx| {
                    let ox = f32::from(bounds.origin.x);
                    let oy = f32::from(bounds.origin.y);
                    let bw = f32::from(bounds.size.width).max(1.0);
                    let bh = f32::from(bounds.size.height).max(1.0);
                    let t_to_x = |at: f64| -> f32 {
                        ox + (((at - win_start) / span).clamp(0.0, 1.0) as f32) * bw
                    };

                    let cx0 = t_to_x(cut_start);
                    let cx1 = t_to_x(cut_end);
                    window.paint_quad(fill(
                        rect(cx0, oy, (cx1 - cx0).max(2.0), bh),
                        t.accent_soft,
                    ));
                    paint_ticks(
                        window,
                        &t,
                        (win_start, win_end),
                        oy + bh - 7.0,
                        7.0,
                        40.0,
                        t_to_x,
                    );

                    // The handles sit just outside the kept range and are clamped into the strip.
                    let start_x = (cx0 - HANDLE_W).max(ox);
                    let end_x = cx1.min(ox + bw - HANDLE_W);
                    window.paint_quad(
                        fill(rect(start_x, oy + 2.0, HANDLE_W, bh - 4.0), t.ok)
                            .corner_radii(px(2.0)),
                    );
                    window.paint_quad(
                        fill(rect(end_x, oy + 2.0, HANDLE_W, bh - 4.0), t.warn)
                            .corner_radii(px(2.0)),
                    );

                    if playhead >= win_start && playhead <= win_end {
                        paint_playhead(window, &t, t_to_x(playhead), oy, bh);
                    }
                },
            )
            .size_full(),
        )
        .child(zone("zoom-start-handle", cut_start, TimelineDrag::ZoomStart, -1.0))
        .child(zone("zoom-end-handle", cut_end, TimelineDrag::ZoomEnd, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pointer_maps_to_time_and_stops_at_the_strip() {
        let strip = Bounds::new(point(px(100.0), px(0.0)), size(px(400.0), px(30.0)));
        let win = (50.0, 90.0);
        assert_eq!(time_at(px(100.0), strip, win), 50.0);
        assert_eq!(time_at(px(300.0), strip, win), 70.0);
        assert_eq!(time_at(px(-40.0), strip, win), 50.0);
        assert_eq!(time_at(px(4000.0), strip, win), 90.0);
    }

    #[test]
    fn tick_step_stays_within_the_limit() {
        for span in [5.0, 61.0, 300.0, 9360.0, 400_000.0] {
            let step = tick_step(span, 40.0);
            assert!(step >= 1.0 && span / step <= 40.0, "{span} -> {step}");
        }
        assert_eq!(tick_step(300.0, 40.0), 10.0);
    }
}
