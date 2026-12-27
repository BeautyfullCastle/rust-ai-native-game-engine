//! Dragging rows of the Files tab onto the Yard3D viewport.
//!
//! Screenshots are written only when `ORR_DROP_SHOTS` names a folder.
#![allow(clippy::disallowed_types, clippy::float_arithmetic)]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use egui::accesskit::Role;
use egui::{pos2, Pos2};
use egui_kittest::kittest::Queryable;
use egui_kittest::Harness;
use orr_editor::{game::EditorGame, Editor, EditorApp, Mode};

const SCENE: &str = "yard.scene.yaml";
const OTHER_SCENE: &str = "다른 장면.scene.yaml";
const SOURCE_GLTF: &str = "원본 모형.gltf";
/// Empty floor in the authoring scene.
const FLOOR: [f32; 3] = [2.0, 0.0, 3.0];

type App<'a> = Harness<'a, EditorApp>;

fn project(dir: &Path) -> (PathBuf, PathBuf) {
    let root = dir.join("게임 프로젝트 1");
    std::fs::create_dir_all(&root).unwrap();
    let yard = include_str!("../../../scenes/yard3d_authoring.scene.yaml");
    for name in [SCENE, OTHER_SCENE] {
        std::fs::write(root.join(name), yard).unwrap();
    }
    std::fs::write(root.join(SOURCE_GLTF), b"{}").unwrap();
    let scene = root.join(SCENE);
    (root, scene)
}

fn open(scene: &Path, render: bool) -> App<'static> {
    open_game(scene, EditorGame::Yard3D, render)
}

fn open_game(scene: &Path, game: EditorGame, render: bool) -> App<'static> {
    let mut editor = Editor::open_game(scene, game).unwrap();
    editor.sync();
    let builder = Harness::builder()
        .with_size([1400.0, 900.0])
        .with_step_dt(1.0 / 60.0);
    let builder = if render { builder.wgpu() } else { builder };
    let mut h =
        builder.build_eframe(move |cc| EditorApp::new(editor, cc.wgpu_render_state.clone()));
    h.run_steps(2);
    h.get_by_label("Files").click();
    h.run_steps(2);
    h.drag_at(pos2(700.0, 753.0));
    h.run_steps(2);
    h.drop_at(pos2(700.0, 620.0));
    settle(&mut h);
    h
}

fn settle(h: &mut App) {
    for _ in 0..3 {
        h.state_mut().editor.sync();
        h.run_steps(2);
    }
    let end = Instant::now() + Duration::from_secs(5);
    while !h.state().editor.yard_rows_coherent() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(2));
        h.step();
    }
}

fn wait_for_row(h: &mut App, name: &str) {
    let end = Instant::now() + Duration::from_secs(10);
    while h.query_by_role_and_label(Role::Button, name).is_none() {
        assert!(Instant::now() < end, "no row {name}");
        std::thread::sleep(Duration::from_millis(5));
        h.step();
    }
    h.run_steps(2);
}

fn screen(h: &App, world: [f32; 3]) -> Pos2 {
    let app = h.state();
    let px = app.ui.viewport_px;
    let camera = app.editor.presentation_camera3d(px).unwrap();
    let at = camera.world_to_screen(world, px).unwrap();
    let rect = app.ui.viewport_rect.unwrap();
    let at = rect.min + egui::vec2(at[0], at[1]);
    assert!(rect.contains(at), "{world:?} is off screen");
    at
}

/// Presses on the row and moves to `to`, holding the button.
fn drag(h: &mut App, name: &str, to: Pos2) {
    wait_for_row(h, name);
    let from = h.get_by_role_and_label(Role::Button, name).rect().center();
    h.drag_at(from);
    h.step();
    h.hover_at(from + egui::vec2(20.0, -20.0));
    h.step();
    h.hover_at(to);
    h.run_steps(3);
    // The hint names an object only while the objects are known.
    settle(h);
}

fn release(h: &mut App, at: Pos2) {
    h.drop_at(at);
    h.step();
    settle(h);
}

fn drop_on(h: &mut App, name: &str, to: Pos2) {
    drag(h, name, to);
    release(h, to);
}

fn says(h: &App, text: &str) -> bool {
    h.query_all_by_label_contains(text).next().is_some()
}

fn message(h: &App) -> String {
    let status = h.state().editor.status();
    status.map_or_else(String::new, |message| message.text.clone())
}

#[cfg(feature = "models")]
fn shot(h: &mut App, name: &str) {
    if let Some(folder) = std::env::var_os("ORR_DROP_SHOTS") {
        let image = h.render().expect("render the editor window");
        image.save(Path::new(&folder).join(name)).expect("write");
    }
}

fn entities(h: &App) -> usize {
    h.state().editor.rows().len()
}

fn untouched(h: &App) -> bool {
    #[cfg(feature = "models")]
    if h.state().models.bindings.is_some() {
        return false;
    }
    entities(h) == 3 && !h.state().editor.is_dirty() && h.state().editor.mode() == Mode::Edit
}

#[test]
fn a_drag_that_cannot_drop_says_why_and_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (root, scene) = project(dir.path());
    let mut h = open(&scene, false);
    let floor = screen(&h, FLOOR);
    let camera = format!("{:?}", h.state().editor.presentation_camera3d((800, 600)));

    drag(&mut h, SOURCE_GLTF, floor);
    assert!(says(&h, "not .gltf"));
    release(&mut h, floor);
    assert!(untouched(&h), "{}", message(&h));
    assert!(message(&h).contains("not .gltf"));

    // Outside the viewport, and Escape before the release.
    drop_on(&mut h, OTHER_SCENE, pos2(700.0, 5.0));
    assert!(untouched(&h) && h.state().ui.dialog.is_none());
    h.state_mut().editor.select_named("box_left");
    settle(&mut h);
    drag(&mut h, OTHER_SCENE, floor);
    assert!(says(&h, "Release to open this scene"));
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    assert!(!says(&h, "Release to open this scene"));
    release(&mut h, floor);
    assert!(untouched(&h) && h.state().ui.dialog.is_none());
    assert!(
        h.state().editor.selection().is_some(),
        "Escape ends the drag only"
    );

    // A file that vanishes during the drag.
    drag(&mut h, OTHER_SCENE, floor);
    std::fs::rename(root.join(OTHER_SCENE), root.join("away.txt")).unwrap();
    release(&mut h, floor);
    assert!(untouched(&h) && h.state().ui.dialog.is_none());
    assert!(message(&h).contains("gone or changed"), "{}", message(&h));
    std::fs::rename(root.join("away.txt"), root.join(OTHER_SCENE)).unwrap();

    let after = format!("{:?}", h.state().editor.presentation_camera3d((800, 600)));
    assert_eq!(camera, after, "a file drag does not move the camera");

    h.state_mut().editor.play();
    let end = Instant::now() + Duration::from_secs(5);
    while h.state().editor.mode() != Mode::Play && Instant::now() < end {
        settle(&mut h);
    }
    let floor = screen(&h, FLOOR);
    drag(&mut h, OTHER_SCENE, floor);
    assert!(says(&h, "Stop Play first"));
    release(&mut h, floor);
    assert!(h.state().ui.dialog.is_none());
    assert_eq!(h.state().editor.path(), Some(scene));
}

#[test]
fn a_dropped_scene_asks_about_unsaved_edits_before_it_opens() {
    let dir = tempfile::tempdir().unwrap();
    let (root, scene) = project(dir.path());
    let mut h = open(&scene, false);
    assert!(h.state_mut().editor.spawn_yard_body(Default::default()));
    settle(&mut h);
    let floor = screen(&h, FLOOR);
    drop_on(&mut h, OTHER_SCENE, floor);
    assert_eq!(h.state().editor.path(), Some(scene.clone()));
    h.get_by_label("Cancel").click();
    h.run_steps(4);
    assert!(h.state().ui.dialog.is_none() && h.state().editor.is_dirty());
    assert_eq!(h.state().editor.path(), Some(scene));

    drop_on(&mut h, OTHER_SCENE, floor);
    h.get_by_label("Open without saving").click();
    settle(&mut h);
    assert_eq!(h.state().editor.path(), Some(root.join(OTHER_SCENE)));
}

#[cfg(feature = "models")]
#[path = "files_drop/models.rs"]
mod models;

#[cfg(feature = "models")]
#[path = "files_drop/hull.rs"]
mod hull;

#[cfg(feature = "package-manager")]
#[path = "files_drop/import.rs"]
mod import;

#[cfg(feature = "package-manager")]
#[path = "files_drop/license.rs"]
mod license;

#[cfg(feature = "package-manager")]
#[path = "files_drop/refusals.rs"]
mod refusals;

#[cfg(feature = "package-manager")]
#[path = "files_drop/leave.rs"]
mod leave;

#[test]
fn a_dropped_scene_of_another_game_asks_about_a_new_window() {
    let dir = tempfile::tempdir().unwrap();
    let (root, scene) = project(dir.path());
    let arena = include_str!("../../../scenes/arena_blank.scene.yaml");
    std::fs::write(root.join("arena.scene.yaml"), arena).unwrap();
    let mut h = open(&scene, false);
    wait_for_row(&mut h, OTHER_SCENE);
    h.get_by_label_contains("Other games' scenes").click();
    h.run_steps(3);
    let at = screen(&h, FLOOR);
    drag(&mut h, "arena.scene.yaml, Arena", at);
    assert!(says(&h, "Release to open this scene in a new window"));
    release(&mut h, at);
    assert!(says(&h, "Open it in a new editor window?"));
    assert!(untouched(&h) && h.state().ui.dialog.is_none());
    assert_eq!(h.state().editor.path(), Some(scene));
}
