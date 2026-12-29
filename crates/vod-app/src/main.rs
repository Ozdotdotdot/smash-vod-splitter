#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod image_util;
mod text_edit;
mod theme;
mod timeline;

use gpui::{
    App, Bounds, Context, Entity, ExternalPaths, FocusHandle, Focusable, FontWeight, KeyDownEvent,
    ObjectFit, PathPromptOptions, Pixels, SharedString, Window, WindowBounds, WindowOptions, div,
    img, prelude::*, px, rgb, size,
};
use gpui_platform::application;
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use vod_core::export::{estimate_export_bytes, plan_export, run_export};
use vod_core::ffmpeg::Ffmpeg;
use vod_core::model::{Edge, EditorModel, Selection};
use vod_core::ocr::read_game_players;
use vod_core::player::VideoPlayer;
use vod_core::scan::{ScanResult, scan_video};
use vod_core::startgg::{align_games_to_bracket, apply_aligned_sets, fetch_bracket};
use vod_core::store::{Store, video_id};
use vod_core::types::{
    BgraFrame, ExportJob, ExportMode, ExportState, Game, Project, RecentItem, ScanProgress,
    VodSet, format_hms, format_timecode,
};

use crate::image_util::{TexturePool, bgra_to_render_image};
use crate::text_edit::InlinePrompt;
use crate::timeline::{TimelineData, render_overview_timeline, render_zoomed_timeline};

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

struct ThumbResult {
    key: String,
    frame: BgraFrame,
}

enum StartGgTask {
    Running,
    Done(Result<(String, String, Vec<Game>, Vec<VodSet>), String>),
}

struct VodSplitterApp {
    focus_handle: FocusHandle,
    ff: Result<Ffmpeg, String>,
    hw_encoder: String,
    store: Store,
    recents: Vec<RecentItem>,

    model: Option<EditorModel>,
    player: Option<VideoPlayer>,
    selected: Option<Selection>,
    last_frame_gen: u64,
    last_position: f64,
    last_playing: bool,

    textures: TexturePool,
    overview_bounds: Rc<Cell<Bounds<Pixels>>>,
    zoom_bounds: Rc<Cell<Bounds<Pixels>>>,

    // Active scan state
    scanning_path: Option<PathBuf>,
    scan_cancel: Option<Arc<AtomicBool>>,
    scan_shared: Option<Arc<Mutex<ScanStatus>>>,
    scan_progress: Option<ScanProgress>,

    // Edge filmstrip state (3 start frames + 3 end frames)
    edge_spacing_s: f64,
    edge_gen: u64,
    edge_cancel: Arc<AtomicBool>,
    edge_times: Vec<f64>,
    edge_pending: Arc<Mutex<Option<EdgeBatchResult>>>,

    // Background game thumbnail queue
    thumb_queue: Arc<Mutex<Vec<ThumbResult>>>,
    thumb_cancel: Arc<AtomicBool>,

    // Export modal state
    export_open: bool,
    export_scope: ExportScope,
    export_cancel: Option<Arc<AtomicBool>>,
    export_shared: Option<Arc<Mutex<ExportJob>>>,
    export_job: Option<ExportJob>,
    export_error: Option<String>,

    // Inline prompt overlay (rename / paste set names / start.gg URL)
    prompt: Option<Entity<InlinePrompt>>,

    // Background Start.gg sync + OCR task
    startgg_task: Option<Arc<Mutex<StartGgTask>>>,

    // Toast / status message
    status_msg: Option<String>,
}

impl VodSplitterApp {
    fn new(window: &mut Window, cx: &mut Context<Self>, initial_file: Option<PathBuf>) -> Self {
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);

        let ff = Ffmpeg::find().map_err(|e| e.to_string());
        let hw_encoder = ff
            .as_ref()
            .map(|f| f.hw_encoder().to_string())
            .unwrap_or_else(|_| "none".to_string());
        let store = Store::open_default();
        let recents = store.list_recents();

        let mut app = Self {
            focus_handle,
            ff,
            hw_encoder,
            store,
            recents,
            model: None,
            player: None,
            selected: None,
            last_frame_gen: 0,
            last_position: -1.0,
            last_playing: false,
            textures: TexturePool::default(),
            overview_bounds: Rc::new(Cell::new(Bounds::default())),
            zoom_bounds: Rc::new(Cell::new(Bounds::default())),
            scanning_path: None,
            scan_cancel: None,
            scan_shared: None,
            scan_progress: None,
            edge_spacing_s: 0.5,
            edge_gen: 0,
            edge_cancel: Arc::new(AtomicBool::new(false)),
            edge_times: Vec::new(),
            edge_pending: Arc::new(Mutex::new(None)),
            thumb_queue: Arc::new(Mutex::new(Vec::new())),
            thumb_cancel: Arc::new(AtomicBool::new(false)),
            export_open: false,
            export_scope: ExportScope::SetsAndGames,
            export_cancel: None,
            export_shared: None,
            export_job: None,
            export_error: None,
            prompt: None,
            startgg_task: None,
            status_msg: None,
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
                app.open_video(p, false, cx);
            }
        }
        app
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        let mut dirty = false;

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
                    if msg != "canceled" {
                        self.status_msg = Some(format!("Scan failed: {msg}"));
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
            if let Some(m) = &mut self.model {
                m.project.exports.insert(0, finished_job);
                let _ = self.store.save_project(&m.project);
            }
        }

        // 6. Sync background Start.gg + OCR alignment
        let mut sgg_done = None;
        if let Some(task) = &self.startgg_task {
            if let Ok(guard) = task.try_lock() {
                if let StartGgTask::Done(res) = &*guard {
                    sgg_done = Some(res.clone());
                }
            }
        }
        if let Some(res) = sgg_done {
            self.startgg_task = None;
            match res {
                Ok((url, tourney, games, sets)) => {
                    let set_n = sets.len();
                    let first_sel = if let Some(m) = &mut self.model {
                        m.apply_startgg_alignment(games, sets, url);
                        m.project
                            .games
                            .first()
                            .map(|g| Selection::Game(g.id.clone()))
                    } else {
                        None
                    };
                    if self.model.is_some() {
                        self.save_now();
                        self.select_item(first_sel, false, cx);
                    }
                    self.status_msg = Some(format!("Matched {set_n} sets · {tourney}"));
                }
                Err(msg) => {
                    self.status_msg = Some(format!("Start.gg: {msg}"));
                }
            }
            dirty = true;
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
            prompt: Some("Open tournament VOD".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                if let Some(path) = paths.into_iter().next() {
                    let _ = this.update(cx, |app, cx| {
                        app.open_video(path, false, cx);
                    });
                }
            }
        })
        .detach();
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
                            let _ = app.store.save_project(&m.project);
                            cx.notify();
                        }
                    });
                }
            }
        })
        .detach();
    }

    fn open_video(&mut self, path: PathBuf, force_rescan: bool, cx: &mut Context<Self>) {
        let Ok(ff) = self.ff.clone() else {
            self.status_msg = Some("FFmpeg was not found on this machine.".to_string());
            cx.notify();
            return;
        };

        self.cancel_scan();
        self.thumb_cancel.store(true, Ordering::SeqCst);
        self.edge_cancel.store(true, Ordering::SeqCst);
        self.player = None;
        self.textures.clear_all();
        self.status_msg = None;
        self.export_open = false;
        self.export_job = None;

        let id = match video_id(&path) {
            Ok(id) => id,
            Err(e) => {
                self.status_msg = Some(format!("Could not read file: {e}"));
                cx.notify();
                return;
            }
        };

        if !force_rescan {
            if let Ok(Some(mut saved)) = self.store.load_project(&id) {
                saved.path = path.clone();
                if let Ok(media) = ff.probe(&path) {
                    saved.media = media;
                    self.load_editor_project(saved, cx);
                    return;
                }
            }
        }

        let media = match ff.probe(&path) {
            Ok(m) => m,
            Err(e) => {
                self.status_msg = Some(format!("{e}"));
                cx.notify();
                return;
            }
        };

        // Launch background scan
        let cancel = Arc::new(AtomicBool::new(false));
        let shared = Arc::new(Mutex::new(ScanStatus::Running(ScanProgress {
            phase: "Finding the game screen".into(),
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
        self.model = None;
        self.selected = None;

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
        cx.notify();
    }

    fn finish_scan(&mut self, path: PathBuf, res: ScanResult, cx: &mut Context<Self>) {
        let Ok(ff) = self.ff.clone() else { return };
        let Ok(media) = ff.probe(&path) else { return };
        let id = video_id(&path).unwrap_or_else(|_| "project".to_string());
        let mut proj = Project::new(id, path, media);
        proj.games = res.games;
        proj.sets = res.sets;
        proj.signal = res.signal;
        proj.warnings = res.warnings;
        let _ = self.store.save_project(&proj);
        self.recents = self.store.list_recents();
        self.status_msg = Some(format!(
            "{:.1}m scanned in {:.2}s ({:.0}x) · {} sets · {} games",
            proj.media.duration / 60.0,
            res.total_seconds,
            proj.media.duration / res.total_seconds.max(0.01),
            proj.sets.len(),
            proj.games.len()
        ));
        self.load_editor_project(proj, cx);
    }

    fn load_editor_project(&mut self, proj: Project, cx: &mut Context<Self>) {
        let Ok(ff) = self.ff.clone() else { return };
        let player = VideoPlayer::new(ff.clone(), proj.path.clone(), proj.media.clone());
        let first_sel = proj
            .games
            .first()
            .map(|g| Selection::Game(g.id.clone()))
            .or_else(|| proj.sets.first().map(|s| Selection::Set(s.id.clone())));

        let path = proj.path.clone();
        let media = proj.media.clone();
        let games_for_thumbs: Vec<(String, f64)> = proj
            .games
            .iter()
            .map(|g| (g.id.clone(), (g.go + 2.0).min(g.end)))
            .collect();

        self.model = Some(EditorModel::new(proj));
        self.player = Some(player);
        self.last_frame_gen = 0;
        self.select_item(first_sel, true, cx);

        // Pre-warm game list thumbnails in background batches (instant sidebar visuals!)
        self.thumb_cancel = Arc::new(AtomicBool::new(false));
        let cancel = Arc::clone(&self.thumb_cancel);
        let queue = Arc::clone(&self.thumb_queue);
        std::thread::spawn(move || {
            for (gid, t) in games_for_thumbs {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                if let Ok(frame) = ff.extract_bgra_frame(&path, &media, t, 160) {
                    if !cancel.load(Ordering::Relaxed) {
                        if let Ok(mut q) = queue.lock() {
                            q.push(ThumbResult { key: gid, frame });
                        }
                    }
                }
            }
        });
        cx.notify();
    }

    fn cancel_scan(&mut self) {
        if let Some(c) = self.scan_cancel.take() {
            c.store(true, Ordering::SeqCst);
        }
        self.scan_shared = None;
        self.scan_progress = None;
        self.scanning_path = None;
    }

    fn save_now(&mut self) {
        if let Some(m) = &self.model {
            let _ = self.store.save_project(&m.project);
            self.recents = self.store.list_recents();
        }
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
        let Some(m) = &self.model else {
            return String::new();
        };
        match self.selected.as_ref() {
            Some(Selection::Game(gid)) => {
                let Some(g) = m.project.games.iter().find(|g| &g.id == gid) else {
                    return String::new();
                };
                if let Some(sid) = &g.set_id {
                    let s_idx = m.project.sets.iter().position(|s| &s.id == sid).unwrap_or(0);
                    let set_title = m.project.sets.get(s_idx).map(|s| {
                        if s.label.is_empty() {
                            format!("Set {}", s_idx + 1)
                        } else {
                            s.label.clone()
                        }
                    }).unwrap_or_default();
                    let g_num = m
                        .project
                        .games
                        .iter()
                        .filter(|x| x.set_id.as_deref() == Some(sid.as_str()))
                        .position(|x| &x.id == gid)
                        .map(|i| i + 1)
                        .unwrap_or(1);
                    format!("{set_title} · Game {g_num}")
                } else {
                    "Game".to_string()
                }
            }
            Some(Selection::Set(sid)) => {
                let s_idx = m.project.sets.iter().position(|s| &s.id == sid).unwrap_or(0);
                m.project
                    .sets
                    .get(s_idx)
                    .map(|s| {
                        if s.label.is_empty() {
                            format!("Set {}", s_idx + 1)
                        } else {
                            s.label.clone()
                        }
                    })
                    .unwrap_or_default()
            }
            None => String::new(),
        }
    }

    fn select_item(&mut self, sel: Option<Selection>, seek_to_start: bool, cx: &mut Context<Self>) {
        self.selected = sel;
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
            self.edge_times.clear();
            self.textures.set_edge_frames(Vec::new());
            return;
        };
        let Some(m) = &self.model else { return };
        let Ok(ff) = self.ff.clone() else { return };

        let step = if self.edge_spacing_s <= 0.0 {
            m.project.media.frame_step()
        } else {
            self.edge_spacing_s
        };
        let dur = m.project.media.duration;
        let times = vec![
            (start - step).clamp(0.0, dur),
            start.clamp(0.0, dur),
            (start + step).clamp(0.0, dur),
            (end - step).clamp(0.0, dur),
            end.clamp(0.0, dur),
            (end + step).clamp(0.0, dur),
        ];

        self.edge_gen += 1;
        let gen_id = self.edge_gen;
        self.edge_times = times.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        self.edge_cancel = Arc::clone(&cancel);

        let path = m.project.path.clone();
        let media = m.project.media.clone();
        let pending = Arc::clone(&self.edge_pending);

        std::thread::spawn(move || {
            if let Ok(frames) = ff.extract_bgra_batch(&path, &media, &times, 240, &cancel) {
                if !cancel.load(Ordering::Relaxed) {
                    if let Ok(mut guard) = pending.lock() {
                        *guard = Some(EdgeBatchResult {
                            gen_id,
                            times,
                            frames,
                        });
                    }
                }
            }
        });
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
            if let Some(p) = &self.player {
                p.seek(new_t);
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
            self.status_msg = Some("All items checked! Ready to export.".to_string());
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
            self.status_msg = Some("No remaining items flagged for check.".to_string());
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
        let prompt = cx.new(|cx| {
            InlinePrompt::new(
                title,
                "Folder / clip filename",
                initial,
                false,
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
        let prompt = cx.new(|cx| {
            InlinePrompt::new(
                "Paste Set Names",
                "One set title per line",
                String::new(),
                true,
                window,
                cx,
                move |val, w, cx| {
                    let _ = weak.update(cx, |app, cx| {
                        app.prompt = None;
                        if let Some(m) = &mut app.model {
                            let n = m.paste_set_labels(&start_set, &val);
                            app.save_now();
                            app.status_msg = Some(format!("Named {n} set(s)."));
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
        let prompt = cx.new(|cx| {
            InlinePrompt::new(
                "Sync Start.gg Bracket",
                "Paste Start.gg bracket or event URL (Cmd/Ctrl+V)",
                initial,
                false,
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
        let path = m.project.path.clone();
        let media = m.project.media.clone();

        let task = Arc::new(Mutex::new(StartGgTask::Running));
        self.startgg_task = Some(Arc::clone(&task));
        self.status_msg = Some("Fetching Start.gg bracket & reading player tags…".into());

        std::thread::spawn(move || {
            let outcome = (|| -> Result<(String, String, Vec<Game>, Vec<VodSet>), String> {
                let bracket = fetch_bracket(&url)?;
                let ocr = read_game_players(&ff, &path, &media, &games_in);
                let mut games = games_in;
                for (g, o) in games.iter_mut().zip(ocr.iter()) {
                    g.ocr_players = o.summary();
                }
                let aligned = align_games_to_bracket(&games, &bracket, &ocr);
                if aligned.is_empty() {
                    return Err("Could not match VOD games to bracket sets.".into());
                }
                let sets = apply_aligned_sets(&mut games, &aligned, media.duration);
                Ok((url, bracket.tournament_name, games, sets))
            })();
            if let Ok(mut guard) = task.lock() {
                *guard = StartGgTask::Done(outcome);
            }
        });
        cx.notify();
    }

    fn start_export(&mut self, cx: &mut Context<Self>) {
        let Some(m) = &self.model else { return };
        let Ok(ff) = self.ff.clone() else { return };
        let Some(out_dir) = m.project.output_dir.clone() else {
            self.export_error = Some("Choose an output folder first.".to_string());
            cx.notify();
            return;
        };

        let mut set_ids = Vec::new();
        let mut game_ids = Vec::new();
        if matches!(
            self.export_scope,
            ExportScope::SetsAndGames | ExportScope::SetsOnly
        ) {
            set_ids = m
                .project
                .sets
                .iter()
                .filter(|s| s.included)
                .map(|s| s.id.clone())
                .collect();
        }
        if matches!(
            self.export_scope,
            ExportScope::SetsAndGames | ExportScope::GamesOnly
        ) {
            game_ids = m
                .project
                .games
                .iter()
                .filter(|g| g.included)
                .map(|g| g.id.clone())
                .collect();
        }

        let mode = m.project.export_mode;
        let files = match plan_export(&m.project, &game_ids, &set_ids, &out_dir, mode) {
            Ok(f) => f,
            Err(e) => {
                self.export_error = Some(e.to_string());
                cx.notify();
                return;
            }
        };

        self.export_error = None;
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

    fn on_key_down(&mut self, ev: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if self.prompt.is_some() {
            return;
        }
        let ks = &ev.keystroke;
        let cmd = ks.modifiers.platform || ks.modifiers.control;
        let shift = ks.modifiers.shift;

        match ks.key.as_str() {
            "o" if cmd => self.open_file_dialog(cx),
            "z" if cmd && shift => {
                if let Some(m) = &mut self.model {
                    if m.redo() {
                        self.save_now();
                        self.refresh_edge_frames();
                        cx.notify();
                    }
                }
            }
            "z" if cmd => {
                if let Some(m) = &mut self.model {
                    if m.undo() {
                        self.save_now();
                        self.refresh_edge_frames();
                        cx.notify();
                    }
                }
            }
            "escape" if self.export_open => {
                self.export_open = false;
                cx.notify();
            }
            "space" if !self.export_open => {
                if let Some(p) = &self.player {
                    p.toggle_play();
                    cx.notify();
                }
            }
            "left" if !self.export_open => {
                if let Some(p) = &self.player {
                    let step = if shift { 15.0 } else { 5.0 };
                    p.seek(p.current_time() - step);
                }
            }
            "right" if !self.export_open => {
                if let Some(p) = &self.player {
                    let step = if shift { 15.0 } else { 5.0 };
                    p.seek(p.current_time() + step);
                }
            }
            "," if !self.export_open => {
                if let (Some(p), Some(m)) = (&self.player, &self.model) {
                    p.seek(p.current_time() - m.project.media.frame_step());
                }
            }
            "." if !self.export_open => {
                if let (Some(p), Some(m)) = (&self.player, &self.model) {
                    p.seek(p.current_time() + m.project.media.frame_step());
                }
            }
            "i" if !self.export_open => {
                if let Some(p) = &self.player {
                    let t = p.current_time();
                    self.trim_selected(Edge::Start, t, cx);
                }
            }
            "o" if !self.export_open => {
                if let Some(p) = &self.player {
                    let t = p.current_time();
                    self.trim_selected(Edge::End, t, cx);
                }
            }
            "[" if !self.export_open => {
                let d = if shift { -5.0 } else { -0.5 };
                self.nudge_selected(Edge::Start, d, cx);
            }
            "]" if !self.export_open => {
                let d = if shift { 5.0 } else { 0.5 };
                self.nudge_selected(Edge::Start, d, cx);
            }
            "q" if !self.export_open => {
                if let (Some((s, _)), Some(p)) = (self.selected_range(), &self.player) {
                    p.play_range((s - 1.5).max(0.0), s + 3.5);
                }
            }
            "w" if !self.export_open => {
                if let (Some((_, e)), Some(p)) = (self.selected_range(), &self.player) {
                    p.play_range((e - 3.5).max(0.0), e + 1.5);
                }
            }
            "m" if !self.export_open => {
                if let Some(p) = &self.player {
                    p.toggle_mute();
                    cx.notify();
                }
            }
            "enter" if !self.export_open => {
                self.approve_and_next(cx);
            }
            "n" if !self.export_open => {
                self.jump_next_to_check(cx);
            }
            _ => {}
        }
    }

    fn render_welcome(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let ff_badge = match &self.ff {
            Ok(f) => format!("FFmpeg · {}", self.hw_encoder_label(&f.version)),
            Err(e) => format!("FFmpeg missing: {e}"),
        };
        let ff_ok = self.ff.is_ok();

        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .p_8()
            .gap_6()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_2xl()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(theme::TEXT_PRIMARY))
                            .child("Smash VOD Splitter"),
                    )
                    .child(
                        div()
                            .mt_1()
                            .px_3()
                            .py_1()
                            .rounded_full()
                            .bg(rgb(if ff_ok { theme::OK_BG } else { theme::DANGER_BG }))
                            .text_xs()
                            .text_color(rgb(if ff_ok { theme::OK } else { theme::DANGER }))
                            .child(ff_badge),
                    ),
            )
            .child(
                div()
                    .id("welcome-drop-zone")
                    .w(px(520.0))
                    .h(px(176.0))
                    .rounded_xl()
                    .bg(rgb(theme::BG_PANEL))
                    .border_2()
                    .border_dashed()
                    .border_color(rgb(theme::BORDER_STRONG))
                    .hover(|s| s.border_color(rgb(theme::ACCENT)).bg(rgb(theme::BG_SURFACE)))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| this.open_file_dialog(cx)))
                    .child(
                        div()
                            .text_base()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::TEXT_PRIMARY))
                            .child("Drop VOD or click to open"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme::TEXT_MUTED))
                            .child("MP4 · MKV · MOV · TS · WebM"),
                    )
                    .child(
                        div()
                            .mt_1()
                            .px_4()
                            .py_2()
                            .rounded_md()
                            .bg(rgb(theme::ACCENT))
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(0xFFFFFF))
                            .child("Open Video…"),
                    ),
            )
            .when_some(self.status_msg.clone(), |this, msg| {
                this.child(
                    div()
                        .px_4()
                        .py_2()
                        .rounded_md()
                        .bg(rgb(theme::DANGER_BG))
                        .text_sm()
                        .text_color(rgb(theme::DANGER))
                        .child(msg),
                )
            })
            .when(!self.recents.is_empty(), |this| {
                this.child(
                    div()
                        .w(px(560.0))
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(theme::TEXT_MUTED))
                                .child("RECENT TOURNAMENTS"),
                        )
                        .children(self.recents.iter().take(5).enumerate().map(|(i, r)| {
                            let path = r.path.clone();
                            let meta = format!(
                                "{} · {} sets · {} games",
                                format_hms(r.duration),
                                r.set_count,
                                r.game_count
                            );
                            div()
                                .id(("recent", i))
                                .w_full()
                                .px_4()
                                .py_2()
                                .rounded_lg()
                                .bg(rgb(theme::BG_PANEL))
                                .border_1()
                                .border_color(rgb(theme::BORDER))
                                .hover(|s| s.bg(rgb(theme::BG_SURFACE)))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .justify_between()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_video(path.clone(), false, cx);
                                }))
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb(theme::TEXT_PRIMARY))
                                        .child(r.name.clone()),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(theme::TEXT_SECONDARY))
                                        .child(meta),
                                )
                        })),
                )
            })
    }

    fn hw_encoder_label(&self, _ver: &str) -> String {
        match self.hw_encoder.as_str() {
            "h264_videotoolbox" => "Apple VideoToolbox".into(),
            "h264_nvenc" => "NVIDIA NVENC".into(),
            "h264_qsv" => "Intel QuickSync".into(),
            "h264_amf" => "AMD AMF".into(),
            other => other.into(),
        }
    }

    fn render_scanning(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let fname = self
            .scanning_path
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|s| s.to_str())
            .unwrap_or("video")
            .to_string();
        let prog = self.scan_progress.clone().unwrap_or(ScanProgress {
            phase: "Starting scan…".into(),
            overall: 0.0,
            phase_progress: 0.0,
            scanned_to: 0.0,
            speed: 0.0,
            eta_seconds: None,
            elapsed_seconds: 0.0,
        });
        let pct = (prog.overall * 100.0).clamp(0.0, 100.0);
        let stats = if prog.speed > 1.0 {
            let eta = prog
                .eta_seconds
                .map(|e| format!(" · ~{:.0}s left", e))
                .unwrap_or_default();
            format!(
                "{:.0}% · {:.0}x realtime · {:.1}s elapsed{eta}",
                pct, prog.speed, prog.elapsed_seconds
            )
        } else {
            format!("{:.0}% · {:.1}s elapsed", pct, prog.elapsed_seconds)
        };

        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .w(px(500.0))
                    .p_6()
                    .rounded_xl()
                    .bg(rgb(theme::BG_PANEL))
                    .border_1()
                    .border_color(rgb(theme::BORDER))
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::TEXT_PRIMARY))
                            .child(format!("Scanning {fname}")),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(theme::ACCENT))
                            .child(prog.phase),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(10.0))
                            .rounded_full()
                            .bg(rgb(theme::BG_APP))
                            .overflow_hidden()
                            .child(
                                div()
                                    .h_full()
                                    .w(gpui::relative(prog.overall.clamp(0.02, 1.0) as f32))
                                    .bg(rgb(theme::ACCENT))
                                    .rounded_full(),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(theme::TEXT_SECONDARY))
                                    .child(stats),
                            )
                            .child(
                                div()
                                    .id("cancel-scan-btn")
                                    .px_3()
                                    .py_1()
                                    .rounded_md()
                                    .bg(rgb(theme::BG_ELEVATED))
                                    .hover(|s| s.bg(rgb(theme::BG_HOVER)))
                                    .text_xs()
                                    .text_color(rgb(theme::TEXT_PRIMARY))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cancel_scan();
                                        cx.notify();
                                    }))
                                    .child("Cancel"),
                            ),
                    ),
            )
    }

    fn render_editor(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let model = self.model.as_ref().unwrap();
        let proj = &model.project;
        let fname = proj
            .path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("video")
            .to_string();
        let meta_badge = format!(
            "{}×{} · {:.0} fps · {}",
            proj.media.width,
            proj.media.height,
            proj.media.fps,
            format_hms(proj.media.duration)
        );
        let to_check = proj.games.iter().filter(|g| g.needs_check()).count()
            + proj.sets.iter().filter(|s| s.needs_check()).count();
        let can_undo = model.can_undo();
        let can_redo = model.can_redo();

        let (playing, pos, rate, muted) = self
            .player
            .as_ref()
            .map(|p| {
                let s = p.snapshot();
                (s.playing, s.position, s.rate, s.muted)
            })
            .unwrap_or((false, 0.0, 1.0, false));

        let weak_seek = cx.entity().downgrade();
        let overview = render_overview_timeline(
            TimelineData {
                duration: proj.media.duration,
                playhead: pos,
                signal: proj.signal.clone(),
                sets: proj.sets.clone(),
                games: proj.games.clone(),
                selected: self.selected.clone(),
            },
            Rc::clone(&self.overview_bounds),
            move |t, _w, cx| {
                let _ = weak_seek.update(cx, |app, cx| {
                    if let Some(p) = &app.player {
                        p.seek(t);
                    }
                    // Also select the game containing `t` so the user immediately sees which set/game they clicked.
                    let hit = app.model.as_ref().and_then(|m| {
                        m.project
                            .games
                            .iter()
                            .find(|g| t >= g.start && t <= g.end)
                            .map(|g| Selection::Game(g.id.clone()))
                    });
                    if let Some(sel) = hit {
                        if app.selected.as_ref() != Some(&sel) {
                            app.select_item(Some(sel), false, cx);
                            return;
                        }
                    }
                    cx.notify();
                });
            },
        );

        let zoomed_panel = self.render_cut_panel(pos, cx);

        div()
            .size_full()
            .flex()
            .flex_col()
            // Top Toolbar
            .child(
                div()
                    .w_full()
                    .h(px(46.0))
                    .px_4()
                    .bg(rgb(theme::BG_PANEL))
                    .border_b_1()
                    .border_color(rgb(theme::BORDER))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(theme::TEXT_PRIMARY))
                                    .child("Smash VOD Splitter"),
                            )
                            .child(div().text_xs().text_color(rgb(theme::BORDER_STRONG)).child("|"))
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(rgb(theme::TEXT_SECONDARY))
                                    .child(fname),
                            )
                            .child(
                                div()
                                    .px_2()
                                    .py(px(2.0))
                                    .rounded_sm()
                                    .bg(rgb(theme::BG_SURFACE))
                                    .text_xs()
                                    .text_color(rgb(theme::TEXT_MUTED))
                                    .child(meta_badge),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(tool_btn("open-btn", "Open…").on_click(
                                cx.listener(|this, _, _, cx| this.open_file_dialog(cx)),
                            ))
                            .child(tool_btn("rescan-btn", "Rescan").on_click(cx.listener(
                                |this, _, _, cx| {
                                    if let Some(m) = &this.model {
                                        let p = m.project.path.clone();
                                        this.open_video(p, true, cx);
                                    }
                                },
                            )))
                            .child(
                                tool_btn(
                                    "startgg-btn",
                                    if self.startgg_task.is_some() {
                                        "Syncing…"
                                    } else {
                                        "Start.gg…"
                                    },
                                )
                                .on_click(cx.listener(|this, _, w, cx| {
                                    if this.startgg_task.is_none() {
                                        this.open_startgg_prompt(w, cx);
                                    }
                                })),
                            )
                            .child(
                                tool_btn("undo-btn", "Undo")
                                    .when(!can_undo, |s| s.opacity(0.4))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(m) = &mut this.model {
                                            if m.undo() {
                                                this.save_now();
                                                this.refresh_edge_frames();
                                                cx.notify();
                                            }
                                        }
                                    })),
                            )
                            .child(
                                tool_btn("redo-btn", "Redo")
                                    .when(!can_redo, |s| s.opacity(0.4))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(m) = &mut this.model {
                                            if m.redo() {
                                                this.save_now();
                                                this.refresh_edge_frames();
                                                cx.notify();
                                            }
                                        }
                                    })),
                            )
                            .child(
                                div()
                                    .id("next-check-btn")
                                    .px_3()
                                    .py_1()
                                    .rounded_md()
                                    .bg(rgb(if to_check > 0 {
                                        theme::WARN_BG
                                    } else {
                                        theme::OK_BG
                                    }))
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(if to_check > 0 {
                                        theme::WARN
                                    } else {
                                        theme::OK
                                    }))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.jump_next_to_check(cx);
                                    }))
                                    .child(if to_check > 0 {
                                        format!("{to_check} to check (N)")
                                    } else {
                                        "All checked ✓".to_string()
                                    }),
                            )
                            .child(
                                div()
                                    .id("open-export-btn")
                                    .px_4()
                                    .py_1()
                                    .rounded_md()
                                    .bg(rgb(theme::ACCENT))
                                    .hover(|s| s.bg(rgb(theme::ACCENT_HOVER)))
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(0xFFFFFF))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.export_open = true;
                                        this.export_error = None;
                                        cx.notify();
                                    }))
                                    .child("Export…"),
                            ),
                    ),
            )
            // Main Body: Left Video + Timelines, Right Sets/Games List
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    // Left column
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .p_3()
                            .flex()
                            .flex_col()
                            .gap_2()
                            // GPU Video Viewport
                            .child(
                                div()
                                    .id("video-viewport")
                                    .flex_1()
                                    .min_h(px(240.0))
                                    .w_full()
                                    .rounded_lg()
                                    .bg(rgb(0x050608))
                                    .border_1()
                                    .border_color(rgb(theme::BORDER))
                                    .overflow_hidden()
                                    .relative()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(p) = &this.player {
                                            p.toggle_play();
                                            cx.notify();
                                        }
                                    }))
                                    .when_some(self.textures.video_frame(), |this, frame_img| {
                                        this.child(
                                            img(frame_img)
                                                .size_full()
                                                .object_fit(ObjectFit::Contain),
                                        )
                                    })
                                    .when(self.textures.video_frame().is_none(), |this| {
                                        this.child(
                                            div()
                                                .text_sm()
                                                .text_color(rgb(theme::TEXT_MUTED))
                                                .child("Loading frame…"),
                                        )
                                    })
                                    .child(
                                        div()
                                            .absolute()
                                            .top_2()
                                            .left_2()
                                            .px_2()
                                            .py(px(3.0))
                                            .rounded_md()
                                            .bg(theme::hsla_from_rgb(0x000000, 0.72))
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb(theme::TEXT_PRIMARY))
                                            .child(self.active_selection_banner()),
                                    )
                                    .child(
                                        div()
                                            .absolute()
                                            .bottom_2()
                                            .right_2()
                                            .px_2()
                                            .py(px(3.0))
                                            .rounded_md()
                                            .bg(theme::hsla_from_rgb(0x000000, 0.72))
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb(theme::TEXT_PRIMARY))
                                            .child(format!(
                                                "{} / {}",
                                                format_timecode(pos),
                                                format_hms(proj.media.duration)
                                            )),
                                    ),
                            )
                            // Transport Bar
                            .child(
                                div()
                                    .w_full()
                                    .px_3()
                                    .py(px(6.0))
                                    .rounded_lg()
                                    .bg(rgb(theme::BG_PANEL))
                                    .border_1()
                                    .border_color(rgb(theme::BORDER))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .child(
                                                div()
                                                    .id("play-pause-btn")
                                                    .px_3()
                                                    .py_1()
                                                    .rounded_md()
                                                    .bg(rgb(theme::ACCENT))
                                                    .hover(|s| s.bg(rgb(theme::ACCENT_HOVER)))
                                                    .text_xs()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(rgb(0xFFFFFF))
                                                    .cursor_pointer()
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        if let Some(p) = &this.player {
                                                            p.toggle_play();
                                                            cx.notify();
                                                        }
                                                    }))
                                                    .child(if playing { "Pause" } else { "Play" }),
                                            )
                                            .child(tool_btn("back-5s", "-5s").on_click(
                                                cx.listener(|this, _, _, _| {
                                                    if let Some(p) = &this.player {
                                                        p.seek(p.current_time() - 5.0);
                                                    }
                                                }),
                                            ))
                                            .child(tool_btn("back-1f", "-1f").on_click(
                                                cx.listener(|this, _, _, _| {
                                                    if let (Some(p), Some(m)) =
                                                        (&this.player, &this.model)
                                                    {
                                                        p.seek(
                                                            p.current_time()
                                                                - m.project.media.frame_step(),
                                                        );
                                                    }
                                                }),
                                            ))
                                            .child(tool_btn("fwd-1f", "+1f").on_click(
                                                cx.listener(|this, _, _, _| {
                                                    if let (Some(p), Some(m)) =
                                                        (&this.player, &this.model)
                                                    {
                                                        p.seek(
                                                            p.current_time()
                                                                + m.project.media.frame_step(),
                                                        );
                                                    }
                                                }),
                                            ))
                                            .child(tool_btn("fwd-5s", "+5s").on_click(
                                                cx.listener(|this, _, _, _| {
                                                    if let Some(p) = &this.player {
                                                        p.seek(p.current_time() + 5.0);
                                                    }
                                                }),
                                            ))
                                            .child(
                                                tool_btn(
                                                    "mute-btn",
                                                    if muted { "Muted" } else { "Audio" },
                                                )
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    if let Some(p) = &this.player {
                                                        p.toggle_mute();
                                                        cx.notify();
                                                    }
                                                })),
                                            )
                                            .children([0.5f64, 1.0, 1.5, 2.0].into_iter().map(
                                                |r| {
                                                    let active = (rate - r).abs() < 0.05;
                                                    div()
                                                        .id(SharedString::from(format!(
                                                            "rate-{r}"
                                                        )))
                                                        .px_2()
                                                        .py_1()
                                                        .rounded_md()
                                                        .bg(rgb(if active {
                                                            theme::ACCENT_BG
                                                        } else {
                                                            theme::BG_SURFACE
                                                        }))
                                                        .text_xs()
                                                        .text_color(rgb(if active {
                                                            theme::ACCENT
                                                        } else {
                                                            theme::TEXT_SECONDARY
                                                        }))
                                                        .cursor_pointer()
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                if let Some(p) = &this.player {
                                                                    p.set_rate(r);
                                                                    cx.notify();
                                                                }
                                                            },
                                                        ))
                                                        .child(format!("{r}x"))
                                                },
                                            )),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .child(tool_btn("set-in", "Set Start (I)").on_click(
                                                cx.listener(|this, _, _, cx| {
                                                    if let Some(p) = &this.player {
                                                        let t = p.current_time();
                                                        this.trim_selected(Edge::Start, t, cx);
                                                    }
                                                }),
                                            ))
                                            .child(tool_btn("set-out", "Set End (O)").on_click(
                                                cx.listener(|this, _, _, cx| {
                                                    if let Some(p) = &this.player {
                                                        let t = p.current_time();
                                                        this.trim_selected(Edge::End, t, cx);
                                                    }
                                                }),
                                            ))
                                            .child(tool_btn("prev-in", "Preview In (Q)").on_click(
                                                cx.listener(|this, _, _, _| {
                                                    if let (Some((s, _)), Some(p)) =
                                                        (this.selected_range(), &this.player)
                                                    {
                                                        p.play_range((s - 1.5).max(0.0), s + 3.5);
                                                    }
                                                }),
                                            ))
                                            .child(
                                                tool_btn("prev-out", "Preview Out (W)").on_click(
                                                    cx.listener(|this, _, _, _| {
                                                        if let (Some((_, e)), Some(p)) =
                                                            (this.selected_range(), &this.player)
                                                        {
                                                            p.play_range(
                                                                (e - 3.5).max(0.0),
                                                                e + 1.5,
                                                            );
                                                        }
                                                    }),
                                                ),
                                            ),
                                    ),
                            )
                            // Whole-VOD overview strip
                            .child(overview)
                            // Zoomed timeline + clickable edge filmstrips
                            .child(zoomed_panel),
                    )
                    // Right sidebar: Sets & Games hierarchy
                    .child(self.render_sidebar(cx)),
            )
            // Status footer bar
            .when_some(self.status_msg.clone(), |this, msg| {
                this.child(
                    div()
                        .w_full()
                        .px_4()
                        .py(px(4.0))
                        .bg(rgb(theme::BG_PANEL))
                        .border_t_1()
                        .border_color(rgb(theme::BORDER))
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(theme::TEXT_SECONDARY))
                                .child(msg),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(theme::TEXT_MUTED))
                                .child("Space Play · ,/. ±1f · I/O Cut · Q/W Preview · Enter Approve & Next"),
                        ),
                )
            })
    }

    fn render_cut_panel(&self, playhead: f64, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(m) = &self.model else {
            return div().into_any_element();
        };
        let Some((start, end)) = self.selected_range() else {
            return div().into_any_element();
        };

        let dur = m.project.media.duration;
        let win_start = (start - 30.0).max(0.0);
        let win_end = (end + 30.0).min(dur).max(win_start + 5.0);
        let weak_seek = cx.entity().downgrade();
        let zoom_bar = render_zoomed_timeline(
            win_start,
            win_end,
            start,
            end,
            playhead,
            Rc::clone(&self.zoom_bounds),
            move |t, _w, cx| {
                let _ = weak_seek.update(cx, |app, cx| {
                    if let Some(p) = &app.player {
                        p.seek(t);
                    }
                    // Also select the game containing `t` so the user immediately sees which set/game they clicked.
                    let hit = app.model.as_ref().and_then(|m| {
                        m.project
                            .games
                            .iter()
                            .find(|g| t >= g.start && t <= g.end)
                            .map(|g| Selection::Game(g.id.clone()))
                    });
                    if let Some(sel) = hit {
                        if app.selected.as_ref() != Some(&sel) {
                            app.select_item(Some(sel), false, cx);
                            return;
                        }
                    }
                    cx.notify();
                });
            },
        );

        let spacing_choices: &[(&str, f64)] = &[
            ("1f", 0.0),
            ("0.5s", 0.5),
            ("2s", 2.0),
            ("10s", 10.0),
        ];

        let build_strip = |label: &'static str, edge: Edge, offset: usize, accent_hex: u32| {
            let cur_t = match edge {
                Edge::Start => start,
                Edge::End => end,
            };
            div()
                .flex_1()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(accent_hex))
                                .child(format!("{label}: {}", format_timecode(cur_t))),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .children([("-1s", -1.0), ("-0.2s", -0.2), ("+0.2s", 0.2), ("+1s", 1.0)].into_iter().map(
                                    |(txt, d)| {
                                        div()
                                            .id(SharedString::from(format!("nudge-{label}-{txt}")))
                                            .px(px(6.0))
                                            .py(px(2.0))
                                            .rounded_sm()
                                            .bg(rgb(theme::BG_SURFACE))
                                            .hover(|s| s.bg(rgb(theme::BG_HOVER)))
                                            .text_xs()
                                            .text_color(rgb(theme::TEXT_SECONDARY))
                                            .cursor_pointer()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.nudge_selected(edge, d, cx);
                                            }))
                                            .child(txt)
                                    },
                                )),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap_1()
                        .children((0..3).map(|k| {
                            let idx = offset + k;
                            let t = self.edge_times.get(idx).copied().unwrap_or(cur_t);
                            let is_center = k == 1;
                            let frame_opt = self.textures.edge_frame(idx);
                            div()
                                .id(SharedString::from(format!("edge-{label}-{k}")))
                                .flex_1()
                                .h(px(68.0))
                                .rounded_md()
                                .bg(rgb(theme::BG_APP))
                                .border_2()
                                .border_color(rgb(if is_center {
                                    accent_hex
                                } else {
                                    theme::BORDER
                                }))
                                .hover(|s| s.border_color(rgb(0xFFFFFF)))
                                .overflow_hidden()
                                .relative()
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.trim_selected(edge, t, cx);
                                }))
                                .when_some(frame_opt, |this, fi| {
                                    this.child(img(fi).size_full().object_fit(ObjectFit::Cover))
                                })
                                .child(
                                    div()
                                        .absolute()
                                        .bottom_0()
                                        .left_0()
                                        .right_0()
                                        .px_1()
                                        .bg(theme::hsla_from_rgb(0x000000, 0.68))
                                        .text_xs()
                                        .text_color(rgb(theme::TEXT_PRIMARY))
                                        .child(format_timecode(t)),
                                )
                        })),
                )
        };

        div()
            .w_full()
            .p_3()
            .rounded_lg()
            .bg(rgb(theme::BG_PANEL))
            .border_1()
            .border_color(rgb(theme::BORDER))
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::TEXT_SECONDARY))
                            .child(format!("CUTS · {}", format_hms(end - start))),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(theme::TEXT_MUTED))
                                    .child("Step:"),
                            )
                            .children(spacing_choices.iter().map(|&(lbl, val)| {
                                let active = (self.edge_spacing_s - val).abs() < 0.01;
                                div()
                                    .id(SharedString::from(format!("step-{lbl}")))
                                    .px_2()
                                    .py(px(2.0))
                                    .rounded_sm()
                                    .bg(rgb(if active {
                                        theme::ACCENT_BG
                                    } else {
                                        theme::BG_SURFACE
                                    }))
                                    .text_xs()
                                    .text_color(rgb(if active {
                                        theme::ACCENT
                                    } else {
                                        theme::TEXT_SECONDARY
                                    }))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.edge_spacing_s = val;
                                        this.refresh_edge_frames();
                                        cx.notify();
                                    }))
                                    .child(lbl)
                            })),
                    ),
            )
            .child(zoom_bar)
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .gap_3()
                    .child(build_strip("Start", Edge::Start, 0, theme::OK))
                    .child(build_strip("End", Edge::End, 3, theme::WARN)),
            )
            .into_any_element()
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let model = self.model.as_ref().unwrap();
        let proj = &model.project;

        let mut rows: Vec<gpui::AnyElement> = Vec::new();
        for (set_idx, s) in proj.sets.iter().enumerate() {
            let sid = s.id.clone();
            let set_sel = matches!(&self.selected, Some(Selection::Set(id)) if id == &s.id);
            let set_title = if s.label.is_empty() {
                format!("Set {}", set_idx + 1)
            } else {
                s.label.clone()
            };
            let set_games: Vec<_> = proj
                .games
                .iter()
                .filter(|g| g.set_id.as_deref() == Some(s.id.as_str()))
                .collect();
            let set_hex = theme::SET_PALETTE[set_idx % theme::SET_PALETTE.len()];
            let can_join_next = set_idx + 1 < proj.sets.len();

            let sid_click = sid.clone();
            let sid_rename = sid.clone();
            let sid_join = sid.clone();
            let sid_inc = sid.clone();
            let sid_chk = sid.clone();

            let mut game_rows = Vec::with_capacity(set_games.len());
            for (g_idx, g) in set_games.iter().enumerate() {
                game_rows.push(self.render_game_row(g, g_idx + 1, g_idx > 0, cx));
            }
            let set_card = div()
                .id(SharedString::from(format!("set-card-{sid}")))
                .w_full()
                .flex_shrink_0()
                .rounded_lg()
                .bg(rgb(if set_sel {
                    theme::BG_ELEVATED
                } else {
                    theme::BG_SURFACE
                }))
                .border_1()
                .border_color(rgb(if set_sel {
                    theme::ACCENT
                } else if s.needs_check() {
                    theme::WARN
                } else {
                    theme::BORDER
                }))
                .when(!s.included, |d| d.opacity(0.45))
                .overflow_hidden()
                .flex()
                .flex_col()
                // Set header row
                .child(
                    div()
                        .id(SharedString::from(format!("set-hdr-{sid}")))
                        .px_3()
                        .py_2()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .border_l_4()
                        .border_color(rgb(set_hex))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.select_item(Some(Selection::Set(sid_click.clone())), true, cx);
                        }))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(theme::TEXT_PRIMARY))
                                        .child(set_title),
                                )
                                .child(status_pill(s.included, s.checked, s.needs_check())),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .text_xs()
                                .text_color(rgb(theme::TEXT_MUTED))
                                .child(format!(
                                    "{} → {} ({})",
                                    format_hms(s.start),
                                    format_hms(s.end),
                                    format_hms(s.end - s.start)
                                ))
                                .child(format!("{} game(s)", set_games.len())),
                        )
                        .children(s.flags.iter().map(|fl| {
                            div()
                                .mt(px(2.0))
                                .px_2()
                                .py(px(2.0))
                                .rounded_sm()
                                .bg(rgb(theme::WARN_BG))
                                .text_xs()
                                .text_color(rgb(theme::WARN))
                                .child(fl.message.clone())
                        }))
                        .when(set_sel, |this| {
                            this.child(
                                div()
                                    .pt_1()
                                    .flex()
                                    .flex_wrap()
                                    .gap_1()
                                    .child(mini_btn(format!("ren-{sid}"), "Rename").on_click(
                                        cx.listener(move |this, _, w, cx| {
                                            this.open_rename_prompt(
                                                Selection::Set(sid_rename.clone()),
                                                w,
                                                cx,
                                            );
                                        }),
                                    ))
                                    .when(can_join_next, |d| {
                                        d.child(
                                            mini_btn(format!("join-{sid}"), "Join Next").on_click(
                                                cx.listener(move |this, _, _, cx| {
                                                    if let Some(m) = &mut this.model {
                                                        if m.join_set_with_next(&sid_join) {
                                                            this.save_now();
                                                            this.refresh_edge_frames();
                                                            cx.notify();
                                                        }
                                                    }
                                                }),
                                            ),
                                        )
                                    })
                                    .child(
                                        mini_btn(
                                            format!("inc-{sid}"),
                                            if s.included { "Leave Out" } else { "Include" },
                                        )
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(m) = &mut this.model {
                                                m.toggle_set_included(&sid_inc);
                                                this.save_now();
                                                cx.notify();
                                            }
                                        })),
                                    )
                                    .child(mini_btn(format!("chk-{sid}"), "Approve ✓").on_click(
                                        cx.listener(move |this, _, _, cx| {
                                            if let Some(m) = &mut this.model {
                                                m.set_set_checked(&sid_chk, true);
                                                this.save_now();
                                                cx.notify();
                                            }
                                        }),
                                    )),
                            )
                        }),
                )
                // Nested Game rows
                .children(game_rows);

            rows.push(set_card.into_any_element());
        }

        // Unassigned games
        let loose: Vec<_> = proj.games.iter().filter(|g| g.set_id.is_none()).collect();
        if !loose.is_empty() {
            let mut loose_rows = Vec::with_capacity(loose.len());
            for (i, g) in loose.iter().enumerate() {
                loose_rows.push(self.render_game_row(g, i + 1, false, cx));
            }
            let loose_card = div()
                .w_full()
                .flex_shrink_0()
                .rounded_lg()
                .bg(rgb(theme::BG_SURFACE))
                .border_1()
                .border_color(rgb(theme::BORDER))
                .flex()
                .flex_col()
                .child(
                    div()
                        .px_3()
                        .py_2()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(theme::TEXT_MUTED))
                        .child("OTHER GAMES"),
                )
                .children(loose_rows);
            rows.push(loose_card.into_any_element());
        }

        div()
            .w(px(380.0))
            .h_full()
            .bg(rgb(theme::BG_PANEL))
            .border_l_1()
            .border_color(rgb(theme::BORDER))
            .flex()
            .flex_col()
            .child(
                div()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(rgb(theme::BORDER))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::TEXT_SECONDARY))
                            .child(format!(
                                "{} SETS · {} GAMES",
                                proj.sets.len(),
                                proj.games.len()
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(mini_btn("paste-names", "Paste Names").on_click(
                                cx.listener(|this, _, w, cx| this.open_paste_sets_prompt(w, cx)),
                            ))
                            .child(mini_btn("add-game", "+ Game").on_click(cx.listener(
                                |this, _, _, cx| {
                                    let t = this
                                        .player
                                        .as_ref()
                                        .map(|p| p.current_time())
                                        .unwrap_or(0.0);
                                    if let Some(m) = &mut this.model {
                                        let id = m.add_game(t, t + 120.0);
                                        this.save_now();
                                        this.select_item(Some(Selection::Game(id)), false, cx);
                                    }
                                },
                            ))),
                    ),
            )
            .when(!proj.warnings.is_empty(), |this| {
                this.child(
                    div()
                        .mx_3()
                        .mt_2()
                        .p_2()
                        .rounded_md()
                        .bg(rgb(theme::WARN_BG))
                        .text_xs()
                        .text_color(rgb(theme::WARN))
                        .child(proj.warnings.join(" ")),
                )
            })
            .child(
                div()
                    .id("sidebar-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        div()
                            .w_full()
                            .p_3()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .children(rows),
                    ),
            )
    }

    fn render_game_row(
        &self,
        g: &vod_core::types::Game,
        num: usize,
        can_break_set: bool,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let gid = g.id.clone();
        let is_sel = matches!(&self.selected, Some(Selection::Game(id)) if id == &g.id);
        let title = if g.label.is_empty() {
            format!("Game {num}")
        } else {
            format!("Game {num} · {}", g.label)
        };
        let thumb = self.textures.get_thumb(&g.id);

        let gid_sel = gid.clone();
        let gid_ren = gid.clone();
        let gid_split = gid.clone();
        let gid_merge = gid.clone();
        let gid_brk = gid.clone();
        let gid_rec_brk = gid.clone();
        let gid_inc = gid.clone();
        let gid_chk = gid.clone();
        let rec_split = g.recommended_split.clone();

        div()
            .id(SharedString::from(format!("game-row-{gid}")))
            .w_full()
            .flex_shrink_0()
            .px_3()
            .py_2()
            .border_t_1()
            .border_color(rgb(theme::BORDER))
            .bg(rgb(if is_sel {
                theme::ACCENT_BG
            } else {
                theme::BG_SURFACE
            }))
            .hover(|s| {
                s.bg(rgb(if is_sel {
                    theme::ACCENT_BG
                } else {
                    theme::BG_ELEVATED
                }))
            })
            .when(!g.included, |d| d.opacity(0.45))
            .flex()
            .flex_col()
            .gap_1()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select_item(Some(Selection::Game(gid_sel.clone())), true, cx);
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .w(px(68.0))
                            .h(px(38.0))
                            .rounded_sm()
                            .bg(rgb(theme::BG_APP))
                            .overflow_hidden()
                            .flex_shrink_0()
                            .when_some(thumb, |d, img_arc| {
                                d.child(img(img_arc).size_full().object_fit(ObjectFit::Cover))
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb(theme::TEXT_PRIMARY))
                                            .child(title),
                                    )
                                    .child(status_pill(g.included, g.checked, g.needs_check())),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(theme::TEXT_MUTED))
                                    .child(format!(
                                        "{} → {} ({})",
                                        format_hms(g.start),
                                        format_hms(g.end),
                                        format_hms(g.end - g.start)
                                    )),
                            )
                            .when_some(g.ocr_players.clone(), |d, ocr_txt| {
                                d.child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(theme::TEXT_SECONDARY))
                                        .child(ocr_txt),
                                )
                            }),
                    ),
            )
            .when_some(rec_split, |this, reason| {
                this.child(
                    div()
                        .mt(px(2.0))
                        .px_2()
                        .py(px(3.0))
                        .rounded_sm()
                        .bg(rgb(theme::WARN_BG))
                        .border_1()
                        .border_color(rgb(theme::WARN))
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(theme::WARN))
                                .child(format!("Suggested split · {reason}")),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("rec-split-{gid_rec_brk}")))
                                .px_2()
                                .py(px(1.0))
                                .rounded_sm()
                                .bg(rgb(theme::WARN))
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(0x111111))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(m) = &mut this.model {
                                        if m.break_set_at(&gid_rec_brk).is_some() {
                                            this.save_now();
                                            cx.notify();
                                        }
                                    }
                                }))
                                .child("Split Set"),
                        ),
                )
            })
            .when(is_sel && !g.flags.is_empty(), |this| {
                this.children(g.flags.iter().map(|fl| {
                    div()
                        .px_2()
                        .py(px(2.0))
                        .rounded_sm()
                        .bg(rgb(theme::WARN_BG))
                        .text_xs()
                        .text_color(rgb(theme::WARN))
                        .child(fl.message.clone())
                }))
            })
            .when(is_sel, |this| {
                this.child(
                    div()
                        .pt_1()
                        .flex()
                        .flex_wrap()
                        .gap_1()
                        .child(mini_btn(format!("gren-{gid}"), "Rename").on_click(cx.listener(
                            move |this, _, w, cx| {
                                this.open_rename_prompt(Selection::Game(gid_ren.clone()), w, cx);
                            },
                        )))
                        .child(mini_btn(format!("gsplit-{gid}"), "Split Here").on_click(
                            cx.listener(move |this, _, _, cx| {
                                let t = this
                                    .player
                                    .as_ref()
                                    .map(|p| p.current_time())
                                    .unwrap_or(0.0);
                                if let Some(m) = &mut this.model {
                                    if let Some(new_id) = m.split_game(&gid_split, t) {
                                        this.save_now();
                                        this.select_item(Some(Selection::Game(new_id)), false, cx);
                                    } else {
                                        this.status_msg = Some(
                                            "Move playhead inside this game to split it.".into(),
                                        );
                                        cx.notify();
                                    }
                                }
                            }),
                        ))
                        .child(mini_btn(format!("gmerge-{gid}"), "Merge Next").on_click(
                            cx.listener(move |this, _, _, cx| {
                                if let Some(m) = &mut this.model {
                                    if m.merge_with_next(&gid_merge) {
                                        this.save_now();
                                        this.refresh_edge_frames();
                                        cx.notify();
                                    }
                                }
                            }),
                        ))
                        .when(can_break_set, |d| {
                            d.child(mini_btn(format!("gbrk-{gid}"), "New Set Here").on_click(
                                cx.listener(move |this, _, _, cx| {
                                    if let Some(m) = &mut this.model {
                                        if m.break_set_at(&gid_brk).is_some() {
                                            this.save_now();
                                            cx.notify();
                                        }
                                    }
                                }),
                            ))
                        })
                        .child(
                            mini_btn(
                                format!("ginc-{gid}"),
                                if g.included { "Leave Out" } else { "Include" },
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(m) = &mut this.model {
                                    m.toggle_game_included(&gid_inc);
                                    this.save_now();
                                    cx.notify();
                                }
                            })),
                        )
                        .child(mini_btn(format!("gchk-{gid}"), "Approve ✓").on_click(
                            cx.listener(move |this, _, _, cx| {
                                if let Some(m) = &mut this.model {
                                    m.set_game_checked(&gid_chk, true);
                                    this.save_now();
                                    this.jump_next_to_check(cx);
                                }
                            }),
                        )),
                )
            })
            .into_any_element()
    }

    fn render_export_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let model = self.model.as_ref().unwrap();
        let proj = &model.project;
        let out_dir_str = proj
            .output_dir
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "Not chosen".into());
        let mode = proj.export_mode;
        let running = self.export_shared.is_some();

        let inc_sets: Vec<_> = proj
            .sets
            .iter()
            .filter(|s| s.included)
            .map(|s| s.id.clone())
            .collect();
        let inc_games: Vec<_> = proj
            .games
            .iter()
            .filter(|g| g.included)
            .map(|g| g.id.clone())
            .collect();
        let (sel_g, sel_s) = match self.export_scope {
            ExportScope::SetsAndGames => (inc_games.clone(), inc_sets.clone()),
            ExportScope::SetsOnly => (vec![], inc_sets.clone()),
            ExportScope::GamesOnly => (inc_games.clone(), vec![]),
        };
        let planned_est = proj
            .output_dir
            .as_ref()
            .and_then(|d| plan_export(proj, &sel_g, &sel_s, d, mode).ok())
            .map(|fs| {
                let bytes = estimate_export_bytes(&fs, &proj.media, mode);
                format!("{} file(s) · ~{:.2} GB estimated", fs.len(), bytes as f64 / 1e9)
            })
            .unwrap_or_else(|| "Nothing selected".into());

        let enc_label = self.hw_encoder_label("");
        let out_dir_reveal = proj.output_dir.clone();

        div()
            .absolute()
            .inset_0()
            .bg(theme::hsla_from_rgb(0x000000, 0.68))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .w(px(580.0))
                    .max_h(px(680.0))
                    .bg(rgb(theme::BG_PANEL))
                    .border_1()
                    .border_color(rgb(theme::BORDER_STRONG))
                    .rounded_xl()
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .shadow_lg()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_lg()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(theme::TEXT_PRIMARY))
                                    .child("Export"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(theme::TEXT_MUTED))
                                    .child("Non-destructive"),
                            ),
                    )
                    // Scope selector
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(theme::TEXT_SECONDARY))
                                    .child("WHAT TO EXPORT"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap_2()
                                    .children(
                                        [
                                            (ExportScope::SetsAndGames, "Sets + Games"),
                                            (ExportScope::SetsOnly, "Full Sets Only"),
                                            (ExportScope::GamesOnly, "Individual Games Only"),
                                        ]
                                        .into_iter()
                                        .map(|(sc, lbl)| {
                                            let active = self.export_scope == sc;
                                            div()
                                                .id(SharedString::from(format!("scope-{lbl}")))
                                                .px_3()
                                                .py_1()
                                                .rounded_md()
                                                .bg(rgb(if active {
                                                    theme::ACCENT_BG
                                                } else {
                                                    theme::BG_SURFACE
                                                }))
                                                .border_1()
                                                .border_color(rgb(if active {
                                                    theme::ACCENT
                                                } else {
                                                    theme::BORDER
                                                }))
                                                .text_xs()
                                                .text_color(rgb(if active {
                                                    theme::ACCENT
                                                } else {
                                                    theme::TEXT_PRIMARY
                                                }))
                                                .cursor_pointer()
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if this.export_shared.is_none() {
                                                        this.export_scope = sc;
                                                        cx.notify();
                                                    }
                                                }))
                                                .child(lbl)
                                        }),
                                    ),
                            ),
                    )
                    // Mode selector
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(theme::TEXT_SECONDARY))
                                    .child("QUALITY & SPEED MODE"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap_2()
                                    .child(
                                        div()
                                            .id("mode-fast")
                                            .flex_1()
                                            .p_3()
                                            .rounded_lg()
                                            .bg(rgb(if mode == ExportMode::Fast {
                                                theme::ACCENT_BG
                                            } else {
                                                theme::BG_SURFACE
                                            }))
                                            .border_1()
                                            .border_color(rgb(if mode == ExportMode::Fast {
                                                theme::ACCENT
                                            } else {
                                                theme::BORDER
                                            }))
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                if this.export_shared.is_none() {
                                                    if let Some(m) = &mut this.model {
                                                        m.project.export_mode = ExportMode::Fast;
                                                        this.save_now();
                                                        cx.notify();
                                                    }
                                                }
                                            }))
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(rgb(theme::TEXT_PRIMARY))
                                                    .child("Fast"),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(rgb(theme::TEXT_SECONDARY))
                                                    .child("Stream copy · keyframe start"),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id("mode-exact")
                                            .flex_1()
                                            .p_3()
                                            .rounded_lg()
                                            .bg(rgb(if mode == ExportMode::Exact {
                                                theme::ACCENT_BG
                                            } else {
                                                theme::BG_SURFACE
                                            }))
                                            .border_1()
                                            .border_color(rgb(if mode == ExportMode::Exact {
                                                theme::ACCENT
                                            } else {
                                                theme::BORDER
                                            }))
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                if this.export_shared.is_none() {
                                                    if let Some(m) = &mut this.model {
                                                        m.project.export_mode = ExportMode::Exact;
                                                        this.save_now();
                                                        cx.notify();
                                                    }
                                                }
                                            }))
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(rgb(theme::TEXT_PRIMARY))
                                                    .child("Exact"),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(rgb(theme::TEXT_SECONDARY))
                                                    .child(format!("Frame-accurate · {enc_label}")),
                                            ),
                                    ),
                            ),
                    )
                    // Output folder
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(theme::TEXT_SECONDARY))
                                    .child("OUTPUT FOLDER"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex_1()
                                            .px_3()
                                            .py_2()
                                            .rounded_md()
                                            .bg(rgb(theme::BG_APP))
                                            .border_1()
                                            .border_color(rgb(theme::BORDER))
                                            .text_xs()
                                            .text_color(rgb(theme::TEXT_PRIMARY))
                                            .child(out_dir_str),
                                    )
                                    .child(tool_btn("choose-dir", "Choose…").on_click(
                                        cx.listener(|this, _, _, cx| this.choose_output_dir(cx)),
                                    )),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(theme::TEXT_MUTED))
                                    .child(planned_est),
                            ),
                    )
                    .when_some(self.export_error.clone(), |this, err| {
                        this.child(
                            div()
                                .p_2()
                                .rounded_md()
                                .bg(rgb(theme::DANGER_BG))
                                .text_xs()
                                .text_color(rgb(theme::DANGER))
                                .child(err),
                        )
                    })
                    // Active / Completed job progress
                    .when_some(self.export_job.clone(), |this, job| {
                        let done_n = job
                            .files
                            .iter()
                            .filter(|f| f.state == ExportState::Done)
                            .count();
                        let summary = format!(
                            "{:?} · {}/{} files · {:.0}% · {:.1}x realtime",
                            job.state,
                            done_n,
                            job.files.len(),
                            job.progress * 100.0,
                            job.speed
                        );
                        this.child(
                            div()
                                .p_3()
                                .rounded_lg()
                                .bg(rgb(theme::BG_APP))
                                .border_1()
                                .border_color(rgb(theme::BORDER))
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb(match job.state {
                                            ExportState::Done => theme::OK,
                                            ExportState::Failed => theme::DANGER,
                                            _ => theme::ACCENT,
                                        }))
                                        .child(summary),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .h(px(6.0))
                                        .rounded_full()
                                        .bg(rgb(theme::BG_SURFACE))
                                        .overflow_hidden()
                                        .child(
                                            div()
                                                .h_full()
                                                .w(gpui::relative(
                                                    job.progress.clamp(0.0, 1.0) as f32,
                                                ))
                                                .bg(rgb(match job.state {
                                                    ExportState::Done => theme::OK,
                                                    ExportState::Failed => theme::DANGER,
                                                    _ => theme::ACCENT,
                                                })),
                                        ),
                                )
                                .child(
                                    div()
                                        .id("export-files-list")
                                        .max_h(px(140.0))
                                        .overflow_y_scroll()
                                        .flex()
                                        .flex_col()
                                        .gap(px(3.0))
                                        .children(job.files.iter().map(|f| {
                                            let st_txt = match f.state {
                                                ExportState::Done => {
                                                    format!("Done ({:.1} MB)", f.size_bytes as f64 / 1e6)
                                                }
                                                ExportState::Running => {
                                                    format!("{:.0}%", f.progress * 100.0)
                                                }
                                                ExportState::Queued => "Queued".into(),
                                                ExportState::Canceled => "Canceled".into(),
                                                ExportState::Failed => f
                                                    .error
                                                    .clone()
                                                    .unwrap_or_else(|| "Failed".into()),
                                            };
                                            div()
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .text_xs()
                                                .child(
                                                    div()
                                                        .text_color(rgb(theme::TEXT_SECONDARY))
                                                        .child(f.name.clone()),
                                                )
                                                .child(
                                                    div()
                                                        .text_color(rgb(match f.state {
                                                            ExportState::Done => theme::OK,
                                                            ExportState::Failed => theme::DANGER,
                                                            _ => theme::TEXT_MUTED,
                                                        }))
                                                        .child(st_txt),
                                                )
                                        })),
                                ),
                        )
                    })
                    // Footer buttons
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .pt_1()
                            .child(
                                div()
                                    .when_some(out_dir_reveal, |d, dir| {
                                        let dir_c = dir.clone();
                                        d.child(
                                            tool_btn(
                                                "reveal-folder",
                                                if cfg!(target_os = "macos") {
                                                    "Reveal in Finder"
                                                } else {
                                                    "Open Folder"
                                                },
                                            )
                                            .on_click(cx.listener(move |_, _, _, cx| {
                                                cx.reveal_path(&dir_c);
                                            })),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap_2()
                                    .when(running, |d| {
                                        d.child(
                                            div()
                                                .id("cancel-export-btn")
                                                .px_3()
                                                .py_1()
                                                .rounded_md()
                                                .bg(rgb(theme::DANGER_BG))
                                                .text_xs()
                                                .text_color(rgb(theme::DANGER))
                                                .cursor_pointer()
                                                .on_click(cx.listener(|this, _, _, _| {
                                                    if let Some(c) = &this.export_cancel {
                                                        c.store(true, Ordering::SeqCst);
                                                    }
                                                }))
                                                .child("Cancel Export"),
                                        )
                                    })
                                    .when(!running, |d| {
                                        d.child(tool_btn("close-export", "Close").on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.export_open = false;
                                                cx.notify();
                                            }),
                                        ))
                                        .child(
                                            div()
                                                .id("start-export-btn")
                                                .px_4()
                                                .py_1()
                                                .rounded_md()
                                                .bg(rgb(theme::ACCENT))
                                                .hover(|s| s.bg(rgb(theme::ACCENT_HOVER)))
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(rgb(0xFFFFFF))
                                                .cursor_pointer()
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.start_export(cx);
                                                }))
                                                .child("Start Export"),
                                        )
                                    }),
                            ),
                    ),
            )
    }
}

impl Focusable for VodSplitterApp {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for VodSplitterApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Free any replaced video/thumbnail textures from the GPU atlas.
        self.textures.flush_garbage(window);

        let body = if self.scan_shared.is_some() {
            self.render_scanning(cx).into_any_element()
        } else if self.model.is_some() {
            self.render_editor(cx).into_any_element()
        } else {
            self.render_welcome(cx).into_any_element()
        };

        div()
            .id("root-app")
            .size_full()
            .bg(rgb(theme::BG_APP))
            .text_color(rgb(theme::TEXT_PRIMARY))
            .relative()
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _window, cx| {
                if let Some(first) = paths.paths().first() {
                    if is_supported_video(first) || first.is_file() {
                        this.open_video(first.clone(), false, cx);
                    }
                }
            }))
            .child(body)
            .when(self.export_open && self.model.is_some(), |this| {
                this.child(self.render_export_modal(cx))
            })
            .when_some(self.prompt.clone(), |this, prompt| this.child(prompt))
    }
}

fn is_supported_video(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    matches!(
        ext.as_str(),
        "mp4" | "mkv" | "mov" | "ts" | "m2ts" | "webm" | "flv" | "avi"
    )
}

fn tool_btn(id: impl Into<SharedString>, label: impl Into<SharedString>) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id.into())
        .px_2()
        .py_1()
        .rounded_md()
        .bg(rgb(theme::BG_ELEVATED))
        .hover(|s| s.bg(rgb(theme::BG_HOVER)))
        .text_xs()
        .text_color(rgb(theme::TEXT_PRIMARY))
        .cursor_pointer()
        .child(label.into())
}

fn mini_btn(id: impl Into<SharedString>, label: impl Into<SharedString>) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id.into())
        .px_2()
        .py(px(2.0))
        .rounded_sm()
        .bg(rgb(theme::BG_ELEVATED))
        .hover(|s| s.bg(rgb(theme::BG_HOVER)))
        .text_xs()
        .text_color(rgb(theme::TEXT_SECONDARY))
        .cursor_pointer()
        .child(label.into())
}

fn status_pill(included: bool, checked: bool, needs_check: bool) -> impl IntoElement {
    let (bg, fg, txt) = if !included {
        (theme::BG_APP, theme::TEXT_MUTED, "Skipped")
    } else if checked {
        (theme::OK_BG, theme::OK, "✓")
    } else if needs_check {
        (theme::WARN_BG, theme::WARN, "Check")
    } else {
        (theme::OK_BG, theme::OK, "Auto")
    };
    div()
        .px_2()
        .py(px(1.0))
        .rounded_full()
        .bg(rgb(bg))
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(fg))
        .child(txt)
}

fn main() {
    let initial_file = std::env::args().nth(1).map(PathBuf::from);
    application().run(move |cx: &mut App| {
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
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some("Smash VOD Splitter".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            move |window, cx| {
                cx.activate(true);
                cx.new(|cx| VodSplitterApp::new(window, cx, init))
            },
        )
        .detach_and_log_err(cx);
    });
}
