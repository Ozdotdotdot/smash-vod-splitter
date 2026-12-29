use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use vod_core::export::{plan_export, run_export};
use vod_core::ffmpeg::Ffmpeg;
use vod_core::scan::scan_video;
use vod_core::types::{ExportJob, ExportMode, ExportState, Project};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("usage:");
        eprintln!("  vod-cli scan <video>");
        eprintln!("  vod-cli seek-bench <video>");
        eprintln!("  vod-cli export-bench <video> <out-dir> [fast|exact]");
        std::process::exit(2);
    }

    let ff = Ffmpeg::find().expect("ffmpeg not found");
    let cmd = args[1].as_str();
    let path = PathBuf::from(&args[2]);
    let media = ff.probe(&path).expect("probe failed");
    let cancel = AtomicBool::new(false);

    match cmd {
        "scan" => {
            let t0 = Instant::now();
            let res = scan_video(&ff, &path, &media, None, &cancel, |_| {}).expect("scan failed");
            let wall = t0.elapsed().as_secs_f64();
            let speed = media.duration / wall.max(1e-6);

            let out = serde_json::json!({
                "file": path,
                "duration_s": media.duration,
                "scan_s": wall,
                "realtime_x": speed,
                "boxes": res.boxes.len(),
                "dropped": res.dropped_count,
                "phases": res.phases,
                "sets": res.sets.iter().map(|s| serde_json::json!({
                    "id": s.id,
                    "start": s.start,
                    "end": s.end,
                    "confidence": s.confidence,
                    "flags": s.flags,
                })).collect::<Vec<_>>(),
                "games": res.games.iter().map(|g| serde_json::json!({
                    "id": g.id,
                    "set_id": g.set_id,
                    "start": g.start,
                    "end": g.end,
                    "go": g.go,
                    "stop": g.stop,
                    "confidence": g.confidence,
                    "flags": g.flags,
                })).collect::<Vec<_>>(),
            });
            println!("{}", serde_json::to_string_pretty(&out).unwrap());
        }
        "seek-bench" => {
            let points: Vec<f64> = (1..=6)
                .map(|i| media.duration * (i as f64) / 7.0)
                .collect();
            let mut single_ms = Vec::new();
            for &t in &points {
                let s = Instant::now();
                let f = ff.extract_bgra_frame(&path, &media, t, 960).expect("seek failed");
                assert_eq!(f.bgra.len(), (f.width * f.height * 4) as usize);
                single_ms.push(s.elapsed().as_secs_f64() * 1000.0);
            }
            // Coalesced 5-frame edge filmstrip (0.5 s spacing around mid-video)
            let mid = media.duration * 0.5;
            let strip: Vec<f64> = (-2..=2).map(|k| mid + k as f64 * 0.5).collect();
            let sb = Instant::now();
            let frames = ff
                .extract_bgra_batch(&path, &media, &strip, 320, &cancel)
                .expect("batch failed");
            let batch_ms = sb.elapsed().as_secs_f64() * 1000.0;
            let got = frames.iter().filter(|f| f.is_some()).count();

            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "single_960w_ms": single_ms,
                    "single_960w_median_ms": median_f64(&single_ms),
                    "batch_5x320w_ms": batch_ms,
                    "batch_got": got,
                }))
                .unwrap()
            );
        }
        "export-bench" => {
            let out_dir = PathBuf::from(args.get(3).expect("missing out-dir"));
            let mode = match args.get(4).map(String::as_str).unwrap_or("fast") {
                "exact" => ExportMode::Exact,
                _ => ExportMode::Fast,
            };
            let res = scan_video(&ff, &path, &media, None, &cancel, |_| {}).expect("scan failed");
            let mut proj = Project::new("bench".into(), path.clone(), media.clone());
            proj.games = res.games;
            proj.sets = res.sets;
            let set_ids: Vec<String> = proj.sets.iter().take(1).map(|s| s.id.clone()).collect();
            let files = plan_export(&proj, &[], &set_ids, &out_dir, mode).expect("plan failed");
            let job = ExportJob {
                id: "bench".into(),
                state: ExportState::Running,
                output_dir: out_dir,
                mode,
                progress: 0.0,
                speed: 0.0,
                eta_seconds: None,
                elapsed_seconds: 0.0,
                files,
                error: None,
            };
            let done = run_export(&ff, &path, &media, job, &cancel, |_| {});
            println!("{}", serde_json::to_string_pretty(&done).unwrap());
        }
        other => {
            eprintln!("unknown subcommand: {other}");
            std::process::exit(2);
        }
    }
}

fn median_f64(v: &[f64]) -> f64 {
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.total_cmp(b));
    let n = s.len();
    if n == 0 {
        0.0
    } else {
        (s[n / 2] + s[(n - 1) / 2]) / 2.0
    }
}
