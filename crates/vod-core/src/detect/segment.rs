use std::collections::HashMap;

use super::hud::Reading;
use crate::types::Flag;

/// A stretch of video showing one running match clock.
#[derive(Clone, Debug)]
pub struct Span {
    pub readings: Vec<Reading>,
    pub go: f64,
    pub full: i32,
    pub late: bool,
    pub joined: bool,
    pub stop: f64,
    pub stop_seen: bool,
}

impl Span {
    pub fn first(&self) -> Reading {
        self.readings[0]
    }

    pub fn last(&self) -> Reading {
        *self.readings.last().unwrap()
    }

    fn set_start(&mut self, usual: i32) {
        let f = self.first();
        self.full = ((f.clock + 59) / 60 * 60).max(usual);
        self.late = self.full - f.clock > 20;
        let mut lo = f64::NEG_INFINITY;
        let mut hi = f64::INFINITY;
        let mut n = 0usize;
        for &r in &self.readings {
            if r.clock >= self.full {
                continue;
            }
            let l = line2(r);
            if n > 0 && (lo.max(l) > hi.min(l + 1.0) || r.t - f.t > 40.0) {
                break;
            }
            lo = lo.max(l);
            hi = hi.min(l + 1.0);
            n += 1;
            if n == 6 {
                break;
            }
        }
        if n == 0 {
            self.go = f.t;
        } else {
            self.go = (lo + hi) / 2.0 - self.full as f64;
        }
    }

    /// Refines `stop` using dense readings around the end of the match.
    pub fn set_stop(&mut self, dense: &[Reading]) {
        let last = self.last();
        self.stop = last.t;
        let mut changed = last.t;
        let n = self.readings.len();
        if n >= 2 {
            let mut before = f64::NEG_INFINITY;
            for &r in &self.readings[n.saturating_sub(5)..n - 1] {
                before = before.max(line2(r));
            }
            changed -= (line2(last) - before).clamp(0.0, 5.0);
        }
        let mut clock = last.clock;
        let mut began = false;
        for &r in dense {
            if r.t < last.t - 0.01 {
                continue;
            }
            if !r.sure() {
                continue;
            }
            if r.clock > clock || r.t - self.stop > 6.0 {
                if began {
                    break;
                }
                continue;
            }
            if (clock - r.clock) as f64 > r.t - changed + 1.4 {
                continue;
            }
            began = true;
            if r.clock < clock {
                clock = r.clock;
                changed = r.t;
                self.stop_seen = false;
            }
            self.stop = r.t;
            if r.t - changed > 1.25 {
                self.stop_seen = true;
            }
        }
        if self.stop - changed > 1.25 {
            self.stop_seen = true;
        }
        if self.stop_seen {
            self.stop = changed + 0.5;
        }
    }
}

const LONGEST_BREAK: f64 = 4.0 * 60.0;

#[inline]
fn line2(r: Reading) -> f64 {
    r.t + r.clock as f64
}

fn follows(p: Reading, r: Reading) -> Option<f64> {
    let gap = r.t - p.t;
    let grow = line2(r) - line2(p);
    if r.clock > p.clock || grow < -1.4 {
        return None;
    }
    let limit = if p.clock % 60 == 0 && gap < 30.0 {
        15.0
    } else {
        6.0 + 0.1 * gap
    };
    if grow <= limit && gap < LONGEST_BREAK {
        Some(grow.abs())
    } else {
        None
    }
}

/// Groups time-ordered readings into match spans, dropping replays and misreadings.
pub fn segment_spans(rs: &[Reading]) -> (Vec<Span>, Vec<Span>) {
    let mut open: Vec<Span> = Vec::new();
    for &r in rs {
        if !r.sure() {
            continue;
        }
        let mut best_idx: Option<usize> = None;
        let mut best_move = f64::INFINITY;
        for (i, s) in open.iter().enumerate() {
            if let Some(mv) = follows(s.last(), r) {
                let better = match best_idx {
                    None => true,
                    Some(bi) => mv < best_move || (mv == best_move && s.last().t > open[bi].last().t),
                };
                if better {
                    best_idx = Some(i);
                    best_move = mv;
                }
            }
        }
        if best_idx.is_none() {
            for (i, s) in open.iter_mut().enumerate() {
                let n = s.readings.len();
                if n >= 3 && r.t - s.last().t < 30.0 {
                    if let Some(mv) = follows(s.readings[n - 2], r) {
                        if mv < 3.0 {
                            s.readings.pop();
                            best_idx = Some(i);
                            break;
                        }
                    }
                }
            }
        }
        if let Some(i) = best_idx {
            open[i].readings.push(r);
        } else {
            open.push(Span {
                readings: vec![r],
                go: 0.0,
                full: 420,
                late: false,
                joined: false,
                stop: 0.0,
                stop_seen: false,
            });
        }
    }

    let mut dropped = Vec::new();
    let mut keep = Vec::new();
    for s in open {
        let ran = s.first().clock - s.last().clock;
        let lasted = s.last().t - s.first().t;
        if s.readings.len() < 3 || ran < 8 || (ran as f64) < 0.5 * (lasted - 15.0) {
            dropped.push(s);
        } else {
            keep.push(s);
        }
    }

    let full = usual_clock(&keep);
    keep.sort_by(|a, b| a.first().t.total_cmp(&b.first().t));

    let mut out: Vec<Span> = Vec::new();
    for mut s in keep {
        s.set_start(full);
        if out.is_empty() {
            out.push(s);
            continue;
        }
        let a = s.first();
        let b = out.last().unwrap().last();
        let ran = a.clock - s.last().clock;
        if !s.late {
            out.push(s);
        } else if a.t < b.t {
            if s.readings.len() > out.last().unwrap().readings.len() {
                let prev = out.pop().unwrap();
                dropped.push(prev);
                out.push(s);
            } else {
                dropped.push(s);
            }
        } else if a.clock <= b.clock
            && ran >= 15
            && ((b.clock - a.clock <= 20 && a.t - b.t < LONGEST_BREAK)
                || (b.clock - a.clock <= 60 && a.t - b.t < 15.0))
        {
            let p = out.last_mut().unwrap();
            p.readings.extend(s.readings);
            p.joined = true;
        } else if ran < 45
            || (ran < 75 && overlaps(&out, &s))
            || 2 * strangers(rs, &s) > s.readings.len()
        {
            dropped.push(s);
        } else {
            out.push(s);
        }
    }
    (out, dropped)
}

fn strangers(rs: &[Reading], s: &Span) -> usize {
    let f = s.first().t;
    let l = s.last().t;
    let n = rs
        .iter()
        .filter(|r| r.sure() && r.t >= f && r.t <= l)
        .count();
    n.saturating_sub(s.readings.len())
}

fn overlaps(old: &[Span], s: &Span) -> bool {
    old.iter().any(|o| {
        s.first().t - o.last().t < 5.0 * 60.0
            && s.first().clock <= o.first().clock
            && s.last().clock >= o.last().clock - 2
    })
}

fn usual_clock(spans: &[Span]) -> i32 {
    let mut count: HashMap<i32, usize> = HashMap::new();
    for s in spans {
        let c = s.first().clock;
        if c % 60 == 0 || c % 60 >= 50 {
            *count.entry((c + 59) / 60 * 60).or_insert(0) += 1;
        }
    }
    let mut best = 420;
    let mut best_n = *count.get(&420).unwrap_or(&0);
    for (c, n) in count {
        if n > best_n {
            best = c;
            best_n = n;
        }
    }
    best
}

#[derive(Clone, Debug)]
pub struct Cut {
    pub start: f64,
    pub end: f64,
    pub go: f64,
    pub stop: f64,
    pub start_confidence: f64,
    pub end_confidence: f64,
    pub confidence: f64,
    pub flags: Vec<Flag>,
    pub same: Option<f64>,
}

pub const LEAD_IN: f64 = 4.0;
pub const LEAD_OUT: f64 = 5.0;

fn clock_text(c: i32) -> String {
    format!("{}:{:02}", c / 60, c % 60)
}

pub fn build_cuts(spans: &[Span], duration: f64) -> Vec<Cut> {
    let mut out: Vec<Cut> = Vec::with_capacity(spans.len());
    for (i, s) in spans.iter().enumerate() {
        let mut c = Cut {
            start: s.go - LEAD_IN,
            end: s.stop + LEAD_OUT,
            go: s.go,
            stop: s.stop,
            start_confidence: 0.97,
            end_confidence: 0.95,
            confidence: 0.95,
            flags: Vec::new(),
            same: None,
        };
        let prev = if i > 0 { out[i - 1].stop } else { 0.0 };
        if s.late && s.go < prev {
            c.start = s.first().t - 1.0;
            c.start_confidence = 0.4;
            if s.go < 0.0 && i == 0 {
                c.start = 0.0;
                c.flags.push(Flag::new(
                    "video_starts_mid_game",
                    format!("Starts mid-game ({})", clock_text(s.first().clock)),
                ));
            } else {
                c.flags.push(Flag::new(
                    "start_estimated",
                    format!("Est. start ({})", clock_text(s.first().clock)),
                ));
            }
        } else if s.late {
            c.start_confidence = 0.7;
            c.flags.push(Flag::new(
                "start_estimated",
                format!("Est. start ({})", clock_text(s.first().clock)),
            ));
        }

        if duration - s.stop < 3.0 {
            c.end_confidence = 0.5;
            c.flags.push(Flag::new("video_ends_mid_game", "Ends at EOF"));
        } else if !s.stop_seen {
            c.end_confidence = 0.7;
            c.flags.push(Flag::new("end_estimated", "Cutaway end"));
        }

        if s.joined {
            c.flags.push(Flag::new("timer_gap", "Clock gap"));
            c.start_confidence = c.start_confidence.min(0.8);
        }

        let len = s.stop - s.go.max(0.0);
        if len < 60.0 {
            c.flags.push(Flag::new(
                "short_game",
                format!("Short ({:.0}s)", len),
            ));
            c.start_confidence = c.start_confidence.min(0.6);
            c.end_confidence = c.end_confidence.min(0.6);
        } else if len > s.full as f64 + 60.0 {
            c.flags.push(Flag::new("long_game", "Long game"));
            c.end_confidence = c.end_confidence.min(0.5);
        }
        out.push(c);
    }

    for i in 0..out.len() {
        out[i].start = out[i].start.max(0.0);
        out[i].end = out[i].end.min(duration);
        if i > 0 && out[i].start < out[i - 1].end {
            let prev_stop = out[i - 1].stop;
            let cur_go = out[i].go;
            let mut mid = (cur_go.max(prev_stop) + prev_stop) / 2.0;
            mid = mid.max(out[i].start.min(out[i - 1].end));
            out[i - 1].end = mid;
            out[i].start = mid;
        }
        out[i].confidence = out[i].start_confidence.min(out[i].end_confidence);
    }
    out
}
