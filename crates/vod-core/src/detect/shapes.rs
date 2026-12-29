use std::collections::HashMap;
use std::f64::consts::PI;
use std::sync::{Arc, Mutex, OnceLock};

use super::image::{Template, clamp_idx};

#[derive(Clone, Copy)]
struct Stroke {
    line: bool,
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    a0: f64,
    a1: f64,
    half: f64,
    flat: bool,
}

const fn line(x0: f64, y0: f64, x1: f64, y1: f64, half: f64) -> Stroke {
    Stroke {
        line: true,
        x0,
        y0,
        x1,
        y1,
        a0: 0.0,
        a1: 0.0,
        half,
        flat: false,
    }
}

const fn bar(x0: f64, y0: f64, x1: f64, y1: f64, half: f64) -> Stroke {
    Stroke {
        line: true,
        x0,
        y0,
        x1,
        y1,
        a0: 0.0,
        a1: 0.0,
        half,
        flat: true,
    }
}

const fn arc(cx: f64, cy: f64, rx: f64, ry: f64, a0: f64, a1: f64, half: f64) -> Stroke {
    Stroke {
        line: false,
        x0: cx,
        y0: cy,
        x1: rx,
        y1: ry,
        a0,
        a1,
        half,
        flat: false,
    }
}

impl Stroke {
    fn distance(&self, x: f64, y: f64) -> f64 {
        if self.line {
            let dx = self.x1 - self.x0;
            let dy = self.y1 - self.y0;
            let l2 = dx * dx + dy * dy;
            let u = ((x - self.x0) * dx + (y - self.y0) * dy) / l2;
            if self.flat {
                let l = l2.sqrt();
                let along = (-u).max(u - 1.0) * l;
                let across = ((x - self.x0) * dy - (y - self.y0) * dx).abs() / l - self.half;
                if along > 0.0 && across > 0.0 {
                    return along.hypot(across);
                }
                return along.max(across);
            }
            let u = u.clamp(0.0, 1.0);
            return (x - self.x0 - u * dx).hypot(y - self.y0 - u * dy) - self.half;
        }
        let mut best = f64::INFINITY;
        let n = 40;
        let mut px = 0.0;
        let mut py = 0.0;
        for i in 0..=n {
            let a = (self.a0 + (self.a1 - self.a0) * (i as f64) / (n as f64)) * PI / 180.0;
            let qx = self.x0 + self.x1 * a.cos();
            let qy = self.y0 + self.y1 * a.sin();
            if i > 0 {
                let seg = line(px, py, qx, qy, 0.0);
                best = best.min(seg.distance(x, y));
            }
            px = qx;
            py = qy;
        }
        best - self.half
    }
}

fn draw(
    strokes: &[Stroke],
    ox: f64,
    oy: f64,
    scale: f64,
    w: usize,
    h: usize,
    outline: f64,
    background: bool,
) -> Template {
    const SS: usize = 4;
    let sw = w * SS;
    let sh = h * SS;
    let mut val = vec![0.0f64; sw * sh];
    let mut far = vec![0.0f64; sw * sh];
    for j in 0..sh {
        for i in 0..sw {
            let x = ((i as f64 + 0.5) / SS as f64 - w as f64 / 2.0) / scale + ox;
            let y = ((j as f64 + 0.5) / SS as f64 - h as f64 / 2.0) / scale + oy;
            let mut d = f64::INFINITY;
            for s in strokes {
                d = d.min(s.distance(x, y));
            }
            let idx = j * sw + i;
            far[idx] = d;
            val[idx] = if d <= 0.0 {
                255.0
            } else if d <= outline {
                40.0
            } else {
                100.0
            };
        }
    }
    let r = (0.55 * SS as f64 * scale.max(1.0)).round().max(2.0) as isize;
    for _ in 0..2 {
        val = box_blur(&val, sw, sh, r);
    }
    let ss2 = (SS * SS) as f64;
    Template::new(w, h, |x, y| {
        let mut s = 0.0;
        let mut d = 0.0;
        for j in 0..SS {
            for i in 0..SS {
                let k = (y * SS + j) * sw + x * SS + i;
                s += val[k];
                d += far[k];
            }
        }
        (s / ss2, background || d / ss2 <= outline)
    })
}

fn box_blur(input: &[f64], w: usize, h: usize, r: isize) -> Vec<f64> {
    let mut tmp = vec![0.0f64; w * h];
    let mut out = vec![0.0f64; w * h];
    let n = (2 * r + 1) as f64;
    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let mut s = 0.0;
            for k in -r..=r {
                s += input[row + clamp_idx(x as isize + k, w)];
            }
            tmp[row + x] = s / n;
        }
    }
    for y in 0..h {
        for x in 0..w {
            let mut s = 0.0;
            for k in -r..=r {
                s += tmp[clamp_idx(y as isize + k, h) * w + x];
            }
            out[y * w + x] = s / n;
        }
    }
    out
}

const PERCENT_SHAPE: &[Stroke] = &[
    arc(-3.45, -3.05, 2.0, 2.65, 0.0, 360.0, 1.15),
    arc(3.45, 3.05, 2.0, 2.65, 0.0, 360.0, 1.15),
    line(-4.7, 5.55, 4.7, -5.55, 0.92),
];

const COLON_SHAPE: &[Stroke] = &[
    bar(-3.2, -5.75, 3.2, -5.75, 3.3),
    bar(-3.2, 5.75, 3.2, 5.75, 3.3),
];

pub const DIGIT_W: f64 = 23.0;
pub const DIGIT_H: f64 = 32.0;
pub const DIGIT_MARGIN: usize = 3;

const DIGIT_0: &[Stroke] = &[arc(11.5, 16.0, 7.2, 12.0, 0.0, 360.0, 4.0)];
const DIGIT_1: &[Stroke] = &[
    bar(13.9, 0.3, 13.9, 31.7, 4.3),
    line(5.2, 9.6, 12.0, 4.6, 3.2),
];
const DIGIT_2: &[Stroke] = &[
    arc(11.0, 10.8, 7.2, 7.2, 180.0, 385.0, 3.8),
    line(16.6, 14.6, 6.5, 26.0, 3.9),
    bar(1.2, 28.0, 21.6, 28.0, 3.7),
];
const DIGIT_3: &[Stroke] = &[
    arc(10.8, 9.6, 6.9, 6.0, 190.0, 440.0, 3.6),
    arc(10.8, 22.0, 7.4, 6.4, 280.0, 530.0, 3.7),
];
const DIGIT_4: &[Stroke] = &[
    line(12.6, 3.6, 4.2, 20.0, 3.2),
    bar(0.6, 21.6, 22.4, 21.6, 3.3),
    bar(15.4, 0.3, 15.4, 31.7, 4.1),
];
const DIGIT_5: &[Stroke] = &[
    bar(3.6, 3.7, 20.6, 3.7, 3.5),
    bar(6.4, 1.0, 5.2, 17.0, 3.3),
    arc(10.8, 20.8, 7.6, 7.4, 215.0, 520.0, 3.8),
];
const DIGIT_6: &[Stroke] = &[
    arc(11.8, 21.2, 7.4, 7.1, 0.0, 360.0, 3.8),
    arc(12.2, 16.0, 8.4, 12.2, 175.0, 318.0, 3.7),
];
const DIGIT_7: &[Stroke] = &[
    bar(1.4, 3.8, 21.4, 3.8, 3.6),
    line(16.8, 6.0, 10.4, 28.2, 4.1),
];
const DIGIT_8: &[Stroke] = &[
    arc(11.5, 9.4, 6.6, 5.8, 0.0, 360.0, 3.6),
    arc(11.5, 22.2, 7.5, 6.2, 0.0, 360.0, 3.7),
];
const DIGIT_9: &[Stroke] = &[
    arc(11.2, 10.8, 7.4, 7.1, 0.0, 360.0, 3.8),
    arc(10.8, 16.0, 8.4, 12.2, -5.0, 138.0, 3.7),
];

const DIGIT_SHAPES: [&[Stroke]; 10] = [
    DIGIT_0, DIGIT_1, DIGIT_2, DIGIT_3, DIGIT_4, DIGIT_5, DIGIT_6, DIGIT_7, DIGIT_8, DIGIT_9,
];

fn percent_cache() -> &'static Mutex<HashMap<i32, Arc<Template>>> {
    static CACHE: OnceLock<Mutex<HashMap<i32, Arc<Template>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn colon_cache() -> &'static Mutex<HashMap<i32, Arc<Template>>> {
    static CACHE: OnceLock<Mutex<HashMap<i32, Arc<Template>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn percent_at(scale: f64) -> Arc<Template> {
    let key = (scale * 100.0).round() as i32;
    let mut guard = percent_cache().lock().unwrap();
    if let Some(t) = guard.get(&key) {
        return Arc::clone(t);
    }
    let s = key as f64 / 100.0;
    let n = 2 * ((8.0 * s).round().max(3.0) as usize) + 1;
    let t = Arc::new(draw(PERCENT_SHAPE, 0.0, 0.0, s, n, n, 3.2, false));
    guard.insert(key, Arc::clone(&t));
    t
}

pub fn colon_at(scale: f64) -> Arc<Template> {
    let key = (scale * 100.0).round() as i32;
    let mut guard = colon_cache().lock().unwrap();
    if let Some(t) = guard.get(&key) {
        return Arc::clone(t);
    }
    let s = key as f64 / 100.0;
    let w = 2 * ((6.0 * s).round().max(3.0) as usize) + 1;
    let h = 2 * ((12.0 * s).round().max(5.0) as usize) + 1;
    let t = Arc::new(draw(COLON_SHAPE, 0.0, 0.0, s, w, h, 3.0, false));
    guard.insert(key, Arc::clone(&t));
    t
}

pub fn digit_templates() -> &'static [Template; 10] {
    static DIGITS: OnceLock<[Template; 10]> = OnceLock::new();
    DIGITS.get_or_init(|| {
        let w = DIGIT_W as usize + 2 * DIGIT_MARGIN;
        let h = DIGIT_H as usize + 2 * DIGIT_MARGIN;
        std::array::from_fn(|d| {
            draw(
                DIGIT_SHAPES[d],
                DIGIT_W / 2.0,
                DIGIT_H / 2.0,
                1.0,
                w,
                h,
                2.6,
                false,
            )
        })
    })
}
