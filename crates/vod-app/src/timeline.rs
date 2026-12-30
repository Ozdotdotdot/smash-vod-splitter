//! The set ribbon over the whole VOD, and the zoomed strip around one cut.

use gpui::{
    App, BorderStyle, Bounds, Corners, FontWeight, Hsla, IntoElement, MouseButton, MouseDownEvent,
    PathBuilder, Pixels, SharedString, TextAlign, TextRun, Window, canvas, div, fill, point,
    prelude::*, px, quad, relative, size, transparent_black,
};
use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};
use vod_core::model::{Edge, Selection};
use vod_core::types::{Game, Project, format_hms};

use crate::theme::{RIBBON_NUM, Theme, ThemeMode, tabular, with_alpha};
use crate::widgets::format_tenths;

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

/// What a press at `at` selects:
/// - When a **Game** is selected: clicking inside the same game seeks; clicking any other game
///   selects that game immediately (same set or another set); clicking dead time inside another
///   set selects that set.
/// - When a **Set** is selected: clicking inside the active set seeks (double-clicking drills into
///   the game under the pointer); clicking another set selects it.
pub fn ribbon_hit(
    p: &Project,
    selected: Option<&Selection>,
    at: f64,
    click_count: usize,
) -> Option<Selection> {
    let game = p.games.iter().find(|g| (g.start..=g.end).contains(&at));
    let game_sel = |g: &Game| Selection::Game(g.id.clone());

    if let Some(Selection::Game(cur_id)) = selected {
        if let Some(g) = game {
            return (&g.id != cur_id).then(|| game_sel(g));
        }
        let cur_set = p
            .games
            .iter()
            .find(|g| &g.id == cur_id)
            .and_then(|g| g.set_id.as_ref());
        return p
            .sets
            .iter()
            .find(|s| (s.start..=s.end).contains(&at) && Some(&s.id) != cur_set)
            .map(|s| Selection::Set(s.id.clone()));
    }

    let set = p.sets.iter().find(|s| (s.start..=s.end).contains(&at));
    let Some(set) = set else {
        return game.map(game_sel);
    };
    if matches!(selected, Some(Selection::Set(id)) if id == &set.id) {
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

/// Pause after a trim commits before the zoomed viewport glides to re-centre on the new cut.
pub const REFRAME_HOLD: Duration = Duration::from_millis(140);
/// Duration of the eased pan/zoom re-centre after a trim.
pub const REFRAME_GLIDE: Duration = Duration::from_millis(380);
/// How long the cut-out / extension ghost lingers after a trim before dissolving.
pub const GHOST_DURATION: Duration = Duration::from_millis(900);

/// Smoothly animated `(start, end)` viewport for the zoomed trim strip.
///
/// Holding briefly after mouse-up lets the user see their cut lock in before the ruler and handles
/// glide smoothly to re-frame the clip with ±30 s margins.
#[derive(Clone, Debug)]
pub struct ZoomView {
    from: (f64, f64),
    to: (f64, f64),
    started: Instant,
    hold: Duration,
    glide: Duration,
}

impl ZoomView {
    pub fn snap(range: (f64, f64)) -> Self {
        Self {
            from: range,
            to: range,
            started: Instant::now(),
            hold: Duration::ZERO,
            glide: Duration::ZERO,
        }
    }

    pub fn current(&self, now: Instant) -> (f64, f64) {
        if self.glide.is_zero()
            || ((self.from.0 - self.to.0).abs() < 1e-4 && (self.from.1 - self.to.1).abs() < 1e-4)
        {
            return self.to;
        }
        let elapsed = now.saturating_duration_since(self.started);
        if elapsed <= self.hold {
            return self.from;
        }
        let t = ((elapsed - self.hold).as_secs_f64() / self.glide.as_secs_f64()).clamp(0.0, 1.0);
        // Cubic ease-out: crisp start, soft landing.
        let eased = 1.0 - (1.0 - t).powi(3);
        (
            self.from.0 + (self.to.0 - self.from.0) * eased,
            self.from.1 + (self.to.1 - self.from.1) * eased,
        )
    }

    pub fn is_animating(&self, now: Instant) -> bool {
        if self.glide.is_zero() {
            return false;
        }
        if (self.from.0 - self.to.0).abs() < 1e-4 && (self.from.1 - self.to.1).abs() < 1e-4 {
            return false;
        }
        now.saturating_duration_since(self.started) < self.hold + self.glide
    }

    pub fn reframe(&mut self, target: (f64, f64), now: Instant, hold: Duration) {
        let cur = self.current(now);
        if (cur.0 - target.0).abs() < 0.01 && (cur.1 - target.1).abs() < 0.01 {
            self.from = target;
            self.to = target;
            self.started = now;
            self.hold = Duration::ZERO;
            self.glide = Duration::ZERO;
            return;
        }
        self.from = cur;
        self.to = target;
        self.started = now;
        self.hold = hold;
        self.glide = REFRAME_GLIDE;
    }

    /// Locks the viewport where it is right now so a drag never fights the pointer.
    pub fn freeze(&mut self, now: Instant) {
        let cur = self.current(now);
        self.from = cur;
        self.to = cur;
        self.started = now;
        self.hold = Duration::ZERO;
        self.glide = Duration::ZERO;
    }
}

/// The region between an old cut and a new (or live dragged) cut.
#[derive(Clone, Copy, Debug)]
pub struct CutDelta {
    pub from: f64,
    pub to: f64,
    pub edge: Edge,
    /// `true` when footage is being cut out (trimmed inward); `false` when extending outward.
    pub removed: bool,
    /// Visual strength in `0.0..=1.0` (`1.0` while dragging, fading out after commit).
    pub strength: f32,
    /// `true` during an active handle drag (shows the live delta pill on the ruler).
    pub live: bool,
}

pub struct ZoomStrip {
    pub win_start: f64,
    pub win_end: f64,
    pub cut_start: f64,
    pub cut_end: f64,
    pub playhead: f64,
    pub accent: Hsla,
    pub active_drag: TimelineDrag,
    pub delta: Option<CutDelta>,
    /// Internal game edges when a Set is selected.
    pub inner_cuts: Vec<f64>,
    /// Other games that overlap the ±30 s margins.
    pub neighbors: Vec<(f64, f64)>,
}

const RULER_H: f32 = 16.0;
const TRACK_H: f32 = 30.0;
pub const ZOOM_H: f32 = RULER_H + TRACK_H;
const HANDLE_W: f32 = 9.0;
/// Width of the invisible grab zone centred over each caliper handle.
const GRAB_W: f32 = 18.0;

/// Picks a clean round interval in seconds so ruler labels stay roughly 95-140 px apart.
fn ruler_step(span: f64, width: f32) -> f64 {
    let target_ticks = (width / 110.0).max(2.0) as f64;
    let raw = span / target_ticks;
    const STEPS: [f64; 10] = [1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0];
    STEPS
        .iter()
        .copied()
        .find(|&s| s >= raw)
        .unwrap_or(600.0)
}

/// Paints 45-degree `/` diagonal hatch lines inside `[rx0, rx1] × [ry0, ry1]`, anchored to
/// `anchor_x` so dragging a handle uncovers a stationary pattern instead of shimmering.
fn paint_hatch(
    window: &mut Window,
    (rx0, rx1): (f32, f32),
    (ry0, ry1): (f32, f32),
    anchor_x: f32,
    spacing: f32,
    color: Hsla,
) {
    if rx1 - rx0 < 1.0 || ry1 - ry0 < 1.0 {
        return;
    }
    let h = ry1 - ry0;
    let k_min = rx0 - anchor_x;
    let k_max = (rx1 - anchor_x) + h;
    let mut k = (k_min / spacing).ceil() * spacing;
    let mut pb = PathBuilder::stroke(px(1.0));
    let mut drew = false;
    while k <= k_max {
        let ya = ry0.max(ry0 + anchor_x + k - rx1);
        let yb = ry1.min(ry0 + anchor_x + k - rx0);
        if yb > ya + 0.5 {
            let xa = anchor_x + k - (ya - ry0);
            let xb = anchor_x + k - (yb - ry0);
            pb.move_to(point(px(xa), px(ya)));
            pb.line_to(point(px(xb), px(yb)));
            drew = true;
        }
        k += spacing;
    }
    if drew {
        if let Ok(path) = pb.build() {
            window.paint_path(path, color);
        }
    }
}

/// Paints a dashed vertical hairline at `x` from `y0` to `y1`.
fn paint_dashed_vline(window: &mut Window, x: f32, y0: f32, y1: f32, color: Hsla) {
    let mut pb = PathBuilder::stroke(px(1.25)).dash_array(&[px(3.0), px(2.5)]);
    pb.move_to(point(px(x), px(y0)));
    pb.line_to(point(px(x), px(y1)));
    if let Ok(path) = pb.build() {
        window.paint_path(path, color);
    }
}

/// Paints one tactile caliper handle (outer corners rounded, two centred grip ticks).
fn paint_handle(
    window: &mut Window,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    is_start: bool,
    color: Hsla,
    active: bool,
) {
    let r = px(3.0);
    let zero = px(0.0);
    let radii = if is_start {
        Corners {
            top_left: r,
            top_right: zero,
            bottom_right: zero,
            bottom_left: r,
        }
    } else {
        Corners {
            top_left: zero,
            top_right: r,
            bottom_right: r,
            bottom_left: zero,
        }
    };
    window.paint_quad(fill(rect(x, y, w, h), color).corner_radii(radii));
    if active {
        // Subtle inner highlight rim while held.
        let rim = quad(
            rect(x, y, w, h),
            radii,
            transparent_black(),
            px(1.0),
            hsla_white(0.45),
            BorderStyle::default(),
        );
        window.paint_quad(rim);
    }
    // Two vertical grip ticks centred in the handle.
    let grip_h = 10.0_f32.min(h - 8.0).max(4.0);
    let gy = y + (h - grip_h) / 2.0;
    let cx = x + w / 2.0;
    let grip = hsla_black(0.50);
    window.paint_quad(fill(rect((cx - 1.75).round(), gy, 1.0, grip_h), grip));
    window.paint_quad(fill(rect((cx + 0.75).round(), gy, 1.0, grip_h), grip));
}

fn hsla_white(a: f32) -> Hsla {
    Hsla {
        h: 0.0,
        s: 0.0,
        l: 1.0,
        a,
    }
}

fn hsla_black(a: f32) -> Hsla {
    Hsla {
        h: 0.0,
        s: 0.0,
        l: 0.0,
        a,
    }
}

fn paint_ruler_ticks(
    window: &mut Window,
    cx: &mut App,
    t: &Theme,
    strip: &ZoomStrip,
    ox: f32,
    oy: f32,
    bw: f32,
    x_of: &impl Fn(f64) -> f32,
) {
    let span = (strip.win_end - strip.win_start).max(1.0);
    let step = ruler_step(span, bw);
    let half = step * 0.5;

    // Hairline separating ruler from track.
    window.paint_quad(fill(rect(ox, oy + RULER_H - 1.0, bw, 1.0), t.hairline));

    let mut base_font = window.text_style().font();
    base_font.weight = FontWeight::MEDIUM;
    base_font.features = tabular();

    // Major and minor ticks.
    let first_half = (strip.win_start / half).ceil() as i64;
    let last_half = (strip.win_end / half).floor() as i64;
    for k in first_half..=last_half {
        let tm = k as f64 * half;
        if tm < strip.win_start || tm > strip.win_end {
            continue;
        }
        let x = x_of(tm).round();
        let is_major = k % 2 == 0;
        let tick_h = if is_major { 5.0 } else { 3.0 };
        let tick_color = if is_major {
            t.hairline_strong
        } else {
            t.hairline
        };
        window.paint_quad(fill(
            rect(x, oy + RULER_H - 1.0 - tick_h, 1.0, tick_h),
            tick_color,
        ));
        if is_major {
            let label: SharedString = format_hms(tm).into();
            let run = TextRun {
                len: label.len(),
                font: base_font.clone(),
                color: t.ink_2,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let shaped = window
                .text_system()
                .shape_line(label, px(10.5), &[run], None);
            let lw = f32::from(shaped.width());
            let lx = x + 3.0;
            if lx + lw <= ox + bw - 2.0 {
                let _ = shaped.paint(
                    point(px(lx), px(oy + 1.0)),
                    px(13.0),
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
            }
        }
    }
}

/// Live timestamp + clip-length delta pill painted on top of the ruler & playhead while dragging.
fn paint_drag_pill(
    window: &mut Window,
    cx: &mut App,
    t: &Theme,
    delta: CutDelta,
    ox: f32,
    oy: f32,
    bw: f32,
    x_of: &impl Fn(f64) -> f32,
) {
    let time_str = format_tenths(delta.to);
    let clip_change = match delta.edge {
        Edge::Start => delta.from - delta.to,
        Edge::End => delta.to - delta.from,
    };
    let (delta_str, delta_color, border_color) = if clip_change.abs() < 0.05 {
        ("  0.0s".to_string(), t.ink_2, t.hairline_strong)
    } else if clip_change < 0.0 {
        (format!("  −{:.1}s", -clip_change), t.danger, t.danger)
    } else {
        (format!("  +{:.1}s", clip_change), t.ok, t.ok)
    };
    let full: SharedString = format!("{time_str}{delta_str}").into();
    let mut bold = window.text_style().font();
    bold.weight = FontWeight::SEMIBOLD;
    bold.features = tabular();
    let runs = [
        TextRun {
            len: time_str.len(),
            font: bold.clone(),
            color: t.ink,
            background_color: None,
            underline: None,
            strikethrough: None,
        },
        TextRun {
            len: delta_str.len(),
            font: bold,
            color: delta_color,
            background_color: None,
            underline: None,
            strikethrough: None,
        },
    ];
    let shaped = window
        .text_system()
        .shape_line(full, px(10.5), &runs, None);
    let pad_x = 6.0;
    let pill_w = f32::from(shaped.width()) + pad_x * 2.0;
    let pill_h = RULER_H - 1.0;
    let center_x = x_of(delta.to);
    let pill_x = (center_x - pill_w / 2.0).clamp(ox + 1.0, (ox + bw - pill_w - 1.0).max(ox));
    let pill = rect(pill_x, oy, pill_w, pill_h);
    window.paint_quad(fill(pill, t.sheet).corner_radii(px(3.0)));
    window.paint_quad(quad(
        pill,
        px(3.0),
        transparent_black(),
        px(1.0),
        with_alpha(border_color, 0.7),
        BorderStyle::default(),
    ));
    let _ = shaped.paint(
        point(px(pill_x + pad_x), px(oy + 1.0)),
        px(13.0),
        TextAlign::Left,
        None,
        window,
        cx,
    );
}

/// Playhead on the zoomed strip: crisp line across ruler + track with a small top triangle cap.
fn paint_zoom_playhead(window: &mut Window, t: &Theme, x: f32, bounds: Bounds<Pixels>) {
    let (left, top) = (f32::from(bounds.left()), f32::from(bounds.top()));
    let right = f32::from(bounds.right());
    let h = f32::from(bounds.size.height);
    let cx = x.clamp(left + 1.0, (right - 1.0).max(left + 1.0));
    window.paint_quad(fill(
        rect(cx - 1.75, top, 3.5, h),
        with_alpha(t.canvas, 0.75),
    ));
    window.paint_quad(fill(rect(cx - 0.75, top, 1.5, h), t.ink));
    // Small downward triangle cap on the ruler edge.
    let mut cap = PathBuilder::fill();
    cap.move_to(point(px(cx - 3.5), px(top)));
    cap.line_to(point(px(cx + 3.5), px(top)));
    cap.line_to(point(px(cx), px(top + 4.5)));
    cap.close();
    if let Ok(path) = cap.build() {
        window.paint_path(path, t.ink);
    }
}

/// Strip around the current cut: live time ruler, hatched excluded zones, tinted kept caliper,
/// cut-out / extension preview delta, and draggable Start/End handles.
pub fn render_zoomed_timeline(
    theme: &Theme,
    strip: ZoomStrip,
    bounds_ref: Rc<Cell<Bounds<Pixels>>>,
    on_grab: impl Fn(TimelineDrag, Pixels, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let t = *theme;
    let win_start = strip.win_start;
    let win_end = strip.win_end;
    let cut_start = strip.cut_start;
    let cut_end = strip.cut_end;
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
            .top(px(RULER_H))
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
        .h(px(ZOOM_H))
        .bg(t.canvas)
        .overflow_hidden()
        .relative()
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, _, cx| {
            grab_strip(TimelineDrag::ZoomScrub, ev.position.x, cx);
        })
        .child(
            canvas(
                move |bounds, _, _| bounds_ref.set(bounds),
                move |bounds, _, window, cx| {
                    let (ox, oy) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
                    let bw = f32::from(bounds.size.width).max(1.0);
                    let ty = oy + RULER_H;
                    let th = TRACK_H;
                    let x_of = |at: f64| {
                        ox + (((at - strip.win_start) / span).clamp(0.0, 1.0) as f32) * bw
                    };
                    let dark = t.mode == ThemeMode::Dark;

                    // 1. Excluded (cut-out) track backdrop + quiet diagonal hatch.
                    let excl_bg = if dark {
                        hsla_black(0.38)
                    } else {
                        hsla_black(0.065)
                    };
                    let excl_hatch = with_alpha(t.ink, if dark { 0.08 } else { 0.09 });
                    window.paint_quad(fill(rect(ox, ty, bw, th), excl_bg));

                    let x0 = x_of(strip.cut_start);
                    let x1 = x_of(strip.cut_end).max(x0 + 2.0);
                    paint_hatch(window, (ox, x0), (ty, ty + th), ox, 8.0, excl_hatch);
                    paint_hatch(window, (x1, ox + bw), (ty, ty + th), ox, 8.0, excl_hatch);

                    // 2. Quiet neighbour game silhouettes inside the margins for spatial context.
                    let neigh_fill = with_alpha(t.ink, if dark { 0.055 } else { 0.055 });
                    for &(ns, ne) in &strip.neighbors {
                        let nx0 = x_of(ns);
                        let nx1 = x_of(ne);
                        if nx1 - nx0 > 2.0 {
                            window.paint_quad(fill(rect(nx0, ty + 4.0, nx1 - nx0, th - 8.0), neigh_fill));
                            window.paint_quad(fill(rect(nx0, ty + 4.0, nx1 - nx0, 1.0), t.hairline_strong));
                        }
                    }

                    // 3. Kept clip region: opaque base + set colour tint + internal game dividers.
                    let kept = rect(x0, ty, (x1 - x0).max(2.0), th);
                    window.paint_quad(fill(kept, t.canvas));
                    window.paint_quad(fill(
                        kept,
                        with_alpha(strip.accent, if dark { 0.20 } else { 0.14 }),
                    ));
                    for &ic in &strip.inner_cuts {
                        let ix = x_of(ic).round();
                        if ix > x0 + 1.0 && ix < x1 - 1.0 {
                            window.paint_quad(fill(
                                rect(ix, ty + 2.0, 1.0, th - 4.0),
                                with_alpha(t.canvas, 0.7),
                            ));
                        }
                    }

                    // 4. Cut-out / extension delta wedge (live during drag, fading after commit).
                    if let Some(d) = strip.delta {
                        let da = x_of(d.from.min(d.to));
                        let db = x_of(d.from.max(d.to));
                        let s = d.strength.clamp(0.0, 1.0);
                        if db - da > 0.75 && s > 0.01 {
                            if d.removed {
                                window.paint_quad(fill(
                                    rect(da, ty, db - da, th),
                                    with_alpha(t.danger, (if dark { 0.28 } else { 0.20 }) * s),
                                ));
                                paint_hatch(
                                    window,
                                    (da, db),
                                    (ty, ty + th),
                                    ox,
                                    7.0,
                                    with_alpha(t.danger, (if dark { 0.50 } else { 0.42 }) * s),
                                );
                            } else {
                                window.paint_quad(fill(
                                    rect(da, ty, db - da, th),
                                    with_alpha(t.ok, (if dark { 0.24 } else { 0.18 }) * s),
                                ));
                            }
                            let ghost_x = x_of(d.from);
                            let ghost_color = with_alpha(
                                if d.removed { t.danger } else { t.ok },
                                0.70 * s,
                            );
                            paint_dashed_vline(window, ghost_x, ty, ty + th, ghost_color);
                        }
                    }

                    // 5. Crisp top & bottom caliper rails binding Start and End into one clip frame.
                    let rail_color = match strip.active_drag {
                        TimelineDrag::ZoomStart => t.ok,
                        TimelineDrag::ZoomEnd => t.warn_dot,
                        _ => with_alpha(strip.accent, 0.85),
                    };
                    let rail_w = (x1 - x0).max(2.0);
                    window.paint_quad(fill(rect(x0, ty, rail_w, 2.0), rail_color));
                    window.paint_quad(fill(rect(x0, ty + th - 2.0, rail_w, 2.0), rail_color));

                    // 6. Tactile caliper handles (flush against outer edges of kept clip).
                    let start_active = strip.active_drag == TimelineDrag::ZoomStart;
                    let end_active = strip.active_drag == TimelineDrag::ZoomEnd;
                    let sw = if start_active { HANDLE_W + 1.0 } else { HANDLE_W };
                    let ew = if end_active { HANDLE_W + 1.0 } else { HANDLE_W };
                    let start_x = (x0 - sw).max(ox);
                    let end_x = x1.min(ox + bw - ew);
                    paint_handle(window, start_x, ty, sw, th, true, t.ok, start_active);
                    paint_handle(window, end_x, ty, ew, th, false, t.warn_dot, end_active);

                    // 7. Bottom hairline framing the strip.
                    window.paint_quad(fill(rect(ox, ty + th - 1.0, bw, 1.0), t.hairline));

                    // 8. Time ruler ticks.
                    paint_ruler_ticks(window, cx, &t, &strip, ox, oy, bw, &x_of);

                    // 9. Playhead across ruler and track.
                    if (strip.win_start..=strip.win_end).contains(&strip.playhead) {
                        paint_zoom_playhead(window, &t, x_of(strip.playhead), bounds);
                    }

                    // 10. Live drag delta pill floats cleanly above the playhead.
                    if let Some(delta) = strip.delta.filter(|d| d.live) {
                        paint_drag_pill(window, cx, &t, delta, ox, oy, bw, &x_of);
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
    fn zoom_view_holds_then_glides_with_ease_out() {
        let t0 = Instant::now();
        let mut z = ZoomView::snap((0.0, 200.0));
        assert!(!z.is_animating(t0));
        z.reframe((20.0, 200.0), t0, REFRAME_HOLD);
        assert!(z.is_animating(t0));
        // During the hold beat, viewport stays anchored at the old frame.
        assert_eq!(z.current(t0 + Duration::from_millis(100)), (0.0, 200.0));
        // Mid-glide, cubic ease-out is well past halfway (u=0.5 -> 1 - 0.125 = 0.875).
        let mid = z.current(t0 + REFRAME_HOLD + REFRAME_GLIDE / 2);
        assert!((mid.0 - 17.5).abs() < 0.1, "expected ~17.5, got {}", mid.0);
        // After hold + glide, animation lands cleanly on target and stops.
        let done = t0 + REFRAME_HOLD + REFRAME_GLIDE + Duration::from_millis(5);
        assert_eq!(z.current(done), (20.0, 200.0));
        assert!(!z.is_animating(done));
    }

    #[test]
    fn zoom_view_freeze_locks_mid_animation() {
        let t0 = Instant::now();
        let mut z = ZoomView::snap((0.0, 200.0));
        z.reframe((40.0, 200.0), t0, Duration::ZERO);
        let t_mid = t0 + REFRAME_GLIDE / 2;
        let expected = z.current(t_mid);
        z.freeze(t_mid);
        assert!(!z.is_animating(t_mid));
        assert_eq!(z.current(t_mid + Duration::from_secs(5)), expected);
    }

    #[test]
    fn ruler_step_picks_readable_intervals() {
        assert_eq!(ruler_step(60.0, 660.0), 10.0);
        assert_eq!(ruler_step(240.0, 880.0), 30.0);
        assert_eq!(ruler_step(900.0, 880.0), 120.0);
    }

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
    fn a_ribbon_press_follows_sets_and_switches_games_directly() {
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
        // With a game selected, clicking inside the same game seeks, while clicking any other game
        // selects it immediately (same set or another set).
        assert_eq!(ribbon_hit(&p, game("g1").as_ref(), 50.0, 1), None);
        assert_eq!(ribbon_hit(&p, game("g1").as_ref(), 150.0, 1), game("g2"));
        assert_eq!(ribbon_hit(&p, game("g1").as_ref(), 350.0, 1), game("g3"));
        assert_eq!(
            ribbon_hit(&p, game("g1").as_ref(), 110.0, 1),
            None,
            "gap inside same set just seeks"
        );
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
