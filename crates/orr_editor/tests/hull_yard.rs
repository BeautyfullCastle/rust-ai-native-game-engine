//! `HullYard` in the editor: hull colliders are chosen by name, over the panel and over ERP,
//! and the viewport draws them with their own faces. Pixel tests skip without a GPU.
#![allow(clippy::disallowed_types, clippy::float_arithmetic)]

mod common;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use common::{doc_checksum, field, gpu, target_named, temp_path};
use egui::accesskit::Role;
use egui_kittest::{kittest::Queryable, Harness};
use orr_editor::game::EditorGame;
use orr_editor::{Editor, EditorApp, Target};
use orr_fp::{FPVec3, FP};
use orr_reflect::Value;
use orr_sample::hull_yard_game::hulls;
use serde_json::{json, Value as J};

const BODY: &str = "orr_physics3d::Body";
const COLLIDER: &str = "orr_physics3d::Collider";
const ROCK: u32 = 1;

fn scene(name: &str, shape: &str) -> PathBuf {
    let path = temp_path(name);
    let text = format!(
        "schema: orr.scene/1\nentities:\n  e_00000001:\n    name: subject\n    {BODY}: {{ pos: [0, 0, 0], rot: {{ kind: unit, x: 0, y: 0, z: 0, w: 1 }}, vel: [0, 0, 0], omega: [0, 0, 0], inv_mass: 1, inv_inertia: [6, 6, 6], linear_damping: 0, angular_damping: 0, kind: static }}\n    {COLLIDER}: {{ shape: {shape}, restitution: 0, friction: 0.5, layer: 1, mask: 4294967295 }}\n"
    );
    std::fs::write(&path, text).unwrap();
    path
}

fn open(path: &std::path::Path) -> Editor {
    let mut editor = Editor::open_game(path, EditorGame::HullYard).expect("HullYard editor");
    editor.sync();
    editor
}

fn hull(name: &str) -> Value {
    Value::Variant("hull".into(), vec![("hull".into(), Value::Enum(name.into()))])
}

fn mass_of(editor: &mut Editor, target: &Target) -> (Value, Value) {
    (field(editor, target, BODY, "inv_mass"), field(editor, target, BODY, "inv_inertia"))
}

fn hull_mass(index: u32) -> (Value, Value) {
    let body = hulls().body(FPVec3::ZERO, index, FP::ONE).unwrap();
    (Value::Fixed(body.inv_mass), Value::Vec3(body.inv_inertia))
}

#[test]
fn the_default_scene_opens_with_hull_bodies() {
    let editor = open(&EditorGame::HullYard.default_scene_path());
    let hull_items = editor
        .yard_frame()
        .items
        .iter()
        .filter(|item| matches!(item.style.shape, orr_view::Shape3::Hull { .. }))
        .count();
    assert_eq!(hull_items, 15);
}

#[test]
fn only_a_game_with_hulls_offers_them_in_its_schema() {
    let schema = |game: EditorGame| game.types().legacy_json_schema();
    assert!(schema(EditorGame::HullYard).contains("\"wedge\""));
    for game in [EditorGame::Yard3D, EditorGame::ViewYard3D] {
        let text = schema(game);
        assert!(!text.contains("wedge") && !text.contains("convex hull"), "{}", game.name());
        assert!(!text.contains("\"sensor\""), "{}", game.name());
    }
}

#[test]
fn choosing_a_hull_in_the_inspector_changes_the_collider_and_survives_undo_save_and_reopen() {
    let path = scene("hull-ui.scene.yaml", "{ kind: box, half_extents: [1, 1, 1] }");
    let mut editor = open(&path);
    assert!(editor.select_named("subject"));
    let subject = target_named(&editor, "subject");
    let before = (field(&mut editor, &subject, COLLIDER, "shape"), mass_of(&mut editor, &subject));
    let mut harness = Harness::builder()
        .with_size([1400.0, 1600.0])
        .build_eframe(move |_| EditorApp::new(editor, None));
    settle(&mut harness);

    pick(&mut harness, "box", "hull");
    assert_eq!(field(&mut harness.state_mut().editor, &subject, COLLIDER, "shape"), hull("wedge"));
    pick(&mut harness, "wedge", "rock");
    let editor = &mut harness.state_mut().editor;
    assert_eq!(field(editor, &subject, COLLIDER, "shape"), hull("rock"));
    assert_eq!(mass_of(editor, &subject), hull_mass(ROCK));
    let chosen = editor.yard_frame().items[0].style.shape;
    let half = hulls().shape(ROCK).unwrap().half;
    assert_eq!(chosen, orr_view::Shape3::Hull { hull: ROCK, half: orr_view::fp_to_vec3(half).to_array() });

    // One choice is one history entry, shape and mass together.
    assert!(editor.undo() && editor.undo());
    editor.sync();
    assert_eq!((field(editor, &subject, COLLIDER, "shape"), mass_of(editor, &subject)), before);
    assert!(editor.redo() && editor.redo());
    editor.sync();
    assert_eq!(field(editor, &subject, COLLIDER, "shape"), hull("rock"));
    assert_eq!(mass_of(editor, &subject), hull_mass(ROCK));

    assert!(editor.save(), "{:?}", editor.status());
    let saved = doc_checksum(editor);
    assert!(std::fs::read_to_string(&path).unwrap().contains("hull: rock"));
    let mut reopened = open(&path);
    assert_eq!(field(&mut reopened, &subject, COLLIDER, "shape"), hull("rock"));
    assert_eq!(mass_of(&mut reopened, &subject), hull_mass(ROCK));
    assert_eq!(doc_checksum(&mut reopened), saved);

    settle(&mut harness);
    pick(&mut harness, "hull", "sphere");
    let editor = &mut harness.state_mut().editor;
    let Value::Variant(kind, _) = field(editor, &subject, COLLIDER, "shape") else { panic!("a shape") };
    assert_eq!(kind, "sphere");
    assert_ne!(mass_of(editor, &subject), hull_mass(ROCK));
}

fn settle(harness: &mut Harness<'_, EditorApp>) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        harness.state_mut().editor.sync();
        harness.run_steps(2);
        if harness.state().editor.yard_rows_coherent() {
            return;
        }
        assert!(Instant::now() < deadline, "no coherent frame");
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Opens the inspector combo box that shows `current` and picks `next`.
fn pick(harness: &mut Harness<'_, EditorApp>, current: &str, next: &str) {
    harness
        .get_all_by_role(Role::ComboBox)
        .find(|node| node.value().as_deref() == Some(current))
        .unwrap_or_else(|| panic!("no combo box showing {current}"))
        .click();
    harness.run_steps(2);
    harness.get_by_label(next).click();
    settle(harness);
}

#[test]
fn erp_edits_set_the_mass_and_refuse_a_hull_outside_the_set() {
    let mut editor = open(&scene("hull-erp.scene.yaml", "{ kind: box, half_extents: [1, 1, 1] }"));
    let subject = target_named(&editor, "subject");
    let entity = subject.param();
    let patch = |editor: &mut Editor, path: &str, value: J| {
        editor
            .agent_client("hull-agent")
            .unwrap()
            .call("world.patch", json!({"entity": entity, "component": COLLIDER, "path": path, "value": value}))
    };
    patch(&mut editor, "shape", json!({"kind": "hull", "hull": "rock"})).unwrap();
    editor.sync();
    assert_eq!(mass_of(&mut editor, &subject), hull_mass(ROCK));

    let before = doc_checksum(&mut editor);
    for (path, value) in [
        ("shape.hull", json!("boulder")),
        ("shape.hull", json!(7)),
        ("shape", json!({"kind": "hull", "hull": "boulder"})),
    ] {
        let error = patch(&mut editor, path, value.clone()).expect_err("refused").to_string();
        assert!(error.contains("wedge") || error.contains("expected"), "{path} {value}: {error}");
    }
    editor.sync();
    assert_eq!(doc_checksum(&mut editor), before);
}

/// Pixels of the viewport that change when the subject is deleted.
fn covered(name: &str, shape: &str) -> usize {
    let mut editor = open(&scene(name, shape));
    editor.camera3d = orr_render::OrbitCamera::new([0.0, 0.0, 0.0], 0.6, 0.5, 6.0);
    let mut harness = Harness::builder()
        .with_size([1000.0, 800.0])
        .wgpu()
        .build_eframe(|cc| EditorApp::new(editor, cc.wgpu_render_state.clone()));
    settle(&mut harness);
    let read = |harness: &Harness<'_, EditorApp>| harness.state().viewport3d_gpu().expect("viewport").gpu().read_rgba8();
    let shown = read(&harness);
    let editor = &mut harness.state_mut().editor;
    assert!(editor.select_named("subject"));
    assert!(editor.delete_selected());
    settle(&mut harness);
    let empty = read(&harness);
    assert_eq!(shown.len(), empty.len());
    shown.as_chunks::<4>().0.iter().zip(empty.as_chunks::<4>().0).filter(|(a, b)| a != b).count()
}

#[test]
fn the_viewport_draws_a_hull_with_its_own_faces() {
    let Some((_guard, _gpu)) = gpu() else { return };
    let half = hulls().shape(0).unwrap().half;
    let decimal = orr_reflect::decimal::fp_to_decimal;
    let wedge = covered("hull-pixels.scene.yaml", "{ kind: hull, hull: wedge }");
    let block = covered(
        "hull-block.scene.yaml",
        &format!("{{ kind: box, half_extents: [{}, {}, {}] }}", decimal(half.x), decimal(half.y), decimal(half.z)),
    );
    eprintln!("wedge covers {wedge} pixels, its bounding box {block}");
    assert!(wedge > 1000, "the wedge is drawn: {wedge}");
    assert!(wedge * 10 < block * 9, "the wedge has its own faces, not its bounding box: {wedge} of {block}");
}

#[test]
fn the_sensor_flag_is_set_over_erp_and_in_the_inspector() {
    let path = scene("sensor.scene.yaml", "{ kind: box, half_extents: [1, 1, 1] }");
    let mut editor = open(&path);
    let subject = target_named(&editor, "subject");
    let entity = subject.param();
    editor
        .agent_client("sensor-agent")
        .unwrap()
        .call("world.patch", json!({"entity": entity, "component": COLLIDER, "path": "sensor", "value": true}))
        .unwrap();
    editor.sync();
    assert_eq!(field(&mut editor, &subject, COLLIDER, "sensor"), Value::Bool(true));
    assert!(editor.yard_frame().items.iter().all(|item| orr_sample::yard3d_view::is_sensor_style(&item.style)));
    assert!(editor.undo());
    editor.sync();
    assert_eq!(field(&mut editor, &subject, COLLIDER, "sensor"), Value::Bool(false));

    assert!(editor.select_named("subject"));
    let mut harness = Harness::builder().with_size([1400.0, 1600.0]).build_eframe(move |_| EditorApp::new(editor, None));
    settle(&mut harness);
    // The inspector checkbox has no label of its own: take the one on the row named "sensor".
    let row = harness.get_by_label("sensor").rect().center().y;
    harness
        .get_all_by_role(Role::CheckBox)
        .find(|node| (node.rect().center().y - row).abs() < 8.0)
        .expect("a checkbox on the sensor row")
        .click();
    settle(&mut harness);
    let editor = &mut harness.state_mut().editor;
    assert_eq!(field(editor, &subject, COLLIDER, "sensor"), Value::Bool(true));
    assert!(editor.save(), "{:?}", editor.status());
    let mut reopened = open(&path);
    assert_eq!(field(&mut reopened, &subject, COLLIDER, "sensor"), Value::Bool(true));
}

#[test]
fn a_click_goes_through_a_sensor_to_the_solid_it_holds() {
    let path = scene("sensor-pick.scene.yaml", "{ kind: sphere, radius: 0.5 }");
    let mut text = std::fs::read_to_string(&path).unwrap();
    text.push_str(&format!(
        "  e_00000002:\n    name: zone\n    {BODY}: {{ pos: [0, 0, 0], rot: {{ kind: unit, x: 0, y: 0, z: 0, w: 1 }}, vel: [0, 0, 0], omega: [0, 0, 0], inv_mass: 0, inv_inertia: [0, 0, 0], linear_damping: 0, angular_damping: 0, kind: static }}\n    {COLLIDER}: {{ shape: {{ kind: box, half_extents: [2, 2, 2] }}, restitution: 0, friction: 0.5, layer: 1, mask: 4294967295, sensor: true }}\n"
    ));
    std::fs::write(&path, text).unwrap();
    let mut editor = open(&path);
    editor.camera3d = orr_render::OrbitCamera::new([0.0, 0.0, 0.0], 0.6, 0.5, 12.0);
    let (subject, zone) = (target_named(&editor, "subject"), target_named(&editor, "zone"));
    assert_eq!(editor.pick3d([400.0, 300.0], (800, 600)), Some(subject));
    // Off the sphere but still on the zone.
    assert_eq!(editor.pick3d([400.0, 240.0], (800, 600)), Some(zone));
}
