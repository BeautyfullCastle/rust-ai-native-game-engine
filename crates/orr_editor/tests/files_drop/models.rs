//! Dropping cooked models.

use super::*;
use orr_package::{Project, Runtime};

pub(super) const MODEL: &str = "상자 모형.orrmodel";
const STRAY: &str = "stray.orrmodel";
const PACKAGE: &str = "sample-imported-scene";

fn cooked(glb: &str) -> Vec<u8> {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/imported_scene_demo");
    orr_model::import::import_path(&source, glb)
        .unwrap()
        .to_bytes()
        .unwrap()
}

/// Installs a package with one cooked model and lists two loose files.
pub(super) fn install(root: &Path) {
    let source = root.parent().unwrap().join("package source");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join("model.orrmodel"), cooked("foreground.glb")).unwrap();
    std::fs::write(source.join("LICENSE.txt"), b"test").unwrap();
    let manifest = serde_json::json!({
        "schema": 1, "name": PACKAGE, "version": "1.0.0", "engine": "^0.0.1",
        "capabilities": ["models"], "dependencies": {},
        "files": ["model.orrmodel", "LICENSE.txt"]
    });
    std::fs::write(source.join("orr.package.json"), manifest.to_string()).unwrap();
    Project::open_for_install(root, Runtime::content_only().engine_version)
        .unwrap()
        .install(&[source])
        .unwrap();
    std::fs::create_dir_all(root.join("모델 폴더")).unwrap();
    std::fs::write(root.join("모델 폴더").join(MODEL), cooked("foreground.glb")).unwrap();
    std::fs::write(root.join(STRAY), cooked("background.glb")).unwrap();
}

pub(super) fn bound(h: &App) -> usize {
    let bindings = h.state().models.bindings.as_ref();
    bindings.map_or(0, |bindings| bindings.document().bindings.len())
}

pub(super) fn drawn(h: &App) -> usize {
    let app = h.state();
    app.models.placements(&app.editor).len()
}

fn save_and_reopen(mut h: App, scene: &Path) -> App<'static> {
    let app = h.state_mut();
    app.models.save(&app.editor).unwrap();
    assert!(app.editor.save(), "{}", message(&h));
    settle(&mut h);
    drop(h);
    let mut h = open(scene, false);
    let app = h.state_mut();
    app.models.open_for_editor(&app.editor, false).unwrap();
    settle(&mut h);
    h
}

#[test]
fn a_game_without_model_bindings_refuses_a_model() {
    let dir = tempfile::tempdir().unwrap();
    let (root, _) = project(dir.path());
    install(&root);
    let scene = root.join("view.scene.yaml");
    let yaml = include_str!("../../../../scenes/view_yard3d/view_yard3d.scene.yaml");
    std::fs::write(&scene, yaml).unwrap();
    let mut h = open_game(&scene, EditorGame::ViewYard3D, false);
    let at = h.state().ui.viewport_rect.unwrap().center();
    drag(&mut h, MODEL, at);
    assert!(says(&h, "require a local Yard3D or HullYard scene"));
    release(&mut h, at);
    assert!(h.state().models.bindings.is_none() && !h.state().editor.is_dirty());
}

#[test]
fn a_model_dropped_on_an_object_connects_and_undoes_in_one_step() {
    let dir = tempfile::tempdir().unwrap();
    let (root, scene) = project(dir.path());
    install(&root);
    let mut h = open(&scene, std::env::var_os("ORR_DROP_SHOTS").is_some());
    let at = screen(&h, [-2.0, 1.0, 0.0]);

    drag(&mut h, STRAY, at);
    assert!(says(&h, "Not in an installed package"));
    release(&mut h, at);
    assert!(untouched(&h), "{}", message(&h));

    drag(&mut h, MODEL, at);
    assert!(
        says(&h, "Release to connect to box_left"),
        "{}",
        message(&h)
    );
    shot(&mut h, "drag_over_object.png");
    release(&mut h, at);
    assert_eq!(
        (bound(&h), drawn(&h), entities(&h)),
        (1, 1, 3),
        "{}",
        message(&h)
    );
    assert!(!h.state().editor.is_dirty(), "the scene is not edited");
    assert!(message(&h).contains("Connected"));
    shot(&mut h, "after_object.png");

    let app = h.state_mut();
    app.models.undo(&app.editor).unwrap();
    assert_eq!(bound(&h), 0);
    let app = h.state_mut();
    app.models.redo(&app.editor).unwrap();
    assert_eq!(bound(&h), 1);

    let h = save_and_reopen(h, &scene);
    assert_eq!((bound(&h), drawn(&h)), (1, 1));
}

#[test]
fn a_model_dropped_on_the_floor_makes_a_box_that_one_undo_takes_back() {
    let dir = tempfile::tempdir().unwrap();
    let (root, scene) = project(dir.path());
    install(&root);
    let mut h = open(&scene, std::env::var_os("ORR_DROP_SHOTS").is_some());
    let at = screen(&h, FLOOR);

    drag(&mut h, MODEL, at);
    assert!(says(&h, "Release to add a box with this model here"));
    shot(&mut h, "drag_over_floor.png");
    release(&mut h, at);
    assert_eq!(
        (entities(&h), bound(&h), drawn(&h)),
        (4, 1, 1),
        "{}",
        message(&h)
    );
    shot(&mut h, "after_floor.png");
    let app = h.state();
    let box_pose = app.editor.yard_frame().poses.iter().find(|(_, pose)| {
        (pose.pos.x - FLOOR[0]).abs() < 0.05 && (pose.pos.z - FLOOR[2]).abs() < 0.05
    });
    assert!((box_pose.expect("a box at the cursor").1.pos.y - 0.5).abs() < 0.01);

    assert!(h.state_mut().editor.undo());
    settle(&mut h);
    assert_eq!((entities(&h), drawn(&h)), (3, 0));
    assert!(!h.state().editor.is_dirty());
    assert_eq!(bound(&h), 1, "the unused binding stays for redo");
    assert!(h.state_mut().editor.redo());
    settle(&mut h);
    assert_eq!((entities(&h), drawn(&h)), (4, 1));

    let h = save_and_reopen(h, &scene);
    assert_eq!((entities(&h), bound(&h), drawn(&h)), (4, 1, 1));
}

#[test]
fn a_refused_model_takes_back_only_its_own_box() {
    let dir = tempfile::tempdir().unwrap();
    let (root, scene) = project(dir.path());
    install(&root);
    let mut h = open(&scene, false);
    let at = screen(&h, FLOOR);
    drag(&mut h, MODEL, at);
    // The package goes away while the file is in the air.
    std::fs::remove_file(root.join("orr.packages.lock.json")).unwrap();
    h.drop_at(at);
    h.step();
    let elsewhere = orr_fp::FPVec3::new(orr_fp::FP::ZERO, orr_fp::FP::from_int(3), orr_fp::FP::ZERO);
    assert!(h.state_mut().editor.spawn_yard_body(elsewhere));
    settle(&mut h);

    assert_eq!((entities(&h), bound(&h)), (4, 0), "{}", message(&h));
    let poses = &h.state().editor.yard_frame().poses;
    assert!(poses.iter().any(|(_, pose)| pose.pos.y == 3.0), "the later box stays");
    assert!(message(&h).contains(MODEL), "{}", message(&h));
}

/// A change notice can arrive just before the release. The objects are then unknown for a few
/// frames, and the drop waits for them.
#[test]
fn a_model_released_during_a_scene_refresh_is_still_placed() {
    let dir = tempfile::tempdir().unwrap();
    let (root, scene) = project(dir.path());
    install(&root);
    let mut h = open(&scene, false);
    for (world, expected) in [([-2.0, 1.0, 0.0], (3, 1)), (FLOOR, (4, 2))] {
        let at = screen(&h, world);
        drag(&mut h, MODEL, at);
        let topics = serde_json::json!({"topics": ["history"]});
        h.state_mut().editor.host_call("watch.subscribe", topics).unwrap();
        assert!(!h.state().editor.yard_rows_coherent());
        h.drop_at(at);
        h.step();
        settle(&mut h);
        settle(&mut h);
        assert_eq!((entities(&h), bound(&h)), expected, "{}", message(&h));
    }
}

const INSTALLED: &str = "sample-imported-scene / model.orrmodel";

#[test]
fn an_installed_model_is_listed_and_dragged_to_an_object_and_to_the_floor() {
    let dir = tempfile::tempdir().unwrap();
    let (root, scene) = project(dir.path());
    install(&root);
    let mut h = open(&scene, std::env::var_os("ORR_DROP_SHOTS").is_some());
    wait_for_row(&mut h, INSTALLED);
    assert!(says(&h, "Installed models"));

    let at = screen(&h, [-2.0, 1.0, 0.0]);
    drag(&mut h, INSTALLED, at);
    assert!(says(&h, "Release to connect to box_left"), "{}", message(&h));
    release(&mut h, at);
    assert_eq!((bound(&h), drawn(&h)), (1, 1), "{}", message(&h));
    let app = h.state_mut();
    app.models.undo(&app.editor).unwrap();
    assert_eq!(bound(&h), 0);

    let at = screen(&h, FLOOR);
    drop_on(&mut h, INSTALLED, at);
    assert_eq!((entities(&h), bound(&h), drawn(&h)), (4, 1, 1), "{}", message(&h));
    assert!(h.state_mut().editor.undo());
    settle(&mut h);
    assert_eq!((entities(&h), drawn(&h)), (3, 0));
}

#[test]
fn the_model_filter_says_how_to_get_a_model_only_without_one() {
    const LINE: &str = "drop a .glb on the 3D viewport";
    let dir = tempfile::tempdir().unwrap();
    let (root, scene) = project(dir.path());
    let mut h = open(&scene, false);
    wait_for_row(&mut h, SOURCE_GLTF);
    assert!(!says(&h, "Installed models"));
    choose_kind(&mut h, "Model");
    assert_eq!(says(&h, LINE), cfg!(feature = "package-manager"));

    install(&root);
    h.get_by_label("Refresh files").click();
    h.run_steps(2);
    wait_for_row(&mut h, INSTALLED);
    assert!(!says(&h, LINE));
}

fn choose_kind(h: &mut App, kind: &str) {
    h.get_by_value("All kinds").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::Button, kind).click();
    h.run_steps(3);
}
