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
/// - macOS: Apple Vision (`VNRecognizeTextRequest`) in a single batch.
/// - Windows: native WinRT `Windows.Media.Ocr.OcrEngine` in a single hidden batch.
/// - Other platforms (or if OS OCR is unavailable): returns empty entries cleanly
///   (Start.gg alignment still works via game counts + gaps + timestamps).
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
    #[cfg(target_os = "windows")]
    {
        read_game_players_windows(ff, video_path, media, games)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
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

#[cfg(any(target_os = "macos", target_os = "windows"))]
#[derive(Deserialize)]
struct OcrRow {
    p1: String,
    p2: String,
    sb: String,
    tokens: Vec<String>,
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn extract_ocr_frames(
    ff: &Ffmpeg,
    video_path: &Path,
    media: &Media,
    games: &[Game],
    tmp_dir: &Path,
) -> Vec<Option<std::path::PathBuf>> {
    use rayon::prelude::*;
    use std::process::{Command, Stdio};

    games
        .par_iter()
        .enumerate()
        .map(|(i, g)| {
            let t = (g.go + 4.0)
                .min((g.end - 1.0).max(g.start))
                .clamp(0.0, media.duration);
            let out = tmp_dir.join(format!("g{i:03}.jpg"));
            let mut cmd = Command::new(&ff.ffmpeg);
            crate::ffmpeg::configure_command(&mut cmd);
            let status = cmd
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
        .collect()
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn apply_ocr_json(games: &[Game], stdout: &[u8]) -> Vec<GameOcr> {
    let mut out_vec: Vec<GameOcr> = games
        .iter()
        .map(|g| GameOcr {
            game_id: g.id.clone(),
            ..Default::default()
        })
        .collect();
    if let Ok(rows) = serde_json::from_slice::<Vec<OcrRow>>(stdout) {
        for (dst, row) in out_vec.iter_mut().zip(rows.into_iter()) {
            dst.p1_hud = row.p1;
            dst.p2_hud = row.p2;
            dst.scoreboard = row.sb;
            dst.raw_tokens = row.tokens;
        }
    }
    out_vec
}

#[cfg(target_os = "macos")]
fn read_game_players_macos(
    ff: &Ffmpeg,
    video_path: &Path,
    media: &Media,
    games: &[Game],
) -> Vec<GameOcr> {
    use std::process::Command;

    let tmp_dir = std::env::temp_dir().join(format!("vod-ocr-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&tmp_dir);
    let img_paths = extract_ocr_frames(ff, video_path, media, games, &tmp_dir);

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

    let out_vec = match cmd.output() {
        Ok(output) if output.status.success() => apply_ocr_json(games, &output.stdout),
        _ => apply_ocr_json(games, &[]),
    };

    let _ = std::fs::remove_dir_all(&tmp_dir);
    out_vec
}

#[cfg(target_os = "windows")]
fn read_game_players_windows(
    ff: &Ffmpeg,
    video_path: &Path,
    media: &Media,
    games: &[Game],
) -> Vec<GameOcr> {
    use std::process::{Command, Stdio};

    if games.is_empty() {
        return Vec::new();
    }
    let tmp_dir = std::env::temp_dir().join(format!("vod-ocr-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&tmp_dir);
    let img_paths = extract_ocr_frames(ff, video_path, media, games, &tmp_dir);

    let list_path = tmp_dir.join("frames.txt");
    let list_body = img_paths
        .iter()
        .map(|p| {
            p.as_ref()
                .map(|path| {
                    crate::ffmpeg::strip_verbatim(path.clone())
                        .to_string_lossy()
                        .into_owned()
                })
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join("\n");
    let _ = std::fs::write(&list_path, list_body);

    // Native Windows 10/11 WinRT OCR (`Windows.Media.Ocr.OcrEngine`) in a single hidden batch.
    let ps_src = r#"
param([string]$ListPath)
$ErrorActionPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8

Add-Type -AssemblyName System.Runtime.WindowsRuntime
$null = [Windows.Storage.StorageFile, Windows.Storage, ContentType = WindowsRuntime]
$null = [Windows.Storage.FileAccessMode, Windows.Storage, ContentType = WindowsRuntime]
$null = [Windows.Graphics.Imaging.BitmapDecoder, Windows.Graphics.Imaging, ContentType = WindowsRuntime]
$null = [Windows.Graphics.Imaging.BitmapTransform, Windows.Graphics.Imaging, ContentType = WindowsRuntime]
$null = [Windows.Graphics.Imaging.BitmapBounds, Windows.Graphics.Imaging, ContentType = WindowsRuntime]
$null = [Windows.Graphics.Imaging.BitmapPixelFormat, Windows.Graphics.Imaging, ContentType = WindowsRuntime]
$null = [Windows.Graphics.Imaging.BitmapAlphaMode, Windows.Graphics.Imaging, ContentType = WindowsRuntime]
$null = [Windows.Graphics.Imaging.ExifOrientationMode, Windows.Graphics.Imaging, ContentType = WindowsRuntime]
$null = [Windows.Graphics.Imaging.ColorManagementMode, Windows.Graphics.Imaging, ContentType = WindowsRuntime]
$null = [Windows.Graphics.Imaging.SoftwareBitmap, Windows.Graphics.Imaging, ContentType = WindowsRuntime]
$null = [Windows.Media.Ocr.OcrEngine, Windows.Foundation, ContentType = WindowsRuntime]
$null = [Windows.Media.Ocr.OcrResult, Windows.Foundation, ContentType = WindowsRuntime]

$asTaskGeneric = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {
    $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1'
})[0]

function Await($WinRtTask, $ResultType) {
    $asTask = $asTaskGeneric.MakeGenericMethod($ResultType)
    $netTask = $asTask.Invoke($null, @($WinRtTask))
    $netTask.Wait(-1) | Out-Null
    $netTask.Result
}

$engine = [Windows.Media.Ocr.OcrEngine]::TryCreateFromUserProfileLanguages()
if ($null -eq $engine) {
    Write-Output '[]'
    exit 0
}

function OcrCrop($decoder, [uint32]$x, [uint32]$y, [uint32]$w, [uint32]$h) {
    $bounds = New-Object Windows.Graphics.Imaging.BitmapBounds
    $bounds.X = $x
    $bounds.Y = $y
    $bounds.Width = $w
    $bounds.Height = $h
    $tx = New-Object Windows.Graphics.Imaging.BitmapTransform
    $tx.Bounds = $bounds
    $bmp = Await ($decoder.GetSoftwareBitmapAsync(
        [Windows.Graphics.Imaging.BitmapPixelFormat]::Bgra8,
        [Windows.Graphics.Imaging.BitmapAlphaMode]::Premultiplied,
        $tx,
        [Windows.Graphics.Imaging.ExifOrientationMode]::IgnoreExifOrientation,
        [Windows.Graphics.Imaging.ColorManagementMode]::DoNotColorManage
    )) ([Windows.Graphics.Imaging.SoftwareBitmap])
    $res = Await ($engine.RecognizeAsync($bmp)) ([Windows.Media.Ocr.OcrResult])
    $lines = @()
    foreach ($line in $res.Lines) {
        $txt = $line.Text.Trim()
        if ($txt.Length -gt 0) { $lines += $txt }
    }
    return ,$lines
}

$paths = Get-Content -LiteralPath $ListPath -Encoding UTF8
$results = @()
foreach ($p in $paths) {
    if ([string]::IsNullOrWhiteSpace($p) -or -not (Test-Path -LiteralPath $p)) {
        $results += [pscustomobject]@{ p1 = ''; p2 = ''; sb = ''; tokens = @() }
        continue
    }
    try {
        $file = Await ([Windows.Storage.StorageFile]::GetFileFromPathAsync($p)) ([Windows.Storage.StorageFile])
        $stream = Await ($file.OpenAsync([Windows.Storage.FileAccessMode]::Read)) ([Windows.Storage.Streams.IRandomAccessStream])
        $decoder = Await ([Windows.Graphics.Imaging.BitmapDecoder]::CreateAsync($stream)) ([Windows.Graphics.Imaging.BitmapDecoder])
        $w = [double]$decoder.PixelWidth
        $h = [double]$decoder.PixelHeight
        $sb = OcrCrop $decoder 0 0 ([uint32]$w) ([uint32]($h * 0.14))
        $p1 = OcrCrop $decoder ([uint32]($w * 0.22)) ([uint32]($h * 0.88)) ([uint32]($w * 0.18)) ([uint32]($h * 0.08))
        $p2 = OcrCrop $decoder ([uint32]($w * 0.60)) ([uint32]($h * 0.88)) ([uint32]($w * 0.18)) ([uint32]($h * 0.08))
        $all = @()
        $all += $sb
        $all += $p1
        $all += $p2
        $stream.Dispose()
        $results += [pscustomobject]@{
            p1 = ($p1 -join ' ')
            p2 = ($p2 -join ' ')
            sb = ($sb -join ' · ')
            tokens = $all
        }
    } catch {
        $results += [pscustomobject]@{ p1 = ''; p2 = ''; sb = ''; tokens = @() }
    }
}
$json = ConvertTo-Json -InputObject @($results) -Depth 4 -Compress
if ($results.Count -eq 0) {
    Write-Output '[]'
} elseif ($results.Count -eq 1) {
    Write-Output "[$json]"
} else {
    Write-Output $json
}
"#;

    let script_path = tmp_dir.join("winrt_ocr.ps1");
    let _ = std::fs::write(&script_path, ps_src);

    let mut cmd = Command::new("powershell.exe");
    crate::ffmpeg::configure_command(&mut cmd);
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-File",
    ])
    .arg(&script_path)
    .arg(&list_path)
    .stdin(Stdio::null())
    .stderr(Stdio::null());

    let out_vec = match cmd.output() {
        Ok(output) if output.status.success() => apply_ocr_json(games, &output.stdout),
        _ => apply_ocr_json(games, &[]),
    };

    let _ = std::fs::remove_dir_all(&tmp_dir);
    out_vec
}
