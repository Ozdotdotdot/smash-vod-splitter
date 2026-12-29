//! The set ribbon over the whole VOD, and the zoomed strip around one cut.

use gpui::{
    App, BorderStyle, Bounds, Hsla, IntoElement, MouseButton, MouseDownEvent, Pixels, SharedString,
    TextAlign, TextRun, Window, canvas, div, fill, point, prelude::*, px, quad, relative, size,
    transparent_black,
};
use std::cell::Cell;
use std::rc::Rc;
use vod_core::model::Selection;
use vod_core::types::{Game, Project};

use crate::theme::{RIBBON_NUM, Theme, with_alpha};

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

/// One set on the ribbon, or a game that belongs to none.
struct Block {
    start: f64,
    end: f64,
    number: Option<usize>,
    color: Hsla,
    selected: bool,
    included: bool,
    games: Vec<Tick>,
}

struct Tick {
    start: f64,
    end: f64,
    flagged: bool,
    selected: bool,
    included: bool,
}

/// What the ribbon paints. Built from the project without copying it.
pub struct Ribbon {
    duration: f64,
    playhead: f64,
    blocks: Vec<Block>,
}

impl Ribbon {
    pub fn new(t: &Theme, p: &Project, selected: Option<&Selection>, playhead: f64) -> Self {
        let tick = |g: &Game| Tick {
            start: g.start,
            end: g.end,
            flagged: g.needs_check(),
            selected: matches!(selected, Some(Selection::Game(id)) if id == &g.id),
            included: g.included,
        };
        let sets = p.sets.iter().enumerate().map(|(i, s)| {
            let members = p.games.iter().filter(|g| g.set_id.as_ref() == Some(&s.id));
            let games: Vec<Tick> = members.map(tick).collect();
            Block {
                start: s.start,
                end: s.end,
                number: Some(i + 1),
                color: t.set_color(i),
                selected: matches!(selected, Some(Selection::Set(id)) if id == &s.id)
                    || games.iter().any(|g| g.selected),
                included: s.included,
                games,
            }
        });
        let loose = p.games.iter().filter(|g| g.set_id.is_none()).map(|g| {
            let g = tick(g);
            Block {
                start: g.start,
                end: g.end,
                number: None,
                color: t.ink_2,
                selected: g.selected,
                included: g.included,
                games: vec![g],
            }
        });
        Self {
            duration: p.media.duration.max(1.0),
            playhead,
            blocks: sets.chain(loose).collect(),
        }
    }
}

/// What a press at `at` selects: a single click inside the active set only seeks (preserving what
/// you are trimming); clicking another set selects it; a double-click inside the active set drills
/// into the game under the pointer.
pub fn ribbon_hit(
    p: &Project,
    selected: Option<&Selection>,
    at: f64,
    click_count: usize,
) -> Option<Selection> {
    let game = p.games.iter().find(|g| (g.start..=g.end).contains(&at));
    let game_sel = |g: &Game| Selection::Game(g.id.clone());
    let set = p.sets.iter().find(|s| (s.start..=s.end).contains(&at));
    let Some(set) = set else {
        return game.map(game_sel);
    };
    let current = match selected {
        Some(Selection::Set(id)) => Some(id),
        Some(Selection::Game(id)) => {
            let g = p.games.iter().find(|g| &g.id == id);
            g.and_then(|g| g.set_id.as_ref())
        }
        None => None,
    };
    if current == Some(&set.id) {
        if click_count >= 2 {
            return game
                .filter(|g| g.set_id.as_ref() == Some(&set.id))
                .map(game_sel);
        }
        return None;
    }
    Some(Selection::Set(set.id.clone()))
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
    Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
}

/// Playhead with a thin halo, so it stays visible over blocks of any colour.
fn paint_playhead(window: &mut Window, t: &Theme, x: f32, strip: Bounds<Pixels>) {
    let (left, top) = (f32::from(strip.left()), f32::from(strip.top()));
    let h = f32::from(strip.size.height);
    let x = (x - 0.75).clamp(left, (f32::from(strip.right()) - 1.5).max(left));
    window.paint_quad(fill(rect(x - 1.0, top, 3.5, h), with_alpha(t.canvas, 0.7)));
    window.paint_quad(fill(rect(x, top, 1.5, h), t.ink));
}

/// Set number at the left edge of its block. Returns how much room it took.
fn paint_set_number(
    window: &mut Window,
    cx: &mut App,
    number: usize,
    (x, y, room): (f32, f32, f32),
    color: Hsla,
) -> f32 {
    let text: SharedString = number.to_string().into();
    let mut font = window.text_style().font();
    font.weight = RIBBON_NUM.weight;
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
        .shape_line(text, px(RIBBON_NUM.size), &[run], None);
    let width = f32::from(line.width());
    if width > room {
        return 0.0;
    }
    let at = point(px(x), px(y));
    let _ = line.paint(at, px(RIBBON_NUM.line), TextAlign::Left, None, window, cx);
    width
}

const RIBBON_H: f32 = 52.0;
/// Clear of the playhead, which rests on the start of the selected set.
const NUMBER_X: f32 = 4.0;
const NUMBER_Y: f32 = 3.0;
const BLOCK_Y: f32 = 19.0;
const BLOCK_H: f32 = 28.0;
const DOT: f32 = 5.0;

/// Every set of the VOD as a flat colour block, with a scrubbable playhead.
pub fn render_ribbon(
    theme: &Theme,
    data: Ribbon,
    bounds_ref: Rc<Cell<Bounds<Pixels>>>,
    on_grab: impl Fn(Pixels, usize, &mut App) + 'static,
) -> impl IntoElement {
    let t = *theme;
    div()
        .id("ribbon")
        .w_full()
        .flex_shrink_0()
        .h(px(RIBBON_H))
        .border_b_1()
        .border_color(t.hairline)
        .overflow_hidden()
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, _, cx| {
            on_grab(ev.position.x, ev.click_count, cx);
        })
        .child(
            canvas(
                move |bounds, _, _| bounds_ref.set(bounds),
                move |bounds, _, window, cx| paint_ribbon(window, cx, &t, &data, bounds),
            )
            .size_full(),
        )
}

fn paint_ribbon(
    window: &mut Window,
    cx: &mut App,
    t: &Theme,
    data: &Ribbon,
    bounds: Bounds<Pixels>,
) {
    let (ox, oy) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
    let bw = f32::from(bounds.size.width).max(1.0);
    let x_of = |at: f64| ox + ((at / data.duration).clamp(0.0, 1.0) as f32) * bw;
    let y = oy + BLOCK_Y;
    let outline = |b: Bounds<Pixels>, color: Hsla| {
        let style = BorderStyle::default();
        quad(b, px(2.0), transparent_black(), px(1.0), color, style)
    };

    // Dead time
    window.paint_quad(fill(rect(ox, y + BLOCK_H / 2.0, bw, 1.0), t.hairline_strong));

    for b in &data.blocks {
        let x0 = x_of(b.start);
        // One pixel is held back on the right so neighbours never fuse.
        let w = (x_of(b.end) - x0 - 1.0).max(2.0);
        let alpha = if b.selected { 1.0 } else { 0.55 };
        let block = rect(x0, y, w, BLOCK_H);
        // Covers the baseline, which would show through a translucent or outlined block.
        window.paint_quad(fill(block, t.canvas).corner_radii(px(2.0)));
        if b.included {
            window.paint_quad(fill(block, with_alpha(b.color, alpha)).corner_radii(px(2.0)));
        } else {
            window.paint_quad(outline(block, with_alpha(b.color, alpha)));
        }

        let mut taken = 0.0;
        if let Some(n) = b.number {
            let color = if b.selected { t.ink } else { t.ink_2 };
            taken = paint_set_number(window, cx, n, (x0 + NUMBER_X, oy + NUMBER_Y, w), color);
        }
        for (i, g) in b.games.iter().enumerate() {
            let (g0, g1) = (x_of(g.start), x_of(g.end));
            if i > 0 {
                let line = if b.included { t.canvas } else { with_alpha(b.color, alpha) };
                window.paint_quad(fill(rect(g0.round(), y, 1.0, BLOCK_H), line));
            }
            if b.included && !g.included {
                let hole = rect(g0 + 1.0, y, (g1 - g0 - 1.0).max(2.0), BLOCK_H);
                window.paint_quad(fill(hole, t.canvas));
                window.paint_quad(outline(hole, with_alpha(b.color, alpha)));
            }
            if g.flagged {
                // Beside the number when the first game is too short to centre over.
                let least = if i == 0 && taken > 0.0 { x0 + NUMBER_X + taken + 4.0 } else { ox };
                let x = ((g0 + g1 - DOT) / 2.0).max(least).min(ox + bw - DOT);
                let at = rect(x, oy + NUMBER_Y + 6.0, DOT, DOT);
                window.paint_quad(fill(at, t.warn_dot).corner_radii(px(DOT / 2.0)));
            }
            if g.selected {
                let under = rect(g0 + 1.0, y + BLOCK_H + 1.0, (g1 - g0 - 1.0).max(3.0), 2.0);
                window.paint_quad(fill(under, t.ink));
            }
        }
    }
    paint_playhead(window, t, x_of(data.playhead), bounds);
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
        .h(px(28.0))
        .bg(t.row_hover)
        .overflow_hidden()
        .relative()
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, _, cx| {
            grab_strip(TimelineDrag::ZoomScrub, ev.position.x, cx);
        })
        .child(
            canvas(
                move |bounds, _, _| bounds_ref.set(bounds),
                move |bounds, _, window, _| {
                    let (ox, oy) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
                    let bw = f32::from(bounds.size.width).max(1.0);
                    let bh = f32::from(bounds.size.height).max(1.0);
                    let x_of = |at: f64| {
                        ox + (((at - win_start) / span).clamp(0.0, 1.0) as f32) * bw
                    };

                    let (x0, x1) = (x_of(cut_start), x_of(cut_end));
                    let kept = rect(x0, oy, (x1 - x0).max(2.0), bh);
                    window.paint_quad(fill(kept, t.row_selected));

                    // The handles sit just outside the kept range and are clamped into the strip.
                    let start_x = (x0 - HANDLE_W).max(ox);
                    let end_x = x1.min(ox + bw - HANDLE_W);
                    window.paint_quad(fill(rect(start_x, oy, HANDLE_W, bh), t.ok));
                    window.paint_quad(fill(rect(end_x, oy, HANDLE_W, bh), t.warn_dot));

                    if (win_start..=win_end).contains(&playhead) {
                        paint_playhead(window, &t, x_of(playhead), bounds);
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
    use crate::tests::project;

    #[test]
    fn pointer_maps_to_time_and_stops_at_the_strip() {
        let strip = Bounds::new(point(px(100.0), px(0.0)), size(px(400.0), px(30.0)));
        let win = (50.0, 90.0);
        assert_eq!(time_at(px(100.0), strip, win), 50.0);
        assert_eq!(time_at(px(300.0), strip, win), 70.0);
        assert_eq!(time_at(px(-40.0), strip, win), 50.0);
        assert_eq!(time_at(px(4000.0), strip, win), 90.0);
    }

    /// `project` has set s1 with g1 0..100 and g2 120..200, and set s2 with g3 300..400.
    #[test]
    fn a_ribbon_press_takes_the_set_then_double_click_takes_its_games() {
        let p = project();
        let (set, game) = (
            |id: &str| Some(Selection::Set(id.into())),
            |id: &str| Some(Selection::Game(id.into())),
        );
        assert_eq!(ribbon_hit(&p, None, 50.0, 1), set("s1"));
        assert_eq!(ribbon_hit(&p, set("s2").as_ref(), 50.0, 1), set("s1"));
        assert_eq!(
            ribbon_hit(&p, set("s1").as_ref(), 50.0, 1),
            None,
            "single click inside the active set only seeks"
        );
        assert_eq!(ribbon_hit(&p, set("s1").as_ref(), 50.0, 2), game("g1"));
        assert_eq!(ribbon_hit(&p, game("g1").as_ref(), 150.0, 1), None);
        assert_eq!(ribbon_hit(&p, game("g1").as_ref(), 150.0, 2), game("g2"));
        assert_eq!(
            ribbon_hit(&p, game("g1").as_ref(), 110.0, 2),
            None,
            "between games"
        );
        assert_eq!(ribbon_hit(&p, game("g1").as_ref(), 350.0, 1), set("s2"));
        assert_eq!(ribbon_hit(&p, set("s1").as_ref(), 250.0, 1), None, "dead time");
    }

    #[test]
    fn the_ribbon_marks_the_set_of_a_selected_game() {
        let p = project();
        let sel = Selection::Game("g2".into());
        let r = Ribbon::new(&Theme::dark(), &p, Some(&sel), 0.0);
        let on: Vec<bool> = r.blocks.iter().map(|b| b.selected).collect();
        assert_eq!(on, [true, false]);
        assert!(r.blocks[0].games[1].selected && !r.blocks[0].games[0].selected);
    }
}
