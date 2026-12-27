//! The Files tab of the bottom panel.
//!
//! A screenshot is written only when `ORR_FILES_SHOT` names a PNG path.
#![allow(clippy::disallowed_types, clippy::float_arithmetic)]

mod common;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::*;
use egui::accesskit::Role;
use egui_kittest::kittest::Queryable;
use egui_kittest::Harness;
use orr_editor::editor::{default_scene_path, Editor};
use orr_editor::{EditorApp, Owner};
use orr_remote::sample::spawn_phys_host;
use orr_remote::{Auth, ServerConfig};

const IMAGE: &str = "타일 그림.png";
const OTHER_SCENE: &str = "other.scene.yaml";

fn write_png(path: &Path) {
    let (width, height) = (96u32, 64u32);
    let mut encoder = png::Encoder::new(std::fs::File::create(path).unwrap(), width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let pixels: Vec<u8> = (0..height)
        .flat_map(|y| (0..width).map(move |x| (x, y)))
        .flat_map(|(x, y)| {
            if (x / 16 + y / 16) % 2 == 0 {
                [224, 138, 60]
            } else {
                [(x * 2) as u8, (y * 3) as u8, 120]
            }
        })
        .collect();
    encoder
        .write_header()
        .unwrap()
        .write_image_data(&pixels)
        .unwrap();
}

/// A project in a folder with Korean text and spaces, and its main scene.
fn project(dir: &Path) -> (PathBuf, PathBuf) {
    let root = dir.join("게임 프로젝트 1");
    std::fs::create_dir_all(root.join("textures")).unwrap();
    std::fs::create_dir_all(root.join("sounds")).unwrap();
    let main = root.join("main.scene.yaml");
    std::fs::copy(default_scene_path(), &main).unwrap();
    std::fs::copy(default_scene_path(), root.join(OTHER_SCENE)).unwrap();
    write_png(&root.join("textures").join(IMAGE));
    std::fs::write(root.join("textures").join("broken.png"), b"not a png").unwrap();
    std::fs::write(root.join("sounds").join("hit.wav"), [0; 2048]).unwrap();
    std::fs::write(root.join("orr.project.json"), b"{}").unwrap();
    (root, main)
}

fn wait_for(
    h: &mut Harness<'_, EditorApp>,
    what: &str,
    pred: impl Fn(&Harness<'_, EditorApp>) -> bool,
) {
    let end = Instant::now() + Duration::from_secs(10);
    while !pred(h) {
        assert!(Instant::now() < end, "timed out waiting for {what}");
        h.step();
        std::thread::sleep(Duration::from_millis(5));
    }
    h.run_steps(2);
}

fn shows(h: &Harness<'_, EditorApp>, label: &str) -> bool {
    h.query_all_by_label(label).next().is_some()
}

fn harness(editor: Editor, render: bool) -> Harness<'static, EditorApp> {
    let builder = Harness::builder()
        .with_size([1400.0, 900.0])
        .with_step_dt(1.0 / 60.0);
    let builder = if render { builder.wgpu() } else { builder };
    let mut h = builder.build_eframe(move |_cc| EditorApp::new(editor, None));
    h.run_steps(2);
    h.get_by_label("Files").click();
    h.run_steps(2);
    // Pull the dock splitter up: the list draws only the rows that fit.
    h.drag_at(egui::pos2(700.0, 753.0));
    h.run_steps(2);
    h.drop_at(egui::pos2(700.0, 520.0));
    h.run_steps(4);
    h
}

/// The row of a file in the list: the details pane shows the name too.
fn click_file(h: &mut Harness<'_, EditorApp>, name: &str) {
    h.get_by_role_and_label(Role::Button, name).click();
}

fn double_click(h: &mut Harness<'_, EditorApp>, label: &str) {
    // Pointer events: an accessibility click never counts as a double click.
    let at = h.get_by_role_and_label(Role::Button, label).rect().center();
    for _ in 0..2 {
        h.drag_at(at);
        h.drop_at(at);
        h.step();
    }
    h.run_steps(4);
}

#[test]
fn files_are_listed_filtered_previewed_and_scenes_open_after_asking() {
    let shot = std::env::var_os("ORR_FILES_SHOT");
    let dir = tempfile::tempdir().unwrap();
    let (root, main) = project(dir.path());
    let mut editor = Editor::open(&main).expect("open the scene");
    editor.sync();
    let mut h = harness(editor, shot.is_some());
    wait_for(&mut h, "the scan", |h| shows(h, IMAGE));
    for label in [
        "main.scene.yaml",
        OTHER_SCENE,
        "hit.wav",
        "textures",
        "sounds",
        "Project folder",
    ] {
        assert!(shows(&h, label), "{label}");
    }

    h.get_by_label("Filter").click();
    h.run_steps(2);
    h.get_by_label("Filter").type_text("타일");
    h.run_steps(3);
    assert!(shows(&h, IMAGE) && !shows(&h, "hit.wav") && !shows(&h, "sounds"));
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.key_press(egui::Key::Backspace);
    h.run_steps(3);
    assert!(shows(&h, "hit.wav"));

    h.get_by_role(Role::ComboBox).click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::Button, "Sound").click();
    h.run_steps(3);
    assert!(shows(&h, "hit.wav") && !shows(&h, IMAGE) && !shows(&h, OTHER_SCENE));
    click_file(&mut h, "hit.wav");
    h.run_steps(3);
    assert!(shows(&h, "Kind: Sound") && shows(&h, "Size: 2.0 KiB"));
    h.get_by_role(Role::ComboBox).click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::Button, "All kinds").click();
    h.run_steps(3);

    click_file(&mut h, "broken.png");
    wait_for(&mut h, "the message", |h| {
        h.query_by_label_contains("No preview").is_some()
    });
    click_file(&mut h, IMAGE);
    wait_for(&mut h, "the preview", |h| shows(h, "96 x 64 pixels"));
    assert!(shows(&h, "Copy path"));
    assert_eq!(shows(&h, "Show in File Explorer"), cfg!(windows));
    if let Some(path) = shot {
        h.render()
            .expect("render the editor window")
            .save(path)
            .expect("write the screenshot");
    }

    let other = root.join(OTHER_SCENE);
    h.state_mut().editor.select_named("body_05");
    wait_for(&mut h, "the selection", |h| {
        h.state().editor.selection().is_some()
    });
    let edited = h
        .state_mut()
        .editor
        .set_field(&Owner::Component(BODY.into()), "pos.x", fixed(2));
    assert!(edited);
    double_click(&mut h, OTHER_SCENE);
    assert_eq!(h.state().editor.path(), Some(main.clone()));
    h.get_by_label("Cancel").click();
    h.run_steps(4);
    assert_eq!(h.state().editor.path(), Some(main.clone()));
    assert!(h.state().editor.is_dirty());
    assert!(h.state().ui.dialog.is_none());

    double_click(&mut h, OTHER_SCENE);
    h.get_by_label("Open without saving").click();
    wait_for(&mut h, "the other scene", |h| {
        h.state().editor.path() == Some(other.clone())
    });
    assert!(h.state().ui.dialog.is_none());

    std::fs::write(root.join("added.wgsl"), b"x").unwrap();
    h.get_by_label("Refresh files").click();
    wait_for(&mut h, "the new file", |h| shows(h, "added.wgsl"));
}

#[test]
fn a_remote_host_has_no_file_list() {
    let text = std::fs::read_to_string(default_scene_path()).unwrap();
    let host =
        spawn_phys_host(text, None, ServerConfig::new(Auth::DevNoAuth)).expect("start the host");
    let mut editor = Editor::attach(host.url().expect("listening"), None).expect("attach");
    editor.sync();
    let h = harness(editor, false);
    assert!(h.query_by_label_contains("remote host").is_some());
    assert!(h.query_by_label("Refresh files").is_none());
}

#[path = "files_ui/hosted_levels.rs"]
mod hosted_levels;

#[cfg(all(feature = "terrain-physics", feature = "navigation", feature = "collect-dodge"))]
#[path = "files_ui/other_games.rs"]
mod other_games;
