use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Flag {
    pub code: String,
    pub message: String,
}

impl Flag {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Media {
    pub size_bytes: u64,
    pub duration: f64,
    pub start_time: f64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub video_codec: String,
    pub pix_fmt: String,
    pub audio_codec: String,
    pub audio_tracks: usize,
}

impl Media {
    pub fn frame_step(&self) -> f64 {
        if self.fps > 0.0 {
            1.0 / self.fps
        } else {
            1.0 / 60.0
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Game {
    pub id: String,
    pub start: f64,
    pub end: f64,
    pub go: f64,
    pub stop: f64,
    pub start_confidence: f64,
    pub end_confidence: f64,
    pub confidence: f64,
    pub flags: Vec<Flag>,
    pub label: String,
    pub included: bool,
    pub checked: bool,
    pub set_id: Option<String>,
    pub same_as_prev: Option<f64>,
    #[serde(default)]
    pub recommended_split: Option<String>,
    #[serde(default)]
    pub ocr_players: Option<String>,
}

impl Game {
    pub fn needs_check(&self) -> bool {
        self.included && !self.checked && (self.confidence < 0.85 || !self.flags.is_empty())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VodSet {
    pub id: String,
    pub label: String,
    pub start: f64,
    pub end: f64,
    pub confidence: f64,
    pub flags: Vec<Flag>,
    pub included: bool,
    pub checked: bool,
}

impl VodSet {
    pub fn needs_check(&self) -> bool {
        self.included && !self.checked && (self.confidence < 0.85 || !self.flags.is_empty())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Signal {
    pub step: f64,
    pub values: Vec<f32>,
}

#[derive(Debug, Clone)]
pub struct BgraFrame {
    pub width: u32,
    pub height: u32,
    pub pts: f64,
    /// Raw BGRA bytes (4 bytes per pixel), ready for GPUI `RenderImage` with zero swizzle.
    pub bgra: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExportMode {
    Fast,
    Exact,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExportKind {
    Game,
    Set,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExportState {
    Queued,
    Running,
    Done,
    Failed,
    Canceled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportFile {
    pub kind: ExportKind,
    pub id: String,
    pub name: String,
    pub path: PathBuf,
    pub start: f64,
    pub end: f64,
    pub actual_start: Option<f64>,
    pub state: ExportState,
    pub progress: f64,
    pub size_bytes: u64,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportJob {
    pub id: String,
    pub state: ExportState,
    pub output_dir: PathBuf,
    pub mode: ExportMode,
    pub progress: f64,
    pub speed: f64,
    pub eta_seconds: Option<f64>,
    pub elapsed_seconds: f64,
    pub files: Vec<ExportFile>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PhaseTime {
    pub name: String,
    pub seconds: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanProgress {
    pub phase: String,
    pub overall: f64,
    pub phase_progress: f64,
    pub scanned_to: f64,
    pub speed: f64,
    pub eta_seconds: Option<f64>,
    pub elapsed_seconds: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Project {
    pub version: u32,
    pub id: String,
    pub path: PathBuf,
    pub media: Media,
    pub games: Vec<Game>,
    pub sets: Vec<VodSet>,
    pub signal: Signal,
    pub warnings: Vec<String>,
    pub output_dir: Option<PathBuf>,
    pub export_mode: ExportMode,
    pub exports: Vec<ExportJob>,
    #[serde(default)]
    pub startgg_url: Option<String>,
    /// Name of the matched bracket's tournament.
    #[serde(default)]
    pub tournament_name: Option<String>,
    pub updated_unix: i64,
}

impl Project {
    pub fn new(id: String, path: PathBuf, media: Media) -> Self {
        let default_out = path
            .parent()
            .map(|p| {
                let stem = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("clips");
                p.join(format!("{stem} - clips"))
            });
        Self {
            version: 2,
            id,
            path,
            media,
            games: Vec::new(),
            sets: Vec::new(),
            signal: Signal::default(),
            warnings: Vec::new(),
            output_dir: default_out,
            export_mode: ExportMode::Fast,
            exports: Vec::new(),
            startgg_url: None,
            tournament_name: None,
            updated_unix: now_unix(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecentItem {
    pub id: String,
    pub path: PathBuf,
    pub name: String,
    pub duration: f64,
    pub game_count: usize,
    pub set_count: usize,
    pub updated_unix: i64,
}

pub fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn format_timecode(secs: f64) -> String {
    let s = secs.max(0.0);
    let total_ms = (s * 100.0).round() as u64;
    let cs = total_ms % 100;
    let total_s = total_ms / 100;
    let sec = total_s % 60;
    let total_m = total_s / 60;
    let min = total_m % 60;
    let hr = total_m / 60;
    if hr > 0 {
        format!("{hr}:{min:02}:{sec:02}.{cs:02}")
    } else {
        format!("{min}:{sec:02}.{cs:02}")
    }
}

pub fn format_hms(secs: f64) -> String {
    let total_s = secs.max(0.0).round() as u64;
    let sec = total_s % 60;
    let total_m = total_s / 60;
    let min = total_m % 60;
    let hr = total_m / 60;
    if hr > 0 {
        format!("{hr}:{min:02}:{sec:02}")
    } else {
        format!("{min}:{sec:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projects_saved_before_tournament_names_still_load() {
        let mut p = Project::new("id".into(), "/v/a.mp4".into(), Media::default());
        p.tournament_name = Some("Supernova 2026".into());
        let mut json = serde_json::to_value(&p).unwrap();
        let back: Project = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(back.tournament_name.as_deref(), Some("Supernova 2026"));

        json.as_object_mut().unwrap().remove("tournament_name");
        let old: Project = serde_json::from_value(json).unwrap();
        assert_eq!(old.tournament_name, None);
    }
}
