use std::collections::HashSet;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use crate::ffmpeg::{Ffmpeg, FfmpegError, Result, configure_command, fmt_secs, input_arg};
use crate::types::{ExportFile, ExportJob, ExportKind, ExportMode, ExportState, Media, Project};

/// Sanitizes a user label into a safe file/folder component across Windows, macOS, and Linux.
pub fn safe_name(s: &str) -> String {
    let mut cleaned = String::with_capacity(s.len());
    for ch in s.chars() {
        if matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
            cleaned.push('-');
        } else if ch.is_control() {
            continue;
        } else {
            cleaned.push(ch);
        }
    }
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = String::new();
    for ch in collapsed.chars() {
        if out.len() + ch.len_utf8() > 80 {
            break;
        }
        out.push(ch);
    }
    let out = out.trim_matches(|c| c == ' ' || c == '.').to_string();
    let lower = out.to_ascii_lowercase();
    let stem = lower.split('.').next().unwrap_or("");
    let reserved = matches!(
        stem,
        "con"
            | "prn"
            | "aux"
            | "nul"
            | "com1"
            | "com2"
            | "com3"
            | "com4"
            | "com5"
            | "com6"
            | "com7"
            | "com8"
            | "com9"
            | "lpt1"
            | "lpt2"
            | "lpt3"
            | "lpt4"
            | "lpt5"
            | "lpt6"
            | "lpt7"
            | "lpt8"
            | "lpt9"
    );
    if reserved {
        format!("_{out}")
    } else {
        out
    }
}

pub fn output_ext(path: &Path, mode: ExportMode, m: &Media) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let mp4_audio = matches!(
        m.audio_codec.as_str(),
        "" | "aac" | "mp3" | "ac3" | "eac3" | "opus" | "alac" | "flac"
    );
    let mp4_video = matches!(
        m.video_codec.as_str(),
        "h264" | "hevc" | "av1" | "vp9" | "mpeg4"
    );
    match ext.as_str() {
        "mkv" => ".mkv",
        "mov" => ".mov",
        "webm" if mode == ExportMode::Fast => ".webm",
        _ if mp4_audio && (mp4_video || mode == ExportMode::Exact) => ".mp4",
        _ => ".mkv",
    }
}

/// Plans every output file path without ever overwriting existing files (appends ` (2)`, etc.).
pub fn plan_export(
    project: &Project,
    game_ids: &[String],
    set_ids: &[String],
    output_dir: &Path,
    mode: ExportMode,
) -> Result<Vec<ExportFile>> {
    let mut want_g: HashSet<&str> = game_ids.iter().map(String::as_str).collect();
    let mut want_s: HashSet<&str> = set_ids.iter().map(String::as_str).collect();
    let ext = output_ext(&project.path, mode, &project.media);
    let mut files = Vec::new();
    let mut taken: HashSet<String> = HashSet::new();

    let title = |label: &str, fallback: String| -> String {
        let s = safe_name(label);
        if s.is_empty() { fallback } else { s }
    };

    let mut add = |kind: ExportKind,
                   id: &str,
                   folder: &str,
                   name: &str,
                   start: f64,
                   end: f64| {
        let mut n = 1usize;
        loop {
            let full = if n == 1 {
                name.to_string()
            } else {
                format!("{name} ({n})")
            };
            let rel = PathBuf::from(folder).join(format!("{full}{ext}"));
            let path = output_dir.join(&rel);
            let key = path.to_string_lossy().to_ascii_lowercase();
            if !path.exists() && !taken.contains(&key) {
                taken.insert(key);
                files.push(ExportFile {
                    kind,
                    id: id.to_string(),
                    name: rel.to_string_lossy().to_string(),
                    path,
                    start,
                    end,
                    actual_start: None,
                    state: ExportState::Queued,
                    progress: 0.0,
                    size_bytes: 0,
                    error: None,
                });
                return;
            }
            n += 1;
        }
    };

    let mut set_num = 0usize;
    for s in &project.sets {
        if !s.included {
            if want_s.contains(s.id.as_str()) {
                return Err(FfmpegError::Message(
                    "One of the chosen sets is excluded. Include it first.".to_string(),
                ));
            }
            continue;
        }
        set_num += 1;
        let name = title(&s.label, format!("Set {set_num}"));
        let folder = format!("{set_num:02} - {name}");
        if want_s.remove(s.id.as_str()) {
            add(
                ExportKind::Set,
                &s.id,
                &folder,
                &format!("{name} - Full"),
                s.start,
                s.end,
            );
        }
        let mut game_num = 0usize;
        for g in &project.games {
            if g.set_id.as_deref() != Some(s.id.as_str()) || !g.included {
                continue;
            }
            game_num += 1;
            if want_g.remove(g.id.as_str()) {
                let gtitle = title(&g.label, format!("Game {game_num}"));
                add(
                    ExportKind::Game,
                    &g.id,
                    &folder,
                    &format!("{name} - {gtitle}"),
                    g.start,
                    g.end,
                );
            }
        }
    }

    let mut other_num = 0usize;
    for g in &project.games {
        if g.set_id.is_some() || !g.included {
            continue;
        }
        other_num += 1;
        if want_g.remove(g.id.as_str()) {
            let gtitle = title(&g.label, format!("Game {other_num}"));
            add(
                ExportKind::Game,
                &g.id,
                "Other games",
                &gtitle,
                g.start,
                g.end,
            );
        }
    }

    if !want_g.is_empty() || !want_s.is_empty() {
        return Err(FfmpegError::Message(
            "Some chosen games or sets are excluded or no longer exist.".to_string(),
        ));
    }
    if files.is_empty() {
        return Err(FfmpegError::Message(
            "Nothing is chosen for export.".to_string(),
        ));
    }
    Ok(files)
}

pub fn estimate_export_bytes(files: &[ExportFile], m: &Media, mode: ExportMode) -> u64 {
    let total_dur: f64 = files.iter().map(|f| (f.end - f.start).max(0.0)).sum();
    let mut rate = if m.duration > 0.0 {
        m.size_bytes as f64 / m.duration
    } else {
        500_000.0
    };
    if mode == ExportMode::Exact {
        let floor = (m.width as f64) * (m.height as f64) * m.fps.max(30.0) * 0.012;
        rate = (rate * 1.5).max(floor);
    }
    (total_dur * rate * 1.05) as u64
}

pub fn check_disk_space(dir: &Path, need_bytes: u64) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    if let Ok(free) = fs2::available_space(dir) {
        if need_bytes > free {
            return Err(FfmpegError::Message(format!(
                "This export needs about {:.1} GB, but only {:.1} GB is free.",
                need_bytes as f64 / 1e9,
                free as f64 / 1e9
            )));
        }
    }
    Ok(())
}

/// Runs a complete export job atomically (writes `.tmp` then renames; never touches the original VOD).
pub fn run_export(
    ff: &Ffmpeg,
    source_path: &Path,
    media: &Media,
    mut job: ExportJob,
    cancel: &AtomicBool,
    mut on_update: impl FnMut(&ExportJob),
) -> ExportJob {
    let began = Instant::now();
    let total_dur: f64 = job
        .files
        .iter()
        .map(|f| (f.end - f.start).max(0.1))
        .sum::<f64>()
        .max(0.1);
    let mut done_dur = 0.0f64;

    if let Err(e) = check_disk_space(
        &job.output_dir,
        estimate_export_bytes(&job.files, media, job.mode),
    ) {
        job.state = ExportState::Failed;
        job.error = Some(e.to_string());
        on_update(&job);
        return job;
    }

    let hw_enc = if job.mode == ExportMode::Exact {
        ff.hw_encoder().to_string()
    } else {
        String::new()
    };

    let mut any_failed = false;
    for idx in 0..job.files.len() {
        if cancel.load(Ordering::Relaxed) {
            for rest in &mut job.files[idx..] {
                rest.state = ExportState::Canceled;
            }
            job.state = ExportState::Canceled;
            job.elapsed_seconds = began.elapsed().as_secs_f64();
            on_update(&job);
            return job;
        }

        let start = job.files[idx].start;
        let end = job.files[idx].end;
        let dur = (end - start).max(0.1);
        let dest = job.files[idx].path.clone();

        if job.mode == ExportMode::Fast {
            job.files[idx].actual_start = ff.keyframe_before(source_path, media, start);
        } else {
            job.files[idx].actual_start = Some(start);
        }
        job.files[idx].state = ExportState::Running;
        on_update(&job);

        let res = export_one_file(
            ff,
            source_path,
            media,
            &dest,
            start,
            end,
            job.mode,
            &hw_enc,
            cancel,
            |file_done_s| {
                let p = (file_done_s / dur).clamp(0.0, 1.0);
                job.files[idx].progress = p;
                let cur_done = done_dur + file_done_s.min(dur);
                let elapsed = began.elapsed().as_secs_f64();
                job.progress = (cur_done / total_dur).clamp(0.0, 1.0);
                job.elapsed_seconds = elapsed;
                job.speed = if elapsed > 0.05 { cur_done / elapsed } else { 0.0 };
                job.eta_seconds = if job.speed > 0.05 {
                    Some(((total_dur - cur_done) / job.speed).max(0.0))
                } else {
                    None
                };
                on_update(&job);
            },
        );

        match res {
            Ok(size) => {
                job.files[idx].state = ExportState::Done;
                job.files[idx].progress = 1.0;
                job.files[idx].size_bytes = size;
                done_dur += dur;
            }
            Err(FfmpegError::Canceled) => {
                job.files[idx].state = ExportState::Canceled;
                for rest in &mut job.files[idx + 1..] {
                    rest.state = ExportState::Canceled;
                }
                job.state = ExportState::Canceled;
                job.elapsed_seconds = began.elapsed().as_secs_f64();
                on_update(&job);
                return job;
            }
            Err(e) => {
                any_failed = true;
                job.files[idx].state = ExportState::Failed;
                job.files[idx].error = Some(e.to_string());
                done_dur += dur;
            }
        }
        job.progress = (done_dur / total_dur).clamp(0.0, 1.0);
        job.elapsed_seconds = began.elapsed().as_secs_f64();
        on_update(&job);
    }

    job.state = if any_failed {
        ExportState::Failed
    } else {
        ExportState::Done
    };
    job.progress = 1.0;
    job.eta_seconds = Some(0.0);
    job.elapsed_seconds = began.elapsed().as_secs_f64();
    on_update(&job);
    job
}

#[allow(clippy::too_many_arguments)]
fn export_one_file(
    ff: &Ffmpeg,
    source_path: &Path,
    media: &Media,
    dest: &Path,
    start: f64,
    end: f64,
    mode: ExportMode,
    hw_enc: &str,
    cancel: &AtomicBool,
    mut on_progress_s: impl FnMut(f64),
) -> Result<u64> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let ext = dest
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("mp4");
    let stem = dest
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("clip");
    let tmp = dest.with_file_name(format!(".{stem}.tmp.{ext}"));
    let _ = std::fs::remove_file(&tmp);

    let dur = (end - start).max(0.1);
    let is_mp4 = ext.eq_ignore_ascii_case("mp4") || ext.eq_ignore_ascii_case("mov");

    let run_attempt = |encoder: Option<&str>, use_cuda_decode: bool, cb: &mut dyn FnMut(f64)| -> Result<()> {
        let mut args: Vec<String> = vec![
            "-hide_banner".into(),
            "-nostdin".into(),
            "-v".into(),
            "error".into(),
            "-progress".into(),
            "pipe:1".into(),
            "-y".into(),
        ];
        if use_cuda_decode {
            args.extend(["-hwaccel".into(), "cuda".into()]);
        }
        match mode {
            ExportMode::Fast => {
                args.extend([
                    "-ss".into(),
                    fmt_secs(start),
                    "-i".into(),
                    input_arg(source_path),
                    "-t".into(),
                    fmt_secs(dur),
                    "-map".into(),
                    "0:v:0".into(),
                    "-map".into(),
                    "0:a?".into(),
                    "-c".into(),
                    "copy".into(),
                    "-avoid_negative_ts".into(),
                    "make_zero".into(),
                ]);
            }
            ExportMode::Exact => {
                // Fast keyframe pre-seek + accurate post-seek trim
                let pre = (start - 10.0).max(0.0);
                let post = start - pre;
                args.extend([
                    "-ss".into(),
                    fmt_secs(pre),
                    "-i".into(),
                    input_arg(source_path),
                    "-ss".into(),
                    fmt_secs(post),
                    "-t".into(),
                    fmt_secs(dur),
                    "-map".into(),
                    "0:v:0".into(),
                    "-map".into(),
                    "0:a?".into(),
                ]);
                let enc = encoder.unwrap_or("libx264");
                for a in Ffmpeg::encoder_args(enc) {
                    args.push(a.to_string());
                }
                if media.audio_tracks > 0 {
                    args.extend(["-c:a".into(), "aac".into(), "-b:a".into(), "192k".into()]);
                }
            }
        }
        if is_mp4 {
            args.extend(["-movflags".into(), "+faststart".into()]);
        }
        args.push(tmp.to_string_lossy().to_string());

        let mut cmd = Command::new(&ff.ffmpeg);
        configure_command(&mut cmd);
        cmd.args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = cmd.spawn()?;
        let stdout = child.stdout.take().unwrap();
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        while reader.read_line(&mut line)? > 0 {
            if cancel.load(Ordering::Relaxed) {
                let _ = child.kill();
                let _ = child.wait();
                let _ = std::fs::remove_file(&tmp);
                return Err(FfmpegError::Canceled);
            }
            if let Some(us_str) = line.trim().strip_prefix("out_time_us=") {
                if let Ok(us) = us_str.parse::<i64>() {
                    if us >= 0 {
                        cb(us as f64 / 1_000_000.0);
                    }
                }
            }
            line.clear();
        }
        let out = child.wait_with_output()?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            let msg = err.lines().rev().take(3).collect::<Vec<_>>().join(" / ");
            let _ = std::fs::remove_file(&tmp);
            return Err(FfmpegError::Message(format!("FFmpeg export failed: {msg}")));
        }
        Ok(())
    };

    let attempt_res = match mode {
        ExportMode::Fast => run_attempt(None, false, &mut on_progress_s),
        ExportMode::Exact => {
            if hw_enc == "h264_nvenc" {
                let use_cuda = matches!(media.video_codec.as_str(), "h264" | "hevc" | "vp9" | "av1");
                if use_cuda {
                    run_attempt(Some("h264_nvenc"), true, &mut on_progress_s)
                        .or_else(|e| {
                            if matches!(e, FfmpegError::Canceled) {
                                Err(e)
                            } else {
                                run_attempt(Some("h264_nvenc"), false, &mut on_progress_s)
                            }
                        })
                        .or_else(|e| {
                            if matches!(e, FfmpegError::Canceled) {
                                Err(e)
                            } else {
                                run_attempt(Some("libx264"), false, &mut on_progress_s)
                            }
                        })
                } else {
                    run_attempt(Some("h264_nvenc"), false, &mut on_progress_s).or_else(|e| {
                        if matches!(e, FfmpegError::Canceled) {
                            Err(e)
                        } else {
                            run_attempt(Some("libx264"), false, &mut on_progress_s)
                        }
                    })
                }
            } else if hw_enc != "libx264" {
                run_attempt(Some(hw_enc), false, &mut on_progress_s).or_else(|e| {
                    if matches!(e, FfmpegError::Canceled) {
                        Err(e)
                    } else {
                        run_attempt(Some("libx264"), false, &mut on_progress_s)
                    }
                })
            } else {
                run_attempt(Some("libx264"), false, &mut on_progress_s)
            }
        }
    };

    attempt_res?;
    std::fs::rename(&tmp, dest)?;
    let size = std::fs::metadata(dest).map(|m| m.len()).unwrap_or(0);
    Ok(size)
}
