use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::sync::Arc;

use super::image::{Gray, Point, SCREEN_H, SCREEN_W, Template, sample_box};
use super::shapes::{DIGIT_MARGIN, colon_at, digit_templates, percent_at};

/// Where the canonical 1280x720 game plane lies inside a 1280-wide video frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BoxRect {
    pub x: f64,
    pub y: f64,
    pub sx: f64,
    pub sy: f64,
}

const ANCHORS: [Point; 3] = [
    Point {
        x: 456.71,
        y: 652.21,
    },
    Point {
        x: 950.09,
        y: 652.20,
    },
    Point { x: 1140.0, y: 53.0 },
];

const LEFT: usize = 0;
const RIGHT: usize = 1;
const COLON: usize = 2;

const MIN_SCALE: f64 = 0.42;
const MAX_STRETCH: f64 = 0.03;
const MIN_MARK: f64 = 0.60;
const MIN_PEAK: f32 = 0.48;
const FIT_ERROR: f64 = 1.8;
const OVERHANG: f64 = 10.0;

pub const SURE_SCORE: f64 = 0.62;
pub const SURE_MARGIN: f64 = 0.015;

const DIGIT_X: [f64; 3] = [1108.5, 1149.5, 1175.5];
const DIGIT_Y: f64 = 33.5;

impl BoxRect {
    #[inline]
    pub fn at(&self, p: Point) -> Point {
        Point {
            x: self.x + self.sx * p.x,
            y: self.y + self.sy * p.y,
        }
    }

    pub fn distance(&self, o: BoxRect) -> f64 {
        let mut d = (self.x - o.x).abs().max((self.y - o.y).abs());
        d = d.max((self.x + self.sx * SCREEN_W as f64 - o.x - o.sx * SCREEN_W as f64).abs());
        d.max((self.y + self.sy * SCREEN_H as f64 - o.y - o.sy * SCREEN_H as f64).abs())
    }

    pub fn near(&self, o: BoxRect) -> bool {
        self.distance(o) < 8.0
    }

    fn inside(&self, h: usize) -> bool {
        let side = OVERHANG + (self.sx - 1.0).max(0.0) * SCREEN_W as f64;
        self.x >= -side
            && self.y >= -OVERHANG
            && self.x + self.sx * SCREEN_W as f64 <= SCREEN_W as f64 + side
            && self.y + self.sy * SCREEN_H as f64 <= h as f64 + OVERHANG
    }

    fn marks(&self, g: &Gray, reach: f64) -> ([f64; 3], [Point; 3]) {
        let mut scores = [0.0; 3];
        let mut pts = [Point::default(); 3];
        let s = (self.sx + self.sy) / 2.0;
        for k in 0..3 {
            let p = self.at(ANCHORS[k]);
            let t = mark_template(k, s);
            let (sc, pt) = t.locate(g, p.x, p.y, reach, reach);
            scores[k] = sc;
            pts[k] = pt;
        }
        (scores, pts)
    }
}

fn mark_template(k: usize, scale: f64) -> Arc<Template> {
    if k == COLON {
        colon_at(scale)
    } else {
        percent_at(scale)
    }
}

fn box_from(p: [Point; 3]) -> Option<BoxRect> {
    let mut sx = (p[RIGHT].x - p[LEFT].x) / (ANCHORS[RIGHT].x - ANCHORS[LEFT].x);
    let mut sy = ((p[LEFT].y + p[RIGHT].y) / 2.0 - p[COLON].y) / (ANCHORS[LEFT].y - ANCHORS[COLON].y);
    if sx <= 0.0 || sy <= 0.0 || (sx / sy - 1.0).abs() > MAX_STRETCH {
        return None;
    }
    if (sx / sy - 1.0).abs() < 0.004 {
        let m = (sx + sy) / 2.0;
        sx = m;
        sy = m;
    }
    let mut b = BoxRect {
        x: 0.0,
        y: 0.0,
        sx,
        sy,
    };
    for i in 0..3 {
        b.x += (p[i].x - sx * ANCHORS[i].x) / 3.0;
        b.y += (p[i].y - sy * ANCHORS[i].y) / 3.0;
    }
    for i in 0..3 {
        let q = b.at(ANCHORS[i]);
        if (q.x - p[i].x).abs() > FIT_ERROR || (q.y - p[i].y).abs() > FIT_ERROR {
            return None;
        }
    }
    Some(b)
}

#[derive(Clone, Copy)]
struct Peak {
    x: f64,
    y: f64,
    score: f32,
}

fn percent_peaks(g: &Gray, scale: f64, slack: f64) -> Vec<Peak> {
    let t = percent_at(scale);
    if g.w <= t.w || g.h <= t.h {
        return Vec::new();
    }
    let large = (scale * slack).min(1.01);
    let small = (scale / slack).min(large);
    let margin = OVERHANG + t.w as f64 / 2.0 + 1.0;

    let x0 = (small * ANCHORS[LEFT].x - margin).max(0.0) as isize;
    let x1 = ((SCREEN_W as f64 - small * (SCREEN_W as f64 - ANCHORS[RIGHT].x) + margin) as isize
        - t.w as isize)
        .min((g.w - t.w) as isize);
    let y0 = (small * ANCHORS[LEFT].y - margin).max(0.0) as isize;
    let y1 = ((g.h as f64 - small * (SCREEN_H as f64 - ANCHORS[LEFT].y) + margin) as isize
        - t.h as isize)
        .min((g.h - t.h) as isize);
    if x1 <= x0 || y1 <= y0 {
        return Vec::new();
    }
    let (x0, x1, y0, y1) = (x0 as usize, x1 as usize, y0 as usize, y1 as usize);
    let m = t.on(g.w);
    let w = x1 - x0 + 1;
    let h = y1 - y0 + 1;
    let mut resp = vec![0.0f32; w * h];
    let mid = (t.h / 2) * g.w + (t.w / 2);

    for y in y0..=y1 {
        let row = &mut resp[(y - y0) * w..(y - y0 + 1) * w];
        let g_row = y * g.w;
        for x in x0..=x1 {
            if g.pix[g_row + x + mid] < 60 {
                continue;
            }
            row[x - x0] = m.score(g, x, y);
        }
    }

    let mut out = Vec::new();
    for y in 0..h {
        for x in 0..w {
            let s = resp[y * w + x];
            if s < MIN_PEAK {
                continue;
            }
            let mut is_max = true;
            let dy_lo = y.saturating_sub(2);
            let dy_hi = (y + 2).min(h - 1);
            let dx_lo = x.saturating_sub(2);
            let dx_hi = (x + 2).min(w - 1);
            'check: for yy in dy_lo..=dy_hi {
                for xx in dx_lo..=dx_hi {
                    if resp[yy * w + xx] > s {
                        is_max = false;
                        break 'check;
                    }
                }
            }
            if is_max {
                out.push(Peak {
                    x: (x0 + x) as f64 + t.w as f64 / 2.0,
                    y: (y0 + y) as f64 + t.h as f64 / 2.0,
                    score: s,
                });
            }
        }
    }
    out.sort_by(|a, b| b.score.total_cmp(&a.score));
    out.truncate(120);
    out
}

#[derive(Clone, Copy)]
struct Proposal {
    box_rect: BoxRect,
    score: f64,
    frame: usize,
}

fn propose(g: &Gray, frame: usize) -> Vec<Proposal> {
    const SLACK: f64 = 1.05;
    let mut out = Vec::new();
    let mut scale = 1.0;
    while scale > MIN_SCALE / SLACK {
        let peaks = percent_peaks(g, scale, SLACK);
        for l in &peaks {
            for r in &peaks {
                let ratio = (r.x - l.x) / ((ANCHORS[RIGHT].x - ANCHORS[LEFT].x) * scale);
                if (l.y - r.y).abs() > 2.5 || ratio < 1.0 / SLACK || ratio > SLACK {
                    continue;
                }
                let s = scale * ratio;
                let b = BoxRect {
                    x: l.x - s * ANCHORS[LEFT].x,
                    y: (l.y + r.y) / 2.0 - s * ANCHORS[LEFT].y,
                    sx: s,
                    sy: s,
                };
                let c = b.at(ANCHORS[COLON]);
                let reach = 4.0 + MAX_STRETCH * s * (ANCHORS[LEFT].y - ANCHORS[COLON].y);
                let (cs, cp) = colon_at(s).locate(g, c.x, c.y, 4.0, reach);
                if cs < MIN_MARK {
                    continue;
                }
                if let Some(bx) = box_from([
                    Point { x: l.x, y: l.y },
                    Point { x: r.x, y: r.y },
                    cp,
                ]) {
                    if bx.inside(g.h) {
                        out.push(Proposal {
                            box_rect: bx,
                            score: (l.score + r.score) as f64 + cs,
                            frame,
                        });
                    }
                }
            }
        }
        scale /= SLACK * SLACK;
    }
    out.sort_by(|a, b| b.score.total_cmp(&a.score));
    out.truncate(12);
    out
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Reading {
    pub t: f64,
    pub box_idx: i32,
    pub marks: f64,
    pub clock: i32,
    pub score: f64,
    pub margin: f64,
}

impl Reading {
    pub fn empty(t: f64) -> Self {
        Self {
            t,
            box_idx: -1,
            marks: 0.0,
            clock: -1,
            score: 0.0,
            margin: 0.0,
        }
    }

    #[inline]
    pub fn sure(&self) -> bool {
        self.clock >= 0 && self.score >= SURE_SCORE && self.margin >= SURE_MARGIN
    }
}

pub fn read_clock(g: &Gray, b: BoxRect) -> (i32, f64, f64) {
    const REACH: usize = 2;
    let ts = digit_templates();
    let w = ts[0].w + 2 * REACH;
    let h = ts[0].h + 2 * REACH;
    let mut cut = Gray::new(w, h);
    let mut score = 1.0f64;
    let mut margin = 1.0f64;
    let mut got = [0i32; 3];

    for c in 0..3 {
        sample_box(
            g,
            b,
            DIGIT_X[c] - DIGIT_MARGIN as f64 - REACH as f64,
            DIGIT_Y - DIGIT_MARGIN as f64 - REACH as f64,
            w,
            h,
            &mut cut,
        );
        let mut first = -1.0f64;
        let mut second = -1.0f64;
        let n = if c == 1 { 6 } else { 10 };
        for d in 0..n {
            let m = ts[d].on(w);
            let mut best = -1.0f32;
            for y in 0..=2 * REACH {
                for x in 0..=2 * REACH {
                    best = best.max(m.score(&cut, x, y));
                }
            }
            let s = best as f64;
            if s > first {
                second = first;
                first = s;
                got[c] = d as i32;
            } else if s > second {
                second = s;
            }
        }
        score = score.min(first);
        margin = margin.min(first - second);
    }
    (got[0] * 60 + got[1] * 10 + got[2], score, margin)
}

pub fn read_frame(g: &Gray, boxes: &[BoxRect], t: f64) -> Reading {
    let mut best = Reading::empty(t);
    for (i, &b) in boxes.iter().enumerate() {
        let (s, _) = b.marks(g, 2.5);
        let mut seen = 0usize;
        let mut sum = 0.0f64;
        for &val in &s {
            if val >= MIN_MARK - 0.05 {
                seen += 1;
                sum += val;
            }
        }
        if seen == 0 || s[COLON] < MIN_MARK - 0.05 {
            continue;
        }
        let (clock, score, margin) = read_clock(g, b);
        if seen < 2 && score < SURE_SCORE {
            continue;
        }
        let r = Reading {
            t,
            box_idx: i as i32,
            marks: sum / 3.0,
            clock,
            score,
            margin,
        };
        if best.box_idx < 0 || (r.score + r.marks) > (best.score + best.marks) {
            best = r;
        }
    }
    best
}

pub fn find_boxes(frames: &[&Gray]) -> Vec<BoxRect> {
    if frames.is_empty() {
        return Vec::new();
    }
    let mut explained = vec![false; frames.len()];
    let mut boxes: Vec<BoxRect> = Vec::new();

    let accept = |b: BoxRect, need: usize, explained: &mut [bool], boxes: &mut Vec<BoxRect>| -> bool {
        if boxes.iter().any(|o| b.distance(*o) < 8.0) {
            return false;
        }
        let (refined, hits) = refine(frames, b);
        if hits.len() < need {
            return false;
        }
        if boxes.iter().any(|o| refined.distance(*o) < 8.0) {
            return false;
        }
        boxes.push(refined);
        for i in hits {
            explained[i] = true;
        }
        true
    };

    let full = BoxRect {
        x: 0.0,
        y: (frames[0].h as f64 - SCREEN_H as f64) / 2.0,
        sx: 1.0,
        sy: 1.0,
    };
    let need = if frames.len() < 12 { 1 } else { 2 };
    accept(full, need, &mut explained, &mut boxes);

    let rest: Vec<usize> = (0..frames.len()).filter(|&i| !explained[i]).collect();
    let mut all: Vec<Proposal> = rest
        .par_iter()
        .flat_map_iter(|&idx| propose(frames[idx], idx))
        .collect();

    while boxes.len() < 8 && !all.is_empty() {
        let mut votes = 0usize;
        let mut best_idx = 0usize;
        let mut best_score = 0.0f64;
        for i in 0..all.len() {
            let mut seen = HashSet::new();
            for j in 0..all.len() {
                if all[i].box_rect.distance(all[j].box_rect) <= 5.0 {
                    seen.insert(all[j].frame);
                }
            }
            if seen.len() > votes || (seen.len() == votes && all[i].score > best_score) {
                votes = seen.len();
                best_idx = i;
                best_score = all[i].score;
            }
        }
        if votes < need {
            break;
        }
        let b = all[best_idx].box_rect;
        accept(b, need.max(2), &mut explained, &mut boxes);
        all.retain(|p| p.box_rect.distance(b) > 8.0 && !explained[p.frame]);
    }
    boxes
}

fn refine(frames: &[&Gray], mut b: BoxRect) -> (BoxRect, Vec<usize>) {
    let mut hits = Vec::new();
    for &reach in &[8.0f64, 3.0, 3.0] {
        let results: Vec<Option<[Point; 3]>> = frames
            .par_iter()
            .map(|g| {
                let (score, at) = b.marks(g, reach);
                if score.iter().any(|&sc| sc < MIN_MARK) {
                    return None;
                }
                let nb = box_from(at)?;
                let (_, s, _) = read_clock(g, nb);
                if s >= SURE_SCORE - 0.05 {
                    Some(at)
                } else {
                    None
                }
            })
            .collect();

        hits.clear();
        let mut xs: [Vec<f64>; 3] = Default::default();
        let mut ys: [Vec<f64>; 3] = Default::default();
        for (i, res) in results.into_iter().enumerate() {
            if let Some(at) = res {
                hits.push(i);
                for k in 0..3 {
                    xs[k].push(at[k].x);
                    ys[k].push(at[k].y);
                }
            }
        }
        if hits.is_empty() {
            return (b, Vec::new());
        }
        let mut p = [Point::default(); 3];
        for k in 0..3 {
            p[k] = Point {
                x: median(&mut xs[k]),
                y: median(&mut ys[k]),
            };
        }
        let Some(nb) = box_from(p) else {
            return (b, Vec::new());
        };
        b = nb;
    }
    (b, hits)
}

pub fn median(v: &mut [f64]) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(|a, b| a.total_cmp(b));
    let n = v.len();
    (v[n / 2] + v[(n - 1) / 2]) / 2.0
}
