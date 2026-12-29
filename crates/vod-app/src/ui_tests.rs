//! Clicks and keys through the real app view, without a display.

use gpui::{Bounds, Entity, Modifiers, Pixels, Point, TestAppContext, VisualTestContext, point, px, size};
use std::path::PathBuf;
use vod_core::model::{EditorModel, Selection};
use vod_core::store::{Appearance, Store};
use vod_core::types::{Flag, Project};

use crate::popover::{Field, Popover};
use crate::tests::project;
use crate::{OpenRequests, VodSplitterApp};

const LINK: &str = "https://www.start.gg/tournament/x/event/ultimate-singles";

struct Ui<'a> {
    app: Entity<VodSplitterApp>,
    cx: &'a mut VisualTestContext,
    root: PathBuf,
}

impl Drop for Ui<'_> {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn open<'a>(cx: &'a mut TestAppContext, name: &str, project: Option<Project>) -> Ui<'a> {
    let root = std::env::temp_dir().join(format!("vod-ui-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let store = Store::open(root.clone());
    let (app, cx) = cx.add_window_view(|window, cx| {
        let mut app = VodSplitterApp::new(window, cx, store, None, OpenRequests::default());
        app.model = project.map(EditorModel::new);
        app
    });
    cx.simulate_resize(size(px(1380.0), px(860.0)));
    cx.run_until_parked();
    Ui { app, cx, root }
}

impl Ui<'_> {
    fn click(&mut self, x: f32, y: f32) {
        self.click_at(point(px(x), px(y)));
    }

    fn click_at(&mut self, at: Point<Pixels>) {
        self.cx.simulate_mouse_move(at, None, Modifiers::none());
        self.cx.simulate_click(at, Modifiers::none());
        self.cx.run_until_parked();
    }

    fn keys(&mut self, keys: &str) {
        self.cx.simulate_keystrokes(keys);
        self.cx.run_until_parked();
    }

    fn with<R>(&mut self, f: impl FnOnce(&mut VodSplitterApp, &mut gpui::Context<VodSplitterApp>) -> R) -> R {
        let out = self.app.update(self.cx, f);
        self.cx.run_until_parked();
        out
    }

    fn selected(&mut self) -> Option<Selection> {
        self.with(|app, _| app.selected.clone())
    }
}

fn set(id: &str) -> Option<Selection> {
    Some(Selection::Set(id.into()))
}

fn game(id: &str) -> Option<Selection> {
    Some(Selection::Game(id.into()))
}

/// First row of the set list, under the bar and tabs. Far enough right that no popover covers it.
const FIRST_ROW: (f32, f32) = (1340.0, 44.0 + 44.0 + 20.0);
const SECOND_ROW: (f32, f32) = (1340.0, FIRST_ROW.1 + 56.0);
/// Middle of the second set's block, on the ribbon under a 562 px stage.
const RIBBON_S2: (f32, f32) = (700.0, 44.0 + 562.0 + 33.0);

fn center(b: Bounds<Pixels>) -> Point<Pixels> {
    b.center()
}

#[gpui::test]
fn rows_and_ribbon_are_live_without_a_popover(cx: &mut TestAppContext) {
    let mut ui = open(cx, "control", Some(project()));
    ui.click(FIRST_ROW.0, FIRST_ROW.1);
    assert_eq!(ui.selected(), set("s1"));
    ui.click(RIBBON_S2.0, RIBBON_S2.1);
    assert_eq!(ui.selected(), set("s2"));
    // s1 is shut again, so s2 is the second row and its game comes right below.
    ui.click(SECOND_ROW.0, SECOND_ROW.1 + 36.0 + 16.0);
    assert_eq!(ui.selected(), game("g3"));
}

/// The bug that started the rewrite: a click meant for the prompt also reached the editor.
#[gpui::test]
fn no_click_gets_through_an_open_popover(cx: &mut TestAppContext) {
    let mut ui = open(cx, "occlude", Some(project()));
    ui.click(FIRST_ROW.0, FIRST_ROW.1);
    for popover in [
        Popover::StartGg,
        Popover::SetNames,
        Popover::More,
        Popover::Rescan,
        Popover::Item,
    ] {
        for (x, y) in [SECOND_ROW, RIBBON_S2, (40.0, 300.0), (30.0, 22.0), (1340.0, 22.0)] {
            ui.with(|app, cx| app.open_popover(popover, cx));
            // Typing suppresses hover in GPUI, and once let the next click fall through.
            if matches!(popover, Popover::StartGg | Popover::SetNames) {
                ui.keys("a");
            }
            ui.click(x, y);
            assert_eq!(ui.selected(), set("s1"), "{popover:?} at {x},{y}");
            ui.with(|app, _| {
                assert_eq!(app.popover, None, "{popover:?} closes on an outside click");
                assert_eq!(app.active_field, None);
                assert!(app.model.is_some() && !app.export_open, "nothing behind it ran");
                assert_eq!(app.drag, crate::TimelineDrag::None);
            });
        }
    }
}

#[gpui::test]
fn a_click_inside_a_popover_keeps_it_open(cx: &mut TestAppContext) {
    let mut ui = open(cx, "inside", Some(project()));
    let link = ui.with(|app, _| app.startgg_anchor.get());
    assert!(link.size.width > px(20.0), "the button reports where it is");
    ui.click_at(center(link));
    ui.with(|app, _| assert_eq!(app.popover, Some(Popover::StartGg)));
    // 20 px under the button is the popover's title.
    let inside = point(link.right() - px(120.0), link.bottom() + px(38.0));
    ui.click_at(inside);
    ui.with(|app, _| {
        assert_eq!(app.popover, Some(Popover::StartGg));
        assert_eq!(app.active_field, Some(Field::StartGg));
        assert_eq!(app.selected, None);
    });
}

#[gpui::test]
fn the_export_sheet_blocks_the_editor(cx: &mut TestAppContext) {
    let mut ui = open(cx, "export", Some(project()));
    ui.click(FIRST_ROW.0, FIRST_ROW.1);
    ui.with(|app, cx| app.open_export_sheet(cx));
    ui.with(|app, _| {
        let plan = app.export_plan.as_ref().and_then(|p| p.files.as_ref().ok());
        assert_eq!(plan.map(Vec::len), Some(2), "sets only by default");
    });
    ui.click(690.0, 330.0);
    ui.with(|app, _| assert!(app.export_open));
    ui.click(SECOND_ROW.0, SECOND_ROW.1);
    assert_eq!(ui.selected(), set("s1"));
    ui.with(|app, _| assert!(!app.export_open));
}

#[gpui::test]
fn escape_keeps_a_typed_link_for_next_time(cx: &mut TestAppContext) {
    let mut ui = open(cx, "keep", Some(project()));
    ui.with(|app, cx| app.open_popover(Popover::StartGg, cx));
    // Letters that are shortcuts everywhere else.
    ui.keys("t i m");
    ui.keys("escape");
    ui.with(|app, _| {
        assert_eq!(app.popover, None);
        assert!(!app.trim_open);
        assert_eq!(app.startgg_input.value(), "tim");
    });
    ui.with(|app, cx| app.open_popover(Popover::StartGg, cx));
    ui.keys("enter");
    ui.with(|app, _| {
        assert_eq!(app.popover, Some(Popover::StartGg), "not a link, so it stays");
        assert_eq!(app.startgg_input.selection(), Some(0..3));
    });
}

#[gpui::test]
fn renaming_happens_in_the_caption(cx: &mut TestAppContext) {
    let mut ui = open(cx, "rename", Some(project()));
    ui.click(FIRST_ROW.0, FIRST_ROW.1);
    let label = |ui: &mut Ui| ui.with(|app, _| app.model.as_ref().unwrap().project.sets[0].label.clone());

    ui.with(|app, cx| app.start_rename(cx));
    ui.keys("a b enter");
    assert_eq!(label(&mut ui), "ab");

    ui.with(|app, cx| app.start_rename(cx));
    ui.keys("x escape");
    assert_eq!(label(&mut ui), "ab");

    // A click elsewhere keeps the name, and still does what it was for.
    ui.with(|app, cx| app.start_rename(cx));
    ui.keys("c");
    ui.click(RIBBON_S2.0, RIBBON_S2.1);
    assert_eq!(label(&mut ui), "c");
    assert_eq!(ui.selected(), set("s2"));
    ui.with(|app, _| assert_eq!(app.active_field, None));
}

fn flagged_project() -> Project {
    let mut p = project();
    p.games[1].confidence = 0.7;
    p.games[1].flags = vec![Flag::new("end_estimated", "Cutaway end")];
    p
}

#[gpui::test]
fn the_trim_drawer_opens_for_flagged_items_and_shuts_after(cx: &mut TestAppContext) {
    let mut ui = open(cx, "trim", Some(flagged_project()));
    ui.click(FIRST_ROW.0, FIRST_ROW.1);
    let trim = |ui: &mut Ui| ui.with(|app, _| (app.trim_open, app.trim_auto_opened));
    assert_eq!(trim(&mut ui), (false, false));

    ui.with(|app, cx| app.select_item(game("g2"), true, cx));
    assert_eq!(trim(&mut ui), (true, true));
    ui.with(|app, cx| app.select_item(set("s2"), true, cx));
    assert_eq!(trim(&mut ui), (false, false), "leaving it closes the drawer");

    ui.keys("t");
    ui.with(|app, cx| app.select_item(game("g2"), true, cx));
    ui.with(|app, cx| app.select_item(set("s1"), true, cx));
    assert_eq!(trim(&mut ui), (true, false), "one the user opened stays");
    ui.keys("escape");
    assert_eq!(trim(&mut ui), (false, false));

    ui.with(|app, cx| app.select_item(game("g2"), true, cx));
    ui.keys("enter");
    assert_eq!(trim(&mut ui), (false, false), "approving the last one is done with it");
    ui.with(|app, _| assert_eq!(app.flagged_count(), 0));
}

#[gpui::test]
fn trim_keys_open_the_drawer(cx: &mut TestAppContext) {
    let mut ui = open(cx, "trimkeys", Some(project()));
    ui.with(|app, cx| app.select_item(game("g2"), true, cx));
    ui.keys("]");
    ui.with(|app, _| {
        assert!(app.trim_open && !app.trim_auto_opened);
        assert_eq!(app.model.as_ref().unwrap().project.games[1].start, 120.5);
    });
}

#[gpui::test]
fn the_toggle_goes_back_to_the_system_when_it_can(cx: &mut TestAppContext) {
    let mut ui = open(cx, "theme", None);
    let saved = |ui: &mut Ui| ui.with(|app, _| app.store.load_appearance());
    let system = ui.with(|app, _| app.mode());
    assert_eq!(saved(&mut ui), Appearance::System);

    ui.click(1350.0, 30.0);
    assert_eq!(ui.with(|app, _| app.mode()), system.toggled());
    assert_ne!(saved(&mut ui), Appearance::System);
    ui.click(1350.0, 30.0);
    assert_eq!(ui.with(|app, _| app.mode()), system);
    assert_eq!(saved(&mut ui), Appearance::System);
}

#[gpui::test]
fn a_welcome_link_is_checked_before_anything_starts(cx: &mut TestAppContext) {
    let mut ui = open(cx, "welcome", None);
    ui.with(|app, cx| {
        app.active_field = Some(Field::Welcome);
        app.onboarding_url.insert("https://www.start.gg/tournament/x");
        cx.notify();
    });
    ui.with(|app, _| assert!(app.onboarding_url_blocks() && app.onboarding_link().is_none()));
    ui.with(|app, _| {
        app.onboarding_url.clear();
        app.onboarding_url.insert(LINK);
    });
    ui.with(|app, _| assert_eq!(app.onboarding_link().as_deref(), Some(LINK)));
    ui.click(200.0, 60.0);
    ui.with(|app, _| assert_eq!(app.active_field, None, "a click on the canvas leaves the field"));
}

#[gpui::test]
fn a_cancelled_scan_keeps_the_file_chosen(cx: &mut TestAppContext) {
    let mut ui = open(cx, "cancel", None);
    ui.with(|app, _| app.scanning_path = Some("/vods/weekly.mp4".into()));
    ui.with(|app, cx| app.cancel_scan(cx));
    ui.with(|app, _| {
        assert_eq!(app.onboarding_video, Some("/vods/weekly.mp4".into()));
        assert!(app.scanning_path.is_none());
    });
}
