pub const SCREEN_W: usize = 1280;
pub const SCREEN_H: usize = 720;

/// Single 8-bit image plane (typically red channel, 1280 wide, where Smash damage "%"
/// stays bright across white -> yellow -> red -> dark red).
#[derive(Clone)]
pub struct Gray {
    pub w: usize,
    pub h: usize,
    pub pix: Vec<u8>,
    /// Optional 640x360 brightness thumbnail (from Y plane) for comparing stream overlays.
    pub small: Option<Vec<u8>>,
}

impl Gray {
    pub fn new(w: usize, h: usize) -> Self {
        Self {
            w,
            h,
            pix: vec![0u8; w * h],
            small: None,
        }
    }

    /// Computes BT.709 limited-range red channel directly from planar YUV 4:2:0.
    /// Pass `with_small = false` when overlay comparison isn't needed (e.g. dense end-of-game refinement).
    pub fn from_yuv420p(yuv: &[u8], w: usize, h: usize, with_small: bool) -> Self {
        let mut pix = vec![0u8; w * h];
        let uv_plane = (w / 2) * (h / 2);
        let v_plane = &yuv[w * h + uv_plane..];
        let half_w = w / 2;

        for y in 0..h {
            let y_row = &yuv[y * w..(y + 1) * w];
            let out_row = &mut pix[y * w..(y + 1) * w];
            let cr_row = &v_plane[(y / 2) * half_w..(y / 2 + 1) * half_w];
            for x_pair in 0..half_w {
                let c = 459 * (cr_row[x_pair] as i32 - 128) + 128;
                let x0 = x_pair * 2;
                let r0 = (298 * (y_row[x0] as i32 - 16) + c) >> 8;
                let r1 = (298 * (y_row[x0 + 1] as i32 - 16) + c) >> 8;
                out_row[x0] = r0.clamp(0, 255) as u8;
                out_row[x0 + 1] = r1.clamp(0, 255) as u8;
            }
        }
        let small = if with_small {
            Some(shrink_luma(&yuv[..w * h], w, h))
        } else {
            None
        };
        Self {
            w,
            h,
            pix,
            small,
        }
    }
}

pub const SMALL_W: usize = 640;
pub const SMALL_H: usize = 360;

/// Downscales a 1280-wide luma plane by 2x into a 640x360 buffer (cropping or zero-padding bottom).
pub fn shrink_luma(pix: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut small = vec![0u8; SMALL_W * SMALL_H];
    let max_y = SMALL_H.min(h / 2);
    let max_x = SMALL_W.min(w / 2);
    for y in 0..max_y {
        let a = &pix[(2 * y) * w..];
        let c = &pix[(2 * y + 1) * w..];
        let dst = &mut small[y * SMALL_W..];
        for x in 0..max_x {
            let sum = u32::from(a[2 * x])
                + u32::from(a[2 * x + 1])
                + u32::from(c[2 * x])
                + u32::from(c[2 * x + 1])
                + 2;
            dst[x] = (sum >> 2) as u8;
        }
    }
    small
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

/// Sparse zero-mean unit-norm correlation template (bright ink + dark outline pixels only).
pub struct Template {
    pub w: usize,
    pub h: usize,
    pub dx: Vec<usize>,
    pub dy: Vec<usize>,
    pub v: Vec<f32>,
}

impl Template {
    pub fn new(w: usize, h: usize, mut value: impl FnMut(usize, usize) -> (f64, bool)) -> Self {
        let mut dx = Vec::new();
        let mut dy = Vec::new();
        let mut vals = Vec::new();
        let mut sum = 0.0f64;
        for y in 0..h {
            for x in 0..w {
                let (v, ok) = value(x, y);
                if ok {
                    dx.push(x);
                    dy.push(y);
                    vals.push(v);
                    sum += v;
                }
            }
        }
        let mean = sum / (vals.len().max(1) as f64);
        let sq: f64 = vals.iter().map(|&v| (v - mean) * (v - mean)).sum();
        let norm = sq.sqrt().max(1e-12);
        let v = vals.into_iter().map(|v| ((v - mean) / norm) as f32).collect();
        Self { w, h, dx, dy, v }
    }

    pub fn on(&self, width: usize) -> Matcher<'_> {
        let mut off = Vec::with_capacity(self.v.len());
        let mut max_off = 0usize;
        for i in 0..self.v.len() {
            let o = self.dy[i] * width + self.dx[i];
            if o > max_off {
                max_off = o;
            }
            off.push(o);
        }
        Matcher {
            v: &self.v,
            off,
            max_off,
        }
    }

    /// Finds the best sub-pixel centre for this template within `(reach_x, reach_y)` of `(cx, cy)`.
    pub fn locate(
        &self,
        g: &Gray,
        cx: f64,
        cy: f64,
        reach_x: f64,
        reach_y: f64,
    ) -> (f64, Point) {
        if g.w < self.w || g.h < self.h {
            return (0.0, Point { x: cx, y: cy });
        }
        let half_w = self.w as f64 / 2.0;
        let half_h = self.h as f64 / 2.0;
        let x0 = (cx - half_w - reach_x).floor().max(0.0) as isize;
        let y0 = (cy - half_h - reach_y).floor().max(0.0) as isize;
        let x1 = (cx - half_w + reach_x)
            .ceil()
            .min((g.w - self.w) as f64) as isize;
        let y1 = (cy - half_h + reach_y)
            .ceil()
            .min((g.h - self.h) as f64) as isize;
        if x1 < x0 || y1 < y0 {
            return (0.0, Point { x: cx, y: cy });
        }
        let m = self.on(g.w);
        let mut best = -2.0f32;
        let mut bx = x0 as usize;
        let mut by = y0 as usize;
        for y in (y0 as usize)..=(y1 as usize) {
            for x in (x0 as usize)..=(x1 as usize) {
                let s = m.score(g, x, y);
                if s > best {
                    best = s;
                    bx = x;
                    by = y;
                }
            }
        }
        let at = |x: isize, y: isize| -> f64 {
            if x < 0 || y < 0 || (x as usize) > g.w - self.w || (y as usize) > g.h - self.h {
                f64::NAN
            } else {
                m.score(g, x as usize, y as usize) as f64
            }
        };
        let sub = |a: f64, b: f64| -> f64 {
            if a.is_nan() || b.is_nan() {
                0.0
            } else {
                peak_offset(a, best as f64, b)
            }
        };
        let bxi = bx as isize;
        let byi = by as isize;
        (
            best as f64,
            Point {
                x: bx as f64 + half_w + sub(at(bxi - 1, byi), at(bxi + 1, byi)),
                y: by as f64 + half_h + sub(at(bxi, byi - 1), at(bxi, byi + 1)),
            },
        )
    }
}

/// Minimum patch standard deviation (grey levels) to avoid matching flat noise.
const MIN_CONTRAST: f64 = 6.0;

pub struct Matcher<'a> {
    v: &'a [f32],
    off: Vec<usize>,
    max_off: usize,
}

impl<'a> Matcher<'a> {
    #[inline]
    pub fn score(&self, g: &Gray, x: usize, y: usize) -> f32 {
        let base = y * g.w + x;
        let pix = &g.pix[base..];
        if self.max_off >= pix.len() {
            return 0.0;
        }
        let mut sum = 0i32;
        let mut sq = 0i32;
        let mut dot = 0.0f32;
        for (&o, &w) in self.off.iter().zip(self.v.iter()) {
            let p = pix[o] as i32;
            sum += p;
            sq += p * p;
            dot += w * (p as f32);
        }
        let n = self.v.len() as f64;
        let variance = (sq as f64) - (sum as f64) * (sum as f64) / n;
        if variance < MIN_CONTRAST * MIN_CONTRAST * n {
            return 0.0;
        }
        dot / (variance.sqrt() as f32)
    }
}

fn peak_offset(low: f64, mid: f64, high: f64) -> f64 {
    let c = low - 2.0 * mid + high;
    if c >= -1e-9 {
        return 0.0;
    }
    ((low - high) / (2.0 * c)).clamp(-0.5, 0.5)
}

/// Bilinearly samples a region `(x, y, w, h)` in canonical 1280x720 coordinates through `b`.
pub fn sample_box(
    g: &Gray,
    b: super::hud::BoxRect,
    x: f64,
    y: f64,
    w: usize,
    h: usize,
    out: &mut Gray,
) {
    for j in 0..h {
        let fy = b.y + b.sy * (y + j as f64 + 0.5) - 0.5;
        let y0 = fy.floor() as isize;
        let wy = fy - y0 as f64;
        let ya = clamp_idx(y0, g.h) * g.w;
        let yb = clamp_idx(y0 + 1, g.h) * g.w;
        let dst = &mut out.pix[j * out.w..(j + 1) * out.w];
        for i in 0..w {
            let fx = b.x + b.sx * (x + i as f64 + 0.5) - 0.5;
            let x0 = fx.floor() as isize;
            let wx = fx - x0 as f64;
            let xa = clamp_idx(x0, g.w);
            let xb = clamp_idx(x0 + 1, g.w);
            let top = (g.pix[ya + xa] as f64) * (1.0 - wx) + (g.pix[ya + xb] as f64) * wx;
            let bot = (g.pix[yb + xa] as f64) * (1.0 - wx) + (g.pix[yb + xb] as f64) * wx;
            dst[i] = (top * (1.0 - wy) + bot * wy + 0.5) as u8;
        }
    }
}

#[inline]
pub fn clamp_idx(v: isize, n: usize) -> usize {
    if v <= 0 {
        0
    } else if (v as usize) >= n {
        n - 1
    } else {
        v as usize
    }
}
