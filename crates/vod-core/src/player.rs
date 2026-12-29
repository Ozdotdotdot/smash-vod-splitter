use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::collections::VecDeque;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::ffmpeg::{Ffmpeg, TIME_SHIFT, configure_command, fmt_secs, input_arg, scaled_height};
use crate::matroska::MatroskaReader;
use crate::types::{BgraFrame, Media};

const PREVIEW_MAX_W: u32 = 960;
/// Wait before decoding after a seek during playback, so a held arrow key starts one decoder and
/// not one per repeat.
const SEEK_SETTLE: Duration = Duration::from_millis(90);

#[derive(Clone)]
pub struct PlayerSnapshot {
    pub playing: bool,
    pub position: f64,
    pub duration: f64,
    pub rate: f64,
    pub muted: bool,
    pub frame: Option<Arc<BgraFrame>>,
    pub frame_gen: u64,
}

struct SharedState {
    playing: bool,
    position: f64,
    duration: f64,
    rate: f64,
    muted: bool,
    frame: Option<Arc<BgraFrame>>,
    frame_gen: u64,
    stop_at: Option<f64>,
}

struct SeekRequest {
    seq: u64,
    /// Playback generation when the seek was made. Any later play or pause makes it stale.
    play_gen: u64,
    t: f64,
}

/// Native GPU-ready video + audio playback engine backed by FFmpeg raw BGRA pipes and `cpal`.
/// Works with every container/codec FFmpeg reads (MP4, MKV, TS, HEVC, AV1, ProRes, MPEG-2).
pub struct VideoPlayer {
    ff: Ffmpeg,
    path: PathBuf,
    media: Media,
    preview_w: u32,
    preview_h: u32,
    shared: Arc<Mutex<SharedState>>,
    play_gen: Arc<AtomicU64>,
    muted_flag: Arc<AtomicBool>,
    seek_slot: Arc<(Mutex<Option<SeekRequest>>, Condvar)>,
    seek_gen: Arc<AtomicU64>,
    shutdown: Arc<AtomicBool>,
}

impl VideoPlayer {
    pub fn new(ff: Ffmpeg, path: PathBuf, media: Media) -> Self {
        let preview_w = media.width.min(PREVIEW_MAX_W).max(320) & !1;
        let preview_h = scaled_height(&media, preview_w);

        let shared = Arc::new(Mutex::new(SharedState {
            playing: false,
            position: 0.0,
            duration: media.duration,
            rate: 1.0,
            muted: false,
            frame: None,
            frame_gen: 0,
            stop_at: None,
        }));
        let play_gen = Arc::new(AtomicU64::new(0));
        let muted_flag = Arc::new(AtomicBool::new(false));
        let seek_slot = Arc::new((Mutex::new(None::<SeekRequest>), Condvar::new()));
        let seek_gen = Arc::new(AtomicU64::new(0));
        let shutdown = Arc::new(AtomicBool::new(false));

        // Dedicated coalescing seek worker so rapid timeline scrubbing never piles up FFmpeg processes.
        {
            let ff_c = ff.clone();
            let path_c = path.clone();
            let media_c = media.clone();
            let shared_c = Arc::clone(&shared);
            let slot_c = Arc::clone(&seek_slot);
            let gen_c = Arc::clone(&seek_gen);
            let play_gen_c = Arc::clone(&play_gen);
            let shut_c = Arc::clone(&shutdown);
            thread::spawn(move || {
                loop {
                    let req = {
                        let (lock, cv) = &*slot_c;
                        let mut guard = lock.lock().unwrap();
                        while guard.is_none() && !shut_c.load(Ordering::Relaxed) {
                            guard = cv.wait(guard).unwrap();
                        }
                        if shut_c.load(Ordering::Relaxed) {
                            return;
                        }
                        guard.take()
                    };
                    let Some(req) = req else { continue };
                    if req.seq != gen_c.load(Ordering::Relaxed) {
                        continue;
                    }
                    if let Ok(frame) = ff_c.extract_bgra_frame(&path_c, &media_c, req.t, preview_w) {
                        // Shown even when a newer seek is waiting, so a drag shows frames as it goes.
                        let mut st = shared_c.lock().unwrap();
                        if !st.playing && req.play_gen == play_gen_c.load(Ordering::SeqCst) {
                            st.frame = Some(Arc::new(frame));
                            st.frame_gen += 1;
                        }
                    }
                }
            });
        }

        let player = Self {
            ff,
            path,
            media,
            preview_w,
            preview_h,
            shared,
            play_gen,
            muted_flag,
            seek_slot,
            seek_gen,
            shutdown,
        };
        // Pre-load first frame immediately.
        player.seek(0.0);
        player
    }

    pub fn snapshot(&self) -> PlayerSnapshot {
        let st = self.shared.lock().unwrap();
        PlayerSnapshot {
            playing: st.playing,
            position: st.position,
            duration: st.duration,
            rate: st.rate,
            muted: st.muted,
            frame: st.frame.clone(),
            frame_gen: st.frame_gen,
        }
    }

    pub fn current_time(&self) -> f64 {
        self.shared.lock().unwrap().position
    }

    pub fn is_playing(&self) -> bool {
        self.shared.lock().unwrap().playing
    }

    pub fn rate(&self) -> f64 {
        self.shared.lock().unwrap().rate
    }

    pub fn is_muted(&self) -> bool {
        self.muted_flag.load(Ordering::Relaxed)
    }

    pub fn set_muted(&self, muted: bool) {
        self.muted_flag.store(muted, Ordering::Relaxed);
        self.shared.lock().unwrap().muted = muted;
    }

    pub fn toggle_mute(&self) {
        let m = !self.is_muted();
        self.set_muted(m);
    }

    pub fn set_rate(&self, rate: f64) {
        let r = rate.clamp(0.5, 2.0);
        let (was_playing, pos, stop_at) = {
            let mut st = self.shared.lock().unwrap();
            st.rate = r;
            (st.playing, st.position, st.stop_at)
        };
        if was_playing {
            self.start_playback(pos, r, stop_at, Duration::ZERO);
        }
    }

    pub fn seek(&self, t: f64) {
        let clamped = t.clamp(0.0, self.media.duration.max(0.0));
        let was_playing = {
            let mut st = self.shared.lock().unwrap();
            let p = st.playing;
            st.playing = false;
            st.position = clamped;
            st.stop_at = None;
            p
        };
        if was_playing {
            self.play_gen.fetch_add(1, Ordering::SeqCst);
        }
        let seq = self.seek_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let (lock, cv) = &*self.seek_slot;
        *lock.lock().unwrap() = Some(SeekRequest {
            seq,
            play_gen: self.play_gen.load(Ordering::SeqCst),
            t: clamped,
        });
        cv.notify_one();
    }

    /// Seeks and carries on playing from there. Same as `seek` while paused.
    pub fn seek_keep_playing(&self, t: f64) {
        if self.is_playing() {
            let last = (self.media.duration - 0.1).max(0.0);
            self.start_playback(t.clamp(0.0, last), self.rate(), None, SEEK_SETTLE);
        } else {
            self.seek(t);
        }
    }

    pub fn pause(&self) {
        let mut st = self.shared.lock().unwrap();
        if st.playing {
            st.playing = false;
            st.stop_at = None;
            self.play_gen.fetch_add(1, Ordering::SeqCst);
        }
    }

    pub fn play(&self) {
        let (pos, rate) = {
            let st = self.shared.lock().unwrap();
            let p = if st.position >= st.duration - 0.1 {
                0.0
            } else {
                st.position
            };
            (p, st.rate)
        };
        self.start_playback(pos, rate, None, Duration::ZERO);
    }

    pub fn toggle_play(&self) {
        if self.is_playing() {
            self.pause();
        } else {
            self.play();
        }
    }

    /// Plays from `from` and automatically pauses at `to` (used by Q / W cut-preview keys).
    pub fn play_range(&self, from: f64, to: f64) {
        let rate = self.rate();
        let start = from.clamp(0.0, self.media.duration.max(0.0));
        let stop = to.clamp(start + 0.1, self.media.duration.max(start + 0.1));
        self.start_playback(start, rate, Some(stop), Duration::ZERO);
    }

    fn start_playback(&self, start_t: f64, rate: f64, stop_at: Option<f64>, settle: Duration) {
        let seq = self.play_gen.fetch_add(1, Ordering::SeqCst) + 1;
        // Invalidate any pending paused seek
        self.seek_gen.fetch_add(1, Ordering::SeqCst);
        {
            let mut st = self.shared.lock().unwrap();
            st.playing = true;
            st.position = start_t;
            st.rate = rate;
            st.stop_at = stop_at;
        }

        let ff = self.ff.clone();
        let path = self.path.clone();
        let media = self.media.clone();
        let w = self.preview_w;
        let h = self.preview_h;
        let shared = Arc::clone(&self.shared);
        let play_gen = Arc::clone(&self.play_gen);
        let muted = Arc::clone(&self.muted_flag);

        thread::spawn(move || {
            if !settle.is_zero() {
                thread::sleep(settle);
                if play_gen.load(Ordering::SeqCst) != seq {
                    return;
                }
            }
            run_playback_loop(
                ff, path, media, w, h, start_t, rate, stop_at, seq, play_gen, muted, shared,
            );
        });
    }
}

impl Drop for VideoPlayer {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        self.play_gen.fetch_add(1, Ordering::SeqCst);
        let (_, cv) = &*self.seek_slot;
        cv.notify_all();
    }
}

#[allow(clippy::too_many_arguments)]
fn run_playback_loop(
    ff: Ffmpeg,
    path: PathBuf,
    media: Media,
    w: u32,
    h: u32,
    start_t: f64,
    rate: f64,
    stop_at: Option<f64>,
    seq: u64,
    play_gen: Arc<AtomicU64>,
    muted: Arc<AtomicBool>,
    shared: Arc<Mutex<SharedState>>,
) {
    let is_active = || play_gen.load(Ordering::Relaxed) == seq;

    // 1. Optional CPAL audio stream + FFmpeg PCM audio feeder (audio frames = drift-free master clock).
    let audio_samples_played = Arc::new(AtomicU64::new(0));
    let mut audio_sample_rate: u32 = 0;
    let mut _audio_stream: Option<cpal::Stream> = None;
    let mut audio_child: Option<std::process::Child> = None;

    if media.audio_tracks > 0 {
        let host = cpal::default_host();
        if let Some(device) = host.default_output_device() {
            if let Ok(supported) = device.default_output_config() {
                let cfg: cpal::StreamConfig = supported.into();
                let sr = cfg.sample_rate;
                let ch = cfg.channels as usize;
                let ring = Arc::new(Mutex::new(VecDeque::<f32>::with_capacity(
                    sr as usize * ch,
                )));

                let mut acmd = Command::new(&ff.ffmpeg);
                configure_command(&mut acmd);
                let mut a_args = vec![
                    "-hide_banner".to_string(),
                    "-nostdin".to_string(),
                    "-v".to_string(),
                    "error".to_string(),
                    "-ss".to_string(),
                    fmt_secs(start_t),
                    "-i".to_string(),
                    input_arg(&path),
                    "-vn".to_string(),
                    "-sn".to_string(),
                    "-dn".to_string(),
                    "-map".to_string(),
                    "0:a:0".to_string(),
                ];
                if (rate - 1.0).abs() > 0.01 {
                    a_args.push("-af".to_string());
                    a_args.push(format!("atempo={rate:.4}"));
                }
                a_args.extend([
                    "-f".to_string(),
                    "f32le".to_string(),
                    "-ac".to_string(),
                    ch.to_string(),
                    "-ar".to_string(),
                    sr.to_string(),
                    "pipe:1".to_string(),
                ]);
                acmd.args(&a_args)
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null());

                if let Ok(mut child) = acmd.spawn() {
                    if let Some(mut stdout) = child.stdout.take() {
                        let ring_prod = Arc::clone(&ring);
                        let play_gen_a = Arc::clone(&play_gen);
                        let max_samples = (sr as usize) * ch / 2; // 0.5 s bounded buffer
                        thread::spawn(move || {
                            let mut raw = vec![0u8; 4096 * 4];
                            while play_gen_a.load(Ordering::Relaxed) == seq {
                                match stdout.read(&mut raw) {
                                    Ok(0) | Err(_) => break,
                                    Ok(n) => {
                                        let floats = n / 4;
                                        loop {
                                            if play_gen_a.load(Ordering::Relaxed) != seq {
                                                return;
                                            }
                                            let len = ring_prod.lock().unwrap().len();
                                            if len < max_samples {
                                                break;
                                            }
                                            thread::sleep(Duration::from_millis(5));
                                        }
                                        let mut q = ring_prod.lock().unwrap();
                                        for c in raw[..floats * 4].chunks_exact(4) {
                                            q.push_back(f32::from_le_bytes([c[0], c[1], c[2], c[3]]));
                                        }
                                    }
                                }
                            }
                        });

                        let ring_cons = Arc::clone(&ring);
                        let played_c = Arc::clone(&audio_samples_played);
                        let muted_c = Arc::clone(&muted);
                        let play_gen_cb = Arc::clone(&play_gen);

                        let stream = device.build_output_stream(
                            cfg,
                            move |data: &mut [f32], _| {
                                if play_gen_cb.load(Ordering::Relaxed) != seq {
                                    data.fill(0.0);
                                    return;
                                }
                                let is_muted = muted_c.load(Ordering::Relaxed);
                                let mut q = ring_cons.lock().unwrap();
                                let mut pulled = 0u64;
                                for sample in data.iter_mut() {
                                    if let Some(v) = q.pop_front() {
                                        *sample = if is_muted { 0.0 } else { v };
                                        pulled += 1;
                                    } else {
                                        *sample = 0.0;
                                    }
                                }
                                if pulled > 0 {
                                    played_c.fetch_add(pulled / (ch as u64).max(1), Ordering::Relaxed);
                                }
                            },
                            |_err| {},
                            None,
                        );
                        let mut started = false;
                        if let Ok(s) = stream {
                            if s.play().is_ok() {
                                audio_sample_rate = sr;
                                _audio_stream = Some(s);
                                started = true;
                            }
                        }
                        if started {
                            audio_child = Some(child);
                        } else {
                            let _ = child.kill();
                            let _ = child.wait();
                        }
                    } else {
                        let _ = child.kill();
                        let _ = child.wait();
                    }
                }
            }
        }
    }

    // 2. Spawn raw BGRA video decoder via framed Matroska.
    let vf = format!(
        "scale={w}:{h}:flags=fast_bilinear,format=bgra,setpts=PTS+{}/TB",
        TIME_SHIFT as i64
    );
    let mut vcmd = Command::new(&ff.ffmpeg);
    configure_command(&mut vcmd);
    vcmd.args([
        "-hide_banner",
        "-nostdin",
        "-v",
        "error",
        "-an",
        "-sn",
        "-dn",
        "-ss",
        &fmt_secs(start_t),
        "-i",
    ])
    .arg(input_arg(&path))
    .args([
        "-map",
        "0:v:0",
        "-vf",
        &vf,
        "-fps_mode",
        "passthrough",
        "-c:v",
        "rawvideo",
        "-allow_raw_vfw",
        "1",
        "-f",
        "matroska",
        "pipe:1",
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::null());

    let Ok(mut vchild) = vcmd.spawn() else {
        if let Some(mut ac) = audio_child {
            let _ = ac.kill();
            let _ = ac.wait();
        }
        let mut st = shared.lock().unwrap();
        if is_active() {
            st.playing = false;
        }
        return;
    };
    let stdout = vchild.stdout.take().unwrap();
    let mut reader = MatroskaReader::new(stdout);
    let frame_bytes = (w as usize) * (h as usize) * 4;
    let mut wall_origin: Option<Instant> = None;
    let mut first_frame_pts: Option<f64> = None;

    let clock_seconds = |wall_origin: Option<Instant>, first_pts: f64| -> f64 {
        if audio_sample_rate > 0 {
            let played = audio_samples_played.load(Ordering::Relaxed);
            if played > 0 {
                return start_t + (played as f64 / audio_sample_rate as f64) * rate;
            }
        }
        if let Some(orig) = wall_origin {
            first_pts + orig.elapsed().as_secs_f64() * rate
        } else {
            first_pts
        }
    };

    loop {
        if !is_active() {
            break;
        }
        let mut buf = vec![0u8; frame_bytes];
        let Ok(Some(ts)) = reader.next_frame(&mut buf) else {
            break;
        };
        let pts = start_t + ts - TIME_SHIFT;
        if let Some(limit) = stop_at {
            if pts >= limit {
                break;
            }
        }
        let first_pts = *first_frame_pts.get_or_insert(pts);
        if wall_origin.is_none() {
            wall_origin = Some(Instant::now());
        }

        // Pace frame to master clock
        loop {
            if !is_active() {
                break;
            }
            let now_t = clock_seconds(wall_origin, first_pts);
            let ahead = (pts - now_t) / rate;
            if ahead <= 0.004 {
                break;
            }
            thread::sleep(Duration::from_secs_f64(ahead.min(0.025)));
        }
        if !is_active() {
            break;
        }

        // Drop frame if decoder fell far behind (> 80 ms) so playback stays synced
        let now_t = clock_seconds(wall_origin, first_pts);
        if now_t - pts > 0.08 * rate {
            continue;
        }

        let mut st = shared.lock().unwrap();
        if !is_active() {
            break;
        }
        st.position = pts.clamp(0.0, media.duration);
        st.frame = Some(Arc::new(BgraFrame {
            width: w,
            height: h,
            pts,
            bgra: buf,
        }));
        st.frame_gen += 1;
    }

    let _ = vchild.kill();
    let _ = vchild.wait();
    drop(_audio_stream);
    if let Some(mut ac) = audio_child {
        let _ = ac.kill();
        let _ = ac.wait();
    }

    let mut st = shared.lock().unwrap();
    if is_active() {
        st.playing = false;
        st.stop_at = None;
    }
}
