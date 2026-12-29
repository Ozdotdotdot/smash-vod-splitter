use gpui::{
    Bounds, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, canvas, div,
    fill, point, prelude::*, px, rgb, size,
};
use std::cell::Cell;
use std::rc::Rc;
use vod_core::model::Selection;
use vod_core::types::{Game, Signal, VodSet};

use crate::theme;

#[derive(Clone)]
pub struct TimelineData {
    pub duration: f64,
    pub playhead: f64,
    pub signal: Signal,
    pub sets: Vec<VodSet>,
    pub games: Vec<Game>,
    pub selected: Option<Selection>,
}

/// Renders the full-VOD overview strip (evidence signal, colored set bands, game blocks,
/// and scrubbable playhead) using GPU-accelerated GPUI quads.
pub fn render_overview_timeline(
    data: TimelineData,
    bounds_ref: Rc<Cell<Bounds<Pixels>>>,
    on_seek: impl Fn(f64, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
) -> impl IntoElement {
    let dur = data.duration.max(1.0);
    let bounds_paint = Rc::clone(&bounds_ref);
    let bounds_down = Rc::clone(&bounds_ref);
    let bounds_move = Rc::clone(&bounds_ref);
    let on_seek_move = on_seek.clone();

    let x_to_time = move |pos: Point<Pixels>, b: Bounds<Pixels>| -> f64 {
        let w = f32::from(b.size.width).max(1.0);
        let rel = ((f32::from(pos.x) - f32::from(b.origin.x)) / w).clamp(0.0, 1.0);
        (rel as f64) * dur
    };

    div()
        .id("overview-timeline")
        .w_full()
        .h(px(52.0))
        .bg(rgb(theme::BG_APP))
        .border_1()
        .border_color(rgb(theme::BORDER))
        .rounded_md()
        .overflow_hidden()
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, w, cx| {
            let b = bounds_down.get();
            if f32::from(b.size.width) > 1.0 {
                let t = x_to_time(ev.position, b);
                on_seek(t, w, cx);
            }
        })
        .on_mouse_move(move |ev: &MouseMoveEvent, w, cx| {
            if ev.pressed_button == Some(MouseButton::Left) {
                let b = bounds_move.get();
                if f32::from(b.size.width) > 1.0 {
                    let t = x_to_time(ev.position, b);
                    on_seek_move(t, w, cx);
                }
            }
        })
        .child(
            canvas(
                move |bounds, _window, _cx| {
                    bounds_paint.set(bounds);
                    bounds
                },
                move |bounds, _, window, _cx| {
                    let ox = f32::from(bounds.origin.x);
                    let oy = f32::from(bounds.origin.y);
                    let bw = f32::from(bounds.size.width).max(1.0);
                    let bh = f32::from(bounds.size.height).max(1.0);
                    let t_to_x = |t: f64| -> f32 { ox + ((t / dur).clamp(0.0, 1.0) as f32) * bw };

                    // 1. Subtle evidence signal bars along the bottom 12 px
                    if !data.signal.values.is_empty() && data.signal.step > 0.0 {
                        let sig_h = 10.0f32;
                        let sig_y = oy + bh - sig_h - 2.0;
                        let n = data.signal.values.len();
                        let stride = (n / (bw as usize).max(1)).max(1);
                        let mut i = 0;
                        while i < n {
                            let mut peak = 0.0f32;
                            for k in i..(i + stride).min(n) {
                                peak = peak.max(data.signal.values[k]);
                            }
                            if peak > 0.05 {
                                let x0 = t_to_x(i as f64 * data.signal.step);
                                let x1 = t_to_x((i + stride) as f64 * data.signal.step);
                                let h = (peak * sig_h).max(2.0);
                                let col = theme::hsla_from_rgb(theme::ACCENT, 0.25 * peak);
                                window.paint_quad(fill(
                                    Bounds::new(
                                        point(px(x0), px(sig_y + (sig_h - h))),
                                        size(px((x1 - x0).max(1.5)), px(h)),
                                    ),
                                    col,
                                ));
                            }
                            i += stride;
                        }
                    }

                    // 2. Set bands along the top 8 px
                    for (idx, s) in data.sets.iter().enumerate() {
                        let x0 = t_to_x(s.start);
                        let x1 = t_to_x(s.end);
                        let is_sel = matches!(&data.selected, Some(Selection::Set(id)) if id == &s.id);
                        let alpha = if !s.included {
                            0.18
                        } else if is_sel {
                            0.95
                        } else {
                            0.55
                        };
                        let col = theme::hsla_from_rgb(
                            theme::SET_PALETTE[idx % theme::SET_PALETTE.len()],
                            alpha,
                        );
                        window.paint_quad(fill(
                            Bounds::new(
                                point(px(x0), px(oy + 3.0)),
                                size(px((x1 - x0).max(2.0)), px(if is_sel { 7.0 } else { 5.0 })),
                            ),
                            col,
                        ));
                    }

                    // 3. Game blocks in the middle band
                    for g in &data.games {
                        let x0 = t_to_x(g.start);
                        let x1 = t_to_x(g.end);
                        let set_idx = g
                            .set_id
                            .as_deref()
                            .and_then(|sid| data.sets.iter().position(|s| s.id == sid))
                            .unwrap_or(0);
                        let hex = if g.needs_check() {
                            theme::WARN
                        } else {
                            theme::SET_PALETTE[set_idx % theme::SET_PALETTE.len()]
                        };
                        let is_sel = matches!(&data.selected, Some(Selection::Game(id)) if id == &g.id);
                        let alpha = if !g.included {
                            0.16
                        } else if is_sel {
                            0.95
                        } else {
                            0.55
                        };
                        window.paint_quad(fill(
                            Bounds::new(
                                point(px(x0), px(oy + 13.0)),
                                size(px((x1 - x0).max(2.5)), px(23.0)),
                            ),
                            theme::hsla_from_rgb(hex, alpha),
                        ));
                        if is_sel {
                            window.paint_quad(fill(
                                Bounds::new(
                                    point(px(x0), px(oy + 12.0)),
                                    size(px((x1 - x0).max(2.5)), px(2.0)),
                                ),
                                rgb(0xFFFFFF),
                            ));
                        }
                    }

                    // 4. Playhead line
                    let px_x = t_to_x(data.playhead);
                    window.paint_quad(fill(
                        Bounds::new(point(px(px_x - 1.0), px(oy)), size(px(2.0), px(bh))),
                        rgb(0xFFFFFF),
                    ));
                },
            )
            .size_full(),
        )
}

/// Renders a zoomed timeline window centered around `[win_start, win_end]` with explicit
/// start/end cut markers for the active selection.
pub fn render_zoomed_timeline(
    win_start: f64,
    win_end: f64,
    cut_start: f64,
    cut_end: f64,
    playhead: f64,
    bounds_ref: Rc<Cell<Bounds<Pixels>>>,
    on_seek: impl Fn(f64, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
) -> impl IntoElement {
    let span = (win_end - win_start).max(1.0);
    let bounds_paint = Rc::clone(&bounds_ref);
    let bounds_down = Rc::clone(&bounds_ref);
    let bounds_move = Rc::clone(&bounds_ref);
    let on_seek_move = on_seek.clone();

    let x_to_time = move |pos: Point<Pixels>, b: Bounds<Pixels>| -> f64 {
        let w = f32::from(b.size.width).max(1.0);
        let rel = ((f32::from(pos.x) - f32::from(b.origin.x)) / w).clamp(0.0, 1.0);
        win_start + (rel as f64) * span
    };

    div()
        .id("zoomed-timeline")
        .w_full()
        .h(px(30.0))
        .bg(rgb(theme::BG_APP))
        .border_1()
        .border_color(rgb(theme::BORDER))
        .rounded_md()
        .overflow_hidden()
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, w, cx| {
            let b = bounds_down.get();
            if f32::from(b.size.width) > 1.0 {
                on_seek(x_to_time(ev.position, b), w, cx);
            }
        })
        .on_mouse_move(move |ev: &MouseMoveEvent, w, cx| {
            if ev.pressed_button == Some(MouseButton::Left) {
                let b = bounds_move.get();
                if f32::from(b.size.width) > 1.0 {
                    on_seek_move(x_to_time(ev.position, b), w, cx);
                }
            }
        })
        .child(
            canvas(
                move |bounds, _window, _cx| {
                    bounds_paint.set(bounds);
                    bounds
                },
                move |bounds, _, window, _cx| {
                    let ox = f32::from(bounds.origin.x);
                    let oy = f32::from(bounds.origin.y);
                    let bw = f32::from(bounds.size.width).max(1.0);
                    let bh = f32::from(bounds.size.height).max(1.0);
                    let t_to_x =
                        |t: f64| -> f32 { ox + (((t - win_start) / span).clamp(0.0, 1.0) as f32) * bw };

                    // Active cut highlight
                    let cx0 = t_to_x(cut_start);
                    let cx1 = t_to_x(cut_end);
                    window.paint_quad(fill(
                        Bounds::new(
                            point(px(cx0), px(oy + 4.0)),
                            size(px((cx1 - cx0).max(2.0)), px(bh - 8.0)),
                        ),
                        theme::hsla_from_rgb(theme::ACCENT, 0.35),
                    ));
                    // Green start cut handle
                    window.paint_quad(fill(
                        Bounds::new(point(px(cx0 - 1.5), px(oy + 2.0)), size(px(3.0), px(bh - 4.0))),
                        rgb(theme::OK),
                    ));
                    // Amber end cut handle
                    window.paint_quad(fill(
                        Bounds::new(point(px(cx1 - 1.5), px(oy + 2.0)), size(px(3.0), px(bh - 4.0))),
                        rgb(theme::WARN),
                    ));
                    // Playhead
                    if playhead >= win_start && playhead <= win_end {
                        let px_x = t_to_x(playhead);
                        window.paint_quad(fill(
                            Bounds::new(point(px(px_x - 1.0), px(oy)), size(px(2.0), px(bh))),
                            rgb(0xFFFFFF),
                        ));
                    }
                },
            )
            .size_full(),
        )
}
