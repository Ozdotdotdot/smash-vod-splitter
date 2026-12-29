#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod editor;
mod export_view;
mod image_util;
mod menus;
mod sidebar;
mod text_edit;
mod theme;
mod timeline;
mod welcome;
mod widgets;

use gpui::{
    App, Bounds, Context, DispatchPhase, Entity, ExternalPaths, FocusHandle, Focusable,
    KeyDownEvent, MouseButton, MouseMoveEvent, MouseUpEvent, PathPromptOptions, Pixels,
    PlatformInput, ScrollHandle, WeakEntity, Window, WindowBounds, WindowOptions, canvas, div,
    point, prelude::*, px, size,
};
use gpui_platform::application;
use std::cell::Cell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use vod_core::export::{estimate_export_bytes, plan_export, run_export};
use vod_core::ffmpeg::Ffmpeg;
use vod_core::model::{Edge, EditorModel, Selection};
use vod_core::ocr::read_game_players;
use vod_core::player::VideoPlayer;
use vod_core::scan::{ScanResult, scan_video};
use vod_core::startgg::{align_games_to_bracket, apply_aligned_sets, fetch_bracket};
use vod_core::store::{Store, video_id};
use vod_core::types::{
    BgraFrame, ExportFile, ExportJob, ExportState, Game, Media, Project, RecentItem, ScanProgress,
    VodSet,
};

use crate::image_util::{TexturePool, bgra_to_render_image};
use crate::text_edit::{InlinePrompt, PromptSpec, TextInput};
use crate::theme::{Theme, ThemeMode};
use crate::timeline::{TimelineDrag, time_at};

#[derive(Clone, Copy, PartialEq, Eq)]
enum ExportScope {
    SetsAndGames,
    SetsOnly,
    GamesOnly,
}

enum ScanStatus {
    Running(ScanProgress),
    Finished(Result<ScanResult, String>),
}

struct EdgeBatchResult {
    gen_id: u64,
    times: Vec<f64>,
    frames: Vec<Option<BgraFrame>>,
}

/// What the open export sheet would write, worked out once per change and not on every frame.
struct ExportPlan {
    files: Result<Vec<ExportFile>, String>,
    bytes: u64,
    folder_exists: bool,
}

struct ThumbResult {
    key: String,
    frame: BgraFrame,
}

/// URL, regrouped games and named sets.
type StartGgOutcome = Result<(String, Vec<Game>, Vec<VodSet>), String>;

enum StartGgTask {
    Running,
    Done(StartGgOutcome),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tone {
    Info,
    Ok,
    /// Stays until dismissed or replaced.
    Error,
}

#[derive(Clone)]
struct Status {
    text: String,
    tone: Tone,
    at: Instant,
}

/// Files handed over by the desktop ("Open With"), waiting for the next tick.
type OpenRequests = Arc<Mutex<Vec<PathBuf>>>;

const STATUS_TTL: Duration = Duration::from_secs(8);

struct VodSplitterApp {
    focus_handle: FocusHandle,
    theme_mode: ThemeMode,
    ff: Result<Ffmpeg, String>,
    hw_encoder: String,
    store: Store,
    recents: Vec<RecentItem>,

    model: Option<EditorModel>,
    player: Option<VideoPlayer>,
    selected: Option<Selection>,
    /// Start of the selection when it was last shown. Finds its nearest neighbour once it is gone.
    selected_at: f64,
    last_frame_gen: u64,
    last_position: f64,
    last_playing: bool,

    textures: TexturePool,
    overview_bounds: Rc<Cell<Bounds<Pixels>>>,
    zoom_bounds: Rc<Cell<Bounds<Pixels>>>,
    drag: TimelineDrag,
    /// Seconds from the pointer to the grabbed cut, so a handle does not jump when grabbed.
    drag_offset: f64,
    /// Where the dragged handle is now. Becomes one trim when the button comes up.
    drag_cut: Option<(Edge, f64)>,

    open_requests: OpenRequests,

    // Welcome form
    onboarding_video: Option<PathBuf>,
    onboarding_size: u64,
    onboarding_url: TextInput,
    onboarding_url_focused: bool,
    /// The button went down in the focused field, so moving it selects text.
    onboarding_url_dragging: bool,

    // Active scan state
    scanning_path: Option<PathBuf>,
    scan_cancel: Option<Arc<AtomicBool>>,
    scan_shared: Option<Arc<Mutex<ScanStatus>>>,
    scan_progress: Option<ScanProgress>,
    confirm_rescan: bool,
    /// The project being rescanned, to go back to when the scan is cancelled or fails.
    rescan_from: Option<(EditorModel, Option<Selection>)>,

    // Edge filmstrip state (a frame step either side of each cut)
    edge_spacing_s: f64,
    edge_gen: u64,
    edge_cancel: Arc<AtomicBool>,
    edge_times: Vec<f64>,
    /// The frames on screen are from before the last trim.
    edge_loading: bool,
    edge_pending: Arc<Mutex<Option<EdgeBatchResult>>>,

    // Background game thumbnail queue
    thumb_queue: Arc<Mutex<Vec<ThumbResult>>>,
    thumb_cancel: Arc<AtomicBool>,
    thumbs_requested: HashSet<String>,

    // Export modal state
    export_open: bool,
    export_scope: ExportScope,
    export_cancel: Option<Arc<AtomicBool>>,
    export_shared: Option<Arc<Mutex<ExportJob>>>,
    export_job: Option<ExportJob>,
    export_error: Option<String>,
    export_plan: Option<ExportPlan>,
    /// Project and file name `export_job` came from. It can outlive its project on screen.
    export_project_id: Option<String>,
    export_source: String,
    /// The export has not been looked at since it ended, so the top bar still offers it.
    export_unseen: bool,

    // Sidebar shows only items that need review
    sidebar_review_only: bool,
    sidebar_scroll: ScrollHandle,
    /// Set until the selected row has been scrolled into view.
    sidebar_reveal: Rc<Cell<bool>>,

    // Inline prompt overlay (rename / paste set names / start.gg URL)
    prompt: Option<Entity<InlinePrompt>>,

    // Background Start.gg sync + OCR task
    startgg_task: Option<Arc<Mutex<StartGgTask>>>,
    /// Games as they were when the running match started, to spot edits made meanwhile.
    startgg_snapshot: Vec<Game>,
    /// Bracket to match as soon as the current scan or cached project is loaded.
    pending_startgg_url: Option<String>,

    status: Option<Status>,
}

impl VodSplitterApp {
    fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        initial_file: Option<PathBuf>,
        open_requests: OpenRequests,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);

        let ff = Ffmpeg::find().map_err(|e| e.to_string());
        let hw_encoder = ff
            .as_ref()
            .map(|f| f.hw_encoder().to_string())
            .unwrap_or_else(|_| "none".to_string());
        let store = Store::open_default();
        let recents = store.list_recents();
        let theme_mode = store.load_theme();
        widgets::sync_window_appearance(theme_mode, cx);

        let mut app = Self {
            focus_handle,
            theme_mode,
            ff,
            hw_encoder,
            store,
            recents,
            model: None,
            player: None,
            selected: None,
            selected_at: 0.0,
            last_frame_gen: 0,
            last_position: -1.0,
            last_playing: false,
            textures: TexturePool::default(),
            overview_bounds: Rc::new(Cell::new(Bounds::default())),
            zoom_bounds: Rc::new(Cell::new(Bounds::default())),
            drag: TimelineDrag::None,
            drag_offset: 0.0,
            drag_cut: None,
            open_requests,
            onboarding_video: None,
            onboarding_size: 0,
            onboarding_url: TextInput::default(),
            onboarding_url_focused: false,
            onboarding_url_dragging: false,
            scanning_path: None,
            scan_cancel: None,
            scan_shared: None,
            scan_progress: None,
            confirm_rescan: false,
            rescan_from: None,
            edge_spacing_s: 0.5,
            edge_gen: 0,
            edge_cancel: Arc::new(AtomicBool::new(false)),
            edge_times: Vec::new(),
            edge_loading: false,
            edge_pending: Arc::new(Mutex::new(None)),
            thumb_queue: Arc::new(Mutex::new(Vec::new())),
            thumb_cancel: Arc::new(AtomicBool::new(false)),
            thumbs_requested: HashSet::new(),
            export_open: false,
            export_scope: ExportScope::SetsAndGames,
            export_cancel: None,
            export_shared: None,
            export_job: None,
            export_error: None,
            export_plan: None,
            export_project_id: None,
            export_source: String::new(),
            export_unseen: false,
            sidebar_review_only: false,
            sidebar_scroll: ScrollHandle::new(),
            sidebar_reveal: Rc::new(Cell::new(false)),
            prompt: None,
            startgg_task: None,
            startgg_snapshot: Vec::new(),
            pending_startgg_url: None,
            status: None,
        };

        // 60 Hz UI pump synchronizing player BGRA frames, scan progress, edge strips, thumbnails & exports.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let keep_going = this.update(cx, |app, cx| {
                    app.tick(cx);
                });
                if keep_going.is_err() {
                    break;
                }
            }
        })
        .detach();

        if let Some(p) = initial_file {
            if p.is_file() {
                app.open_video(p, None, cx);
            }
        }
        app
    }

    fn theme(&self) -> Theme {
        Theme::for_mode(self.theme_mode)
    }

    fn set_theme(&mut self, mode: ThemeMode, cx: &mut Context<Self>) {
        if self.theme_mode == mode {
            return;
        }
        self.theme_mode = mode;
        widgets::sync_window_appearance(mode, cx);
        if let Err(e) = self.store.save_theme(mode) {
            self.set_status(Tone::Error, format!("Could not save appearance: {e}"));
        }
        cx.notify();
    }

    fn set_status(&mut self, tone: Tone, text: impl Into<String>) {
        self.status = Some(Status {
            text: text.into(),
            tone,
            at: Instant::now(),
        });
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        let mut dirty = false;

        let opened: Vec<PathBuf> = self
            .open_requests
            .lock()
            .map(|mut q| q.drain(..).collect())
            .unwrap_or_default();
        if let Some(path) = opened.into_iter().find(|p| p.is_file()) {
            self.accept_video(path, cx);
        }

        // 1. Sync video player frame & timecode
        if let Some(player) = &self.player {
            let snap = player.snapshot();
            if snap.frame_gen != self.last_frame_gen {
                self.last_frame_gen = snap.frame_gen;
                if let Some(frame) = snap.frame {
                    if let Some(ri) = bgra_to_render_image(&frame) {
                        self.textures.set_video_frame(ri);
                    }
                }
                dirty = true;
            }
            if (snap.position - self.last_position).abs() > 0.015 || snap.playing != self.last_playing
            {
                self.last_position = snap.position;
                self.last_playing = snap.playing;
                dirty = true;
            }
        }

        // 2. Sync background scan state
        let mut finished_scan: Option<Result<ScanResult, String>> = None;
        if let Some(shared) = &self.scan_shared {
            if let Ok(guard) = shared.try_lock() {
                match &*guard {
                    ScanStatus::Running(p) => {
                        self.scan_progress = Some(p.clone());
                        dirty = true;
                    }
                    ScanStatus::Finished(res) => {
                        finished_scan = Some(res.clone());
                    }
                }
            }
        }
        if let Some(res) = finished_scan {
            self.scan_shared = None;
            self.scan_cancel = None;
            self.scan_progress = None;
            let path = self.scanning_path.take();
            match res {
                Ok(scan_res) => {
                    if let Some(p) = path {
                        self.finish_scan(p, scan_res, cx);
                    }
                }
                Err(msg) => {
                    self.pending_startgg_url = None;
                    self.return_from_rescan(cx);
                    if msg != "canceled" {
                        self.set_status(Tone::Error, format!("Scan failed: {msg}"));
                    }
                }
            }
            dirty = true;
        }

        // 3. Sync edge strip frames
        if let Ok(mut guard) = self.edge_pending.try_lock() {
            if let Some(batch) = guard.take() {
                if batch.gen_id == self.edge_gen {
                    let imgs: Vec<_> = batch
                        .frames
                        .iter()
                        .map(|o| o.as_ref().and_then(bgra_to_render_image))
                        .collect();
                    self.edge_times = batch.times;
                    self.edge_loading = false;
                    self.textures.set_edge_frames(imgs);
                    dirty = true;
                }
            }
        }

        // 4. Drain background list thumbnails
        if let Ok(mut q) = self.thumb_queue.try_lock() {
            if !q.is_empty() {
                for item in q.drain(..) {
                    if let Some(ri) = bgra_to_render_image(&item.frame) {
                        self.textures.set_thumb(item.key, ri);
                        dirty = true;
                    }
                }
            }
        }

        // 5. Sync active export job
        let mut finished_export: Option<ExportJob> = None;
        if let Some(shared) = &self.export_shared {
            if let Ok(guard) = shared.try_lock() {
                let done = !matches!(guard.state, ExportState::Running | ExportState::Queued);
                self.export_job = Some(guard.clone());
                if done {
                    finished_export = Some(guard.clone());
                }
                dirty = true;
            }
        }
        if let Some(finished_job) = finished_export {
            self.export_shared = None;
            self.export_cancel = None;
            // The export may outlive its project on screen, so record it on the one it came from.
            let id = self.export_project_id.clone();
            match &mut self.model {
                Some(m) if Some(&m.project.id) == id.as_ref() => {
                    m.project.exports.insert(0, finished_job);
                    self.save_now();
                }
                _ => {
                    let saved = id.and_then(|id| self.store.load_project(&id).ok().flatten());
                    if let Some(mut p) = saved {
                        p.exports.insert(0, finished_job);
                        if let Err(e) = self.store.save_project(&p) {
                            self.set_status(Tone::Error, format!("Could not save project: {e}"));
                        }
                    }
                }
            }
            // The new files change what the next run would be called.
            self.refresh_export_plan();
        }

        // 6. Sync background Start.gg + OCR alignment
        // The match rebuilds every set, so it waits for an open prompt or drag that points at one.
        let mut sgg_done = None;
        let busy = self.prompt.is_some() || self.drag != TimelineDrag::None;
        if let Some(task) = self.startgg_task.as_ref().filter(|_| !busy) {
            if let Ok(guard) = task.try_lock() {
                if let StartGgTask::Done(res) = &*guard {
                    sgg_done = Some(res.clone());
                }
            }
        }
        if let Some(res) = sgg_done {
            self.startgg_task = None;
            match res {
                Ok((url, mut games, sets)) => self.finish_startgg_sync(url, &mut games, sets, cx),
                Err(msg) => self.set_status(Tone::Error, format!("Start.gg: {msg}")),
            }
            dirty = true;
        }

        if let Some(s) = &self.status {
            if s.tone != Tone::Error && s.at.elapsed() > STATUS_TTL {
                self.status = None;
                dirty = true;
            }
        }

        // Released here and not in `render`, which does not run while the window is hidden.
        for img in self.textures.take_garbage() {
            cx.drop_image(img, None);
        }

        if dirty {
            cx.notify();
        }
    }

    fn open_file_dialog(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose VOD".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                if let Some(path) = paths.into_iter().next() {
                    let _ = this.update(cx, |app, cx| {
                        app.accept_video(path, cx);
                    });
                }
            }
        })
        .detach();
    }

    /// Routes a picked, dropped or handed-over file. A saved project opens at once. Anything else
    /// waits in the Welcome form, so a wrong file never starts a scan.
    fn accept_video(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        cx.notify();
        if let Some(m) = &self.model {
            let id = match video_id(&path) {
                Ok(id) => id,
                Err(e) => {
                    self.set_status(Tone::Error, format!("Could not read file: {e}"));
                    return;
                }
            };
            if id == m.project.id {
                return;
            }
            if self.store.project_path(&id).is_file() {
                self.open_video(path, None, cx);
                return;
            }
            self.close_project();
        } else {
            self.status = None;
        }
        self.onboarding_size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        self.onboarding_video = Some(path);
    }

    fn on_welcome(&self) -> bool {
        self.scan_shared.is_none() && self.model.is_none()
    }

    fn clear_onboarding_video(&mut self, cx: &mut Context<Self>) {
        self.onboarding_video = None;
        self.onboarding_size = 0;
        cx.notify();
    }

    fn start_onboarding(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.onboarding_video.clone() else {
            return;
        };
        if self.onboarding_url_blocks() {
            return;
        }
        self.onboarding_url_focused = false;
        let url = self.onboarding_link();
        self.open_video(path, url, cx);
    }

    /// The typed bracket link, when it can be matched.
    fn onboarding_link(&self) -> Option<String> {
        let url = self.onboarding_url.value().trim();
        welcome::link_ready(url).then(|| url.to_string())
    }

    /// The URL field holds something that cannot be matched.
    fn onboarding_url_blocks(&self) -> bool {
        !self.onboarding_url.value().trim().is_empty() && self.onboarding_link().is_none()
    }

    fn open_recent(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let url = self.onboarding_link();
        let used = url.is_some();
        self.open_video(path, url, cx);
        if used && !self.on_welcome() {
            self.onboarding_url.clear();
        }
    }

    fn choose_output_dir(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose export folder".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                if let Some(dir) = paths.into_iter().next() {
                    let _ = this.update(cx, |app, cx| {
                        if let Some(m) = &mut app.model {
                            m.project.output_dir = Some(dir);
                            app.export_error = None;
                            app.save_now();
                            app.refresh_export_plan();
                            cx.notify();
                        }
                    });
                }
            }
        })
        .detach();
    }

    /// Opens a saved project or scans the file. `startgg_url` is matched once games are loaded.
    fn open_video(
        &mut self,
        path: PathBuf,
        startgg_url: Option<String>,
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        let Ok(ff) = self.ff.clone() else {
            self.set_status(Tone::Error, "FFmpeg not found");
            return;
        };
        let id = match video_id(&path) {
            Ok(id) => id,
            Err(e) => {
                self.set_status(Tone::Error, format!("Could not read file: {e}"));
                return;
            }
        };
        let media = match ff.probe(&path) {
            Ok(m) => m,
            Err(e) => {
                self.set_status(Tone::Error, e.to_string());
                return;
            }
        };

        self.stop_scan();
        self.rescan_from = None;
        self.close_project();
        self.pending_startgg_url = startgg_url;

        if let Ok(Some(mut saved)) = self.store.load_project(&id) {
            saved.path = path;
            saved.media = media;
            self.load_editor_model(EditorModel::new(saved), None, cx);
            self.run_pending_match(cx);
            return;
        }
        self.start_scan(ff, path, media);
    }

    /// Scans the open VOD again. The project stays aside until the new scan is in.
    fn rescan(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        self.confirm_rescan = false;
        let (Some(m), Ok(ff)) = (&self.model, self.ff.clone()) else {
            return;
        };
        let path = m.project.path.clone();
        let media = match ff.probe(&path) {
            Ok(m) => m,
            Err(e) => {
                self.set_status(Tone::Error, e.to_string());
                return;
            }
        };
        if !self.save_now() {
            return;
        }
        let selected = self.selected.take();
        let model = self.model.take();
        self.close_project();
        self.rescan_from = model.map(|m| (m, selected));
        self.start_scan(ff, path, media);
    }

    /// Puts the project that was being rescanned back on screen.
    fn return_from_rescan(&mut self, cx: &mut Context<Self>) {
        let Some((mut model, selected)) = self.rescan_from.take() else {
            return;
        };
        // An export that ended meanwhile was recorded on disk.
        if let Ok(Some(saved)) = self.store.load_project(&model.project.id) {
            model.project.exports = saved.exports;
        }
        self.load_editor_model(model, selected, cx);
    }

    fn start_scan(&mut self, ff: Ffmpeg, path: PathBuf, media: Media) {
        // Launch background scan
        let cancel = Arc::new(AtomicBool::new(false));
        let shared = Arc::new(Mutex::new(ScanStatus::Running(ScanProgress {
            phase: "Starting".into(),
            overall: 0.0,
            phase_progress: 0.0,
            scanned_to: 0.0,
            speed: 0.0,
            eta_seconds: None,
            elapsed_seconds: 0.0,
        })));
        self.scanning_path = Some(path.clone());
        self.scan_cancel = Some(Arc::clone(&cancel));
        self.scan_shared = Some(Arc::clone(&shared));

        let marks_dir = self.store.marks_dir();
        std::thread::spawn(move || {
            let res = scan_video(
                &ff,
                &path,
                &media,
                Some(&marks_dir),
                &cancel,
                |prog| {
                    if let Ok(mut guard) = shared.lock() {
                        *guard = ScanStatus::Running(prog);
                    }
                },
            );
            let final_status = match res {
                Ok(sr) => ScanStatus::Finished(Ok(sr)),
                Err(e) => ScanStatus::Finished(Err(e.to_string())),
            };
            if let Ok(mut guard) = shared.lock() {
                *guard = final_status;
            }
        });
    }

    fn finish_scan(&mut self, path: PathBuf, res: ScanResult, cx: &mut Context<Self>) {
        let Ok(ff) = self.ff.clone() else { return };
        let read = ff
            .probe(&path)
            .map_err(|e| e.to_string())
            .and_then(|m| Ok((m, video_id(&path).map_err(|e| e.to_string())?)));
        let (media, id) = match read {
            Ok(v) => v,
            Err(e) => {
                self.return_from_rescan(cx);
                self.set_status(Tone::Error, format!("Could not read file: {e}"));
                return;
            }
        };
        self.rescan_from = None;
        let before = self.store.load_project(&id).ok().flatten();
        let mut proj = Project::new(id, path, media);
        if let Some(before) = before {
            keep_settings(&mut proj, before);
        }
        proj.games = res.games;
        proj.sets = res.sets;
        proj.signal = res.signal;
        proj.warnings = res.warnings;
        let summary = format!(
            "Scanned in {:.1}s · {:.0}x",
            res.total_seconds,
            proj.media.duration / res.total_seconds.max(0.01)
        );
        self.load_editor_model(EditorModel::new(proj), None, cx);
        if self.save_now() {
            self.set_status(Tone::Info, summary);
        }
        self.run_pending_match(cx);
    }

    /// Starts the bracket match that was requested together with this VOD.
    fn run_pending_match(&mut self, cx: &mut Context<Self>) {
        let Some(url) = self.pending_startgg_url.take() else {
            return;
        };
        let url = url.trim().to_string();
        if url.is_empty() {
            return;
        }
        let saved_url = self
            .model
            .as_ref()
            .and_then(|m| m.project.startgg_url.as_deref());
        if self.bracket_matched() && saved_url == Some(url.as_str()) {
            // Matching again would replace set edits made since. The Start.gg button still can.
            self.set_status(Tone::Ok, "Bracket already matched");
            return;
        }
        self.run_startgg_sync(url, cx);
    }

    /// The sets on screen come from a bracket. A rescan keeps the URL but not the matched sets.
    fn bracket_matched(&self) -> bool {
        self.model.as_ref().is_some_and(|m| {
            m.project.startgg_url.is_some() && m.project.sets.iter().any(|s| !s.label.is_empty())
        })
    }

    /// Saves and unloads the current project. A running export carries on.
    fn close_project(&mut self) {
        let saved = self.save_now();
        self.thumb_cancel.store(true, Ordering::SeqCst);
        self.edge_cancel.store(true, Ordering::SeqCst);
        self.edge_gen += 1;
        self.edge_times.clear();
        self.edge_loading = false;
        self.thumbs_requested.clear();
        self.drag = TimelineDrag::None;
        self.drag_cut = None;
        self.confirm_rescan = false;
        if let Ok(mut q) = self.thumb_queue.lock() {
            q.clear();
        }
        self.player = None;
        self.textures.clear_all();
        self.model = None;
        self.selected = None;
        self.startgg_task = None;
        self.startgg_snapshot.clear();
        self.pending_startgg_url = None;
        self.prompt = None;
        self.export_open = false;
        self.export_plan = None;
        self.export_error = None;
        if self.export_shared.is_none() {
            self.export_job = None;
        }
        self.sidebar_review_only = false;
        if saved {
            self.status = None;
        }
    }

    /// Shows `model`, with `selected` or else its first game selected.
    fn load_editor_model(
        &mut self,
        model: EditorModel,
        selected: Option<Selection>,
        cx: &mut Context<Self>,
    ) {
        let Ok(ff) = self.ff.clone() else { return };
        let proj = &model.project;
        if self.onboarding_video.as_ref() == Some(&proj.path) {
            self.onboarding_video = None;
            self.onboarding_size = 0;
            self.onboarding_url.clear();
        }
        self.onboarding_url_focused = false;
        let first_sel = selected
            .or_else(|| proj.games.first().map(|g| Selection::Game(g.id.clone())))
            .or_else(|| proj.sets.first().map(|s| Selection::Set(s.id.clone())));

        self.player = Some(VideoPlayer::new(ff, proj.path.clone(), proj.media.clone()));
        self.model = Some(model);
        self.last_frame_gen = 0;
        self.sidebar_scroll.set_offset(point(px(0.0), px(0.0)));
        self.thumb_cancel = Arc::new(AtomicBool::new(false));
        self.select_item(first_sel, true, cx);
        self.queue_thumbs();
    }

    /// Decodes sidebar thumbnails, in the background, for every game that has none yet.
    fn queue_thumbs(&mut self) {
        let (Some(m), Ok(ff)) = (&self.model, self.ff.clone()) else {
            return;
        };
        let mut wanted: Vec<(String, f64)> = Vec::new();
        for g in &m.project.games {
            if !self.textures.has_thumb(&g.id) && self.thumbs_requested.insert(g.id.clone()) {
                wanted.push((g.id.clone(), (g.go + 2.0).min(g.end)));
            }
        }
        if wanted.is_empty() {
            return;
        }
        let path = m.project.path.clone();
        let media = m.project.media.clone();
        let cancel = Arc::clone(&self.thumb_cancel);
        let queue = Arc::clone(&self.thumb_queue);
        std::thread::spawn(move || {
            for (key, t) in wanted {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let Ok(frame) = ff.extract_bgra_frame(&path, &media, t, 160) else {
                    continue;
                };
                if let Ok(mut q) = queue.lock() {
                    // Checked under the lock, so a closed project's frame never lands in the next.
                    if !cancel.load(Ordering::Relaxed) {
                        q.push(ThumbResult { key, frame });
                    }
                }
            }
        });
    }

    fn stop_scan(&mut self) {
        if let Some(c) = self.scan_cancel.take() {
            c.store(true, Ordering::SeqCst);
        }
        self.scan_shared = None;
        self.scan_progress = None;
        self.scanning_path = None;
        self.pending_startgg_url = None;
    }

    fn cancel_scan(&mut self, cx: &mut Context<Self>) {
        self.stop_scan();
        self.return_from_rescan(cx);
        cx.notify();
    }

    /// `false` when the project could not be written. The error is then on screen.
    fn save_now(&mut self) -> bool {
        let Some(m) = &self.model else {
            return true;
        };
        if let Err(e) = self.store.save_project(&m.project) {
            self.set_status(Tone::Error, format!("Could not save project: {e}"));
            return false;
        }
        self.recents = self.store.list_recents();
        true
    }

    fn selected_range(&self) -> Option<(f64, f64)> {
        let m = self.model.as_ref()?;
        match self.selected.as_ref()? {
            Selection::Game(id) => m
                .project
                .games
                .iter()
                .find(|g| &g.id == id)
                .map(|g| (g.start, g.end)),
            Selection::Set(id) => m
                .project
                .sets
                .iter()
                .find(|s| &s.id == id)
                .map(|s| (s.start, s.end)),
        }
    }

    fn active_selection_banner(&self) -> String {
        let (Some(m), Some(sel)) = (&self.model, &self.selected) else {
            return String::new();
        };
        let set_title = |sid: &str| {
            let i = m.project.sets.iter().position(|s| s.id == sid)?;
            let label = &m.project.sets[i].label;
            Some(if label.is_empty() {
                format!("Set {}", i + 1)
            } else {
                label.clone()
            })
        };
        let title = match sel {
            Selection::Set(sid) => set_title(sid),
            Selection::Game(gid) => m.project.games.iter().find(|g| &g.id == gid).map(|g| {
                let Some(title) = g.set_id.as_deref().and_then(set_title) else {
                    return "Game".to_string();
                };
                let mut members = m.project.games.iter().filter(|x| x.set_id == g.set_id);
                let n = members.position(|x| &x.id == gid).unwrap_or(0) + 1;
                format!("{title} · Game {n}")
            }),
        };
        title.unwrap_or_default()
    }

    fn select_item(&mut self, sel: Option<Selection>, seek_to_start: bool, cx: &mut Context<Self>) {
        if self.selected != sel {
            self.selected = sel;
            // The old item's frames must not pass for the new one's.
            self.textures.set_edge_frames(Vec::new());
        }
        self.sidebar_reveal.set(true);
        if seek_to_start {
            if let Some((start, _)) = self.selected_range() {
                if let Some(p) = &self.player {
                    p.seek(start);
                }
            }
        }
        self.refresh_edge_frames();
        cx.notify();
    }

    fn refresh_edge_frames(&mut self) {
        self.edge_cancel.store(true, Ordering::SeqCst);
        let Some((start, end)) = self.selected_range() else {
            self.edge_gen += 1;
            self.edge_times.clear();
            self.edge_loading = false;
            self.textures.set_edge_frames(Vec::new());
            return;
        };
        self.selected_at = start;
        let Some(m) = &self.model else { return };
        let Ok(ff) = self.ff.clone() else { return };

        let step = self.edge_step();
        let dur = m.project.media.duration;
        let times = editor::edge_times(start, end, step, dur).to_vec();

        self.edge_gen += 1;
        let gen_id = self.edge_gen;
        self.edge_times = times.clone();
        self.edge_loading = true;
        let cancel = Arc::new(AtomicBool::new(false));
        self.edge_cancel = Arc::clone(&cancel);

        let path = m.project.path.clone();
        let media = m.project.media.clone();
        let pending = Arc::clone(&self.edge_pending);

        std::thread::spawn(move || {
            let decoded = ff.extract_bgra_batch(&path, &media, &times, 240, &cancel);
            // A cancelled batch has a newer one behind it. A failed one still clears the old frames.
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let frames = decoded.unwrap_or_else(|_| vec![None; times.len()]);
            if let Ok(mut guard) = pending.lock() {
                *guard = Some(EdgeBatchResult {
                    gen_id,
                    times,
                    frames,
                });
            }
        });
    }

    /// Seconds between edge frames, and the size of one nudge.
    fn edge_step(&self) -> f64 {
        match &self.model {
            Some(m) if self.edge_spacing_s <= 0.0 => m.project.media.frame_step(),
            _ => self.edge_spacing_s,
        }
    }

    fn trim_selected(&mut self, edge: Edge, new_t: f64, cx: &mut Context<Self>) {
        let Some(sel) = self.selected.clone() else { return };
        let changed = if let Some(m) = &mut self.model {
            match &sel {
                Selection::Game(id) => m.trim_game(id, edge, new_t),
                Selection::Set(id) => m.trim_set(id, edge, new_t),
            }
        } else {
            false
        };
        if changed {
            self.save_now();
            // The model may have stopped the cut short of `new_t`.
            if let (Some((s, e)), Some(p)) = (self.selected_range(), &self.player) {
                p.seek(match edge {
                    Edge::Start => s,
                    Edge::End => e,
                });
            }
            self.refresh_edge_frames();
            cx.notify();
        }
    }

    fn nudge_selected(&mut self, edge: Edge, delta: f64, cx: &mut Context<Self>) {
        let Some((s, e)) = self.selected_range() else { return };
        let target = match edge {
            Edge::Start => s + delta,
            Edge::End => e + delta,
        };
        self.trim_selected(edge, target, cx);
    }

    fn approve_and_next(&mut self, cx: &mut Context<Self>) {
        let cur = self.selected.clone();
        let next = if let Some(m) = &mut self.model {
            if let Some(sel) = &cur {
                match sel {
                    Selection::Game(id) => {
                        m.set_game_checked(id, true);
                    }
                    Selection::Set(id) => {
                        m.set_set_checked(id, true);
                    }
                }
            }
            m.next_to_check(cur.as_ref())
        } else {
            None
        };
        self.save_now();
        if let Some(n) = next {
            self.select_item(Some(n), true, cx);
        } else {
            self.set_status(Tone::Ok, "Nothing left to review");
            cx.notify();
        }
    }

    fn jump_next_to_check(&mut self, cx: &mut Context<Self>) {
        let next = self
            .model
            .as_ref()
            .and_then(|m| m.next_to_check(self.selected.as_ref()));
        if let Some(n) = next {
            self.select_item(Some(n), true, cx);
        } else {
            self.set_status(Tone::Ok, "Nothing left to review");
            cx.notify();
        }
    }

    fn open_rename_prompt(
        &mut self,
        sel: Selection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(m) = &self.model else { return };
        let (title, initial) = match &sel {
            Selection::Game(id) => {
                let g = m.project.games.iter().find(|g| &g.id == id);
                ("Rename Game", g.map(|g| g.label.clone()).unwrap_or_default())
            }
            Selection::Set(id) => {
                let s = m.project.sets.iter().find(|s| &s.id == id);
                ("Rename Set", s.map(|s| s.label.clone()).unwrap_or_default())
            }
        };

        let weak = cx.entity().downgrade();
        let weak2 = weak.clone();
        let sel_c = sel.clone();
        let theme = self.theme();
        let prompt = cx.new(|cx| {
            InlinePrompt::new(
                PromptSpec {
                    title: title.into(),
                    placeholder: "Name".into(),
                    action: "Save".into(),
                    initial,
                    multiline: false,
                },
                theme,
                window,
                cx,
                move |val, w, cx| {
                    let _ = weak.update(cx, |app, cx| {
                        app.prompt = None;
                        if let Some(m) = &mut app.model {
                            match &sel_c {
                                Selection::Game(id) => {
                                    m.set_game_label(id, val.trim().to_string());
                                }
                                Selection::Set(id) => {
                                    m.set_set_label(id, val.trim().to_string());
                                }
                            }
                            app.save_now();
                        }
                        app.focus_handle.focus(w, cx);
                        cx.notify();
                    });
                },
                move |w, cx| {
                    let _ = weak2.update(cx, |app, cx| {
                        app.prompt = None;
                        app.focus_handle.focus(w, cx);
                        cx.notify();
                    });
                },
            )
        });
        self.prompt = Some(prompt);
        cx.notify();
    }

    fn open_paste_sets_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = &self.model else { return };
        let start_set = match &self.selected {
            Some(Selection::Set(id)) => id.clone(),
            _ => match m.project.sets.first() {
                Some(s) => s.id.clone(),
                None => return,
            },
        };
        let weak = cx.entity().downgrade();
        let weak2 = weak.clone();
        let theme = self.theme();
        let prompt = cx.new(|cx| {
            InlinePrompt::new(
                PromptSpec {
                    title: "Set Names".into(),
                    placeholder: "One per line".into(),
                    action: "Apply".into(),
                    initial: String::new(),
                    multiline: true,
                },
                theme,
                window,
                cx,
                move |val, w, cx| {
                    let _ = weak.update(cx, |app, cx| {
                        app.prompt = None;
                        if let Some(m) = &mut app.model {
                            let n = m.paste_set_labels(&start_set, &val);
                            if app.save_now() {
                                let named = format!("Named {}", widgets::count(n, "set"));
                                app.set_status(Tone::Ok, named);
                            }
                        }
                        app.focus_handle.focus(w, cx);
                        cx.notify();
                    });
                },
                move |w, cx| {
                    let _ = weak2.update(cx, |app, cx| {
                        app.prompt = None;
                        app.focus_handle.focus(w, cx);
                        cx.notify();
                    });
                },
            )
        });
        self.prompt = Some(prompt);
        cx.notify();
    }

    fn open_startgg_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let initial = self
            .model
            .as_ref()
            .and_then(|m| m.project.startgg_url.clone())
            .unwrap_or_default();
        let weak = cx.entity().downgrade();
        let weak2 = weak.clone();
        let theme = self.theme();
        let prompt = cx.new(|cx| {
            InlinePrompt::new(
                PromptSpec {
                    title: "Start.gg URL".into(),
                    placeholder: welcome::URL_PLACEHOLDER.into(),
                    action: "Match".into(),
                    initial,
                    multiline: false,
                },
                theme,
                window,
                cx,
                move |val, w, cx| {
                    let _ = weak.update(cx, |app, cx| {
                        app.prompt = None;
                        app.focus_handle.focus(w, cx);
                        let url = val.trim().to_string();
                        if !url.is_empty() {
                            app.run_startgg_sync(url, cx);
                        }
                        cx.notify();
                    });
                },
                move |w, cx| {
                    let _ = weak2.update(cx, |app, cx| {
                        app.prompt = None;
                        app.focus_handle.focus(w, cx);
                        cx.notify();
                    });
                },
            )
        });
        self.prompt = Some(prompt);
        cx.notify();
    }

    fn run_startgg_sync(&mut self, url: String, cx: &mut Context<Self>) {
        let Some(m) = &self.model else { return };
        let Ok(ff) = self.ff.clone() else { return };
        let games_in = m.project.games.clone();
        if games_in.is_empty() {
            self.set_status(Tone::Error, "Start.gg: no games to match");
            cx.notify();
            return;
        }
        let path = m.project.path.clone();
        let media = m.project.media.clone();

        let task = Arc::new(Mutex::new(StartGgTask::Running));
        self.startgg_task = Some(Arc::clone(&task));
        self.startgg_snapshot = games_in.clone();
        self.status = None;

        std::thread::spawn(move || {
            let outcome = (|| -> StartGgOutcome {
                let bracket = fetch_bracket(&url)?;
                let ocr = read_game_players(&ff, &path, &media, &games_in);
                let mut games = games_in;
                for (g, o) in games.iter_mut().zip(ocr.iter()) {
                    g.ocr_players = o.summary();
                }
                let aligned = align_games_to_bracket(&games, &bracket, &ocr);
                if aligned.is_empty() {
                    return Err("no bracket sets fit these games".into());
                }
                let sets = apply_aligned_sets(&mut games, &aligned, media.duration);
                Ok((url, games, sets))
            })();
            if let Ok(mut guard) = task.lock() {
                *guard = StartGgTask::Done(outcome);
            }
        });
        cx.notify();
    }

    fn finish_startgg_sync(
        &mut self,
        url: String,
        games: &mut Vec<Game>,
        sets: Vec<VodSet>,
        cx: &mut Context<Self>,
    ) {
        let snapshot = std::mem::take(&mut self.startgg_snapshot);
        let Some(m) = &mut self.model else { return };
        if !keep_edits(games, &snapshot, &m.project.games) {
            self.set_status(Tone::Error, "Start.gg: games changed while matching, run it again");
            return;
        }
        let matched = games.iter().filter(|g| g.set_id.is_some()).count();
        let summary = format!(
            "Matched {} · {}",
            widgets::count(sets.len(), "set"),
            widgets::count(matched, "game")
        );
        m.apply_startgg_alignment(std::mem::take(games), sets, url);
        // Set ids are rebuilt by the match, so the same id can now be another set.
        let was = match &self.selected {
            Some(Selection::Set(_)) => Some(Selection::Set(String::new())),
            sel => sel.clone(),
        };
        let keep = m.resolve_selection(was.as_ref(), self.selected_at);
        let saved = self.save_now();
        self.select_item(keep, false, cx);
        self.refresh_export_plan();
        if saved {
            self.set_status(Tone::Ok, summary);
        }
    }

    /// Included games and sets that the chosen scope covers.
    fn export_ids(&self, p: &Project) -> (Vec<String>, Vec<String>) {
        let games = || {
            let kept = p.games.iter().filter(|g| g.included);
            kept.map(|g| g.id.clone()).collect()
        };
        let sets = || {
            let kept = p.sets.iter().filter(|s| s.included);
            kept.map(|s| s.id.clone()).collect()
        };
        match self.export_scope {
            ExportScope::SetsAndGames => (games(), sets()),
            ExportScope::SetsOnly => (Vec::new(), sets()),
            ExportScope::GamesOnly => (games(), Vec::new()),
        }
    }

    /// Works out the open sheet's file list. It checks the disk for every name.
    fn refresh_export_plan(&mut self) {
        let Some(m) = self.model.as_ref().filter(|_| self.export_open) else {
            self.export_plan = None;
            return;
        };
        let p = &m.project;
        let (game_ids, set_ids) = self.export_ids(p);
        self.export_plan = p.output_dir.as_ref().map(|dir| {
            let files = plan_export(p, &game_ids, &set_ids, dir, p.export_mode);
            ExportPlan {
                bytes: files
                    .as_ref()
                    .map_or(0, |f| estimate_export_bytes(f, &p.media, p.export_mode)),
                files: files.map_err(|e| e.to_string()),
                folder_exists: dir.is_dir(),
            }
        });
    }

    fn open_export_sheet(&mut self, cx: &mut Context<Self>) {
        self.export_open = true;
        self.export_error = None;
        self.refresh_export_plan();
        cx.notify();
    }

    fn close_export_sheet(&mut self, cx: &mut Context<Self>) {
        self.export_open = false;
        self.export_plan = None;
        if self.export_shared.is_none() {
            self.export_unseen = false;
            if self.export_is_foreign() {
                self.export_job = None;
            }
        }
        cx.notify();
    }

    /// The current export came from another project than the one on screen.
    fn export_is_foreign(&self) -> bool {
        self.model.as_ref().map(|m| &m.project.id) != self.export_project_id.as_ref()
    }

    fn start_export(&mut self, cx: &mut Context<Self>) {
        let Some(m) = &self.model else { return };
        let Ok(ff) = self.ff.clone() else { return };
        let Some(out_dir) = m.project.output_dir.clone() else {
            self.export_error = Some("Choose an output folder".to_string());
            cx.notify();
            return;
        };
        let mode = m.project.export_mode;
        let (game_ids, set_ids) = self.export_ids(&m.project);
        let files = match plan_export(&m.project, &game_ids, &set_ids, &out_dir, mode) {
            Ok(f) => f,
            Err(e) => {
                self.export_error = Some(e.to_string());
                cx.notify();
                return;
            }
        };

        self.export_error = None;
        self.export_project_id = Some(m.project.id.clone());
        self.export_source = file_name(&m.project.path);
        self.export_unseen = true;
        let job = ExportJob {
            id: format!("exp-{}", vod_core::types::now_unix()),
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
        let cancel = Arc::new(AtomicBool::new(false));
        let shared = Arc::new(Mutex::new(job.clone()));
        self.export_job = Some(job.clone());
        self.export_cancel = Some(Arc::clone(&cancel));
        self.export_shared = Some(Arc::clone(&shared));

        let src = m.project.path.clone();
        let media = m.project.media.clone();
        std::thread::spawn(move || {
            let done = run_export(&ff, &src, &media, job, &cancel, |upd| {
                if let Ok(mut guard) = shared.lock() {
                    *guard = upd.clone();
                }
            });
            if let Ok(mut guard) = shared.lock() {
                *guard = done;
            }
        });
        cx.notify();
    }

    /// Undo and redo are for the editor itself, never for a project behind a sheet or prompt.
    fn can_edit(&self) -> bool {
        self.model.is_some()
            && self.prompt.is_none()
            && !self.export_open
            && self.drag == TimelineDrag::None
    }

    fn undo(&mut self, cx: &mut Context<Self>) {
        if self.can_edit() && self.model.as_mut().is_some_and(|m| m.undo()) {
            // A message such as "Matched 3 sets" is about what was just taken back.
            self.status = None;
            self.after_edit(cx);
        }
    }

    fn redo(&mut self, cx: &mut Context<Self>) {
        if self.can_edit() && self.model.as_mut().is_some_and(|m| m.redo()) {
            self.status = None;
            self.after_edit(cx);
        }
    }

    /// Saves and redraws after games or sets came, went or moved. A selection that no longer
    /// exists moves to its nearest neighbour.
    fn after_edit(&mut self, cx: &mut Context<Self>) {
        self.save_now();
        let keep = self
            .model
            .as_ref()
            .and_then(|m| m.resolve_selection(self.selected.as_ref(), self.selected_at));
        self.select_item(keep, false, cx);
        self.queue_thumbs();
    }

    fn toggle_play(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = &self.player {
            p.toggle_play();
            cx.notify();
        }
    }

    fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = &self.player {
            p.toggle_mute();
            cx.notify();
        }
    }

    /// Skips without stopping playback.
    fn seek_by(&self, seconds: f64) {
        if let Some(p) = &self.player {
            p.seek_keep_playing(p.current_time() + seconds);
        }
    }

    /// Steps single frames, which pauses.
    fn seek_frames(&self, frames: f64) {
        if let (Some(m), Some(p)) = (&self.model, &self.player) {
            p.seek(p.current_time() + frames * m.project.media.frame_step());
        }
    }

    fn seek(&self, at: f64) {
        if let Some(p) = &self.player {
            p.seek(at);
        }
    }

    /// `selected_range`, with a handle that is being dragged where the pointer has it.
    fn shown_range(&self) -> Option<(f64, f64)> {
        let (s, e) = self.selected_range()?;
        Some(match self.drag_cut {
            Some((Edge::Start, at)) => (at, e),
            Some((Edge::End, at)) => (s, at),
            None => (s, e),
        })
    }

    /// Time range of the zoomed strip. Follows the saved cut, so it holds still during a drag.
    fn zoom_window(&self) -> Option<(f64, f64)> {
        let (start, end) = self.selected_range()?;
        let dur = self.model.as_ref()?.project.media.duration;
        let from = (start - 30.0).max(0.0);
        Some((from, (end + 30.0).min(dur).max(from + 5.0)))
    }

    /// Time under window position `x` on the strip that `drag` belongs to.
    fn drag_time(&self, drag: TimelineDrag, x: Pixels) -> Option<f64> {
        let (bounds, range) = match drag {
            TimelineDrag::None => return None,
            TimelineDrag::Overview => {
                let dur = self.model.as_ref()?.project.media.duration;
                (self.overview_bounds.get(), (0.0, dur.max(1.0)))
            }
            _ => (self.zoom_bounds.get(), self.zoom_window()?),
        };
        (f32::from(bounds.size.width) > 1.0).then(|| time_at(x, bounds, range))
    }

    /// Mouse-down on a timeline.
    fn grab_timeline(&mut self, drag: TimelineDrag, x: Pixels, cx: &mut Context<Self>) {
        let Some(at) = self.drag_time(drag, x) else {
            return;
        };
        let (start, end) = self.selected_range().unwrap_or_default();
        self.drag = drag;
        self.drag_cut = None;
        match drag {
            TimelineDrag::Overview => {
                self.seek(at);
                // Only the press selects. Dragging on across other games just scrubs.
                let hit = self.model.as_ref().and_then(|m| {
                    let mut games = m.project.games.iter();
                    games.find(|g| (g.start..=g.end).contains(&at))
                });
                let hit = hit.map(|g| Selection::Game(g.id.clone()));
                if hit.is_some() && hit != self.selected {
                    self.select_item(hit, false, cx);
                }
            }
            TimelineDrag::ZoomStart => {
                self.drag_offset = start - at;
                self.seek(start);
            }
            TimelineDrag::ZoomEnd => {
                self.drag_offset = end - at;
                self.seek(end);
            }
            _ => self.seek(at),
        }
        cx.notify();
    }

    fn drag_timeline(&mut self, x: Pixels, cx: &mut Context<Self>) {
        let Some(at) = self.drag_time(self.drag, x) else {
            return;
        };
        let edge = match self.drag {
            TimelineDrag::ZoomStart => Edge::Start,
            TimelineDrag::ZoomEnd => Edge::End,
            _ => {
                self.seek(at);
                cx.notify();
                return;
            }
        };
        let cut = self
            .model
            .as_ref()
            .zip(self.selected.as_ref())
            .and_then(|(m, sel)| m.clamp_trim(sel, edge, at + self.drag_offset));
        if let Some(cut) = cut {
            if self.drag_cut != Some((edge, cut)) {
                self.drag_cut = Some((edge, cut));
                self.seek(cut);
                cx.notify();
            }
        }
    }

    /// Ends the drag. A moved handle becomes one trim, or goes back when `keep` is false.
    fn release_timeline(&mut self, keep: bool, cx: &mut Context<Self>) {
        self.drag = TimelineDrag::None;
        if let Some((edge, at)) = self.drag_cut.take() {
            if keep {
                self.trim_selected(edge, at, cx);
            } else if let Some((s, e)) = self.selected_range() {
                self.seek(if edge == Edge::Start { s } else { e });
            }
        }
        cx.notify();
    }

    fn cut_at_playhead(&mut self, edge: Edge, cx: &mut Context<Self>) {
        if let Some(at) = self.player.as_ref().map(|p| p.current_time()) {
            self.trim_selected(edge, at, cx);
        }
    }

    fn preview_cut(&self, edge: Edge) {
        let (Some((s, e)), Some(p)) = (self.selected_range(), &self.player) else {
            return;
        };
        match edge {
            Edge::Start => p.play_range((s - 1.5).max(0.0), s + 3.5),
            Edge::End => p.play_range((e - 3.5).max(0.0), e + 1.5),
        }
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if self.prompt.is_some() {
            return;
        }
        let ks = &ev.keystroke;
        let shift = ks.modifiers.shift;

        if self.drag != TimelineDrag::None {
            if ks.key == "escape" {
                self.release_timeline(false, cx);
            }
            return;
        }
        if self.scan_shared.is_some() && ks.key == "escape" {
            self.cancel_scan(cx);
            return;
        }
        if self.on_welcome() && self.on_welcome_key(ev, cx) {
            return;
        }
        if ks.modifiers.platform || ks.modifiers.control || ks.modifiers.alt {
            return;
        }
        // A held key repeats. These act once per press.
        let once = ["enter", "space", "n", "m", "t", "q", "w"];
        if ev.is_held && once.contains(&ks.key.as_str()) {
            return;
        }
        if ks.key == "t" {
            self.set_theme(self.theme_mode.toggled(), cx);
            return;
        }
        if self.export_open {
            if ks.key == "escape" {
                self.close_export_sheet(cx);
            }
            return;
        }
        if self.model.is_none() {
            return;
        }
        if self.confirm_rescan && matches!(ks.key.as_str(), "escape" | "enter") {
            // Enter normally approves, and must not while a question is open.
            if ks.key == "escape" {
                self.confirm_rescan = false;
                cx.notify();
            }
            return;
        }

        match ks.key.as_str() {
            "space" => self.toggle_play(cx),
            "left" => self.seek_by(if shift { -15.0 } else { -5.0 }),
            "right" => self.seek_by(if shift { 15.0 } else { 5.0 }),
            "," => self.seek_frames(-1.0),
            "." => self.seek_frames(1.0),
            "i" => self.cut_at_playhead(Edge::Start, cx),
            "o" => self.cut_at_playhead(Edge::End, cx),
            // Shift+[ arrives as `{` on some layouts and platforms.
            "[" if !shift => self.nudge_selected(Edge::Start, -0.5, cx),
            "]" if !shift => self.nudge_selected(Edge::Start, 0.5, cx),
            "[" | "{" => self.nudge_selected(Edge::Start, -5.0, cx),
            "]" | "}" => self.nudge_selected(Edge::Start, 5.0, cx),
            "q" => self.preview_cut(Edge::Start),
            "w" => self.preview_cut(Edge::End),
            "m" => self.toggle_mute(cx),
            "enter" => self.approve_and_next(cx),
            "n" => self.jump_next_to_check(cx),
            _ => {}
        }
    }

    /// Welcome-screen keys. A focused URL field takes every key, so typing never hits a shortcut.
    /// `false` when the key was not used.
    fn on_welcome_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let ks = &ev.keystroke;
        if ks.key == "enter" {
            if !ev.is_held {
                self.start_onboarding(cx);
            }
            return true;
        }
        if !self.onboarding_url_focused {
            return false;
        }
        if ks.key == "escape" {
            self.blur_url_field(cx);
        } else {
            self.onboarding_url.handle_key(ks, false, cx);
        }
        cx.notify();
        true
    }

    fn blur_url_field(&mut self, cx: &mut Context<Self>) {
        self.onboarding_url_focused = false;
        self.onboarding_url.deselect();
        cx.notify();
    }

    fn on_files_dropped(&mut self, paths: &ExternalPaths, cx: &mut Context<Self>) {
        if self.scan_shared.is_some() {
            return;
        }
        let mut files = paths.paths().iter();
        match files.find(|p| p.is_file() && is_supported_video(p)) {
            Some(path) => self.accept_video(path.clone(), cx),
            None => self.set_status(Tone::Error, "Not a video file"),
        }
        cx.notify();
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "video".into())
}

/// Carries everything a scan does not produce over to a rescanned project.
fn keep_settings(new: &mut Project, before: Project) {
    new.output_dir = before.output_dir;
    new.export_mode = before.export_mode;
    new.exports = before.exports;
    new.startgg_url = before.startgg_url;
}

/// Carries trims, labels and approvals made during a match over to its result. `false` when games
/// were added, split or merged meanwhile, so the result no longer lines up.
fn keep_edits(matched: &mut [Game], snapshot: &[Game], current: &[Game]) -> bool {
    if matched.len() != current.len() || snapshot.len() != current.len() {
        return false;
    }
    for (m, was) in matched.iter_mut().zip(snapshot) {
        let Some(now) = current.iter().find(|g| g.id == m.id) else {
            return false;
        };
        if now != was {
            *m = Game {
                set_id: m.set_id.take(),
                ocr_players: m.ocr_players.take(),
                recommended_split: m.recommended_split.take(),
                ..now.clone()
            };
        }
    }
    true
}

impl Focusable for VodSplitterApp {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for VodSplitterApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme();
        // A prompt that closed with its project leaves nothing focused, and keys would go nowhere.
        if self.prompt.is_none() && !self.focus_handle.is_focused(window) {
            self.focus_handle.focus(window, cx);
        }

        let body = if self.scan_shared.is_some() {
            self.render_scanning(&t, cx)
        } else if self.model.is_some() {
            self.render_editor(&t, cx)
        } else {
            self.render_welcome(&t, cx)
        };

        div()
            .id("root-app")
            .size_full()
            .bg(t.bg_app)
            .text_color(t.text_primary)
            .relative()
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_action(cx.listener(|this, _: &menus::Undo, _, cx| this.undo(cx)))
            .on_action(cx.listener(|this, _: &menus::Redo, _, cx| this.redo(cx)))
            .on_action(cx.listener(|this, _: &menus::OpenVideo, _, cx| {
                if this.prompt.is_none() && this.scan_shared.is_none() {
                    this.open_file_dialog(cx);
                }
            }))
            .on_action(cx.listener(|_, _: &menus::Minimize, window, _| window.minimize_window()))
            .on_action(cx.listener(|_, _: &menus::CloseWindow, window, _| window.remove_window()))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _window, cx| {
                this.on_files_dropped(paths, cx);
            }))
            .child(accept_drops_after_typing())
            .child(track_timeline_drag(cx.entity().downgrade()))
            .child(body)
            .when(self.export_open && self.model.is_some(), |this| {
                this.child(self.render_export_modal(&t, cx))
            })
            .when(
                matches!(self.drag, TimelineDrag::ZoomStart | TimelineDrag::ZoomEnd),
                // Keeps the resize cursor when the pointer leaves the strip.
                |this| this.child(div().absolute().inset_0().occlude().cursor_col_resize()),
            )
            .when_some(self.prompt.clone(), |this, prompt| this.child(prompt))
    }
}

/// GPUI ignores hover, and with it file drops, from a key press until the next real mouse move. A
/// drag from the file manager sends none, so pasting a URL and then dropping a VOD would do nothing.
/// Such a drag still reaches window-level listeners as a move, which is replayed here as a real one.
fn accept_drops_after_typing() -> impl IntoElement {
    canvas(
        |_, _, _| (),
        |_, _, window, _| {
            window.on_mouse_event(|ev: &MouseMoveEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture && window.last_input_was_keyboard() {
                    let ev = ev.clone();
                    window.defer(cx, move |window, cx| {
                        window.dispatch_event(PlatformInput::MouseMove(ev), cx);
                    });
                }
            });
        },
    )
    .absolute()
    .size_0()
}

/// Follows a grabbed timeline over the whole window. Always listening, because a quick click comes
/// up before the frame after its press is drawn.
fn track_timeline_drag(app: WeakEntity<VodSplitterApp>) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |_, _, window, _| {
            let on_up = app.clone();
            window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                let _ = app.update(cx, |app, cx| {
                    if app.drag == TimelineDrag::None {
                        return;
                    }
                    if ev.pressed_button == Some(MouseButton::Left) {
                        app.drag_timeline(ev.position.x, cx);
                    } else {
                        // The button came up where this window could not see it.
                        app.release_timeline(true, cx);
                    }
                });
            });
            window.on_mouse_event(move |ev: &MouseUpEvent, phase, _, cx| {
                if phase != DispatchPhase::Capture || ev.button != MouseButton::Left {
                    return;
                }
                let _ = on_up.update(cx, |app, cx| {
                    if app.drag != TimelineDrag::None {
                        app.release_timeline(true, cx);
                    }
                });
            });
        },
    )
    .absolute()
    .size_0()
}

fn is_supported_video(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    matches!(
        ext.as_str(),
        "mp4"
            | "m4v"
            | "mkv"
            | "mov"
            | "ts"
            | "mts"
            | "m2ts"
            | "webm"
            | "flv"
            | "avi"
            | "wmv"
            | "mpg"
            | "mpeg"
    )
}

fn main() {
    let initial_file = std::env::args().nth(1).map(PathBuf::from);
    let open_requests = OpenRequests::default();
    let app = application();
    let opened = Arc::clone(&open_requests);
    app.on_open_urls(move |urls| {
        if let Ok(mut q) = opened.lock() {
            q.extend(urls.iter().filter_map(|u| menus::file_url_path(u)));
        }
    });
    app.run(move |cx: &mut App| {
        menus::install(cx);
        cx.on_window_closed(|cx, _window_id| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        let bounds = Bounds::centered(None, size(px(1380.0), px(860.0)), cx);
        let init = initial_file.clone();
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(1200.0), px(720.0))),
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some("Smash VOD Splitter".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            move |window, cx| {
                cx.activate(true);
                cx.new(|cx| VodSplitterApp::new(window, cx, init, open_requests))
            },
        )
        .detach_and_log_err(cx);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(id: &str, start: f64, end: f64) -> Game {
        Game {
            id: id.into(),
            start,
            end,
            go: start,
            stop: end,
            start_confidence: 1.0,
            end_confidence: 1.0,
            confidence: 1.0,
            flags: Vec::new(),
            label: String::new(),
            included: true,
            checked: false,
            set_id: Some("s0".into()),
            same_as_prev: None,
            recommended_split: None,
            ocr_players: None,
        }
    }

    #[test]
    fn match_keeps_trims_made_while_it_ran() {
        let snapshot = vec![game("g1", 0.0, 100.0), game("g2", 120.0, 200.0)];
        let mut current = snapshot.clone();
        current[1].end = 205.5;
        current[1].label = "Decider".into();
        let mut matched = snapshot.clone();
        for g in &mut matched {
            g.set_id = Some("s1".into());
            g.ocr_players = Some("A vs B".into());
        }

        assert!(keep_edits(&mut matched, &snapshot, &current));
        assert_eq!((matched[0].end, matched[1].end), (100.0, 205.5));
        assert_eq!(matched[1].label, "Decider");
        assert_eq!(matched[1].set_id.as_deref(), Some("s1"));
        assert_eq!(matched[1].ocr_players.as_deref(), Some("A vs B"));
    }

    #[test]
    fn a_rescan_keeps_the_export_setup_and_bracket() {
        let path = PathBuf::from("/v/a.mp4");
        let mut before = Project::new("id".into(), path.clone(), Media::default());
        before.output_dir = Some("/clips".into());
        before.export_mode = vod_core::types::ExportMode::Exact;
        before.startgg_url = Some("https://www.start.gg/x".into());
        before.games = vec![game("g1", 0.0, 100.0)];
        let mut new = Project::new("id".into(), path, Media::default());
        keep_settings(&mut new, before);
        assert_eq!(new.output_dir, Some("/clips".into()));
        assert_eq!(new.export_mode, vod_core::types::ExportMode::Exact);
        assert_eq!(new.startgg_url.as_deref(), Some("https://www.start.gg/x"));
        assert!(new.games.is_empty());
    }

    #[test]
    fn match_is_refused_after_a_split_or_replacement() {
        let snapshot = vec![game("g1", 0.0, 100.0)];
        let split = vec![game("g1", 0.0, 50.0), game("g9", 50.0, 100.0)];
        assert!(!keep_edits(&mut snapshot.clone(), &snapshot, &split));
        let replaced = vec![game("g7", 0.0, 100.0)];
        assert!(!keep_edits(&mut snapshot.clone(), &snapshot, &replaced));
    }
}
