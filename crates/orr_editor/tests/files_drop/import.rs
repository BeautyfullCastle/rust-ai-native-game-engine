//! Dropping a `.glb` that no package holds yet.

use std::sync::Arc;

use super::models::{bound, drawn};
use super::*;
use orr_package::{Lock, Project, Runtime};

pub(super) const RED: &str = "빨간 상자 1.glb";
const BROKEN: &str = "broken.glb";
const GLTF: &str = "scene.gltf";
const NAME: &str = "Package name";
pub(super) const REVIEWED: &str = "I have reviewed rights to distribute this content";
const IMPORT: &str = "Import and place";

/// The project folder with two models, one broken, and one license.
fn models_folder(root: &Path) {
    let scenes = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scenes/view_yard3d");
    std::fs::copy(scenes.join("red.glb"), root.join(RED)).unwrap();
    std::fs::copy(scenes.join("blue.glb"), root.join("blue.glb")).unwrap();
    std::fs::copy(scenes.join("LICENSE.txt"), root.join("LICENSE.txt")).unwrap();
    std::fs::write(root.join(BROKEN), b"glTF").unwrap();
    std::fs::write(root.join(GLTF), b"{}").unwrap();
}

fn fixture() -> (tempfile::TempDir, PathBuf, App<'static>) {
    let dir = tempfile::tempdir().unwrap();
    let (root, scene) = project(dir.path());
    models_folder(&root);
    let h = open(&scene, std::env::var_os("ORR_DROP_SHOTS").is_some());
    (dir, root, h)
}

pub(super) fn packages(root: &Path) -> Vec<String> {
    let project = Project::open_for_install(root, Runtime::content_only().engine_version).unwrap();
    let lock: Lock = project.verify().unwrap();
    lock.packages.into_keys().collect()
}

/// The dialog moves its buttons once, when the license files are listed.
fn wait_for_layout(h: &mut App) {
    super::license::wait_until_gone(h, "Looking for license files");
}

pub(super) fn click(h: &mut App, label: &str) {
    wait_for_layout(h);
    h.get_by_role_and_label(Role::Button, label).click();
    h.run_steps(3);
}

pub(super) fn review(h: &mut App) {
    wait_for_layout(h);
    h.get_by_label(REVIEWED).click();
    h.run_steps(3);
}

/// Steps until the import thread has answered.
pub(super) fn finish(h: &mut App) {
    let end = Instant::now() + Duration::from_secs(30);
    h.step();
    while says(h, "Importing and installing") {
        assert!(Instant::now() < end, "the import does not finish");
        std::thread::sleep(Duration::from_millis(5));
        h.step();
    }
    settle(h);
}

fn accept(h: &mut App) {
    review(h);
    click(h, IMPORT);
    finish(h);
}

fn rename(h: &mut App, name: &str) {
    let field = h.get_by_role_and_label(Role::TextInput, NAME);
    field.focus();
    h.run_steps(2);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.run_steps(1);
    h.get_by_role_and_label(Role::TextInput, NAME).type_text(name);
    h.run_steps(2);
}

#[test]
fn a_dropped_glb_is_imported_after_the_acknowledgement_and_connected() {
    let (_dir, root, mut h) = fixture();
    let at = screen(&h, [-2.0, 1.0, 0.0]);
    drag(&mut h, RED, at);
    assert!(says(&h, "Release to import to box_left"), "{}", message(&h));
    release(&mut h, at);
    assert!(says(&h, "Import model") && says(&h, "Tick the acknowledgement"));
    shot(&mut h, "import_dialog.png");
    click(&mut h, IMPORT);
    assert!(untouched(&h) && packages(&root).is_empty(), "no acknowledgement");

    accept(&mut h);
    assert_eq!((bound(&h), drawn(&h), entities(&h)), (1, 1, 3), "{}", message(&h));
    let names = packages(&root);
    assert!(names.len() == 1 && names[0] == "model-".to_owned() + &names[0][6..]);
    assert!(!h.state().editor.is_dirty(), "the scene is not edited");
    wait_for_row(&mut h, &format!("{} / model.glb", names[0]));
    shot(&mut h, "after_import.png");

    let app = h.state_mut();
    app.models.undo(&app.editor).unwrap();
    assert_eq!(bound(&h), 0);
}

#[test]
fn an_installed_glb_connects_without_another_import() {
    let (_dir, root, mut h) = fixture();
    let at = screen(&h, [-2.0, 1.0, 0.0]);
    drop_on(&mut h, RED, at);
    accept(&mut h);
    let names = packages(&root);
    let row = format!("{} / model.glb", names[0]);

    let floor = screen(&h, FLOOR);
    drag(&mut h, &row, floor);
    assert!(says(&h, "Release to add a box with this model here"), "{}", message(&h));
    release(&mut h, floor);
    assert!(!says(&h, "Import model"));
    assert_eq!((entities(&h), bound(&h), drawn(&h)), (4, 2, 2), "{}", message(&h));

    let app = h.state_mut();
    app.models.undo(&app.editor).unwrap();
    app.models.undo(&app.editor).unwrap();
    assert_eq!(bound(&h), 0);
    drag(&mut h, &row, at);
    assert!(says(&h, "Release to connect to box_left"), "{}", message(&h));
    release(&mut h, at);
    assert!(!says(&h, "Import model"));
    assert_eq!((entities(&h), bound(&h)), (4, 1), "{}", message(&h));
    assert_eq!(packages(&root), names);
}

#[test]
fn cancel_and_failures_change_nothing() {
    let (_dir, root, mut h) = fixture();
    let at = screen(&h, FLOOR);
    drop_on(&mut h, RED, at);
    // A second drop waits for the first.
    drag(&mut h, "blue.glb", pos2(360.0, 200.0));
    release(&mut h, pos2(360.0, 200.0));
    assert!(message(&h).contains("Finish or cancel"), "{}", message(&h));
    click(&mut h, "Cancel");
    assert!(!says(&h, "Import model"));
    assert!(untouched(&h) && !root.join("orr.packages.lock.json").exists());

    drop_on(&mut h, BROKEN, at);
    accept(&mut h);
    assert!(says(&h, "static GLB import"), "the reason stays in the dialog");
    assert!(says(&h, "Tick the acknowledgement"), "asked again");
    assert!(untouched(&h) && !root.join("orr.packages.lock.json").exists());
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    assert!(!says(&h, "Import model"));

    drag(&mut h, GLTF, at);
    assert!(says(&h, "not .gltf"));
    release(&mut h, at);
    assert!(!says(&h, "Import model") && untouched(&h));
}

#[test]
fn the_same_content_is_reused_and_a_taken_name_is_refused() {
    let (_dir, root, mut h) = fixture();
    let at = screen(&h, FLOOR);
    drop_on(&mut h, RED, at);
    accept(&mut h);
    assert_eq!((entities(&h), bound(&h)), (4, 1), "{}", message(&h));
    let first = packages(&root);
    // The rescan puts the installed model on top and moves the other rows.
    wait_for_row(&mut h, &format!("{} / model.glb", first[0]));

    let at = screen(&h, [-2.0, 1.0, 0.0]);
    drop_on(&mut h, RED, at);
    accept(&mut h);
    assert!(message(&h).contains("already installed as"), "{}", message(&h));
    assert_eq!((packages(&root), bound(&h)), (first.clone(), 2));

    drop_on(&mut h, "blue.glb", at);
    rename(&mut h, &first[0]);
    accept(&mut h);
    assert!(says(&h, "is taken by other content"));
    assert_eq!(packages(&root), first);
    rename(&mut h, "blue-box");
    accept(&mut h);
    assert_eq!(packages(&root).len(), 2, "{}", message(&h));
}

#[test]
fn an_install_is_taken_back_when_the_model_cannot_be_placed() {
    let (_dir, root, mut h) = fixture();
    let at = screen(&h, FLOOR);
    drop_on(&mut h, RED, at);
    review(&mut h);
    h.state_mut().editor.play();
    let end = Instant::now() + Duration::from_secs(5);
    while h.state().editor.mode() != Mode::Play && Instant::now() < end {
        settle(&mut h);
    }
    click(&mut h, IMPORT);
    finish(&mut h);
    assert!(says(&h, "Not imported: Stop Play first"), "{}", message(&h));
    assert!(packages(&root).is_empty());
    assert!(h.state().models.bindings.is_none());
}

#[derive(Debug)]
struct Outside(PathBuf);

impl egui::DroppedFile for Outside {
    fn path(&self) -> &Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|error| error.to_string())
    }
}

/// Files dragged in from File Explorer.
pub(super) fn drop_outside(h: &mut App, paths: &[&PathBuf]) {
    for path in paths {
        let file = Arc::new(Outside((*path).clone()));
        h.input_mut().dropped_files.push(file);
    }
    h.run_steps(3);
}

#[test]
fn a_glb_dropped_from_outside_goes_to_a_new_box_in_the_middle_of_the_view() {
    let (dir, root, mut h) = fixture();
    let outside = dir.path().join("내 모델 폴더");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::copy(root.join(RED), outside.join(RED)).unwrap();
    drop_outside(&mut h, &[&outside.join(RED)]);
    assert!(says(&h, "Import model"), "{}", message(&h));
    assert!(says(&h, "Choose the license file"), "no license next to it");
    let license = h.get_by_role_and_label(Role::TextInput, "License file");
    license.focus();
    h.run_steps(2);
    let text = root.join("LICENSE.txt").display().to_string();
    h.get_by_role_and_label(Role::TextInput, "License file").type_text(&text);
    h.run_steps(2);
    accept(&mut h);
    assert_eq!((entities(&h), bound(&h), drawn(&h)), (4, 1, 1), "{}", message(&h));
    assert_eq!(packages(&root).len(), 1);
}
