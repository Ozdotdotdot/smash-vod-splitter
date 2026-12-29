use serde::{Deserialize, Serialize};
use std::path::Path;

use crate::ffmpeg::Ffmpeg;
use crate::types::{Game, Media};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GameOcr {
    pub game_id: String,
    pub p1_hud: String,
    pub p2_hud: String,
    pub scoreboard: String,
    pub raw_tokens: Vec<String>,
}

impl GameOcr {
    /// Returns a clean `P1 vs P2` string only when both in-game Smash HUD tags were read cleanly.
    pub fn summary(&self) -> Option<String> {
        let p1 = self.p1_hud.trim();
        let p2 = self.p2_hud.trim();
        if !p1.is_empty() && !p2.is_empty() && p1.len() <= 24 && p2.len() <= 24 {
            return Some(format!("{p1} vs {p2}"));
        }
        None
    }
}

/// Reads player tags / scoreboard text for each game.
/// On macOS, uses Apple's native Vision framework (`VNRecognizeTextRequest`) in a single fast batch.
/// On other platforms, returns empty entries (Start.gg alignment still works via game counts + gaps + timestamps).
pub fn read_game_players(
    ff: &Ffmpeg,
    video_path: &Path,
    media: &Media,
    games: &[Game],
) -> Vec<GameOcr> {
    #[cfg(target_os = "macos")]
    {
        read_game_players_macos(ff, video_path, media, games)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (ff, video_path, media);
        games
            .iter()
            .map(|g| GameOcr {
                game_id: g.id.clone(),
                ..Default::default()
            })
            .collect()
    }
}

#[cfg(target_os = "macos")]
fn read_game_players_macos(
    ff: &Ffmpeg,
    video_path: &Path,
    media: &Media,
    games: &[Game],
) -> Vec<GameOcr> {
    use rayon::prelude::*;
    use std::process::{Command, Stdio};

    let tmp_dir = std::env::temp_dir().join(format!("vod-ocr-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&tmp_dir);

    // Extract 1 JPEG per game at `go + 4s` (in-game HUD + top scoreboard visible) in parallel.
    let img_paths: Vec<Option<std::path::PathBuf>> = games
        .par_iter()
        .enumerate()
        .map(|(i, g)| {
            let t = (g.go + 4.0).min((g.end - 1.0).max(g.start)).clamp(0.0, media.duration);
            let out = tmp_dir.join(format!("g{i:03}.jpg"));
            let status = Command::new(&ff.ffmpeg)
                .args([
                    "-hide_banner",
                    "-nostdin",
                    "-v",
                    "error",
                    "-an",
                    "-sn",
                    "-dn",
                    "-ss",
                    &crate::ffmpeg::fmt_secs(t),
                    "-i",
                    &crate::ffmpeg::input_arg(video_path),
                    "-map",
                    "0:v:0",
                    "-frames:v",
                    "1",
                    "-vf",
                    "scale=1280:720:flags=fast_bilinear",
                    "-q:v",
                    "4",
                    "-y",
                ])
                .arg(&out)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            if status.map(|s| s.success()).unwrap_or(false) && out.is_file() {
                Some(out)
            } else {
                None
            }
        })
        .collect();

    // Run a single Apple Vision batch script over all extracted frames (~15 ms/frame on Neural Engine).
    let swift_src = r#"
import Foundation
import Vision
import AppKit

func ocrCrop(_ cg: CGImage, _ rect: CGRect) -> [String] {
    guard let cropped = cg.cropping(to: rect) else { return [] }
    let req = VNRecognizeTextRequest()
    req.recognitionLevel = .fast
    req.usesLanguageCorrection = false
    let handler = VNImageRequestHandler(cgImage: cropped, options: [:])
    try? handler.perform([req])
    guard let obs = req.results else { return [] }
    return obs.compactMap { $0.topCandidates(1).first?.string.trimmingCharacters(in: .whitespacesAndNewlines) }
        .filter { !$0.isEmpty }
}

var results: [[String: Any]] = []
for arg in CommandLine.arguments.dropFirst() {
    guard let img = NSImage(contentsOfFile: arg),
          let cg = img.cgImage(forProposedRect: nil, context: nil, hints: nil) else {
        results.append(["p1": "", "p2": "", "sb": "", "tokens": []])
        continue
    }
    let w = CGFloat(cg.width)
    let h = CGFloat(cg.height)
    // Top scoreboard bar (top 14%)
    let sb = ocrCrop(cg, CGRect(x: 0, y: 0, width: w, height: h * 0.14))
    // In-game Smash P1 & P2 nameplates (bottom HUD)
    let p1 = ocrCrop(cg, CGRect(x: w * 0.22, y: h * 0.88, width: w * 0.18, height: h * 0.08))
    let p2 = ocrCrop(cg, CGRect(x: w * 0.60, y: h * 0.88, width: w * 0.18, height: h * 0.08))
    var all: [String] = []
    all.append(contentsOf: sb)
    all.append(contentsOf: p1)
    all.append(contentsOf: p2)
    results.append([
        "p1": p1.joined(separator: " "),
        "p2": p2.joined(separator: " "),
        "sb": sb.joined(separator: " · "),
        "tokens": all
    ])
}
if let data = try? JSONSerialization.data(withJSONObject: results),
   let str = String(data: data, encoding: .utf8) {
    print(str)
}
"#;

    let script_path = tmp_dir.join("vision_ocr.swift");
    let _ = std::fs::write(&script_path, swift_src);

    let mut cmd = Command::new("/usr/bin/swift");
    cmd.arg(&script_path);
    for p in &img_paths {
        match p {
            Some(path) => {
                cmd.arg(path);
            }
            None => {
                cmd.arg("/nonexistent");
            }
        }
    }

    let mut out_vec: Vec<GameOcr> = games
        .iter()
        .map(|g| GameOcr {
            game_id: g.id.clone(),
            ..Default::default()
        })
        .collect();

    if let Ok(output) = cmd.output() {
        if output.status.success() {
            #[derive(Deserialize)]
            struct Row {
                p1: String,
                p2: String,
                sb: String,
                tokens: Vec<String>,
            }
            if let Ok(rows) = serde_json::from_slice::<Vec<Row>>(&output.stdout) {
                for (dst, row) in out_vec.iter_mut().zip(rows.into_iter()) {
                    dst.p1_hud = row.p1;
                    dst.p2_hud = row.p2;
                    dst.scoreboard = row.sb;
                    dst.raw_tokens = row.tokens;
                }
            }
        }
    }

    let _ = std::fs::remove_dir_all(&tmp_dir);
    out_vec
}
