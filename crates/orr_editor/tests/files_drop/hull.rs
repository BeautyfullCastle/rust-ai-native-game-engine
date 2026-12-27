//! Dropping models on the bodies and floor of a `HullYard` scene.

use orr_editor::viewport3d::gizmo::{self, Part, Shape, Tool, View};
use orr_render::OrbitCamera;

use super::models::{bound, drawn, install, MODEL};
use super::*;

const WEDGE_AT: [f32; 3] = [-2.0, 1.0, 0.0];
const BODY: &str = "orr_physics3d::Body";
const COLLIDER: &str = "orr_physics3d::Collider";

/// The default scene's physics settings with a floor, a resting wedge and a falling rock.
fn hull_scene() -> String {
    let whole = include_str!("../../../../scenes/hull_yard.scene.yaml");
    let head = whole.split("entities:").next().unwrap();
    let body = |id: u32, name: &str, pos: &str, mass: &str, inertia: &str, kind: &str, shape: &str| {
        format!(
            "  e_0000000{id}:\n    name: {name}\n    {BODY}: {{ pos: {pos}, rot: {{ kind: unit, x: 0, y: 0, z: 0, w: 1 }}, vel: [0, 0, 0], omega: [0, 0, 0], inv_mass: {mass}, inv_inertia: {inertia}, linear_damping: 0, angular_damping: 0, kind: {kind} }}\n    {COLLIDER}: {{ shape: {shape}, restitution: 0, friction: 0.5, layer: 1, mask: 4294967295 }}\n"
        )
    };
    let floor = "{ kind: box, half_extents: [12, 1, 12] }";
    format!(
        "{head}entities:\n{}{}{}",
        body(1, "floor", "[0, -1, 0]", "0", "[0, 0, 0]", "static", floor),
        body(2, "wedge_left", "[-2, 1, 0]", "0", "[0, 0, 0]", "static", "{ kind: hull, hull: wedge }"),
        body(3, "rock_high", "[2, 4, 0]", "1", "[3, 3, 3]", "dynamic", "{ kind: hull, hull: rock }"),
    )
}

fn open_hull(scene: &Path) -> App<'static> {
    let render = std::env::var_os("ORR_DROP_SHOTS").is_some();
    let mut h = open_game(scene, EditorGame::HullYard, render);
    h.state_mut().editor.camera3d = OrbitCamera::new([0.0, 1.0, 0.0], 0.6, 0.6, 14.0);
    settle(&mut h);
    h
}

fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf, App<'static>) {
    let dir = tempfile::tempdir().unwrap();
    let (root, _) = project(dir.path());
    install(&root);
    let scene = root.join("hull.scene.yaml");
    std::fs::write(&scene, hull_scene()).unwrap();
    let h = open_hull(&scene);
    (dir, root, scene, h)
}

/// Each drawn model sits where the body it is bound to is.
fn assert_on_bodies(h: &App) {
    let app = h.state();
    let placements = app.models.placements(&app.editor);
    assert!(!placements.is_empty());
    for placement in placements {
        let poses = &app.editor.yard_frame().poses;
        let (_, pose) = poses.iter().find(|(e, _)| *e == placement.entity).expect("a body");
        assert_eq!(placement.instance.translation, pose.pos.to_array());
    }
}

fn height(h: &App, name: &str) -> f32 {
    let editor = &h.state().editor;
    let row = editor.rows().iter().find(|row| row.label().contains(name)).expect(name);
    let poses = &editor.yard_frame().poses;
    poses.iter().find(|(e, _)| *e == row.entity).expect("a pose").1.pos.y
}

fn run_ticks(h: &mut App, ticks: u32) -> u64 {
    h.state_mut().editor.step(ticks);
    settle(h);
    assert_eq!(h.state().editor.mode(), Mode::Play);
    h.state().editor.snapshot().expect("a frame").predicted().checksum()
}

#[test]
fn a_model_dropped_on_a_hull_body_connects_saves_and_reopens() {
    let (_dir, _root, scene, mut h) = fixture();
    let at = screen(&h, WEDGE_AT);
    drag(&mut h, MODEL, at);
    assert!(says(&h, "Release to connect to wedge_left"), "{}", message(&h));
    shot(&mut h, "hull_over_body.png");
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    release(&mut h, at);
    assert!(untouched(&h), "{}", message(&h));

    drop_on(&mut h, MODEL, at);
    assert_eq!((bound(&h), drawn(&h), entities(&h)), (1, 1, 3), "{}", message(&h));
    assert!(!h.state().editor.is_dirty(), "the scene is not edited");
    assert_on_bodies(&h);
    shot(&mut h, "hull_after_body.png");
    let app = h.state_mut();
    app.models.undo(&app.editor).unwrap();
    assert_eq!(bound(&h), 0);
    let app = h.state_mut();
    app.models.redo(&app.editor).unwrap();
    assert_eq!((bound(&h), drawn(&h)), (1, 1));

    let app = h.state_mut();
    app.models.save(&app.editor).unwrap();
    assert!(scene.with_file_name("hull.scene.yaml.models.json").is_file());
    // A second editor, and the same file again after both closed.
    let second = open_hull(&scene);
    assert_eq!((bound(&second), drawn(&second)), (1, 1), "{}", message(&second));
    drop((h, second));
    let h = open_hull(&scene);
    assert_eq!((bound(&h), drawn(&h)), (1, 1), "{}", message(&h));
}

#[test]
fn a_model_dropped_on_the_floor_makes_a_box_that_one_undo_takes_back() {
    let (_dir, _root, _scene, mut h) = fixture();
    let at = screen(&h, FLOOR);
    drag(&mut h, MODEL, at);
    assert!(says(&h, "Release to add a box with this model here"), "{}", message(&h));
    shot(&mut h, "hull_over_floor.png");
    release(&mut h, at);
    assert_eq!((entities(&h), bound(&h), drawn(&h)), (4, 1, 1), "{}", message(&h));
    let app = h.state();
    let new_box = app.editor.yard_frame().items.iter().find(|item| {
        item.style.shape == orr_view::Shape3::Box { half: [0.5; 3] }
    });
    let pos = new_box.expect("a box collider").transform.pos;
    assert!((pos.x - FLOOR[0]).abs() < 0.05 && (pos.z - FLOOR[2]).abs() < 0.05, "{pos:?}");
    assert!((pos.y - 0.5).abs() < 0.01, "rests on the floor: {pos:?}");
    assert_on_bodies(&h);
    shot(&mut h, "hull_after_floor.png");

    assert!(h.state_mut().editor.undo());
    settle(&mut h);
    assert_eq!((entities(&h), drawn(&h)), (3, 0));
    assert!(!h.state().editor.is_dirty());
    assert!(h.state_mut().editor.redo());
    settle(&mut h);
    assert_eq!((entities(&h), drawn(&h)), (4, 1));
}

#[test]
fn the_floor_of_the_default_hull_scene_takes_a_new_box() {
    let dir = tempfile::tempdir().unwrap();
    let (root, _) = project(dir.path());
    install(&root);
    let scene = root.join("default.scene.yaml");
    std::fs::write(&scene, include_str!("../../../../scenes/hull_yard.scene.yaml")).unwrap();
    let mut h = open_hull(&scene);
    h.state_mut().editor.camera3d = OrbitCamera::new([8.0, 0.0, 6.0], 0.6, 0.9, 16.0);
    settle(&mut h);
    let count = entities(&h);
    let at = screen(&h, [9.5, 0.0, 9.5]);
    drag(&mut h, MODEL, at);
    assert!(says(&h, "Release to add a box with this model here"), "{}", message(&h));
    release(&mut h, at);
    assert_eq!((entities(&h), bound(&h), drawn(&h)), (count + 1, 1, 1), "{}", message(&h));
    shot(&mut h, "hull_default_floor.png");
}

#[test]
fn the_model_follows_a_dragged_body_and_play_and_leaves_checksums_alone() {
    let (_dir, root, _scene, mut h) = fixture();
    let plain = root.join("plain.scene.yaml");
    std::fs::write(&plain, hull_scene()).unwrap();
    let at = screen(&h, [2.0, 4.0, 0.0]);
    drag(&mut h, MODEL, at);
    assert!(says(&h, "Release to connect to rock_high"), "{}", message(&h));
    release(&mut h, at);
    assert_eq!((bound(&h), drawn(&h)), (1, 1), "{}", message(&h));

    drag_gizmo_up(&mut h);
    assert!(height(&h, "rock_high") > 4.2, "{}", height(&h, "rock_high"));
    assert_on_bodies(&h);
    assert!(h.state_mut().editor.undo());
    settle(&mut h);
    assert_on_bodies(&h);

    let start = height(&h, "rock_high");
    let with_model = run_ticks(&mut h, 30);
    assert!(height(&h, "rock_high") < start - 0.5, "the rock falls");
    assert_on_bodies(&h);
    shot(&mut h, "hull_play.png");
    let floor = screen(&h, FLOOR);
    drag(&mut h, MODEL, floor);
    assert!(says(&h, "Stop Play first"), "{}", message(&h));
    release(&mut h, floor);
    assert_eq!((entities(&h), bound(&h)), (3, 1));

    let mut without = open_hull(&plain);
    assert!(without.state().models.bindings.is_none());
    assert_eq!(run_ticks(&mut without, 30), with_model);
}

/// Pulls the Y arrow of the move handles of the selected body.
fn drag_gizmo_up(h: &mut App) {
    let app = h.state();
    let components = &app.editor.inspect().expect("the bound body is selected").components;
    let pose = gizmo::Pose::read(components).expect("a placed body");
    let camera = app.editor.camera3d.camera();
    let rect = app.ui.viewport_rect.unwrap();
    let view = View { camera: &camera, rect, ppp: 1.0 };
    let handles = gizmo::handles(&view, Tool::Move, pose.origin(), pose.axes(Tool::Move), false);
    let arrow = handles.iter().find(|handle| handle.part == Part::Axis(1)).expect("a Y handle");
    let Shape::Arrow(a, b) = arrow.shape else { panic!("an arrow") };
    let from = a + (b - a) * 0.85;
    let to = from + (b - a).normalized() * 80.0;
    h.drag_at(from);
    h.step();
    h.hover_at(to);
    h.run_steps(2);
    h.drop_at(to);
    h.step();
    settle(h);
    settle(h);
}

#[cfg(feature = "package-manager")]
#[test]
fn a_glb_dropped_on_a_hull_body_and_the_floor_is_imported_and_connected() {
    use super::import::{click, packages, review, RED};

    let (_dir, root, _scene, mut h) = fixture();
    let scenes = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scenes/view_yard3d");
    std::fs::copy(scenes.join("red.glb"), root.join(RED)).unwrap();
    std::fs::copy(scenes.join("LICENSE.txt"), root.join("LICENSE.txt")).unwrap();
    h.get_by_label("Refresh files").click();
    h.run_steps(2);
    let installed = packages(&root);

    let at = screen(&h, WEDGE_AT);
    drag(&mut h, RED, at);
    assert!(says(&h, "Release to import to wedge_left"), "{}", message(&h));
    release(&mut h, at);
    assert!(says(&h, "Import model") && says(&h, "Tick the acknowledgement"));
    click(&mut h, "Cancel");
    assert!(untouched(&h) && packages(&root) == installed);

    for (world, expected) in [(WEDGE_AT, (3, 1)), (FLOOR, (4, 2))] {
        let at = screen(&h, world);
        drop_on(&mut h, RED, at);
        review(&mut h);
        click(&mut h, "Import and place");
        super::import::finish(&mut h);
        assert_eq!((entities(&h), bound(&h)), expected, "{}", message(&h));
        assert_eq!(drawn(&h), expected.1);
        // The rescan puts the installed model on top and moves the other rows.
        let names = packages(&root);
        let added = names.iter().find(|name| !installed.contains(name)).unwrap();
        wait_for_row(&mut h, &format!("{added} / model.glb"));
    }
    assert_eq!(packages(&root).len(), installed.len() + 1, "the same file is reused");
    shot(&mut h, "hull_after_glb.png");
}
