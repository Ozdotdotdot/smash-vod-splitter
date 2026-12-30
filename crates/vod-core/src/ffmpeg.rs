use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use thiserror::Error;

use crate::matroska::MatroskaReader;
use crate::types::{BgraFrame, Media};

pub const TIME_SHIFT: f64 = 100.0;

#[derive(Debug, Error)]
pub enum FfmpegError {
    #[error("{0}")]
    Message(String),
    #[error("canceled")]
    Canceled,
    #[error("io error: {0}")]
    Io(#[from] io::Error),
}

pub type Result<T> = std::result::Result<T, FfmpegError>;

#[derive(Debug, Clone)]
pub struct Ffmpeg {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
    pub version: String,
    hw_encoder: OnceLock<String>,
}

/// Applies `CREATE_NO_WINDOW` on Windows so spawning FFmpeg never flashes a console window.
pub fn configure_command(cmd: &mut Command) -> &mut Command {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Strips the Windows verbatim `\\?\` prefix for standard drive paths so relative joins
/// (`../Resources/ffmpeg`) and FFmpeg `file:` inputs work cleanly.
pub(crate) fn strip_verbatim(path: PathBuf) -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Some(s) = path.to_str() {
            if let Some(rest) = s.strip_prefix(r"\\?\") {
                if !rest.starts_with("UNC\\") {
                    return PathBuf::from(rest);
                }
            }
        }
    }
    path
}

pub fn input_arg(path: &Path) -> String {
    let clean = strip_verbatim(path.to_path_buf());
    format!("file:{}", clean.display())
}

pub fn fmt_secs(t: f64) -> String {
    format!("{:.6}", t.max(0.0))
}

pub fn scaled_height(m: &Media, target_w: u32) -> u32 {
    if m.width == 0 {
        return 720;
    }
    let h = ((m.height as f64) * (target_w as f64) / (m.width as f64) / 2.0 + 0.5) as u32 * 2;
    h.max(2)
}

impl Ffmpeg {
    /// Finds bundled or system `ffmpeg` and `ffprobe`.
    pub fn find() -> Result<Self> {
        let exe_ext = if cfg!(windows) { ".exe" } else { "" };
        let ff_name = format!("ffmpeg{exe_ext}");
        let fp_name = format!("ffprobe{exe_ext}");

        let mut dirs: Vec<PathBuf> = Vec::new();
        if let Ok(env_dir) = std::env::var("VOD_SPLITTER_FFMPEG") {
            if !env_dir.is_empty() {
                dirs.push(PathBuf::from(env_dir));
            }
        }
        if let Ok(exe) = std::env::current_exe() {
            let real = strip_verbatim(std::fs::canonicalize(&exe).unwrap_or(exe));
            if let Some(d) = real.parent() {
                // macOS .app bundle: Contents/MacOS/vod-splitter -> Contents/Resources/ffmpeg
                dirs.push(d.join("../Resources/ffmpeg"));
                dirs.push(d.join("../Resources"));
                dirs.push(d.join("ffmpeg"));
                dirs.push(d.join("ffmpeg/bin"));
                dirs.push(d.join("bin"));
                dirs.push(d.to_path_buf());
            }
        }
        if let Ok(path_var) = std::env::var("PATH") {
            for p in std::env::split_paths(&path_var) {
                dirs.push(p);
            }
        }
        #[cfg(target_os = "macos")]
        {
            dirs.push(PathBuf::from("/opt/homebrew/bin"));
            dirs.push(PathBuf::from("/usr/local/bin"));
        }
        #[cfg(target_os = "windows")]
        {
            dirs.push(PathBuf::from(r"C:\ffmpeg\bin"));
            if let Ok(pf) = std::env::var("ProgramFiles") {
                dirs.push(PathBuf::from(pf).join("ffmpeg").join("bin"));
            }
            if let Ok(local) = std::env::var("LOCALAPPDATA") {
                dirs.push(PathBuf::from(&local).join(r"Microsoft\WinGet\Links"));
            }
        }

        let mut last_err: Option<String> = None;
        for d in dirs {
            let ffmpeg = d.join(&ff_name);
            let ffprobe = d.join(&fp_name);
            if !ffmpeg.is_file() || !ffprobe.is_file() {
                continue;
            }
            let mut cmd = Command::new(&ffmpeg);
            configure_command(&mut cmd);
            cmd.args(["-hide_banner", "-version"]);
            match cmd.output() {
                Ok(out) if out.status.success() => {
                    let version = String::from_utf8_lossy(&out.stdout)
                        .lines()
                        .next()
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    return Ok(Self {
                        ffmpeg,
                        ffprobe,
                        version,
                        hw_encoder: OnceLock::new(),
                    });
                }
                Ok(out) => {
                    last_err = Some(format!(
                        "{} exited with {}",
                        ffmpeg.display(),
                        out.status
                    ));
                }
                Err(e) => {
                    last_err = Some(format!("{} failed to start: {e}", ffmpeg.display()));
                }
            }
        }

        if let Some(err) = last_err {
            return Err(FfmpegError::Message(err));
        }
        Err(FfmpegError::Message(
            "FFmpeg was not found. Install FFmpeg (or place ffmpeg & ffprobe in a folder named \"ffmpeg\" next to the app).".to_string(),
        ))
    }

    pub fn probe(&self, path: &Path) -> Result<Media> {
        let meta = std::fs::metadata(path)?;
        let mut cmd = Command::new(&self.ffprobe);
        configure_command(&mut cmd);
        cmd.args([
            "-v",
            "error",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
            "-i",
        ])
        .arg(input_arg(path));

        let out = cmd.output()?;
        if !out.status.success() {
            return Err(FfmpegError::Message(
                "This file has no video that FFmpeg can read.".to_string(),
            ));
        }
        let parsed: ProbeOut = serde_json::from_slice(&out.stdout).map_err(|_| {
            FfmpegError::Message("This file has no video that FFmpeg can read.".to_string())
        })?;

        let mut m = Media {
            size_bytes: meta.len(),
            duration: parsed
                .format
                .duration
                .as_deref()
                .and_then(|s| s.parse::<f64>().ok())
                .unwrap_or(0.0),
            start_time: parsed
                .format
                .start_time
                .as_deref()
                .and_then(|s| s.parse::<f64>().ok())
                .unwrap_or(0.0),
            ..Default::default()
        };

        for s in parsed.streams {
            match s.codec_type.as_deref() {
                Some("video") => {
                    let attached = s
                        .disposition
                        .as_ref()
                        .and_then(|d| d.get("attached_pic"))
                        .copied()
                        .unwrap_or(0);
                    if !m.video_codec.is_empty() || attached == 1 {
                        continue;
                    }
                    m.video_codec = s.codec_name.unwrap_or_default();
                    m.width = s.width.unwrap_or(0);
                    m.height = s.height.unwrap_or(0);
                    m.pix_fmt = s.pix_fmt.unwrap_or_default();
                    m.fps = parse_rate(s.avg_frame_rate.as_deref().unwrap_or(""));
                    if m.fps <= 0.0 {
                        m.fps = parse_rate(s.r_frame_rate.as_deref().unwrap_or(""));
                    }
                    if m.duration <= 0.0 {
                        if let Some(d) = s.duration.as_deref().and_then(|v| v.parse::<f64>().ok()) {
                            m.duration = d;
                        }
                    }
                }
                Some("audio") => {
                    m.audio_tracks += 1;
                    if m.audio_codec.is_empty() {
                        m.audio_codec = s.codec_name.unwrap_or_default();
                    }
                }
                _ => {}
            }
        }
        if m.video_codec.is_empty() || m.width == 0 || m.duration <= 0.0 || m.duration.is_nan() {
            return Err(FfmpegError::Message(
                "This file has no video that FFmpeg can read.".to_string(),
            ));
        }
        Ok(m)
    }

    pub fn keyframes(
        &self,
        path: &Path,
        media: &Media,
        from: f64,
        to: f64,
    ) -> Result<Vec<f64>> {
        let mut cmd = Command::new(&self.ffprobe);
        configure_command(&mut cmd);
        cmd.args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-skip_frame",
            "nokey",
            "-show_entries",
            "packet=pts_time,dts_time,flags",
            "-of",
            "csv=p=0",
        ]);
        if from > 0.0 || to > 0.0 {
            let interval = if to > 0.0 {
                format!("{}%+{}", fmt_secs(from), fmt_secs((to - from).max(0.1)))
            } else {
                format!("{}%", fmt_secs(from))
            };
            cmd.args(["-read_intervals", &interval]);
        }
        cmd.arg("-i").arg(input_arg(path));

        let out = cmd.output()?;
        if !out.status.success() {
            return Err(FfmpegError::Message("ffprobe keyframes failed".to_string()));
        }
        let mut keys = Vec::new();
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let mut parts = line.split(',');
            let pts_s = parts.next().unwrap_or("");
            let dts_s = parts.next().unwrap_or("");
            let flags = parts.next().unwrap_or("");
            if !flags.contains('K') {
                continue;
            }
            let t = pts_s
                .parse::<f64>()
                .or_else(|_| dts_s.parse::<f64>())
                .ok();
            if let Some(t) = t {
                let adj = t - media.start_time;
                if (from <= 0.0 || adj >= from - 10.0) && (to <= 0.0 || adj <= to + 1.0) {
                    keys.push(adj);
                }
            }
        }
        keys.sort_by(|a, b| a.total_cmp(b));
        Ok(keys)
    }

    /// Finds the keyframe timestamp at or immediately before `target`.
    pub fn keyframe_before(&self, path: &Path, media: &Media, target: f64) -> Option<f64> {
        let from = (target - 15.0).max(0.0);
        let to = (target + 1.0).min(media.duration);
        let keys = self.keyframes(path, media, from, to).ok()?;
        keys.into_iter().rfind(|&k| k <= target + 0.05)
    }

    /// Decodes YUV 4:2:0 frames at 1280 wide via framed Matroska rawvideo.
    /// Uses the two-stage `setts`->NUT->Matroska pipeline when `opts.keyframes` is true
    /// to prevent FFmpeg timestamp slippage on uneven-GOP files.
    pub fn decode_yuv(
        &self,
        path: &Path,
        media: &Media,
        opts: &DecodeOptions,
        cancel: &AtomicBool,
        mut on_frame: impl FnMut(f64, usize, usize, Vec<u8>) -> Result<()>,
    ) -> Result<()> {
        let w = 1280usize;
        let h = scaled_height(media, w as u32) as usize;
        let frame_bytes = w * h + 2 * (w / 2) * (h / 2);

        let mut source: Vec<String> = vec!["-an".into(), "-sn".into(), "-dn".into()];
        if opts.from > 0.0 {
            source.push("-ss".into());
            source.push(fmt_secs(opts.from));
        }
        if opts.to > 0.0 {
            source.push("-t".into());
            source.push(fmt_secs((opts.to - opts.from).max(0.05)));
        }
        source.push("-i".into());
        source.push(input_arg(path));

        let mut args: Vec<String> = vec![
            "-hide_banner".into(),
            "-nostdin".into(),
            "-v".into(),
            "error".into(),
        ];
        if opts.threads > 0 {
            args.push("-threads".into());
            args.push(opts.threads.to_string());
        }

        if opts.keyframes {
            let mut kcmd = Command::new(&self.ffmpeg);
            configure_command(&mut kcmd);
            // `-copyts` keeps the true stream PTS across `-ss` chunk seeks; without it,
            // `-c copy` re-zeroes timestamps to the prior keyframe and shifts chunks by up to 1 GOP.
            kcmd.args([
                "-hide_banner",
                "-nostdin",
                "-v",
                "error",
                "-copyts",
                "-discard",
                "nokey",
            ])
                .args(&source)
                .args([
                    "-map",
                    "0:v:0",
                    "-c",
                    "copy",
                    "-bsf:v",
                    "setts=pts=PTS:dts=PTS",
                    "-f",
                    "nut",
                    "pipe:1",
                ])
                .stdout(Stdio::piped())
                .stderr(Stdio::null());
            let mut child = kcmd.spawn()?;
            let kout = child.stdout.take().ok_or_else(|| {
                FfmpegError::Message("failed to open keyframe remux pipe".to_string())
            })?;
            args.extend([
                "-copyts".into(),
                "-fflags".into(),
                "+igndts+nofillin".into(),
                "-f".into(),
                "nut".into(),
                "-i".into(),
                "pipe:0".into(),
            ]);
            let mut keys_child = Some(child);

            let mut vf = String::new();
            if opts.fps > 0.0 {
                vf.push_str(&format!(
                    "select='isnan(prev_selected_t)+gte(t-prev_selected_t,{:.6})',",
                    0.98 / opts.fps
                ));
            }
            vf.push_str(&format!(
                "scale={w}:{h}:flags=fast_bilinear,format=yuv420p,setpts=PTS+{}/TB",
                TIME_SHIFT as i64
            ));
            args.extend(["-map".into(), "0:v:0".into(), "-vf".into(), vf]);
            if opts.count > 0 {
                args.extend(["-frames:v".into(), opts.count.to_string()]);
            }
            args.extend([
                "-fps_mode".into(),
                "passthrough".into(),
                "-c:v".into(),
                "rawvideo".into(),
                "-f".into(),
                "matroska".into(),
                "pipe:1".into(),
            ]);

            let mut cmd = Command::new(&self.ffmpeg);
            configure_command(&mut cmd);
            cmd.args(&args)
                .stdin(Stdio::from(kout))
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            let mut child = cmd.spawn()?;
            let res = read_yuv_stream(
                &mut child,
                keys_child.as_mut(),
                -media.start_time,
                w,
                h,
                frame_bytes,
                cancel,
                &mut on_frame,
            );
            if let Some(mut kc) = keys_child {
                let _ = kc.kill();
                let _ = kc.wait();
            }
            return res;
        }

        args.extend(source);
        let mut vf = String::new();
        if opts.fps > 0.0 {
            vf.push_str(&format!(
                "select='isnan(prev_selected_t)+gte(t-prev_selected_t,{:.6})',",
                0.98 / opts.fps
            ));
        }
        vf.push_str(&format!(
            "scale={w}:{h}:flags=fast_bilinear,format=yuv420p,setpts=PTS+{}/TB",
            TIME_SHIFT as i64
        ));
        args.extend(["-map".into(), "0:v:0".into(), "-vf".into(), vf]);
        if opts.count > 0 {
            args.extend(["-frames:v".into(), opts.count.to_string()]);
        }
        args.extend([
            "-fps_mode".into(),
            "passthrough".into(),
            "-c:v".into(),
            "rawvideo".into(),
            "-f".into(),
            "matroska".into(),
            "pipe:1".into(),
        ]);

        let mut cmd = Command::new(&self.ffmpeg);
        configure_command(&mut cmd);
        cmd.args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn()?;
        read_yuv_stream(
            &mut child,
            None,
            opts.from,
            w,
            h,
            frame_bytes,
            cancel,
            &mut on_frame,
        )
    }

    /// Extracts a single exact frame in raw BGRA format ready for GPUI `RenderImage`.
    pub fn extract_bgra_frame(
        &self,
        path: &Path,
        media: &Media,
        t: f64,
        width: u32,
    ) -> Result<BgraFrame> {
        let w = width.max(16) & !1;
        let h = scaled_height(media, w);
        let step = media.frame_step();
        let clamped_t = t.min((media.duration - 2.0 * step).max(0.0)).max(0.0);
        let want_bytes = (w as usize) * (h as usize) * 4;

        for &back in &[0.0f64, 0.5, 2.0, 6.0] {
            let at = (clamped_t - back).max(0.0);
            let mut cmd = Command::new(&self.ffmpeg);
            configure_command(&mut cmd);
            cmd.args([
                "-hide_banner",
                "-nostdin",
                "-v",
                "error",
                "-an",
                "-sn",
                "-dn",
                "-ss",
                &fmt_secs(at),
                "-i",
            ])
            .arg(input_arg(path))
            .args([
                "-map",
                "0:v:0",
                "-frames:v",
                "1",
                "-vf",
                &format!("scale={w}:{h}:flags=fast_bilinear,format=bgra"),
                "-f",
                "rawvideo",
                "pipe:1",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

            let out = cmd.output()?;
            if out.stdout.len() == want_bytes {
                return Ok(BgraFrame {
                    width: w,
                    height: h,
                    pts: at,
                    bgra: out.stdout,
                });
            }
        }
        Err(FfmpegError::Message(
            "No video frame available at this timestamp.".to_string(),
        ))
    }

    /// Coalesces multiple requested timestamps into single-GOP BGRA batch decodes (up to 9 s per cluster).
    /// Places `-t` BEFORE `-i` so `select` + `setpts` never over-reads the file.
    pub fn extract_bgra_batch(
        &self,
        path: &Path,
        media: &Media,
        times: &[f64],
        width: u32,
        cancel: &AtomicBool,
    ) -> Result<Vec<Option<BgraFrame>>> {
        if times.is_empty() {
            return Ok(Vec::new());
        }
        let w = width.max(16) & !1;
        let h = scaled_height(media, w);
        let step = media.frame_step();
        let max_t = (media.duration - 2.0 * step).max(0.0);

        let mut indexed: Vec<(usize, f64)> = times
            .iter()
            .enumerate()
            .map(|(i, &t)| (i, t.clamp(0.0, max_t)))
            .collect();
        indexed.sort_by(|a, b| a.1.total_cmp(&b.1));

        let mut results: Vec<Option<BgraFrame>> = vec![None; times.len()];
        let mut i = 0;
        while i < indexed.len() {
            if cancel.load(Ordering::Relaxed) {
                return Err(FfmpegError::Canceled);
            }
            let mut j = i + 1;
            while j < indexed.len() && indexed[j].1 - indexed[i].1 <= 9.0 {
                j += 1;
            }
            let cluster = &indexed[i..j];
            if cluster.len() == 1 {
                let (orig_idx, t) = cluster[0];
                if let Ok(frame) = self.extract_bgra_frame(path, media, t, w) {
                    results[orig_idx] = Some(frame);
                }
            } else {
                let t0 = cluster[0].1;
                let t_end = cluster[cluster.len() - 1].1;
                let extracted = self.decode_bgra_cluster(path, media, t0, t_end, cluster, w, h, cancel)?;
                for (k, frame) in extracted.into_iter().enumerate() {
                    if let Some(f) = frame {
                        results[cluster[k].0] = Some(f);
                    }
                }
                // Fill any missed target with single-frame fallback
                for &(orig_idx, t) in cluster {
                    if results[orig_idx].is_none() && !cancel.load(Ordering::Relaxed) {
                        if let Ok(frame) = self.extract_bgra_frame(path, media, t, w) {
                            results[orig_idx] = Some(frame);
                        }
                    }
                }
            }
            i = j;
        }
        Ok(results)
    }

    #[allow(clippy::too_many_arguments)]
    fn decode_bgra_cluster(
        &self,
        path: &Path,
        media: &Media,
        t0: f64,
        t_end: f64,
        cluster: &[(usize, f64)],
        w: u32,
        h: u32,
        cancel: &AtomicBool,
    ) -> Result<Vec<Option<BgraFrame>>> {
        let step = media.frame_step();
        let half = (step * 0.65).max(0.015);
        let rel_targets: Vec<f64> = cluster.iter().map(|(_, t)| t - t0).collect();

        // Build `select` expression selecting a tiny window around each target timestamp
        let expr_parts: Vec<String> = rel_targets
            .iter()
            .map(|&rt| {
                let lo = (rt - half).max(0.0);
                let hi = rt + half;
                format!("between(t,{lo:.4},{hi:.4})")
            })
            .collect();
        let select_expr = expr_parts.join("+");
        let dur = (t_end - t0 + 0.35).max(0.5);

        let vf = format!(
            "select='{select_expr}',scale={w}:{h}:flags=fast_bilinear,format=bgra,setpts=PTS+{}/TB",
            TIME_SHIFT as i64
        );

        let mut cmd = Command::new(&self.ffmpeg);
        configure_command(&mut cmd);
        cmd.args([
            "-hide_banner",
            "-nostdin",
            "-v",
            "error",
            "-an",
            "-sn",
            "-dn",
            "-ss",
            &fmt_secs(t0),
            "-t",
            &fmt_secs(dur),
            "-i",
        ])
        .arg(input_arg(path))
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

        let mut child = cmd.spawn()?;
        let stdout = child.stdout.take().ok_or_else(|| {
            FfmpegError::Message("failed to open batch frame stdout".to_string())
        })?;
        let mut reader = MatroskaReader::new(stdout);
        let frame_bytes = (w as usize) * (h as usize) * 4;
        let mut best: Vec<Option<(f64, BgraFrame)>> = vec![None; cluster.len()];

        loop {
            if cancel.load(Ordering::Relaxed) {
                let _ = child.kill();
                let _ = child.wait();
                return Err(FfmpegError::Canceled);
            }
            let mut buf = vec![0u8; frame_bytes];
            match reader.next_frame(&mut buf) {
                Ok(Some(ts)) => {
                    let abs_t = t0 + ts - TIME_SHIFT;
                    for (idx, &(_, target)) in cluster.iter().enumerate() {
                        let dist = (abs_t - target).abs();
                        if dist <= 0.25 {
                            let replace = best[idx]
                                .as_ref()
                                .map(|(d, _)| dist < *d)
                                .unwrap_or(true);
                            if replace {
                                best[idx] = Some((
                                    dist,
                                    BgraFrame {
                                        width: w,
                                        height: h,
                                        pts: abs_t,
                                        bgra: buf.clone(),
                                    },
                                ));
                            }
                        }
                    }
                }
                Ok(None) | Err(_) => break,
            }
        }
        let _ = child.wait();
        Ok(best.into_iter().map(|opt| opt.map(|(_, f)| f)).collect())
    }

    /// Probes the fastest working H.264 encoder once per process.
    pub fn hw_encoder(&self) -> &str {
        self.hw_encoder.get_or_init(|| {
            let candidates: &[&str] = if cfg!(target_os = "macos") {
                &["h264_videotoolbox", "libx264"]
            } else {
                &["h264_nvenc", "h264_qsv", "h264_amf", "libx264"]
            };
            for &enc in candidates {
                if enc == "libx264" {
                    return enc.to_string();
                }
                let mut cmd = Command::new(&self.ffmpeg);
                configure_command(&mut cmd);
                cmd.args([
                    "-hide_banner",
                    "-nostdin",
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "color=c=black:s=256x144:d=0.1",
                    "-frames:v",
                    "1",
                    "-c:v",
                    enc,
                    "-f",
                    "null",
                    "-",
                ])
                .stdout(Stdio::null())
                .stderr(Stdio::null());
                if cmd.status().map(|s| s.success()).unwrap_or(false) {
                    return enc.to_string();
                }
            }
            "libx264".to_string()
        })
    }

    /// Quality-tuned encoder flags matching our v1 SSIM > 0.983 / compact-file benchmarks.
    pub fn encoder_args(encoder: &str) -> Vec<&'static str> {
        match encoder {
            "h264_videotoolbox" => vec![
                "-c:v",
                "h264_videotoolbox",
                "-q:v",
                "62",
                "-pix_fmt",
                "yuv420p",
            ],
            "h264_nvenc" => vec![
                "-c:v",
                "h264_nvenc",
                "-preset",
                "p4",
                "-rc",
                "vbr",
                "-cq",
                "24",
                "-b:v",
                "0",
                "-pix_fmt",
                "yuv420p",
            ],
            "h264_qsv" => vec![
                "-c:v",
                "h264_qsv",
                "-global_quality",
                "23",
                "-pix_fmt",
                "nv12",
            ],
            "h264_amf" => vec![
                "-c:v",
                "h264_amf",
                "-rc",
                "cqp",
                "-qp_i",
                "22",
                "-qp_p",
                "24",
                "-pix_fmt",
                "yuv420p",
            ],
            _ => vec![
                "-c:v",
                "libx264",
                "-preset",
                "veryfast",
                "-crf",
                "21",
                "-pix_fmt",
                "yuv420p",
            ],
        }
    }
}

#[derive(Default)]
pub struct DecodeOptions {
    pub from: f64,
    pub to: f64,
    pub keyframes: bool,
    pub fps: f64,
    pub count: usize,
    pub threads: usize,
}

#[allow(clippy::too_many_arguments)]
fn read_yuv_stream(
    child: &mut Child,
    keys_child: Option<&mut Child>,
    from: f64,
    w: usize,
    h: usize,
    frame_bytes: usize,
    cancel: &AtomicBool,
    on_frame: &mut impl FnMut(f64, usize, usize, Vec<u8>) -> Result<()>,
) -> Result<()> {
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| FfmpegError::Message("failed to open ffmpeg stdout".to_string()))?;
    let mut stderr = child.stderr.take();
    let stderr_handle = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(ref mut err) = stderr {
            let _ = err.read_to_string(&mut s);
        }
        s
    });

    let mut reader = MatroskaReader::new(stdout);
    let mut decoded = 0usize;
    let mut failed: Option<FfmpegError> = None;

    loop {
        if cancel.load(Ordering::Relaxed) {
            failed = Some(FfmpegError::Canceled);
            break;
        }
        let mut buf = vec![0u8; frame_bytes];
        match reader.next_frame(&mut buf) {
            Ok(Some(ts)) => {
                decoded += 1;
                let abs_t = from + ts - TIME_SHIFT;
                if let Err(e) = on_frame(abs_t, w, h, buf) {
                    failed = Some(e);
                    break;
                }
            }
            Ok(None) => break,
            Err(e) => {
                if e.kind() != io::ErrorKind::UnexpectedEof {
                    failed = Some(FfmpegError::Io(e));
                }
                break;
            }
        }
    }

    if failed.is_some() {
        let _ = child.kill();
        if let Some(kc) = keys_child {
            let _ = kc.kill();
        }
    }
    let status = child.wait()?;
    let err_text = stderr_handle.join().unwrap_or_default();

    if let Some(err) = failed {
        return Err(err);
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(FfmpegError::Canceled);
    }
    if !status.success() && decoded == 0 {
        let msg = err_text
            .lines()
            .rev()
            .take(3)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join(" / ");
        return Err(FfmpegError::Message(format!(
            "FFmpeg: {}",
            if msg.is_empty() {
                status.to_string()
            } else {
                msg
            }
        )));
    }
    Ok(())
}

fn parse_rate(s: &str) -> f64 {
    if let Some((a, b)) = s.split_once('/') {
        let n = a.parse::<f64>().unwrap_or(0.0);
        let d = b.parse::<f64>().unwrap_or(0.0);
        if d == 0.0 { 0.0 } else { n / d }
    } else {
        s.parse::<f64>().unwrap_or(0.0)
    }
}

#[derive(serde::Deserialize)]
struct ProbeOut {
    #[serde(default)]
    streams: Vec<ProbeStream>,
    #[serde(default)]
    format: ProbeFormat,
}

#[derive(serde::Deserialize)]
struct ProbeStream {
    codec_type: Option<String>,
    codec_name: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    pix_fmt: Option<String>,
    avg_frame_rate: Option<String>,
    r_frame_rate: Option<String>,
    duration: Option<String>,
    disposition: Option<std::collections::HashMap<String, i32>>,
}

#[derive(Default, serde::Deserialize)]
struct ProbeFormat {
    duration: Option<String>,
    start_time: Option<String>,
}
