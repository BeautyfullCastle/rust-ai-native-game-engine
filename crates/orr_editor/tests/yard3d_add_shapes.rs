//! The add menu of 3D scenes and the mass of a body whose shape or mass is edited, driven through
//! the real UI against the real local host. Screenshots skip without a GPU.
#![allow(clippy::disallowed_types, clippy::float_arithmetic)]

mod common;

use std::path::Path;
use std::time::{Duration, Instant};

use common::{doc_checksum, field, gpu, target_named, temp_path};
use egui::accesskit::Role;
use egui::{Key, Modifiers};
use egui_kittest::{kittest::Queryable, Harness};
use orr_editor::game::EditorGame;
use orr_editor::editor::MassState;
use orr_editor::{Editor, EditorApp, Mode, Target};
use orr_fp::{fp, FPVec3, FP};
use orr_reflect::Value;
use serde_json::json;

const BODY: &str = "orr_physics3d::Body";
const COLLIDER: &str = "orr_physics3d::Collider";
const FIXTURE: &str = include_str!("../../../scenes/yard3d_authoring.scene.yaml");
const MISMATCH: &str = "Inertia does not match the shape.";
const ENTRIES: [(&str, &str, &str); 5] = [
    ("Box", "box", "dynamic"),
    ("Sphere", "sphere", "dynamic"),
    ("Capsule", "capsule", "dynamic"),
    ("Floor (static)", "box", "static"),
    ("Wall (static)", "box", "static"),
];

fn open(path: &Path, game: EditorGame) -> Editor {
    let mut editor = Editor::open_game(path, game).expect("a 3D editor");
    editor.sync();
    editor
}

fn yard(name: &str) -> Editor {
    let path = temp_path(name);
    std::fs::write(&path, FIXTURE).unwrap();
    open(&path, EditorGame::Yard3D)
}

fn app(editor: Editor) -> Harness<'static, EditorApp> {
    let mut h = Harness::builder().with_size([1500.0, 1600.0]).build_eframe(move |_| EditorApp::new(editor, None));
    settle(&mut h);
    h
}

fn settle(h: &mut Harness<'_, EditorApp>) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        h.state_mut().editor.sync();
        h.run_steps(2);
        let editor = &h.state().editor;
        if !editor.in_gesture() && editor.yard_rows_coherent() {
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

fn select(h: &mut Harness<'_, EditorApp>, name: &str) -> Target {
    let target = target_named(&h.state().editor, name);
    h.state_mut().editor.select(Some(target.clone()));
    settle(h);
    target
}

fn history(h: &Harness<'_, EditorApp>) -> usize {
    h.state().editor.history().entries.len()
}

fn read(h: &mut Harness<'_, EditorApp>, target: &Target, component: &str, path: &str) -> Value {
    field(&mut h.state_mut().editor, target, component, path)
}

fn kind_of(h: &mut Harness<'_, EditorApp>, target: &Target) -> String {
    let Value::Variant(kind, _) = read(h, target, COLLIDER, "shape") else { panic!("a shape") };
    kind
}

fn inverse_mass(h: &mut Harness<'_, EditorApp>, target: &Target) -> FP {
    let Value::Fixed(value) = read(h, target, BODY, "inv_mass") else { panic!("inv_mass") };
    value
}

fn inertia(h: &mut Harness<'_, EditorApp>, target: &Target) -> FPVec3 {
    let Value::Vec3(value) = read(h, target, BODY, "inv_inertia") else { panic!("inv_inertia") };
    value
}

fn near(actual: FPVec3, x: f64, y: f64, z: f64) {
    for (a, e) in [(actual.x, x), (actual.y, y), (actual.z, z)] {
        assert!((a.to_f64() - e).abs() <= e * 0.02 + 0.001, "{actual:?} is not about [{x}, {y}, {z}]");
    }
}

/// Picks `next` in the inspector combo box that shows `current`.
fn pick(h: &mut Harness<'_, EditorApp>, current: &str, next: &str) {
    h.get_all_by_role(Role::ComboBox)
        .find(|node| node.value().as_deref() == Some(current))
        .unwrap_or_else(|| panic!("no combo box showing {current}"))
        .click();
    h.run_steps(2);
    click(h, next);
}

/// Types `next` over the number field of the row labelled `label`.
fn type_number(h: &mut Harness<'_, EditorApp>, label: &str, next: &str) {
    let row = h.get_by_label(label).rect().center().y;
    h.get_all_by_role(Role::TextInput)
        .find(|node| (node.rect().center().y - row).abs() < 8.0)
        .unwrap_or_else(|| panic!("no text field on the {label} row"))
        .focus();
    h.run_steps(2);
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.run_steps(1);
    h.get_all_by_role(Role::TextInput)
        .find(|node| (node.rect().center().y - row).abs() < 8.0)
        .expect("the focused field")
        .type_text(next);
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(3);
    settle(h);
}

/// Adds every menu entry, plays it to rest, and takes it back with one undo.
fn every_entry_rests_and_undoes(h: &mut Harness<'_, EditorApp>) {
    for (label, shape, kind) in ENTRIES {
        let (rows, before) = (h.state().editor.rows().len(), doc_checksum(&mut h.state_mut().editor));
        click(h, "+ Shape");
        click(h, label);
        assert_eq!(h.state().editor.rows().len(), rows + 1, "{label}: {:?}", h.state().editor.status());
        // The undone entry before it is dropped, so the new one is alone.
        assert_eq!(history(h), 1, "{label} is one undo step");
        let body = h.state().editor.selection().expect("the new body is selected").clone();
        assert_eq!(kind_of(h, &body), shape, "{label}");
        assert_eq!(read(h, &body, BODY, "kind"), Value::Enum(kind.into()), "{label}");
        assert!(h.query_by_label(MISMATCH).is_none(), "{label}");
        if kind == "static" {
            assert_eq!((inverse_mass(h, &body), inertia(h, &body)), (FP::ZERO, FPVec3::ZERO), "{label}");
        } else {
            assert!(inverse_mass(h, &body) > FP::ZERO && inertia(h, &body).y > FP::ZERO, "{label}");
        }
        let Value::Vec3(start) = read(h, &body, BODY, "pos") else { panic!("pos") };
        let size = h.state().ui.viewport_px;
        let point = [start.x.to_f32(), start.y.to_f32(), start.z.to_f32()];
        let seen = h.state().editor.camera3d.camera().world_to_screen(point, size).expect("in front of the camera");
        // A floor or wall goes beside what is in its place.
        assert!(kind == "static" || (seen[0] - size.0 as f32 / 2.0).abs() < 8.0, "{label} is not in the middle of the view: {seen:?} of {size:?}");

        h.state_mut().editor.step(360);
        h.state_mut().editor.sync();
        h.run_steps(3);
        assert_eq!(h.state().editor.mode(), Mode::Play, "{label}: {:?}", h.state().editor.status());
        for part in ["vel", "omega"] {
            let Value::Vec3(speed) = read(h, &body, BODY, part) else { panic!("{part}") };
            assert!(speed.length() < fp!(0.1), "{label} still moves: {part} {speed:?}");
        }
        let Value::Vec3(end) = read(h, &body, BODY, "pos") else { panic!("pos") };
        assert!(end.y > fp!(-0.5) && end.y <= start.y, "{label} rests at {end:?}");
        h.state_mut().editor.stop();
        settle(h);

        assert!(h.state_mut().editor.undo());
        settle(h);
        assert_eq!((h.state().editor.rows().len(), doc_checksum(&mut h.state_mut().editor)), (rows, before), "{label}");
    }
}

#[test]
fn every_menu_entry_makes_a_body_that_rests_in_yard3d() {
    every_entry_rests_and_undoes(&mut app(yard("add-shapes.scene.yaml")));
}

#[cfg(feature = "terrain-physics")]
fn terrain(root: &Path) -> Editor {
    std::fs::create_dir(root.join("terrain")).unwrap();
    std::fs::write(root.join("terrain/sphere_demo.orrt"), include_bytes!("../../../scenes/terrain/sphere_demo.orrt")).unwrap();
    let scene = root.join("terrain.scene.yaml");
    std::fs::write(&scene, include_str!("../../../scenes/terrain_sphere.scene.yaml")).unwrap();
    open(&scene, EditorGame::TerrainYard3D)
}

#[cfg(feature = "terrain-physics")]
#[test]
fn every_menu_entry_makes_a_body_that_rests_on_terrain() {
    let root = tempfile::tempdir().unwrap();
    every_entry_rests_and_undoes(&mut app(terrain(root.path())));
}

#[cfg(feature = "terrain-physics")]
#[test]
fn a_shape_change_on_terrain_updates_inertia_in_the_same_step() {
    let root = tempfile::tempdir().unwrap();
    let mut h = app(terrain(root.path()));
    let ball = select(&mut h, "sphere_on_terrain");
    pick(&mut h, "sphere", "box");
    assert_eq!(kind_of(&mut h, &ball), "box", "{:?}", h.state().editor.status());
    near(inertia(&mut h, &ball), 6.0, 6.0, 6.0);
    assert_eq!(history(&h), 1);
}

#[test]
fn a_shape_change_keeps_mass_and_updates_inertia_as_one_step() {
    let mut h = app(yard("shape-change.scene.yaml"));
    let target = select(&mut h, "box_left");
    let before = doc_checksum(&mut h.state_mut().editor);
    assert!(h.query_by_label("mass").is_some() && h.query_by_label(MISMATCH).is_none());

    pick(&mut h, "box", "sphere");
    assert_eq!(kind_of(&mut h, &target), "sphere");
    assert_eq!(inverse_mass(&mut h, &target), FP::ONE);
    near(inertia(&mut h, &target), 10.0, 10.0, 10.0);
    assert_eq!(history(&h), 1);
    assert!(h.query_by_label(MISMATCH).is_none());

    type_number(&mut h, "radius", "1");
    near(inertia(&mut h, &target), 2.5, 2.5, 2.5);
    assert_eq!(history(&h), 2);

    pick(&mut h, "sphere", "capsule");
    let capsule = inertia(&mut h, &target);
    assert!(capsule.y > capsule.x && capsule.x == capsule.z, "{capsule:?}");

    assert!(h.state_mut().editor.undo() && h.state_mut().editor.undo() && h.state_mut().editor.undo());
    settle(&mut h);
    assert_eq!(doc_checksum(&mut h.state_mut().editor), before);
}

#[test]
fn authored_inertia_stays_until_the_user_asks_to_fix_it() {
    let mut h = app(yard("authored-inertia.scene.yaml"));
    let target = select(&mut h, "box_left");
    let authored = FPVec3::splat(fp!(3));
    assert!(h.state_mut().editor.set_field(&orr_editor::editor::Owner::Component(BODY.into()), "inv_inertia", Value::Vec3(authored)));
    settle(&mut h);
    assert!(h.query_by_label(MISMATCH).is_some());

    pick(&mut h, "box", "sphere");
    assert_eq!(inertia(&mut h, &target), authored);
    type_number(&mut h, "mass", "4");
    assert_eq!((inverse_mass(&mut h, &target), inertia(&mut h, &target)), (fp!(0.25), authored));

    let steps = history(&h);
    click(&mut h, "Fix inertia");
    near(inertia(&mut h, &target), 2.5, 2.5, 2.5);
    assert_eq!(inverse_mass(&mut h, &target), fp!(0.25));
    assert_eq!(history(&h), steps + 1);
    assert!(h.query_by_label(MISMATCH).is_none());
    assert!(h.state_mut().editor.undo());
    settle(&mut h);
    assert_eq!(inertia(&mut h, &target), authored);
}

#[test]
fn a_typed_mass_sets_inverse_mass_and_inertia_as_one_step() {
    let mut h = app(yard("typed-mass.scene.yaml"));
    let target = select(&mut h, "box_left");
    type_number(&mut h, "mass", "2");
    assert_eq!(inverse_mass(&mut h, &target), fp!(0.5));
    near(inertia(&mut h, &target), 3.0, 3.0, 3.0);
    assert_eq!(history(&h), 1);
    type_number(&mut h, "mass", "0");
    assert_eq!(history(&h), 1);
    assert!(h.state().editor.status().is_some_and(|m| m.error && m.text.contains("Mass must be")));
}

#[test]
fn a_locked_axis_stays_locked_and_a_body_without_mass_can_take_it_from_its_shape() {
    let mut h = app(yard("locked-axis.scene.yaml"));
    let target = select(&mut h, "box_left");
    let owner = orr_editor::editor::Owner::Component(BODY.into());
    let locked = Value::Vec3(FPVec3::new(FP::ZERO, fp!(6), FP::ZERO));
    assert!(h.state_mut().editor.set_field(&owner, "inv_inertia", locked));
    settle(&mut h);
    pick(&mut h, "box", "sphere");
    let after = inertia(&mut h, &target);
    assert_eq!((after.x, after.z), (FP::ZERO, FP::ZERO));
    near(FPVec3::splat(after.y), 10.0, 10.0, 10.0);

    assert!(h.state_mut().editor.set_field(&owner, "inv_mass", Value::Fixed(FP::ZERO)));
    assert!(h.state_mut().editor.set_field(&owner, "inv_inertia", Value::Vec3(FPVec3::ZERO)));
    settle(&mut h);
    click(&mut h, "Set mass from shape");
    // A sphere of radius 0.5 at density 1.
    near(FPVec3::splat(inverse_mass(&mut h, &target)), 1.9099, 1.9099, 1.9099);
    near(inertia(&mut h, &target), 19.099, 19.099, 19.099);
}

#[test]
fn a_static_wall_keeps_no_mass_and_shows_no_mass_field() {
    let mut h = app(yard("static-wall.scene.yaml"));
    click(&mut h, "+ Shape");
    click(&mut h, "Wall (static)");
    let wall = h.state().editor.selection().unwrap().clone();
    assert!(h.query_by_label("mass").is_none());
    pick(&mut h, "box", "capsule");
    assert_eq!(kind_of(&mut h, &wall), "capsule");
    assert_eq!((inverse_mass(&mut h, &wall), inertia(&mut h, &wall)), (FP::ZERO, FPVec3::ZERO));
    assert!(h.query_by_label(MISMATCH).is_none());
}

#[test]
fn a_remote_patch_of_the_shape_changes_nothing_else() {
    let mut editor = yard("remote-shape.scene.yaml");
    let target = target_named(&editor, "box_left");
    editor
        .agent_client("shape-agent")
        .unwrap()
        .call("world.patch", json!({"entity": target.param(), "component": COLLIDER, "path": "shape", "value": {"kind": "sphere", "radius": 2}}))
        .unwrap();
    editor.sync();
    assert_eq!(field(&mut editor, &target, BODY, "inv_inertia"), Value::Vec3(FPVec3::splat(fp!(6))));
}

#[test]
fn the_mass_of_a_hull_body_scales_its_inertia() {
    let path = EditorGame::HullYard.default_scene_path();
    let copy = temp_path("hull-mass.scene.yaml");
    std::fs::copy(path, &copy).unwrap();
    let mut editor = open(&copy, EditorGame::HullYard);
    let target = editor
        .rows()
        .iter()
        .map(|row| row.target())
        .collect::<Vec<_>>()
        .into_iter()
        .find(|t| {
            matches!(editor.field_of(t, COLLIDER, "shape"), Ok(Value::Variant(kind, _)) if kind == "hull")
                && editor.field_of(t, BODY, "kind") == Ok(Value::Enum("dynamic".into()))
        })
        .expect("a dynamic hull body");
    // Give it the hull's own values first, then change only the mass.
    let shape = field(&mut editor, &target, COLLIDER, "shape");
    editor.select(Some(target.clone()));
    assert!(editor.set_inertia_from_shape(&target), "{:?}", editor.status());
    let Value::Vec3(before) = field(&mut editor, &target, BODY, "inv_inertia") else { panic!() };
    let Value::Fixed(inv_mass) = field(&mut editor, &target, BODY, "inv_mass") else { panic!() };
    let mass = FP::ONE / inv_mass;
    assert!(editor.set_body_mass(&target, mass * 2), "{:?}", editor.status());
    let Value::Vec3(after) = field(&mut editor, &target, BODY, "inv_inertia") else { panic!() };
    near(after, before.x.to_f64() / 2.0, before.y.to_f64() / 2.0, before.z.to_f64() / 2.0);
    assert_eq!(field(&mut editor, &target, COLLIDER, "shape"), shape);
}

#[test]
fn the_shipped_scenes_show_no_mass_note() {
    let mut checked = 0;
    for game in [EditorGame::Yard3D, EditorGame::ViewYard3D, EditorGame::HullYard] {
        let copy = temp_path("shipped.scene.yaml");
        std::fs::copy(game.default_scene_path(), &copy).unwrap();
        let mut editor = open(&copy, game);
        for target in editor.rows().iter().map(|row| row.target()).collect::<Vec<_>>() {
            let (Ok(body), Ok(collider)) = (editor.field_of(&target, BODY, ""), editor.field_of(&target, COLLIDER, "")) else { continue };
            let components = [(BODY.to_owned(), body), (COLLIDER.to_owned(), collider)];
            if let Some(mass) = editor.body_mass(&components) {
                assert_eq!(mass.state, MassState::Matches, "{}: {components:?}", game.name());
                checked += 1;
            }
        }
    }
    assert!(checked > 10, "{checked}");
}

#[test]
fn the_menu_and_new_bodies_render() {
    let Some((_guard, _gpu)) = gpu() else { return };
    let out = std::env::var_os("ORR_SHOTS").map(std::path::PathBuf::from);
    let mut editor = yard("add-shapes-shot.scene.yaml");
    editor.camera3d = orr_render::OrbitCamera::new([0.0, 1.0, 0.0], 0.7, 0.45, 14.0);
    let mut h = Harness::builder()
        .with_size([1500.0, 1000.0])
        .wgpu()
        .build_eframe(|cc| EditorApp::new(editor, cc.wgpu_render_state.clone()));
    settle(&mut h);
    let save = |h: &mut Harness<'_, EditorApp>, name: &str| {
        let image = h.render().expect("render");
        if let Some(out) = &out {
            image.save(out.join(name)).unwrap();
        }
    };
    click(&mut h, "+ Shape");
    save(&mut h, "add-menu.png");
    click(&mut h, "Floor (static)");
    click(&mut h, "+ Shape");
    click(&mut h, "Wall (static)");
    for label in ["Capsule", "Sphere"] {
        click(&mut h, "+ Shape");
        click(&mut h, label);
        h.state_mut().editor.step(240);
        h.state_mut().editor.sync();
        h.run_steps(3);
        save(&mut h, &format!("add-{}-played.png", label.to_lowercase()));
        h.state_mut().editor.stop();
        settle(&mut h);
    }
    save(&mut h, "add-bodies.png");
    let target = select(&mut h, "box_left");
    assert!(h.state_mut().editor.set_field(&orr_editor::editor::Owner::Component(BODY.into()), "inv_inertia", Value::Vec3(FPVec3::splat(fp!(3)))));
    settle(&mut h);
    assert!(h.query_by_label(MISMATCH).is_some());
    save(&mut h, "add-mismatch.png");
    assert_eq!(kind_of(&mut h, &target), "box");
}

#[cfg(feature = "terrain-physics")]
#[test]
fn new_bodies_render_on_terrain() {
    let Some((_guard, _gpu)) = gpu() else { return };
    let root = tempfile::tempdir().unwrap();
    let mut editor = terrain(root.path());
    editor.camera3d = orr_render::OrbitCamera::new([0.0, 0.5, 0.0], 0.7, 0.55, 14.0);
    let mut h = Harness::builder()
        .with_size([1500.0, 1000.0])
        .wgpu()
        .build_eframe(|cc| EditorApp::new(editor, cc.wgpu_render_state.clone()));
    settle(&mut h);
    for label in ["Wall (static)", "Box", "Capsule"] {
        click(&mut h, "+ Shape");
        click(&mut h, label);
    }
    h.state_mut().editor.step(240);
    h.state_mut().editor.sync();
    h.run_steps(3);
    let image = h.render().expect("render");
    if let Some(out) = std::env::var_os("ORR_SHOTS") {
        image.save(std::path::Path::new(&out).join("add-terrain-played.png")).unwrap();
    }
}
