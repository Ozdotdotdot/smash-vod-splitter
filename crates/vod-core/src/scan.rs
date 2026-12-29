use rayon::prelude::*;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::detect::{
    BoxRect, Cut, Gray, Group, PlayerMarks, Reading, Span, build_cuts, find_boxes, group_games,
    read_frame, segment_spans,
};
use crate::ffmpeg::{DecodeOptions, Ffmpeg, FfmpegError, Result};
use crate::types::{Game, Media, PhaseTime, ScanProgress, Signal, VodSet};

pub const SIGNAL_STEP: f64 = 2.0;
pub const SET_LEAD_IN: f64 = 6.0;
pub const SET_LEAD_OUT: f64 = 10.0;

#[derive(Debug, Clone)]
pub struct ScanResult {
    pub games: Vec<Game>,
    pub sets: Vec<VodSet>,
    pub signal: Signal,
    pub warnings: Vec<String>,
    pub boxes: Vec<BoxRect>,
    pub readings: Vec<Reading>,
    pub dropped_count: usize,
    pub phases: Vec<PhaseTime>,
    pub total_seconds: f64,
}

fn phase_span(phase: &str) -> (f64, f64) {
    match phase {
        "Finding the game screen" => (0.0, 0.12),
        "Reading the match timer" => (0.12, 0.80),
        "Looking for more layouts" => (0.80, 0.88),
        "Checking where games end" => (0.88, 0.97),
        "Grouping games into sets" => (0.97, 1.0),
        _ => (0.0, 1.0),
    }
}

struct KeptFrame {
    t: f64,
    g: Gray,
}

/// Scans a tournament VOD end-to-end: discovers stream layouts, reads match timers,
/// refines game endings at 5 fps, groups games into sets, and builds the timeline signal.
pub fn scan_video(
    ff: &Ffmpeg,
    path: &Path,
    media: &Media,
    marks_dir: Option<&Path>,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(ScanProgress) + Send,
) -> Result<ScanResult> {
    let scan_start = Instant::now();
    let mut lap_start = Instant::now();
    let mut phases = Vec::new();
    let mut lap = |name: &str| {
        phases.push(PhaseTime {
            name: name.to_string(),
            seconds: lap_start.elapsed().as_secs_f64(),
        });
        lap_start = Instant::now();
    };

    let progress_cb = Mutex::new(move |phase: &str, part: f64, scanned_to: f64| {
        let part = part.clamp(0.0, 1.0);
        let (a, b) = phase_span(phase);
        let overall = a + (b - a) * part;
        let elapsed = scan_start.elapsed().as_secs_f64();
        let speed = if elapsed > 0.05 && scanned_to > 0.0 {
            scanned_to / elapsed
        } else {
            0.0
        };
        let eta = if overall > 0.03 && overall < 0.999 {
            Some(elapsed * (1.0 - overall) / overall)
        } else {
            None
        };
        on_progress(ScanProgress {
            phase: phase.to_string(),
            overall,
            phase_progress: part,
            scanned_to,
            speed,
            eta_seconds: eta,
            elapsed_seconds: elapsed,
        });
    });

    let emit = |phase: &str, part: f64, scanned_to: f64| {
        if let Ok(mut f) = progress_cb.lock() {
            f(phase, part, scanned_to);
        }
    };

    let mut marks = PlayerMarks::new(marks_dir)?;
    let keyframes = keyframes_are_close(ff, path, media);

    let (boxes, readings) = if keyframes {
        if media.duration >= 1800.0 {
            run_parallel_keyframe_pass(ff, path, media, &marks, cancel, &emit, &mut lap)?
        } else {
            run_keyframe_pass(ff, path, media, &marks, cancel, &emit, &mut lap)?
        }
    } else {
        // Sparse-keyframe fallback: sample evenly, then read at 0.5 fps.
        let phase = "Finding the game screen";
        let n = ((media.duration / 20.0).clamp(24.0, 160.0)) as usize;
        let at: Vec<f64> = (0..n)
            .map(|i| (i as f64 + 0.5) * media.duration / n as f64)
            .collect();
        let samples = sample_frames(ff, path, media, &at, cancel, |p| emit(phase, p * 0.7, 0.0))?;
        if samples.is_empty() {
            return Err(FfmpegError::Message(
                "No picture in this video could be decoded.".to_string(),
            ));
        }
        let refs: Vec<&Gray> = samples.iter().collect();
        let mut boxes = find_boxes(&refs);
        drop(samples);
        lap(phase);

        let phase = "Reading the match timer";
        let mut readings = read_range(ff, path, media, &boxes, &marks, 0.0, 0.0, false, cancel, |t| {
            emit(phase, t / media.duration.max(1.0), t);
        })?;
        lap(phase);

        let phase = "Looking for more layouts";
        emit(phase, 0.0, media.duration);
        more_layouts(
            ff,
            path,
            media,
            &mut boxes,
            &mut readings,
            &marks,
            false,
            None,
            cancel,
            |p| emit(phase, p, media.duration),
        )?;
        lap(phase);

        (boxes, readings)
    };

    // Phase 4: Refine game ends at 5 fps.
    let phase = "Checking where games end";
    let (mut spans, dropped) = segment_spans(&readings);
    find_stops(
        ff,
        path,
        media,
        &boxes,
        &readings,
        &mut spans,
        keyframes,
        cancel,
        |p| emit(phase, p, media.duration),
    )?;
    let mut cuts = build_cuts(&spans, media.duration);
    lap(phase);

    // Phase 5: Group games into sets.
    let phase = "Grouping games into sets";
    emit(phase, 0.0, media.duration);
    marks.compare(&mut cuts);
    let groups = group_games(&cuts);
    let signal = make_signal(&readings, media.duration);
    lap(phase);

    let mut warnings = Vec::new();
    if boxes.is_empty() {
        warnings.push(
            "No Smash Ultimate match screen was found. The program needs to see both damage numbers and the match timer of a 1v1 game.".to_string(),
        );
    } else if cuts.is_empty() {
        warnings.push("The game screen was found, but no complete match.".to_string());
    }

    let (games, sets) = materialize_games_and_sets(&cuts, &groups, media.duration);
    emit(phase, 1.0, media.duration);

    Ok(ScanResult {
        games,
        sets,
        signal,
        warnings,
        boxes,
        readings,
        dropped_count: dropped.len(),
        phases,
        total_seconds: scan_start.elapsed().as_secs_f64(),
    })
}

fn keyframes_are_close(ff: &Ffmpeg, path: &Path, media: &Media) -> bool {
    let parts = [0.2f64, 0.6];
    let ok: Vec<bool> = parts
        .par_iter()
        .map(|&part| {
            let from = media.duration * part;
            let win = 35.0f64.min((media.duration - from).max(0.0));
            if win <= 1.0 {
                return true;
            }
            let want = win / 11.0;
            ff.keyframes(path, media, from, from + win)
                .map(|k| k.len() as f64 >= want)
                .unwrap_or(false)
        })
        .collect();
    ok.into_iter().all(|v| v)
}

/// Fuses layout discovery (Phase 1), full-VOD timer reading (Phase 2), and secondary layout
/// reservoir (Phase 3) into a single bounded-memory keyframe decode pass.
fn run_keyframe_pass(
    ff: &Ffmpeg,
    path: &Path,
    media: &Media,
    marks: &PlayerMarks,
    cancel: &AtomicBool,
    emit: &(impl Fn(&str, f64, f64) + Sync),
    lap: &mut impl FnMut(&str),
) -> Result<(Vec<BoxRect>, Vec<Reading>)> {
    const BOOTSTRAP_N: usize = 12;
    const MAX_UNMATCHED: usize = 120;

    let mut boxes: Vec<BoxRect> = Vec::new();
    let mut pending: Vec<KeptFrame> = Vec::new();
    let unmatched = Mutex::new((
        Vec::<KeptFrame>::new(),
        (media.duration / MAX_UNMATCHED as f64).max(10.0),
        -1e9f64,
    ));
    let readings = Mutex::new(Vec::<Reading>::new());
    let last_t = Mutex::new(0.0f64);
    let mut phase1_done = false;
    let mut decoded = 0usize;

    let offer_unmatched = |t: f64, g: Gray| {
        let mut guard = unmatched.lock().unwrap();
        let (ref mut list, ref mut step, ref mut last_ut) = *guard;
        if t - *last_ut < *step {
            return;
        }
        list.push(KeptFrame { t, g });
        *last_ut = t;
        if list.len() > MAX_UNMATCHED {
            let mut kept = Vec::with_capacity(MAX_UNMATCHED / 2 + 1);
            for (idx, item) in list.drain(..).enumerate() {
                if idx % 2 == 0 {
                    kept.push(item);
                }
            }
            *list = kept;
            *step *= 2.0;
        }
    };

    emit("Finding the game screen", 0.0, 0.0);
    let opts = DecodeOptions {
        keyframes: true,
        ..Default::default()
    };

    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(8)
        .clamp(2, 16);
    let (tx, rx) = std::sync::mpsc::sync_channel::<(f64, usize, usize, Vec<u8>, Arc<Vec<BoxRect>>)>(
        workers * 2,
    );
    let rx = Arc::new(Mutex::new(rx));

    let decode_res: Result<()> = std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(workers);
        for _ in 0..workers {
            let rx_c = Arc::clone(&rx);
            let readings_ref = &readings;
            let last_t_ref = &last_t;
            let offer_ref = &offer_unmatched;
            let emit_ref = emit;
            handles.push(scope.spawn(move || {
                loop {
                    let msg = { rx_c.lock().unwrap().recv() };
                    let Ok((t, w, h, yuv, cur_boxes)) = msg else {
                        break;
                    };
                    let g = Gray::from_yuv420p(&yuv, w, h, true);
                    let r = read_frame(&g, &cur_boxes, t);
                    if r.sure() {
                        marks.add(&g, cur_boxes[r.box_idx as usize], r);
                    }
                    if r.box_idx < 0 {
                        offer_ref(r.t, g);
                    }
                    readings_ref.lock().unwrap().push(r);
                    let mut lt = last_t_ref.lock().unwrap();
                    if r.t > *lt {
                        *lt = r.t;
                        emit_ref(
                            "Reading the match timer",
                            r.t / media.duration.max(1.0),
                            r.t,
                        );
                    }
                }
            }));
        }

        let mut boxes_arc: Option<Arc<Vec<BoxRect>>> = None;
        let res = ff.decode_yuv(path, media, &opts, cancel, |t, w, h, yuv| {
            decoded += 1;
            if boxes.is_empty() {
                let g = Gray::from_yuv420p(&yuv, w, h, true);
                pending.push(KeptFrame { t, g });
                if !phase1_done {
                    emit(
                        "Finding the game screen",
                        (pending.len() as f64 / BOOTSTRAP_N as f64).min(0.95),
                        t,
                    );
                }
                if pending.len() >= BOOTSTRAP_N {
                    let refs: Vec<&Gray> = pending.iter().map(|kf| &kf.g).collect();
                    let found = find_boxes(&refs);
                    if !found.is_empty() {
                        boxes = found;
                        boxes_arc = Some(Arc::new(boxes.clone()));
                        if !phase1_done {
                            lap("Finding the game screen");
                            phase1_done = true;
                        }
                        let batch: Vec<KeptFrame> = pending.drain(..).collect();
                        let results: Vec<(Reading, Option<Gray>)> = batch
                            .into_par_iter()
                            .map(|kf| {
                                let r = read_frame(&kf.g, &boxes, kf.t);
                                if r.sure() {
                                    marks.add(&kf.g, boxes[r.box_idx as usize], r);
                                }
                                let keep_g = if r.box_idx < 0 { Some(kf.g) } else { None };
                                (r, keep_g)
                            })
                            .collect();
                        let mut rs_guard = readings.lock().unwrap();
                        for (r, maybe_g) in results {
                            if let Some(g) = maybe_g {
                                offer_unmatched(r.t, g);
                            }
                            rs_guard.push(r);
                        }
                    } else {
                        let keep_tail = pending.len().min(2);
                        let drop_n = pending.len() - keep_tail;
                        let mut rs_guard = readings.lock().unwrap();
                        for kf in pending.drain(..drop_n) {
                            rs_guard.push(Reading::empty(kf.t));
                            offer_unmatched(kf.t, kf.g);
                        }
                    }
                }
                return Ok(());
            }

            let b_arc = boxes_arc.as_ref().unwrap().clone();
            let _ = tx.send((t, w, h, yuv, b_arc));
            Ok(())
        });

        drop(tx);
        for h in handles {
            let _ = h.join();
        }
        res
    });

    decode_res?;

    if decoded == 0 {
        return Err(FfmpegError::Message(
            "No picture in this video could be decoded.".to_string(),
        ));
    }

    let mut readings = readings.into_inner().unwrap();
    if !pending.is_empty() {
        if boxes.is_empty() {
            let refs: Vec<&Gray> = pending.iter().map(|kf| &kf.g).collect();
            boxes = find_boxes(&refs);
        }
        if !phase1_done {
            lap("Finding the game screen");
        }
        if !boxes.is_empty() {
            let batch: Vec<KeptFrame> = pending.drain(..).collect();
            let results: Vec<(Reading, Option<Gray>)> = batch
                .into_par_iter()
                .map(|kf| {
                    let r = read_frame(&kf.g, &boxes, kf.t);
                    if r.sure() {
                        marks.add(&kf.g, boxes[r.box_idx as usize], r);
                    }
                    let keep_g = if r.box_idx < 0 { Some(kf.g) } else { None };
                    (r, keep_g)
                })
                .collect();
            for (r, maybe_g) in results {
                if let Some(g) = maybe_g {
                    offer_unmatched(r.t, g);
                }
                readings.push(r);
            }
        } else {
            for kf in pending.drain(..) {
                readings.push(Reading::empty(kf.t));
                offer_unmatched(kf.t, kf.g);
            }
        }
    } else if !phase1_done {
        lap("Finding the game screen");
    }

    readings.sort_by(|a, b| a.t.total_cmp(&b.t));
    lap("Reading the match timer");

    // Phase 3: Check unmatched reservoir for secondary layouts (zero seeks!).
    let unmatched_list = unmatched.into_inner().unwrap().0;
    let phase = "Looking for more layouts";
    emit(phase, 0.0, media.duration);
    more_layouts(
        ff,
        path,
        media,
        &mut boxes,
        &mut readings,
        marks,
        true,
        Some(&unmatched_list),
        cancel,
        |p| emit(phase, p, media.duration),
    )?;
    lap(phase);

    Ok((boxes, readings))
}

/// For long VODs (>= 30 min), bootstraps layout on evenly-spaced keyframes and decodes
/// 4 time chunks concurrently so single-stream MP4 demuxing never bottlenecks multi-core CPUs.
fn run_parallel_keyframe_pass(
    ff: &Ffmpeg,
    path: &Path,
    media: &Media,
    marks: &PlayerMarks,
    cancel: &AtomicBool,
    emit: &(impl Fn(&str, f64, f64) + Sync),
    lap: &mut impl FnMut(&str),
) -> Result<(Vec<BoxRect>, Vec<Reading>)> {
    emit("Finding the game screen", 0.0, 0.0);
    // 1. Sample 16 evenly spaced keyframes in parallel (~0.5s) to lock primary layout(s).
    let n_sample = 16usize;
    let at: Vec<f64> = (0..n_sample)
        .map(|i| (i as f64 + 0.5) * media.duration / n_sample as f64)
        .collect();
    let samples = sample_frames(ff, path, media, &at, cancel, |p| {
        emit("Finding the game screen", p * 0.7, 0.0);
    })?;
    if samples.is_empty() {
        return Err(FfmpegError::Message(
            "No picture in this video could be decoded.".to_string(),
        ));
    }
    let refs: Vec<&Gray> = samples.iter().collect();
    let mut boxes = find_boxes(&refs);
    drop(samples);
    lap("Finding the game screen");

    if boxes.is_empty() {
        // Fall back to sequential pass if 16 samples missed a short match section.
        return run_keyframe_pass(ff, path, media, marks, cancel, emit, lap);
    }

    // 2. Decode 4 independent keyframe chunks concurrently.
    let chunks = 4usize;
    let chunk_dur = media.duration / chunks as f64;
    let done_dur = Mutex::new(vec![0.0f64; chunks]);
    let unmatched = Mutex::new(Vec::<KeptFrame>::new());
    let unmatched_step = (media.duration / 120.0).max(12.0);
    let boxes_ref = &boxes;
    let done_ref = &done_dur;
    let unmatched_ref = &unmatched;

    let chunk_results: Vec<Result<Vec<Reading>>> = (0..chunks)
        .into_par_iter()
        .map(|ci| {
            let from = ci as f64 * chunk_dur;
            let to = if ci + 1 == chunks {
                0.0
            } else {
                (ci + 1) as f64 * chunk_dur + 0.5
            };
            let opts = DecodeOptions {
                from,
                to,
                keyframes: true,
                threads: 3,
                ..Default::default()
            };
            let mut local_rs = Vec::new();
            let mut last_ut = -1e9f64;
            let mut chunk_batch: Vec<(f64, usize, usize, Vec<u8>)> = Vec::with_capacity(16);

            let flush_chunk =
                |batch: &mut Vec<(f64, usize, usize, Vec<u8>)>,
                 local_rs: &mut Vec<Reading>,
                 last_ut: &mut f64| {
                    if batch.is_empty() {
                        return;
                    }
                    let items: Vec<_> = batch.drain(..).collect();
                    let out: Vec<(Reading, Option<Gray>)> = items
                        .into_par_iter()
                        .map(|(t, w, h, yuv)| {
                            let g = Gray::from_yuv420p(&yuv, w, h, true);
                            let r = read_frame(&g, boxes_ref, t);
                            if r.sure() {
                                marks.add(&g, boxes_ref[r.box_idx as usize], r);
                            }
                            let keep_g = if r.box_idx < 0 { Some(g) } else { None };
                            (r, keep_g)
                        })
                        .collect();
                    let mut max_t = from;
                    for (r, maybe_g) in out {
                        if r.t > max_t {
                            max_t = r.t;
                        }
                        if let Some(g) = maybe_g {
                            if r.t - *last_ut >= unmatched_step {
                                *last_ut = r.t;
                                let mut ug = unmatched_ref.lock().unwrap();
                                if ug.len() < 160 {
                                    ug.push(KeptFrame { t: r.t, g });
                                }
                            }
                        }
                        local_rs.push(r);
                    }
                    let mut dg = done_ref.lock().unwrap();
                    dg[ci] = (max_t - from).clamp(0.0, chunk_dur);
                    let total_done: f64 = dg.iter().sum();
                    emit(
                        "Reading the match timer",
                        total_done / media.duration.max(1.0),
                        total_done,
                    );
                };

            ff.decode_yuv(path, media, &opts, cancel, |t, w, h, yuv| {
                chunk_batch.push((t, w, h, yuv));
                if chunk_batch.len() >= 16 {
                    flush_chunk(&mut chunk_batch, &mut local_rs, &mut last_ut);
                }
                Ok(())
            })?;
            flush_chunk(&mut chunk_batch, &mut local_rs, &mut last_ut);
            Ok(local_rs)
        })
        .collect();

    let mut readings = Vec::new();
    for res in chunk_results {
        readings.extend(res?);
    }
    readings.sort_by(|a, b| a.t.total_cmp(&b.t));
    // Deduplicate overlap frames at chunk boundaries
    let mut deduped: Vec<Reading> = Vec::with_capacity(readings.len());
    for r in readings {
        if let Some(prev) = deduped.last() {
            if (r.t - prev.t).abs() < 0.15 {
                if r.sure() && !prev.sure() {
                    *deduped.last_mut().unwrap() = r;
                }
                continue;
            }
        }
        deduped.push(r);
    }
    let mut readings = deduped;
    lap("Reading the match timer");

    // 3. Secondary layout check on unmatched reservoir
    let unmatched_list = unmatched.into_inner().unwrap();
    let phase = "Looking for more layouts";
    emit(phase, 0.0, media.duration);
    more_layouts(
        ff,
        path,
        media,
        &mut boxes,
        &mut readings,
        marks,
        true,
        Some(&unmatched_list),
        cancel,
        |p| emit(phase, p, media.duration),
    )?;
    lap(phase);

    Ok((boxes, readings))
}

fn sample_frames(
    ff: &Ffmpeg,
    path: &Path,
    media: &Media,
    at: &[f64],
    cancel: &AtomicBool,
    on_progress: impl Fn(f64) + Sync,
) -> Result<Vec<Gray>> {
    let done = AtomicUsize::new(0);
    let total = at.len().max(1);
    let frames: Vec<Option<Gray>> = at
        .par_iter()
        .map(|&t| {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            let opts = DecodeOptions {
                from: t,
                to: t + 15.0,
                keyframes: true,
                count: 1,
                threads: 1,
                ..Default::default()
            };
            let mut got = None;
            let _ = ff.decode_yuv(path, media, &opts, cancel, |_ft, w, h, yuv| {
                got = Some(Gray::from_yuv420p(&yuv, w, h, true));
                Ok(())
            });
            let d = done.fetch_add(1, Ordering::Relaxed) + 1;
            on_progress(d as f64 / total as f64);
            got
        })
        .collect();
    if cancel.load(Ordering::Relaxed) {
        return Err(FfmpegError::Canceled);
    }
    Ok(frames.into_iter().flatten().collect())
}

#[allow(clippy::too_many_arguments)]
fn read_range(
    ff: &Ffmpeg,
    path: &Path,
    media: &Media,
    boxes: &[BoxRect],
    marks: &PlayerMarks,
    from: f64,
    to: f64,
    keyframes: bool,
    cancel: &AtomicBool,
    on_t: impl Fn(f64) + Sync,
) -> Result<Vec<Reading>> {
    let opts = DecodeOptions {
        from,
        to,
        keyframes,
        fps: if keyframes { 0.0 } else { 0.5 },
        ..Default::default()
    };
    let mut raw_batch: Vec<(f64, usize, usize, Vec<u8>)> = Vec::with_capacity(24);
    let mut out = Vec::new();

    let flush = |batch: &mut Vec<(f64, usize, usize, Vec<u8>)>, out: &mut Vec<Reading>| {
        if batch.is_empty() {
            return;
        }
        let items: Vec<_> = batch.drain(..).collect();
        let rs: Vec<Reading> = items
            .into_par_iter()
            .map(|(t, w, h, yuv)| {
                let g = Gray::from_yuv420p(&yuv, w, h, true);
                let r = read_frame(&g, boxes, t);
                if r.sure() {
                    marks.add(&g, boxes[r.box_idx as usize], r);
                }
                r
            })
            .collect();
        if let Some(max_t) = rs.iter().map(|r| r.t).reduce(f64::max) {
            on_t(max_t);
        }
        out.extend(rs);
    };

    ff.decode_yuv(path, media, &opts, cancel, |t, w, h, yuv| {
        raw_batch.push((t, w, h, yuv));
        if raw_batch.len() >= 24 {
            flush(&mut raw_batch, &mut out);
        }
        Ok(())
    })?;
    flush(&mut raw_batch, &mut out);
    out.sort_by(|a, b| a.t.total_cmp(&b.t));
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
fn more_layouts(
    ff: &Ffmpeg,
    path: &Path,
    media: &Media,
    boxes: &mut Vec<BoxRect>,
    readings: &mut Vec<Reading>,
    marks: &PlayerMarks,
    keyframes: bool,
    cached: Option<&[KeptFrame]>,
    cancel: &AtomicBool,
    on_progress: impl Fn(f64) + Sync,
) -> Result<()> {
    let mut gaps: Vec<(f64, f64)> = Vec::new();
    let mut prev = 0.0f64;
    for r in readings
        .iter()
        .copied()
        .chain(std::iter::once(Reading {
            t: media.duration,
            box_idx: 0,
            marks: 0.0,
            clock: -1,
            score: 0.0,
            margin: 0.0,
        }))
    {
        if r.box_idx >= 0 {
            if r.t - prev > 100.0 {
                gaps.push((prev, r.t));
            }
            prev = r.t;
        }
    }
    if gaps.is_empty() {
        return Ok(());
    }

    let owned_samples;
    let frame_refs: Vec<&Gray> = if let Some(unmatched) = cached {
        let refs: Vec<&Gray> = unmatched
            .iter()
            .filter(|kf| gaps.iter().any(|&(a, b)| kf.t >= a && kf.t <= b))
            .map(|kf| &kf.g)
            .collect();
        if refs.len() < 3 {
            return Ok(());
        }
        on_progress(0.5);
        refs
    } else {
        let total: f64 = gaps.iter().map(|(a, b)| b - a).sum();
        let step = (total / 150.0).max(20.0);
        let mut at = Vec::new();
        for &(a, b) in &gaps {
            let mut t = a + step / 2.0;
            while t < b {
                at.push(t);
                t += step;
            }
        }
        if at.len() < 3 {
            return Ok(());
        }
        owned_samples = sample_frames(ff, path, media, &at, cancel, |p| on_progress(p * 0.5))?;
        owned_samples.iter().collect()
    };

    let fresh: Vec<BoxRect> = find_boxes(&frame_refs)
        .into_iter()
        .filter(|b| !boxes.iter().any(|o| b.near(*o)))
        .collect();
    if fresh.is_empty() {
        return Ok(());
    }

    let mut all_boxes = boxes.clone();
    all_boxes.extend(fresh);
    for (idx, &(a, b)) in gaps.iter().enumerate() {
        let more = read_range(ff, path, media, &all_boxes, marks, a, b, keyframes, cancel, |_| {})?;
        readings.retain(|r| r.t <= a || r.t >= b);
        readings.extend(more.into_iter().filter(|r| r.t > a && r.t < b));
        readings.sort_by(|x, y| x.t.total_cmp(&y.t));
        on_progress(0.5 + 0.5 * (idx + 1) as f64 / gaps.len() as f64);
    }
    *boxes = all_boxes;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn find_stops(
    ff: &Ffmpeg,
    path: &Path,
    media: &Media,
    boxes: &[BoxRect],
    readings: &[Reading],
    spans: &mut [Span],
    keyframes: bool,
    cancel: &AtomicBool,
    on_progress: impl Fn(f64) + Sync,
) -> Result<()> {
    if spans.is_empty() {
        return Ok(());
    }
    let done = AtomicUsize::new(0);
    let total = spans.len();
    let readings_arc = Arc::new(readings.to_vec());

    spans.par_iter_mut().for_each(|sp| {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let last = sp.last();
        let from = last.t;
        let mut to = from + 12.0;
        for r in readings_arc.iter() {
            if r.t > from {
                to = to.min(r.t + 1.0);
                break;
            }
        }
        to = to.max(from + 4.0).min(media.duration);
        let start = if keyframes {
            if from > 0.0 { from + 0.002 } else { 0.0 }
        } else {
            (from - 0.1).max(0.0)
        };
        let mut dense = Vec::new();
        if to - start > 0.2 {
            let box_idx = last.box_idx as usize;
            if box_idx < boxes.len() {
                let single_box = [boxes[box_idx]];
                let opts = DecodeOptions {
                    from: start,
                    to,
                    keyframes: false,
                    fps: 5.0,
                    threads: 2,
                    ..Default::default()
                };
                // Track stop state live so we terminate the dense FFmpeg process the moment
                // the match clock freezes or disappears (cuts Phase 4 decode work by ~60%).
                let mut clock = last.clock;
                let mut changed = last.t;
                let mut stop_t = last.t;
                let mut began = false;
                let mut missed_after_began = 0usize;
                let _ = ff.decode_yuv(path, media, &opts, cancel, |t, w, h, yuv| {
                    let g = Gray::from_yuv420p(&yuv, w, h, false);
                    let r = read_frame(&g, &single_box, t);
                    dense.push(r);
                    if r.t >= last.t - 0.01 {
                        if r.sure() {
                            if r.clock > clock || r.t - stop_t > 6.0 {
                                if began {
                                    return Err(FfmpegError::Canceled);
                                }
                            } else if (clock - r.clock) as f64 <= r.t - changed + 1.4 {
                                began = true;
                                missed_after_began = 0;
                                if r.clock < clock {
                                    clock = r.clock;
                                    changed = r.t;
                                }
                                stop_t = r.t;
                                if r.t - changed > 1.5 {
                                    return Err(FfmpegError::Canceled);
                                }
                            }
                        } else if began {
                            missed_after_began += 1;
                            if missed_after_began >= 8 {
                                return Err(FfmpegError::Canceled);
                            }
                        }
                    }
                    Ok(())
                });
            }
        }
        sp.set_stop(&dense);
        let d = done.fetch_add(1, Ordering::Relaxed) + 1;
        on_progress(d as f64 / total as f64);
    });

    if cancel.load(Ordering::Relaxed) {
        return Err(FfmpegError::Canceled);
    }
    Ok(())
}

fn make_signal(rs: &[Reading], duration: f64) -> Signal {
    let n = (duration / SIGNAL_STEP).ceil().max(1.0) as usize;
    let mut values = vec![0.0f32; n];
    for i in 0..rs.len() {
        let val = if rs[i].sure() {
            1.0f32
        } else if rs[i].box_idx >= 0 {
            0.5f32
        } else {
            0.0f32
        };
        let from = if i > 0 {
            (rs[i - 1].t + rs[i].t) / 2.0
        } else {
            0.0
        };
        let to = if i + 1 < rs.len() {
            (rs[i].t + rs[i + 1].t) / 2.0
        } else {
            duration
        };
        let mut k = (from / SIGNAL_STEP).max(0.0) as usize;
        while k < n && (k as f64) * SIGNAL_STEP < to {
            values[k] = values[k].max(val);
            k += 1;
        }
    }
    Signal {
        step: SIGNAL_STEP,
        values,
    }
}

pub fn materialize_games_and_sets(
    cuts: &[Cut],
    groups: &[Group],
    duration: f64,
) -> (Vec<Game>, Vec<VodSet>) {
    let mut games: Vec<Game> = cuts
        .iter()
        .enumerate()
        .map(|(i, c)| Game {
            id: format!("g{}", i + 1),
            start: c.start,
            end: c.end,
            go: c.go,
            stop: c.stop,
            start_confidence: c.start_confidence,
            end_confidence: c.end_confidence,
            confidence: c.confidence,
            flags: c.flags.clone(),
            label: String::new(),
            included: true,
            checked: false,
            set_id: None,
            same_as_prev: c.same,
            recommended_split: None,
            ocr_players: None,
        })
        .collect();

    let mut sets: Vec<VodSet> = Vec::with_capacity(groups.len());
    for (k, g) in groups.iter().enumerate() {
        let set_id = format!("s{}", k + 1);
        for game in &mut games[g.first..=g.last] {
            game.set_id = Some(set_id.clone());
        }
        for (gi, reason) in &g.recommended_splits {
            if let Some(game) = games.get_mut(*gi) {
                game.recommended_split = Some(reason.clone());
            }
        }
        let mut start = (cuts[g.first].go - SET_LEAD_IN)
            .min(cuts[g.first].start)
            .max(0.0);
        let mut end = (cuts[g.last].stop + SET_LEAD_OUT)
            .max(cuts[g.last].end)
            .min(duration);
        if k > 0 {
            let prev_end: f64 = sets[k - 1usize].end;
            if start < prev_end {
                let mid = (cuts[g.first].go.max(cuts[g.first - 1].stop) + cuts[g.first - 1].stop)
                    / 2.0;
                let mid = mid.max(start.min(prev_end));
                sets[k - 1].end = mid;
                start = mid;
            }
        }
        if end < start {
            end = start;
        }
        sets.push(VodSet {
            id: set_id,
            label: String::new(),
            start,
            end,
            confidence: g.confidence,
            flags: g.flags.clone(),
            included: true,
            checked: false,
        });
    }
    (games, sets)
}
