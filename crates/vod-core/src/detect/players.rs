use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use super::hud::{BoxRect, Reading, median};
use super::image::{Gray, Point, SMALL_H, SMALL_W, sample_box, shrink_luma};
use super::segment::Cut;

const TAG_W: usize = 136;
const TAG_H: usize = 26;
const TAG_PLACE: [Point; 2] = [
    Point { x: 345.0, y: 664.0 },
    Point { x: 838.0, y: 664.0 },
];

struct MarkItem {
    t: f64,
    box_rect: BoxRect,
    tags: [Vec<u8>; 2],
    place: u64,
}

#[derive(Clone, Debug)]
pub struct MarkNote {
    pub same: f64,
    pub swapped: f64,
    pub overlay: f64,
    pub gap: f64,
}

impl MarkNote {
    fn evidence(&self) -> f64 {
        let unit = |v: f64| v.clamp(-1.0, 1.0);
        let tags = unit((self.same.max(self.swapped) - 0.7) / 0.1).max(-0.6);
        if self.overlay < 0.0 {
            return 0.8 * tags;
        }
        let mut v = 0.75 * unit((0.075 - self.overlay) / 0.04) + 0.25 * tags;
        let fit = ((self.same - 0.63) / 0.15).max((self.swapped - 0.34) / 0.12);
        if v > 0.0 && fit < 0.3 {
            v = fit.max(-0.3);
        }
        v
    }
}

struct MarksInner {
    file: File,
    items: Vec<MarkItem>,
}

/// Captures player name plates and 640x360 brightness snapshots on disk so multi-hour VODs
/// never bloat RAM while comparing neighbouring games for set grouping.
pub struct PlayerMarks {
    path: PathBuf,
    inner: Mutex<MarksInner>,
    pub notes: Vec<MarkNote>,
}

impl PlayerMarks {
    pub fn new(dir: Option<&Path>) -> io::Result<Self> {
        let base = match dir {
            Some(d) => d.to_path_buf(),
            None => std::env::temp_dir(),
        };
        let _ = std::fs::create_dir_all(&base);
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = base.join(format!("vod-marks-{}-{stamp}.tmp", std::process::id()));
        let file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .read(true)
            .write(true)
            .open(&path)?;
        Ok(Self {
            path,
            inner: Mutex::new(MarksInner {
                file,
                items: Vec::new(),
            }),
            notes: Vec::new(),
        })
    }

    /// Stores one running-match frame's name plates and 640x360 brightness map. Thread-safe.
    pub fn add(&self, g: &Gray, b: BoxRect, r: Reading) {
        let mut tags = [Vec::new(), Vec::new()];
        for k in 0..2 {
            let mut tmp = Gray::new(TAG_W, TAG_H);
            sample_box(g, b, TAG_PLACE[k].x, TAG_PLACE[k].y, TAG_W, TAG_H, &mut tmp);
            tags[k] = tmp.pix;
        }
        let owned_small;
        let small: &[u8] = match &g.small {
            Some(s) => s.as_slice(),
            None => {
                owned_small = shrink_luma(&g.pix, g.w, g.h);
                &owned_small
            }
        };
        let mut guard = self.inner.lock().unwrap();
        let place = guard.items.len() as u64;
        let offset = place * (SMALL_W * SMALL_H) as u64;
        if guard.file.seek(SeekFrom::Start(offset)).is_ok() {
            let _ = guard.file.write_all(small);
        }
        guard.items.push(MarkItem {
            t: r.t,
            box_rect: b,
            tags,
            place,
        });
    }

    pub fn compare(&mut self, cuts: &mut [Cut]) {
        let mut guard = self.inner.lock().unwrap();
        guard.items.sort_by(|a, b| a.t.total_cmp(&b.t));

        let mut prev: Option<GameLook> = None;
        for i in 0..cuts.len() {
            let now = look_game(&mut guard, cuts[i].go + 3.0, cuts[i].stop - 1.0);
            if i > 0 {
                let gap = cuts[i].go - cuts[i - 1].stop;
                if let (Some(p), Some(n)) = (&prev, &now) {
                    let same = correlate(&p.tags[0], &n.tags[0])
                        .min(correlate(&p.tags[1], &n.tags[1]));
                    let swapped = correlate(&p.tags[0], &n.tags[1])
                        .min(correlate(&p.tags[1], &n.tags[0]));
                    let overlay = if p.box_rect == n.box_rect {
                        overlay_change(p, n)
                    } else {
                        -1.0
                    };
                    let note = MarkNote {
                        same,
                        swapped,
                        overlay,
                        gap,
                    };
                    let ev = note.evidence();
                    self.notes.push(note);
                    cuts[i].same = Some(ev);
                } else {
                    self.notes.push(MarkNote {
                        same: 0.0,
                        swapped: 0.0,
                        overlay: -1.0,
                        gap,
                    });
                }
            }
            if now.is_some() {
                prev = now;
            }
        }
    }
}

impl Drop for PlayerMarks {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

struct GameLook {
    box_rect: BoxRect,
    tags: [Vec<f64>; 2],
    mean: Vec<f32>,
    dev: Vec<f32>,
}

fn look_game(inner: &mut MarksInner, from: f64, to: f64) -> Option<GameLook> {
    let indices: Vec<usize> = inner
        .items
        .iter()
        .enumerate()
        .filter(|(_, it)| it.t >= from && it.t <= to)
        .map(|(i, _)| i)
        .collect();
    if indices.is_empty() {
        return None;
    }
    let box_rect = inner.items[indices[indices.len() / 2]].box_rect;
    let mut same: Vec<usize> = indices
        .into_iter()
        .filter(|&i| inner.items[i].box_rect == box_rect)
        .collect();
    const MOST: usize = 24;
    if same.len() > MOST {
        let step = same.len() as f64 / MOST as f64;
        same = (0..MOST)
            .map(|i| same[(i as f64 * step) as usize])
            .collect();
    }

    let tag_len = TAG_W * TAG_H;
    let mut tags = [vec![0.0f64; tag_len], vec![0.0f64; tag_len]];
    let mut col = vec![0.0f64; same.len()];
    for k in 0..2 {
        for p in 0..tag_len {
            for (j, &idx) in same.iter().enumerate() {
                col[j] = inner.items[idx].tags[k][p] as f64;
            }
            tags[k][p] = median(&mut col);
        }
    }

    let small_len = SMALL_W * SMALL_H;
    let mut buf = vec![0u8; small_len];
    let mut mean = vec![0.0f32; small_len];
    let mut sq = vec![0.0f32; small_len];
    for &idx in &same {
        let offset = inner.items[idx].place * small_len as u64;
        inner.file.seek(SeekFrom::Start(offset)).ok()?;
        inner.file.read_exact(&mut buf).ok()?;
        for (i, &v) in buf.iter().enumerate() {
            let f = v as f32;
            mean[i] += f;
            sq[i] += f * f;
        }
    }
    let n = same.len() as f32;
    let mut dev = vec![0.0f32; small_len];
    for i in 0..small_len {
        mean[i] /= n;
        dev[i] = (sq[i] / n - mean[i] * mean[i]).max(0.0).sqrt();
    }
    Some(GameLook {
        box_rect,
        tags,
        mean,
        dev,
    })
}

fn correlate(a: &[f64], b: &[f64]) -> f64 {
    let n = a.len() as f64;
    let ma = a.iter().sum::<f64>() / n;
    let mb = b.iter().sum::<f64>() / n;
    let mut ab = 0.0;
    let mut aa = 0.0;
    let mut bb = 0.0;
    for (&av, &bv) in a.iter().zip(b.iter()) {
        let x = av - ma;
        let y = bv - mb;
        ab += x * y;
        aa += x * x;
        bb += y * y;
    }
    if aa < 1.0 || bb < 1.0 {
        return 0.0;
    }
    ab / (aa * bb).sqrt()
}

fn overlay_change(a: &GameLook, b: &GameLook) -> f64 {
    const STILL: f32 = 7.0;
    const SHARP: f32 = 40.0;
    const DIFFERS: f32 = 28.0;

    let edge = |m: &[f32], i: usize| -> bool {
        (m[i] - m[i + 1]).abs() > SHARP || (m[i] - m[i + SMALL_W]).abs() > SHARP
    };
    let mut changed = 0usize;
    let mut all = 0usize;
    for y in 1..(SMALL_H - 1) {
        let py = (2.0 * y as f64 - a.box_rect.y) / a.box_rect.sy;
        for x in 1..(SMALL_W - 1) {
            let i = y * SMALL_W + x;
            if a.dev[i] > STILL || b.dev[i] > STILL {
                continue;
            }
            if !edge(&a.mean, i) && !edge(&b.mean, i) {
                continue;
            }
            let px = (2.0 * x as f64 - a.box_rect.x) / a.box_rect.sx;
            if (py > 590.0 && ((px > 230.0 && px < 490.0) || (px > 725.0 && px < 985.0)))
                || (py < 80.0 && px > 1090.0 && px < 1260.0)
            {
                continue;
            }
            all += 1;
            if (a.mean[i] - b.mean[i]).abs() > DIFFERS {
                changed += 1;
            }
        }
    }
    if all < 150 {
        return -1.0;
    }
    changed as f64 / all as f64
}
