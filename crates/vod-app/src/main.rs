#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod editor;
mod export_view;
mod icons;
mod image_util;
mod labels;
mod menus;
mod popover;
mod sidebar;
mod text_edit;
mod theme;
mod timeline;
#[cfg(test)]
mod ui_tests;
mod welcome;
mod widgets;

use gpui::{
    App, Bounds, Context, DispatchPhase, ExternalPaths, FocusHandle, Focusable, KeyDownEvent,
    MouseButton, MouseMoveEvent, MouseUpEvent, PathPromptOptions, Pixels, PlatformInput,
    ScrollHandle, Subscription, WeakEntity, Window, WindowAppearance, WindowBounds, WindowOptions,
    canvas, div, point, prelude::*, px, size,
};
use gpui_platform::application;
use std::cell::Cell;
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
use vod_core::startgg::{
    StartGgBracket, align_games_to_bracket, apply_aligned_sets, fetch_bracket,
};
use vod_core::store::{Appearance, Store, video_id};
use vod_core::types::{
    BgraFrame, ExportFile, ExportJob, ExportState, Game, Media, Project, RecentItem, ScanProgress,
    VodSet,
};

use crate::image_util::{TexturePool, bgra_to_render_image};
use crate::popover::{Field, Popover};
use crate::text_edit::TextInput;
use crate::theme::{ROW, Theme, ThemeMode, TypeExt};
use crate::timeline::{
    CutDelta, GHOST_DURATION, REFRAME_HOLD, TimelineDrag, ZoomView, ribbon_hit, time_at,
};
use crate::widgets::Anchor;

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
}

/// A finished match.
#[derive(Clone)]
struct Matched {
    url: String,
    tournament: Option<String>,
    games: Vec<Game>,
    sets: Vec<VodSet>,
}

type StartGgOutcome = Result<Matched, String>;

enum StartGgTask {
    Running,
    Done(StartGgOutcome),
}

enum BracketPreviewTask {
    Running,
    Done(String, Result<StartGgBracket, String>),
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
    appearance: Appearance,
    /// The system's own setting, as last seen.
    os_mode: ThemeMode,
    /// Latest click on the toggle that handed the appearance back to the system, and what it was
    /// meant to look like.
    toggled: Option<(Instant, ThemeMode)>,
    /// Keeps following the system for as long as the app is open.
    _appearance_changes: Subscription,
    ff: Result<Ffmpeg, String>,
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
    /// Whether the player was playing when a timeline scrub began, so releasing resumes it.
    drag_was_playing: bool,
    /// Animated viewport for the zoomed trim strip so re-centring glides instead of snapping.
    zoom_view: Option<ZoomView>,
    /// Recently committed cut slice, lingering briefly and fading out as the viewport re-frames.
    cut_ghost: Option<(CutDelta, Instant)>,

    open_requests: OpenRequests,

    // Welcome form
    onboarding_video: Option<PathBuf>,
    onboarding_size: u64,
    onboarding_url: TextInput,
    /// Pre-fetched Start.gg bracket preview for the welcome screen (also reused during match).
    onboarding_bracket: Option<StartGgBracket>,
    onboarding_bracket_url: Option<String>,
    onboarding_bracket_err: Option<String>,
    onboarding_bracket_task: Option<Arc<Mutex<BracketPreviewTask>>>,

    // Text fields
    active_field: Option<Field>,
    /// The button went down in this focused field, so moving it selects text.
    field_dragging: Option<Field>,
    rename_input: TextInput,
    rename_target: Option<Selection>,
    startgg_input: TextInput,
    names_input: TextInput,
    names_scroll: ScrollHandle,
    /// Set that the first pasted name goes to.
    names_from: String,

    // Popovers, and what each hangs off
    popover: Option<Popover>,
    startgg_anchor: Anchor,
    more_anchor: Anchor,
    item_anchor: Anchor,

    // Active scan state
    scanning_path: Option<PathBuf>,
    scan_cancel: Option<Arc<AtomicBool>>,
    scan_shared: Option<Arc<Mutex<ScanStatus>>>,
    scan_progress: Option<ScanProgress>,
    /// The project being rescanned, to go back to when the scan is cancelled or fails.
    rescan_from: Option<(EditorModel, Option<Selection>)>,

    // Trim drawer: a zoomed strip, and frames a step either side of each cut
    trim_open: bool,
    /// Opened by selecting something flagged, so it closes again when that is left.
    trim_auto_opened: bool,
    edge_spacing_s: f64,
    edge_gen: u64,
    edge_cancel: Arc<AtomicBool>,
    edge_times: Vec<f64>,
    /// The frames on screen are from before the last trim.
    edge_loading: bool,
    edge_pending: Arc<Mutex<Option<EdgeBatchResult>>>,

    // Export sheet state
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

    /// The right pane is on its "Needs a look" tab.
    pane_review: bool,
    sidebar_scroll: ScrollHandle,
    /// Set until the selected row has been scrolled into view.
    sidebar_reveal: Rc<Cell<bool>>,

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
        store: Store,
        initial_file: Option<PathBuf>,
        open_requests: OpenRequests,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);

        let ff = Ffmpeg::find().map_err(|e| e.to_string());
        let recents = store.list_recents();
        let appearance = store.load_appearance();
        // Read before the app's own choice is applied, which hides the system's on macOS.
        let os_mode = ThemeMode::from(window.appearance());
        apply_window_appearance(appearance, cx);
        let appearance_changes = cx.observe_window_appearance(window, |app, window, cx| {
            app.on_system_appearance(window.appearance(), cx);
        });

        let mut app = Self {
            focus_handle,
            appearance,
            os_mode,
            toggled: None,
            _appearance_changes: appearance_changes,
            ff,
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
            drag_was_playing: false,
            zoom_view: None,
            cut_ghost: None,
            open_requests,
            onboarding_video: None,
            onboarding_size: 0,
            onboarding_url: TextInput::default(),
            onboarding_bracket: None,
            onboarding_bracket_url: None,
            onboarding_bracket_err: None,
            onboarding_bracket_task: None,
            active_field: None,
            field_dragging: None,
            rename_input: TextInput::default(),
            rename_target: None,
            startgg_input: TextInput::default(),
            names_input: TextInput::default(),
            names_scroll: ScrollHandle::new(),
            names_from: String::new(),
            popover: None,
            startgg_anchor: Anchor::default(),
            more_anchor: Anchor::default(),
            item_anchor: Anchor::default(),
            scanning_path: None,
            scan_cancel: None,
            scan_shared: None,
            scan_progress: None,
            rescan_from: None,
            trim_open: false,
            trim_auto_opened: false,
            edge_spacing_s: 0.5,
            edge_gen: 0,
            edge_cancel: Arc::new(AtomicBool::new(false)),
            edge_times: Vec::new(),
            edge_loading: false,
            edge_pending: Arc::new(Mutex::new(None)),
            export_open: false,
            export_scope: ExportScope::SetsOnly,
            export_cancel: None,
            export_shared: None,
            export_job: None,
            export_error: None,
            export_plan: None,
            export_project_id: None,
            export_source: String::new(),
            export_unseen: false,
            pane_review: false,
            sidebar_scroll: ScrollHandle::new(),
            sidebar_reveal: Rc::new(Cell::new(false)),
            startgg_task: None,
            startgg_snapshot: Vec::new(),
            pending_startgg_url: None,
            status: None,
        };

        // 60 Hz UI pump for player frames, scan progress, edge frames and exports.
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

    fn mode(&self) -> ThemeMode {
        match self.appearance {
            Appearance::System => self.os_mode,
            Appearance::Light => ThemeMode::Light,
            Appearance::Dark => ThemeMode::Dark,
        }
    }

    fn theme(&self) -> Theme {
        Theme::for_mode(self.mode())
    }

    fn toggle_theme(&mut self, cx: &mut Context<Self>) {
        let target = self.mode().toggled();
        if cfg!(target_os = "macos") && self.appearance != Appearance::System {
            // Clear any active override first so macOS reports the true current OS appearance,
            // even if Auto mode switched while we were overridden.
            cx.set_window_appearance(None);
            self.os_mode = cx.window_appearance().into();
        }
        let choice = appearance_for(target, self.os_mode);
        self.toggled = (choice == Appearance::System).then(|| (Instant::now(), target));
        self.set_appearance(choice, cx);
    }

    fn set_appearance(&mut self, appearance: Appearance, cx: &mut Context<Self>) {
        self.appearance = appearance;
        apply_window_appearance(appearance, cx);
        if let Err(e) = self.store.save_appearance(appearance) {
            self.set_status(Tone::Error, format!("Could not save appearance: {e}"));
        }
        cx.notify();
    }

    fn on_system_appearance(&mut self, now: WindowAppearance, cx: &mut Context<Self>) {
        // While the app forces its own appearance on macOS, the window only reports that one.
        if self.appearance != Appearance::System && cfg!(target_os = "macos") {
            return;
        }
        self.os_mode = now.into();
        // So a system setting that changed meanwhile only shows once the app follows it again. The
        // click still has to do what its icon said.
        let missed = self
            .toggled
            .take()
            .filter(|(at, target)| *target != self.os_mode && at.elapsed() < Duration::from_secs(1));
        if let Some((_, target)) = missed.filter(|_| self.appearance == Appearance::System) {
            self.set_appearance(appearance_for(target, self.os_mode), cx);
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

        // 4. Sync active export job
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

        // 5. Sync background Start.gg + OCR alignment
        // The match rebuilds every set, so it waits for a rename, popover or drag that points at one.
        let mut sgg_done = None;
        let busy = self.active_field.is_some()
            || self.popover.is_some()
            || self.drag != TimelineDrag::None;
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
                Ok(matched) => self.finish_startgg_sync(matched, cx),
                Err(msg) => self.set_status(Tone::Error, format!("Start.gg: {msg}")),
            }
            dirty = true;
        }

        // 5b. Sync background Start.gg bracket preview on the Welcome screen
        let mut preview_done = None;
        if let Some(task) = &self.onboarding_bracket_task {
            if let Ok(guard) = task.try_lock() {
                if let BracketPreviewTask::Done(url, res) = &*guard {
                    preview_done = Some((url.clone(), res.clone()));
                }
            }
        }
        if let Some((url, res)) = preview_done {
            self.onboarding_bracket_task = None;
            if self.onboarding_url.value().trim() == url {
                match res {
                    Ok(bracket) => {
                        self.onboarding_bracket = Some(bracket);
                        self.onboarding_bracket_err = None;
                    }
                    Err(e) => {
                        self.onboarding_bracket = None;
                        self.onboarding_bracket_err = Some(e);
                    }
                }
            }
            dirty = true;
        }

        if let Some(s) = &self.status {
            if s.tone != Tone::Error && s.at.elapsed() > STATUS_TTL {
                self.status = None;
                dirty = true;
            }
        }

        // 6. Drive smooth zoomed-timeline re-frame animation and fading cut-out ghost.
        let now = Instant::now();
        if self.zoom_view.as_ref().is_some_and(|v| v.is_animating(now)) {
            dirty = true;
        }
        if let Some((_, at)) = self.cut_ghost {
            if now.saturating_duration_since(at) >= GHOST_DURATION {
                self.cut_ghost = None;
            }
            dirty = true;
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
        self.set_onboarding_video(path);
    }

    fn set_onboarding_video(&mut self, path: PathBuf) {
        self.onboarding_size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        self.onboarding_video = Some(path);
        // Move focus straight into the Start.gg link field when empty so pasting is one Cmd+V.
        if self.onboarding_url.value().trim().is_empty() {
            self.active_field = Some(Field::Welcome);
        }
    }

    pub(crate) fn sync_onboarding_bracket(&mut self) {
        let url = self.onboarding_url.value().trim().to_string();
        if self.onboarding_bracket_url.as_deref() == Some(url.as_str()) {
            return;
        }
        self.onboarding_bracket = None;
        self.onboarding_bracket_err = None;
        self.onboarding_bracket_task = None;
        if !welcome::link_ready(&url) {
            self.onboarding_bracket_url = None;
            return;
        }
        self.onboarding_bracket_url = Some(url.clone());
        if cfg!(test) {
            return;
        }
        let task = Arc::new(Mutex::new(BracketPreviewTask::Running));
        self.onboarding_bracket_task = Some(Arc::clone(&task));
        std::thread::spawn(move || {
            let res = fetch_bracket(&url);
            if let Ok(mut guard) = task.lock() {
                *guard = BracketPreviewTask::Done(url, res);
            }
        });
    }

    pub(crate) fn clear_onboarding_link(&mut self, cx: &mut Context<Self>) {
        self.onboarding_url.clear();
        self.onboarding_bracket = None;
        self.onboarding_bracket_url = None;
        self.onboarding_bracket_err = None;
        self.onboarding_bracket_task = None;
        cx.notify();
    }

    fn on_welcome(&self) -> bool {
        self.scan_shared.is_none() && self.model.is_none()
    }

    fn start_onboarding(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.onboarding_video.clone() else {
            return;
        };
        let Some(url) = self.onboarding_link() else {
            return;
        };
        self.blur_field();
        self.open_video(path, Some(url), cx);
    }

    pub(crate) fn start_onboarding_video_only(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.onboarding_video.clone() else {
            return;
        };
        self.blur_field();
        self.open_video(path, None, cx);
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
                            if app.export_shared.is_none() {
                                app.export_job = None;
                            }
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
        self.close_popover(cx);
        let (Some(m), Ok(ff)) = (&self.model, self.ff.clone()) else {
            return;
        };
        let path = m.project.path.clone();
        let saved_startgg = m.project.startgg_url.clone();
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
        // Force a fresh Start.gg fetch + re-match after the new scan completes.
        self.onboarding_bracket = None;
        self.onboarding_bracket_url = None;
        self.pending_startgg_url = saved_startgg;
        self.rescan_from = model.map(|m| (m, selected));
        self.start_scan(ff, path, media);
    }

    /// Puts the project that was being rescanned back on screen.
    fn return_from_rescan(&mut self, cx: &mut Context<Self>) {
        self.pending_startgg_url = None;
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
            "Scanned in {:.1}s · {:.0}×",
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
        self.edge_cancel.store(true, Ordering::SeqCst);
        self.edge_gen += 1;
        self.edge_times.clear();
        self.edge_loading = false;
        self.trim_open = false;
        self.trim_auto_opened = false;
        self.drag = TimelineDrag::None;
        self.drag_cut = None;
        self.drag_was_playing = false;
        self.zoom_view = None;
        self.cut_ghost = None;
        self.player = None;
        self.textures.clear_all();
        self.model = None;
        self.selected = None;
        self.startgg_task = None;
        self.startgg_snapshot.clear();
        self.pending_startgg_url = None;
        self.popover = None;
        self.active_field = None;
        self.rename_target = None;
        self.startgg_input.clear();
        self.export_open = false;
        self.export_plan = None;
        self.export_error = None;
        if self.export_shared.is_none() {
            self.export_job = None;
        }
        self.pane_review = false;
        if saved {
            self.status = None;
        }
    }

    /// Shows `model`, with `selected` or else its first set selected.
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
        let first_sel = selected
            .or_else(|| proj.sets.first().map(|s| Selection::Set(s.id.clone())))
            .or_else(|| proj.games.first().map(|g| Selection::Game(g.id.clone())));

        self.player = Some(VideoPlayer::new(ff, proj.path.clone(), proj.media.clone()));
        self.model = Some(model);
        self.active_field = None;
        self.last_frame_gen = 0;
        self.sidebar_scroll.set_offset(point(px(0.0), px(0.0)));
        self.select_item(first_sel, true, cx);
        // Nobody picked this one, so it does not open the drawer.
        self.close_trim(cx);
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
        let path = self.scanning_path.take();
        self.stop_scan();
        if let Some(path) = path.filter(|_| self.rescan_from.is_none()) {
            // Back on Welcome with the file still chosen, however it was opened.
            self.set_onboarding_video(path);
        }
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

    fn select_item(&mut self, sel: Option<Selection>, seek_to_start: bool, cx: &mut Context<Self>) {
        self.select_item_with_trim(sel, seek_to_start, true, cx);
    }

    fn select_item_with_trim(
        &mut self,
        sel: Option<Selection>,
        seek_to_start: bool,
        auto_trim: bool,
        cx: &mut Context<Self>,
    ) {
        if self.selected != sel {
            self.selected = sel;
            // The old item's frames must not pass for the new one's.
            self.textures.set_edge_frames(Vec::new());
            self.zoom_view = self.target_zoom_window().map(ZoomView::snap);
            self.cut_ghost = None;
            if auto_trim {
                self.follow_selection_with_trim();
            }
        }
        self.sidebar_reveal.set(true);
        if seek_to_start {
            if let Some((start, _)) = self.selected_range() {
                if let Some(p) = &self.player {
                    p.seek_keep_playing(start);
                }
            }
        }
        self.refresh_edge_frames();
        cx.notify();
    }

    /// A flagged game opens the trim drawer, and leaving it closes it again. Set-level flags are
    /// about grouping rather than cuts, so they leave the drawer closed. A drawer the user opened
    /// stays.
    fn follow_selection_with_trim(&mut self) {
        if !self.trim_open || self.trim_auto_opened {
            let flagged_game = matches!(self.selected, Some(Selection::Game(_)))
                && self.selection_needs_check();
            self.trim_open = flagged_game;
            self.trim_auto_opened = flagged_game;
        }
    }

    fn open_trim(&mut self, cx: &mut Context<Self>) {
        if self.selected.is_some() && !self.trim_open {
            self.trim_open = true;
            self.trim_auto_opened = false;
            self.refresh_edge_frames();
            cx.notify();
        }
    }

    fn close_trim(&mut self, cx: &mut Context<Self>) {
        self.trim_open = false;
        self.trim_auto_opened = false;
        self.refresh_edge_frames();
        cx.notify();
    }

    /// Decodes the frames around both cuts, which only the open drawer shows.
    fn refresh_edge_frames(&mut self) {
        self.edge_cancel.store(true, Ordering::SeqCst);
        let range = self.selected_range();
        if let Some((start, _)) = range {
            self.selected_at = start;
        }
        let Some((start, end)) = range.filter(|_| self.trim_open) else {
            self.edge_gen += 1;
            self.edge_times.clear();
            self.edge_loading = false;
            self.textures.set_edge_frames(Vec::new());
            return;
        };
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
        let old_range = self.selected_range();
        let prev_win = self.zoom_window();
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
            let new_range = self.selected_range();
            if let (Some((s, e)), Some(p)) = (new_range, &self.player) {
                p.seek(match edge {
                    Edge::Start => s,
                    Edge::End => e,
                });
            }
            let now = Instant::now();
            if let (Some((os, oe)), Some((ns, ne))) = (old_range, new_range) {
                let (old_cut, new_cut) = match edge {
                    Edge::Start => (os, ns),
                    Edge::End => (oe, ne),
                };
                // Repeated nudges on the same edge keep the original anchor so the whole cut reads.
                let from = self
                    .cut_ghost
                    .filter(|(g, at)| {
                        g.edge == edge && now.saturating_duration_since(*at) < GHOST_DURATION
                    })
                    .map_or(old_cut, |(g, _)| g.from);
                let removed = match edge {
                    Edge::Start => new_cut > from,
                    Edge::End => new_cut < from,
                };
                if (new_cut - from).abs() > 0.01 {
                    self.cut_ghost = Some((
                        CutDelta {
                            from,
                            to: new_cut,
                            edge,
                            removed,
                            strength: 1.0,
                            live: false,
                        },
                        now,
                    ));
                }
            }
            if let Some(target) = self.target_zoom_window() {
                let view = self
                    .zoom_view
                    .get_or_insert_with(|| ZoomView::snap(prev_win.unwrap_or(target)));
                view.reframe(target, now, REFRAME_HOLD);
            }
            self.refresh_edge_frames();
            cx.notify();
        }
    }

    fn nudge_selected(&mut self, edge: Edge, delta: f64, cx: &mut Context<Self>) {
        self.open_trim(cx);
        let Some((s, e)) = self.selected_range() else { return };
        let target = match edge {
            Edge::Start => s + delta,
            Edge::End => e + delta,
        };
        self.trim_selected(edge, target, cx);
    }

    fn approve_and_next(&mut self, cx: &mut Context<Self>) {
        let cur = self.selected.clone();
        let flagged = self.selection_needs_check();
        let next = if let Some(m) = &mut self.model {
            // Approving something that was never in doubt would be an undo step nobody can see.
            if let Some(sel) = cur.as_ref().filter(|_| flagged) {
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
            if self.trim_auto_opened {
                self.close_trim(cx);
            }
            self.set_status(Tone::Ok, "Nothing left to look at");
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
            self.set_status(Tone::Ok, "Nothing left to look at");
            cx.notify();
        }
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
        let cached_bracket = self
            .onboarding_bracket
            .as_ref()
            .filter(|_| self.onboarding_bracket_url.as_deref() == Some(url.as_str()))
            .cloned();

        std::thread::spawn(move || {
            let outcome = (|| -> StartGgOutcome {
                let bracket = match cached_bracket {
                    Some(b) => b,
                    None => fetch_bracket(&url)?,
                };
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
                Ok(Matched {
                    tournament: bracket.display_tournament(),
                    url,
                    games,
                    sets,
                })
            })();
            if let Ok(mut guard) = task.lock() {
                *guard = StartGgTask::Done(outcome);
            }
        });
        cx.notify();
    }

    fn finish_startgg_sync(&mut self, matched: Matched, cx: &mut Context<Self>) {
        let Matched {
            url,
            tournament,
            mut games,
            sets,
        } = matched;
        let snapshot = std::mem::take(&mut self.startgg_snapshot);
        let Some(m) = &mut self.model else { return };
        if !keep_edits(&mut games, &snapshot, &m.project.games) {
            self.set_status(Tone::Error, "Start.gg: games changed while matching, run it again");
            return;
        }
        let in_sets = games.iter().filter(|g| g.set_id.is_some()).count();
        let summary = format!(
            "Matched {} · {}",
            widgets::count(sets.len(), "set"),
            widgets::count(in_sets, "game")
        );
        m.apply_startgg_alignment(games, sets, url, tournament);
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

    /// Undo and redo are for the editor itself, never for a project behind a sheet or popover.
    fn can_edit(&self) -> bool {
        self.model.is_some()
            && self.popover.is_none()
            && self.active_field.is_none()
            && !self.export_open
            && self.drag == TimelineDrag::None
    }

    fn undo(&mut self, cx: &mut Context<Self>) {
        let prev_sel = self.selected.clone();
        let prev_win = self.zoom_window();
        if self.can_edit() && self.model.as_mut().is_some_and(|m| m.undo()) {
            // A message such as "Matched 3 sets" is about what was just taken back.
            self.status = None;
            self.after_edit(cx);
            self.reframe_after_history(prev_sel, prev_win);
        }
    }

    fn redo(&mut self, cx: &mut Context<Self>) {
        let prev_sel = self.selected.clone();
        let prev_win = self.zoom_window();
        if self.can_edit() && self.model.as_mut().is_some_and(|m| m.redo()) {
            self.status = None;
            self.after_edit(cx);
            self.reframe_after_history(prev_sel, prev_win);
        }
    }

    /// Glides the zoomed viewport when undo/redo changed the selected item's bounds in place.
    fn reframe_after_history(&mut self, prev_sel: Option<Selection>, prev_win: Option<(f64, f64)>) {
        if self.selected == prev_sel {
            if let Some(target) = self.target_zoom_window() {
                let now = Instant::now();
                let view = self
                    .zoom_view
                    .get_or_insert_with(|| ZoomView::snap(prev_win.unwrap_or(target)));
                view.reframe(target, now, Duration::ZERO);
            }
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

    /// Target time range of the zoomed strip: the clip with ±30 s breathing room on each side.
    fn target_zoom_window(&self) -> Option<(f64, f64)> {
        let (start, end) = self.selected_range()?;
        let dur = self.model.as_ref()?.project.media.duration;
        let from = (start - 30.0).max(0.0);
        Some((from, (end + 30.0).min(dur).max(from + 5.0)))
    }

    /// Displayed time range of the zoomed strip: glides smoothly after trims, holds still during a drag.
    fn zoom_window(&self) -> Option<(f64, f64)> {
        if let Some(view) = &self.zoom_view {
            return Some(view.current(Instant::now()));
        }
        self.target_zoom_window()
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
    fn grab_timeline(
        &mut self,
        drag: TimelineDrag,
        x: Pixels,
        click_count: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(at) = self.drag_time(drag, x) else {
            return;
        };
        let (start, end) = self.selected_range().unwrap_or_default();
        self.drag_was_playing = self.player.as_ref().is_some_and(|p| p.is_playing());
        self.drag = drag;
        self.drag_cut = None;
        if matches!(
            drag,
            TimelineDrag::ZoomScrub | TimelineDrag::ZoomStart | TimelineDrag::ZoomEnd
        ) {
            let now = Instant::now();
            if let Some(view) = &mut self.zoom_view {
                view.freeze(now);
            } else if let Some(target) = self.target_zoom_window() {
                self.zoom_view = Some(ZoomView::snap(target));
            }
        }
        match drag {
            TimelineDrag::Overview => {
                self.seek(at);
                // Only the press selects, and never auto-opens the trim drawer so the ribbon stays
                // put under the pointer. Dragging across other sets just scrubs.
                let hit = self
                    .model
                    .as_ref()
                    .and_then(|m| ribbon_hit(&m.project, self.selected.as_ref(), at, click_count));
                if hit.is_some() && hit != self.selected {
                    self.select_item_with_trim(hit, false, false, cx);
                }
            }
            TimelineDrag::ZoomStart => {
                self.cut_ghost = None;
                self.drag_offset = start - at;
                self.drag_cut = Some((Edge::Start, start));
                self.seek(start);
            }
            TimelineDrag::ZoomEnd => {
                self.cut_ghost = None;
                self.drag_offset = end - at;
                self.drag_cut = Some((Edge::End, end));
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
        let drag = std::mem::replace(&mut self.drag, TimelineDrag::None);
        let was_playing = std::mem::take(&mut self.drag_was_playing);
        if let Some((edge, at)) = self.drag_cut.take() {
            if keep {
                self.trim_selected(edge, at, cx);
            } else if let Some((s, e)) = self.selected_range() {
                self.seek(if edge == Edge::Start { s } else { e });
            }
        } else if keep
            && was_playing
            && matches!(drag, TimelineDrag::Overview | TimelineDrag::ZoomScrub)
        {
            if let Some(p) = &self.player {
                p.play();
            }
        }
        cx.notify();
    }

    fn cut_at_playhead(&mut self, edge: Edge, cx: &mut Context<Self>) {
        self.open_trim(cx);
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
        if let Some(field) = self.active_field {
            self.on_field_key(field, ev, cx);
            return;
        }
        if let Some(pop) = self.popover {
            if ks.key == "escape" {
                self.close_popover(cx);
            } else if pop == Popover::Rescan && ks.key == "enter" && !ev.is_held {
                self.rescan(cx);
            }
            return;
        }
        if self.on_welcome() {
            if ks.key == "enter" && !ev.is_held {
                self.start_onboarding(cx);
            }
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
        if self.export_open {
            if ks.key == "escape" {
                self.close_export_sheet(cx);
            }
            return;
        }
        if self.model.is_none() {
            return;
        }
        match ks.key.as_str() {
            "space" => self.toggle_play(cx),
            "left" => self.seek_by(if shift { -15.0 } else { -5.0 }),
            "right" => self.seek_by(if shift { 15.0 } else { 5.0 }),
            "," => self.seek_frames(-1.0),
            "." => self.seek_frames(1.0),
            "t" if self.trim_open => self.close_trim(cx),
            "t" => self.open_trim(cx),
            "escape" => self.close_trim(cx),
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

/// What to save so the app looks like `target`: the system's setting where that already does.
fn appearance_for(target: ThemeMode, os: ThemeMode) -> Appearance {
    match target {
        _ if target == os => Appearance::System,
        ThemeMode::Light => Appearance::Light,
        ThemeMode::Dark => Appearance::Dark,
    }
}

/// Keeps the native title bar in step with an explicit choice. `None` lets it follow the system.
fn apply_window_appearance(appearance: Appearance, cx: &App) {
    cx.set_window_appearance(match appearance {
        Appearance::System => None,
        Appearance::Light => Some(WindowAppearance::Light),
        Appearance::Dark => Some(WindowAppearance::Dark),
    });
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
    new.tournament_name = before.tournament_name;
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
        // Every key comes through here, also the ones for text fields and popovers.
        if !self.focus_handle.is_focused(window) {
            self.focus_handle.focus(window, cx);
        }

        let body = if self.scan_shared.is_some() {
            self.render_scanning(&t, cx)
        } else if self.model.is_some() {
            self.render_editor(&t, window.viewport_size(), cx)
        } else {
            self.render_welcome(&t, cx)
        };

        div()
            .id("root-app")
            .size_full()
            .bg(t.canvas)
            .text_color(t.ink)
            .typ(ROW)
            .relative()
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_action(cx.listener(|this, _: &menus::Undo, _, cx| this.undo(cx)))
            .on_action(cx.listener(|this, _: &menus::Redo, _, cx| this.redo(cx)))
            .on_action(cx.listener(|this, _: &menus::OpenVideo, _, cx| {
                let typing = this.active_field.is_some_and(|f| f != Field::Welcome);
                if !typing
                    && !this.export_open
                    && this.popover.is_none()
                    && this.scan_shared.is_none()
                {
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
            .children(self.render_popover(&t, window.viewport_size(), cx))
            .when(self.export_open && self.model.is_some(), |this| {
                this.child(self.render_export_sheet(&t, cx))
            })
            .when(
                matches!(self.drag, TimelineDrag::ZoomStart | TimelineDrag::ZoomEnd),
                // Keeps the resize cursor when the pointer leaves the strip.
                |this| this.child(div().absolute().inset_0().occlude().cursor_col_resize()),
            )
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

        let default_size = cx
            .primary_display()
            .map(|d| {
                let vis = d.visible_bounds().size;
                let w = f32::from(vis.width).min(1380.0).max(1200.0);
                // Leave room for the native title bar on smaller laptop displays (e.g., 13" MacBook).
                let h = (f32::from(vis.height) - 36.0).min(860.0).max(720.0);
                size(px(w), px(h))
            })
            .unwrap_or_else(|| size(px(1380.0), px(860.0)));
        let bounds = Bounds::centered(None, default_size, cx);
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
                cx.new(|cx| {
                    let store = Store::open_default();
                    VodSplitterApp::new(window, cx, store, init, open_requests)
                })
            },
        )
        .detach_and_log_err(cx);
    });
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Set s1 with g1 0..100 and g2 120..200, set s2 with g3 300..400, in a 500 s VOD.
    pub(crate) fn project() -> Project {
        let media = Media {
            duration: 500.0,
            fps: 60.0,
            width: 1280,
            height: 720,
            size_bytes: 50_000_000,
            ..Default::default()
        };
        let mut p = Project::new("id".into(), "/v/weekly.mp4".into(), media);
        for (id, set, start, end) in [
            ("g1", "s1", 0.0, 100.0),
            ("g2", "s1", 120.0, 200.0),
            ("g3", "s2", 300.0, 400.0),
        ] {
            p.games.push(Game {
                set_id: Some(set.into()),
                ..game(id, start, end)
            });
        }
        for (id, start, end) in [("s1", 0.0, 200.0), ("s2", 300.0, 400.0)] {
            p.sets.push(VodSet {
                id: id.into(),
                label: String::new(),
                start,
                end,
                confidence: 1.0,
                flags: Vec::new(),
                included: true,
                checked: false,
            });
        }
        p
    }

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
        before.tournament_name = Some("Supernova 2026".into());
        before.games = vec![game("g1", 0.0, 100.0)];
        let mut new = Project::new("id".into(), path, Media::default());
        keep_settings(&mut new, before);
        assert_eq!(new.output_dir, Some("/clips".into()));
        assert_eq!(new.export_mode, vod_core::types::ExportMode::Exact);
        assert_eq!(new.startgg_url.as_deref(), Some("https://www.start.gg/x"));
        assert_eq!(new.tournament_name.as_deref(), Some("Supernova 2026"));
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
