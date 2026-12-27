//! Where the add buttons of 3D scenes put a new body or light, driven through the real UI against the real
//! local host. Screenshots skip without a GPU and are kept when `ORR_SHOTS` names a folder.
#![allow(clippy::disallowed_types, clippy::float_arithmetic)]

mod common;

use std::path::Path;
use std::time::{Duration, Instant};

use common::{doc_checksum, field, gpu, temp_path};
use egui_kittest::{kittest::Queryable, Harness};
use orr_editor::editor::NewBody;
use orr_editor::game::EditorGame;
use orr_editor::{Editor, EditorApp, Mode, Target};
use orr_fp::{fp, FPVec3, FP};
use orr_reflect::Value;
use orr_render::OrbitCamera;

const BODY: &str = "orr_physics3d::Body";
const FIXTURE: &str = include_str!("../../../scenes/yard3d_authoring.scene.yaml");

fn open(path: &Path, game: EditorGame) -> Editor {
    let mut editor = Editor::open_game(path, game).expect("a 3D editor");
    editor.sync();
    editor
}

fn app(name: &str) -> Harness<'static, EditorApp> {
    let path = temp_path(name);
    std::fs::write(&path, FIXTURE).unwrap();
    harness(open(&path, EditorGame::Yard3D))
}

fn harness(editor: Editor) -> Harness<'static, EditorApp> {
    let mut h = Harness::builder().with_size([1500.0, 1000.0]).build_eframe(move |_| EditorApp::new(editor, None));
    settle(&mut h);
    h
}

fn settle(h: &mut Harness<'_, EditorApp>) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        h.state_mut().editor.sync();
        h.run_steps(2);
        let editor = &h.state().editor;
        if editor.yard_rows_coherent() {
            return;
        }
        assert!(Instant::now() < deadline, "no coherent frame: {:?}", editor.status());
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn click(h: &mut Harness<'_, EditorApp>, label: &str) {
    h.get_by_label(label).click();
    h.run_steps(3);
    settle(h);
}

/// Points the editor camera at `target`.
fn look(h: &mut Harness<'_, EditorApp>, target: [f32; 3], pitch: f32) {
    h.state_mut().editor.camera3d = OrbitCamera::new(target, 0.55, pitch, 16.0);
    h.run_steps(2);
}

fn position(h: &mut Harness<'_, EditorApp>, target: &Target) -> FPVec3 {
    let Value::Vec3(value) = field(&mut h.state_mut().editor, target, BODY, "pos") else { panic!("pos") };
    value
}

/// Clicks `+ Light` and returns the position of the new light.
fn light(h: &mut Harness<'_, EditorApp>) -> FPVec3 {
    let rows = h.state().editor.rows().len();
    click(h, "+ Light");
    assert_eq!(h.state().editor.rows().len(), rows + 1, "{:?}", h.state().editor.status());
    let light = h.state().editor.selection().expect("the new light is selected").clone();
    let Value::Vec3(at) = field(&mut h.state_mut().editor, &light, "orr_gfx::Transform3", "position") else { panic!("position") };
    tidy(at);
    at
}

/// Clicks `label` and returns the new body and its position.
fn add(h: &mut Harness<'_, EditorApp>, label: &str) -> (Target, FPVec3) {
    let rows = h.state().editor.rows().len();
    click(h, label);
    assert_eq!(h.state().editor.rows().len(), rows + 1, "{label}: {:?}", h.state().editor.status());
    let body = h.state().editor.selection().expect("the new body is selected").clone();
    let pos = position(h, &body);
    (body, pos)
}

fn shape(h: &mut Harness<'_, EditorApp>, label: &str) -> (Target, FPVec3) {
    click(h, "+ Shape");
    add(h, label)
}

fn near(at: FPVec3, x: f64, y: f64, z: f64) {
    for (a, e) in [(at.x, x), (at.y, y), (at.z, z)] {
        assert!((a.to_f64() - e).abs() <= 0.051, "{at:?} is not about [{x}, {y}, {z}]");
    }
}

/// Written positions are multiples of 0.05.
fn tidy(at: FPVec3) {
    for value in [at.x, at.y, at.z] {
        let steps = value.to_f64() * 20.0;
        assert!((steps - steps.round()).abs() < 0.01, "{at:?} is not a multiple of 0.05");
    }
}

/// Plays, and checks that each body ends slow and where `rests` says.
fn comes_to_rest(h: &mut Harness<'_, EditorApp>, bodies: &[(Target, FPVec3)], sideways: FP) {
    h.state_mut().editor.step(360);
    h.state_mut().editor.sync();
    h.run_steps(3);
    assert_eq!(h.state().editor.mode(), Mode::Play, "{:?}", h.state().editor.status());
    for (body, start) in bodies {
        for part in ["vel", "omega"] {
            let Value::Vec3(speed) = field(&mut h.state_mut().editor, body, BODY, part) else { panic!("{part}") };
            assert!(speed.length() < fp!(0.1), "still moves: {part} {speed:?}");
        }
        let end = position(h, body);
        assert!((end.x - start.x).abs() <= sideways && (end.z - start.z).abs() <= sideways, "thrown from {start:?} to {end:?}");
        assert!(end.y <= start.y + fp!(0.1), "thrown up from {start:?} to {end:?}");
    }
    h.state_mut().editor.stop();
    settle(h);
}

#[test]
fn a_box_goes_where_the_camera_looks_and_one_undo_takes_it_back() {
    let mut h = app("spawn-look.scene.yaml");
    look(&mut h, [6.0, 0.0, -4.0], 0.6);
    let before = doc_checksum(&mut h.state_mut().editor);
    let (body, pos) = add(&mut h, "+ 3D Box");
    near(pos, 6.0, 0.5, -4.0);
    tidy(pos);
    assert_eq!(h.state().editor.history().entries.len(), 1);
    comes_to_rest(&mut h, &[(body, pos)], fp!(0.05));
    assert!(h.state_mut().editor.undo());
    settle(&mut h);
    assert_eq!(doc_checksum(&mut h.state_mut().editor), before);

    look(&mut h, [-7.0, 0.0, 5.0], 0.9);
    near(add(&mut h, "+ 3D Box").1, -7.0, 0.5, 5.0);
}

#[test]
fn bodies_added_in_a_row_stack_and_stay() {
    let mut h = app("spawn-row.scene.yaml");
    look(&mut h, [5.0, 0.0, 5.0], 0.6);
    let bodies: Vec<_> = (0..3).map(|_| add(&mut h, "+ 3D Box")).collect();
    for (level, (_, pos)) in bodies.iter().enumerate() {
        near(*pos, 5.0, 0.5 + level as f64, 5.0);
    }
    comes_to_rest(&mut h, &bodies, fp!(0.1));
}

#[test]
fn a_box_looked_at_gets_the_new_one_on_top() {
    let mut h = app("spawn-on-box.scene.yaml");
    // The middle of box_left, and a little off it: the new box stays on its top.
    for (x, above) in [(-2.0, 2.0), (-1.7, 3.0)] {
        look(&mut h, [x, 1.0, 0.0], 0.6);
        near(add(&mut h, "+ 3D Box").1, -2.0, above, 0.0);
    }
}

/// A change notice can arrive just before a press. The bodies of the scene are then unknown for a
/// few frames, and both presses must still add their body, the second on top of the first.
#[test]
fn a_press_during_a_scene_refresh_still_adds_the_body() {
    let mut h = app("spawn-refresh.scene.yaml");
    look(&mut h, [6.0, 0.0, -4.0], 0.6);
    let rows = h.state().editor.rows().len();
    for _ in 0..2 {
        h.state_mut().editor.host_call("watch.subscribe", serde_json::json!({"topics": ["history"]})).unwrap();
        assert!(!h.state().editor.yard_rows_coherent());
        h.get_by_label("+ 3D Box").click();
        h.step();
    }
    settle(&mut h);
    assert_eq!(h.state().editor.rows().len(), rows + 2, "{:?}", h.state().editor.status());
    let top = h.state().editor.selection().expect("the last body is selected").clone();
    near(position(&mut h, &top), 6.0, 1.5, -4.0);
    assert_eq!(h.state().editor.history().entries.len(), 2);
}

#[test]
fn a_static_wall_goes_beside_what_is_in_its_place() {
    let mut h = app("spawn-wall.scene.yaml");
    look(&mut h, [-0.6, 0.0, 0.0], 0.9);
    // box_left covers x -2.5..-1.5 at y 0.5..1.5; the 4 m wall would reach x -2.6.
    let (_, wall) = shape(&mut h, "Wall (static)");
    near(wall, 0.5, 1.0, 0.0);
}

#[test]
fn a_camera_on_the_sky_or_far_away_still_makes_a_body() {
    let mut h = app("spawn-sky.scene.yaml");
    look(&mut h, [3.0, 30.0, 2.0], -0.5);
    near(add(&mut h, "+ 3D Box").1, 3.0, 30.0, 2.0);
    look(&mut h, [-6.0, 30.0, -6.0], -0.5);
    near(shape(&mut h, "Floor (static)").1, -6.0, 0.25, -6.0);
    look(&mut h, [90_000.0, 40.0, -90_000.0], -0.5);
    near(add(&mut h, "+ 3D Box").1, 1000.0, 40.0, -1000.0);
}

#[test]
fn a_light_hangs_above_what_the_camera_looks_at() {
    let mut h = app("light-look.scene.yaml");
    let before = doc_checksum(&mut h.state_mut().editor);
    look(&mut h, [6.0, 0.0, -4.0], 0.6);
    near(light(&mut h), 6.0, 4.0, -4.0);
    assert_eq!(h.state().editor.history().entries.len(), 1);
    assert!(h.state_mut().editor.undo());
    settle(&mut h);
    assert_eq!(doc_checksum(&mut h.state_mut().editor), before);

    // Above the top of box_left (y 1.5), not above the floor.
    look(&mut h, [-2.0, 1.5, 0.0], 0.9);
    near(light(&mut h), -2.0, 5.5, 0.0);
    // Nothing to hang above: the focus point.
    look(&mut h, [3.0, 30.0, 2.0], -0.5);
    near(light(&mut h), 3.0, 30.0, 2.0);
}

#[test]
fn a_light_stays_below_a_near_ceiling() {
    let mut h = app("light-ceiling.scene.yaml");
    assert!(h.state_mut().editor.spawn_shape(NewBody::Floor, FPVec3::new(FP::from_int(8), fp!(3.25), FP::from_int(8))));
    settle(&mut h);
    // From below its edge the camera sees the ground under the slab (y 3 to 3.5).
    h.state_mut().editor.camera3d = OrbitCamera::new([8.0, 0.0, 8.0], 0.55, 0.15, 8.0);
    h.run_steps(2);
    let at = light(&mut h);
    // Such a flat ray ends some centimeters off.
    assert!((at.x.to_f64() - 8.0).abs() < 0.3 && (at.z.to_f64() - 8.0).abs() < 0.3, "{at:?}");
    assert_eq!(at.y.to_f64(), 1.5);
}

/// Two lights in one place could not be told apart or picked.
#[test]
fn lights_added_in_a_row_stand_side_by_side() {
    let mut h = app("light-row.scene.yaml");
    look(&mut h, [6.0, 0.0, -4.0], 0.6);
    for x in [6.0, 7.0, 8.0] {
        near(light(&mut h), x, 4.0, -4.0);
    }
    // The same for presses that come while the scene is read again.
    let rows = h.state().editor.rows().len();
    for _ in 0..2 {
        h.state_mut().editor.host_call("watch.subscribe", serde_json::json!({"topics": ["history"]})).unwrap();
        assert!(!h.state().editor.yard_rows_coherent());
        h.get_by_label("+ Light").click();
        h.step();
    }
    settle(&mut h);
    assert_eq!(h.state().editor.rows().len(), rows + 2, "{:?}", h.state().editor.status());
    near(light(&mut h), 11.0, 4.0, -4.0);
}

/// A scene without bodies: the ground is the plane y = 0.
#[cfg(feature = "navigation")]
#[test]
fn a_light_in_a_navigation_scene_follows_the_view() {
    let path = temp_path("light-navigation.scene.yaml");
    std::fs::write(&path, include_str!("../../../scenes/navigation_blank.scene.yaml")).unwrap();
    let mut h = harness(open(&path, EditorGame::NavigationYard3D));
    look(&mut h, [3.0, 0.0, -2.0], 0.9);
    near(light(&mut h), 3.0, 4.0, -2.0);
    near(light(&mut h), 4.0, 4.0, -2.0);
}

#[cfg(feature = "terrain-physics")]
#[test]
fn a_light_hangs_above_the_terrain() {
    let root = tempfile::tempdir().unwrap();
    let mut h = harness(terrain(root.path(), include_str!("../../../scenes/terrain_sphere.scene.yaml")));
    look(&mut h, [-2.0, 0.0, 2.0], 1.2);
    let lamp = light(&mut h);
    // A sphere on the same spot has its center half a meter above the ground.
    let (_, sphere) = add(&mut h, "+ Terrain Sphere");
    assert!((lamp.x - sphere.x).abs() < fp!(0.1) && (lamp.z - sphere.z).abs() < fp!(0.1), "{lamp:?} {sphere:?}");
    let above = lamp.y - (sphere.y - FP::HALF);
    assert!(above > fp!(3.5) && above < fp!(4.1), "{lamp:?} {sphere:?}");
    // Past the edge of the terrain the light stays over it.
    look(&mut h, [500.0, 5.0, -500.0], -0.5);
    let far = light(&mut h);
    assert!(far.x.abs() <= fp!(64) && far.z.abs() <= fp!(64), "{far:?}");
}

#[cfg(feature = "terrain-physics")]
fn terrain(root: &Path, scene: &str) -> Editor {
    std::fs::create_dir(root.join("terrain")).unwrap();
    std::fs::write(root.join("terrain/sphere_demo.orrt"), include_bytes!("../../../scenes/terrain/sphere_demo.orrt")).unwrap();
    let path = root.join("terrain.scene.yaml");
    std::fs::write(&path, scene).unwrap();
    open(&path, EditorGame::TerrainYard3D)
}

#[cfg(feature = "terrain-physics")]
#[test]
fn bodies_on_terrain_rest_on_its_surface() {
    let root = tempfile::tempdir().unwrap();
    let mut h = harness(terrain(root.path(), include_str!("../../../scenes/terrain_sphere.scene.yaml")));
    look(&mut h, [-2.0, 0.0, 2.0], 1.2);
    let sphere = add(&mut h, "+ Terrain Sphere");
    let crate_ = shape(&mut h, "Box");
    tidy(sphere.1);
    assert!((sphere.1.x - FP::from_int(-2)).abs() < fp!(1) && (sphere.1.z - FP::from_int(2)).abs() < fp!(1), "{:?}", sphere.1);
    // The box is above the sphere that took the place.
    assert!(crate_.1.y >= sphere.1.y + FP::ONE, "{:?} {:?}", sphere.1, crate_.1);
    h.state_mut().editor.step(360);
    h.state_mut().editor.sync();
    h.run_steps(3);
    assert_eq!(h.state().editor.mode(), Mode::Play, "{:?}", h.state().editor.status());
    for (body, start) in [sphere, crate_] {
        let Value::Vec3(speed) = field(&mut h.state_mut().editor, &body, BODY, "vel") else { panic!("vel") };
        assert!(speed.length() < fp!(0.1), "still moves: {speed:?}");
        let end = position(&mut h, &body);
        assert!(end.y > start.y - fp!(4) && end.y <= start.y + fp!(0.1), "from {start:?} to {end:?}");
    }
    h.state_mut().editor.stop();
    settle(&mut h);

    // Past the edge of the terrain the body stays on it.
    look(&mut h, [500.0, 5.0, -500.0], -0.5);
    let (_, far) = add(&mut h, "+ Terrain Sphere");
    assert!(far.x.abs() <= fp!(64) && far.z.abs() <= fp!(64), "{far:?}");
}

#[test]
fn new_bodies_render_where_the_view_looks() {
    let Some((_guard, _gpu)) = gpu() else { return };
    let out = std::env::var_os("ORR_SHOTS").map(std::path::PathBuf::from);
    let shot = |editor: Editor, camera: OrbitCamera, name: &str| {
        let mut h = Harness::builder()
            .with_size([1500.0, 1000.0])
            .wgpu()
            .build_eframe(|cc| EditorApp::new(editor, cc.wgpu_render_state.clone()));
        settle(&mut h);
        h.state_mut().editor.camera3d = camera;
        h.run_steps(3);
        for _ in 0..3 {
            add(&mut h, if name == "terrain" { "+ Terrain Sphere" } else { "+ 3D Box" });
        }
        h.state_mut().editor.camera3d = OrbitCamera::new(camera.target, 0.9, camera.pitch, camera.distance);
        for (entry, label) in ["Capsule", "Wall (static)"].into_iter().enumerate() {
            h.state_mut().editor.camera3d.target[0] += 2.5 + entry as f32;
            h.run_steps(2);
            shape(&mut h, label);
        }
        h.state_mut().editor.camera3d = camera;
        settle(&mut h);
        let save = |h: &mut Harness<'_, EditorApp>, stage: &str| {
            let image = h.render().expect("render");
            if let Some(out) = &out {
                image.save(out.join(format!("spawn-{name}-{stage}.png"))).unwrap();
            }
        };
        save(&mut h, "added");
        h.state_mut().editor.step(360);
        h.state_mut().editor.sync();
        h.run_steps(3);
        assert_eq!(h.state().editor.mode(), Mode::Play, "{:?}", h.state().editor.status());
        save(&mut h, "played");
    };
    let path = temp_path("spawn-shot.scene.yaml");
    std::fs::write(&path, FIXTURE).unwrap();
    shot(open(&path, EditorGame::Yard3D), OrbitCamera::new([3.0, 0.5, 3.0], 0.55, 0.45, 14.0), "yard");
    #[cfg(feature = "terrain-physics")]
    {
        let root = tempfile::tempdir().unwrap();
        shot(terrain(root.path(), include_str!("../../../scenes/terrain_level.scene.yaml")), OrbitCamera::new([-1.0, 0.0, 2.0], 0.55, 0.6, 16.0), "terrain");
    }
}

#[test]
fn the_add_buttons_fit_one_row_of_the_default_panel() {
    let row = |h: &Harness<'_, EditorApp>, label: &str| h.get_by_label(label).rect().center().y;
    let h = app("spawn-buttons.scene.yaml");
    assert_eq!(row(&h, "+ 3D Box"), row(&h, "+ Light"));
    #[cfg(feature = "terrain-physics")]
    {
        let root = tempfile::tempdir().unwrap();
        let h = harness(terrain(root.path(), include_str!("../../../scenes/terrain_sphere.scene.yaml")));
        assert_eq!(row(&h, "+ Terrain Sphere"), row(&h, "+ Light"));
    }
}
