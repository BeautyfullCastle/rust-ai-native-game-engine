//! Move, rotate and scale handles of the 3D viewport, driven by pointer and keys against the real
//! local host. Headless egui: the handles are found with the same geometry the viewport paints.
#![allow(clippy::disallowed_types)]
#![allow(clippy::float_arithmetic)] // Pointer coordinates are view-only.

mod common;

use common::{scene_text, target_named, temp_path};
use egui::{Event, Key, Modifiers, PointerButton, Pos2};
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::Harness;
use orr_editor::game::EditorGame;
use orr_editor::viewport3d::gizmo::{self, Part, Pose, Shape, Tool, View};
use orr_editor::{Editor, EditorApp, Target};
use orr_fp::{FPVec3, FP};
use orr_reflect::Value;
use orr_remote::yard3d::yard3d_doc_from_yaml;

const FIXTURE: &str = include_str!("../../../scenes/yard3d_authoring.scene.yaml");

fn settle(h: &mut Harness<'_, EditorApp>) {
    for _ in 0..3 {
        h.state_mut().editor.sync();
        h.run_steps(2);
    }
    // A commit's reply marks the caches old again: read once more after it.
    // While a button is down the gesture stays open, so the wait is bounded.
    for _ in 0..3 {
        if h.state().editor.in_gesture() {
            h.state_mut().editor.sync();
        }
    }
    h.state_mut().editor.sync();
    h.run_steps(2);
}

fn harness_on(name: &str, scene: &str) -> Harness<'static, EditorApp> {
    let path = temp_path(name);
    std::fs::write(&path, scene).unwrap();
    let mut editor = Editor::open_game(&path, EditorGame::Yard3D).expect("real Yard3D editor");
    editor.sync();
    let mut h = Harness::builder().with_size([1500.0, 1000.0]).build_eframe(move |_| EditorApp::new(editor, None));
    h.state_mut().editor.camera3d = orr_render::OrbitCamera::new([-2.0, 1.0, 0.0], 0.6, 0.5, 9.0);
    settle(&mut h);
    h
}

fn selected(name: &str) -> (Harness<'static, EditorApp>, Target) {
    let mut h = harness_on(name, FIXTURE);
    let target = select(&mut h, "box_left");
    (h, target)
}

fn select(h: &mut Harness<'_, EditorApp>, name: &str) -> Target {
    let target = target_named(&h.state().editor, name);
    h.state_mut().editor.select(Some(target.clone()));
    settle(h);
    target
}

fn pose(h: &mut Harness<'_, EditorApp>) -> Pose {
    Pose::read(&h.state().editor.inspect().expect("a selected entity").components).expect("a placed entity")
}

fn document(h: &mut Harness<'_, EditorApp>) -> Vec<u8> {
    yard3d_doc_from_yaml(&scene_text(&mut h.state_mut().editor)).unwrap().frame().to_bytes()
}

fn undo_steps(h: &Harness<'_, EditorApp>) -> usize {
    h.state().editor.history().entries.len()
}

/// A screen point on the handle `part` of the current tool.
fn handle(h: &mut Harness<'_, EditorApp>, part: Part) -> Pos2 {
    let pose = pose(h);
    let app = h.state();
    let tool = app.gizmo_tool();
    let camera = app.editor.camera3d.camera();
    let view = View { camera: &camera, rect: app.ui.viewport_rect.unwrap(), ppp: 1.0 };
    let handles = gizmo::handles(&view, tool, pose.origin(), pose.axes(tool), pose.scales_per_axis());
    let found = handles.iter().find(|h| h.part == part).unwrap_or_else(|| panic!("no handle {part:?}"));
    let candidates: Vec<Pos2> = match &found.shape {
        Shape::Arrow(a, b) | Shape::Stick(a, b) => vec![*a + (*b - *a) * 0.85],
        Shape::Box(c) => vec![*c],
        Shape::Quad(q) => vec![q[0] + (q[2] - q[0]) * 0.5],
        Shape::Ring(points) => points.clone(),
    };
    candidates.into_iter().find(|at| gizmo::hit(&handles, *at) == Some(part)).expect("a reachable point")
}

fn button(h: &mut Harness<'_, EditorApp>, at: Pos2, pressed: bool, modifiers: Modifiers) {
    h.event(Event::ModifiersChanged(modifiers));
    h.event(Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers });
    h.step();
}

fn press_and_move(h: &mut Harness<'_, EditorApp>, from: Pos2, to: Pos2, modifiers: Modifiers) {
    h.event(Event::ModifiersChanged(modifiers));
    h.event(Event::PointerMoved(from));
    h.step();
    button(h, from, true, modifiers);
    h.event(Event::PointerMoved(from + (to - from) * 0.5));
    h.step();
    h.event(Event::PointerMoved(to));
    h.step();
    settle(h);
}

fn drag(h: &mut Harness<'_, EditorApp>, from: Pos2, to: Pos2, modifiers: Modifiers) {
    press_and_move(h, from, to, modifiers);
    button(h, to, false, modifiers);
    h.event(Event::ModifiersChanged(Modifiers::NONE));
    settle(h);
}

fn key(h: &mut Harness<'_, EditorApp>, key: Key) {
    h.key_press(key);
    h.run_steps(2);
}

/// Screen direction that moves along the world X axis.
fn along_x(h: &mut Harness<'_, EditorApp>) -> egui::Vec2 {
    let at = handle(h, Part::Axis(0));
    let pose = pose(h);
    let app = h.state();
    let camera = app.editor.camera3d.camera();
    let view = View { camera: &camera, rect: app.ui.viewport_rect.unwrap(), ppp: 1.0 };
    (at - view.project(pose.origin()).unwrap()).normalized()
}

#[test]
fn move_changes_one_axis_as_one_undo_step() {
    let (mut h, target) = selected("gizmo-move.scene.yaml");
    let before = document(&mut h);
    let start = pose(&mut h);
    let from = handle(&mut h, Part::Axis(0));
    let to = from + along_x(&mut h) * 70.0;
    drag(&mut h, from, to, Modifiers::NONE);
    let moved = pose(&mut h);
    assert!(moved.pos.x > start.pos.x, "{moved:?}");
    assert_eq!((moved.pos.y, moved.pos.z, moved.rot, moved.size), (start.pos.y, start.pos.z, start.rot, start.size));
    assert_eq!(undo_steps(&h), 1);
    assert_eq!(h.state().editor.selection(), Some(&target), "the drag does not reselect");
    assert!(h.state_mut().editor.undo());
    settle(&mut h);
    assert_eq!(document(&mut h), before);
}

#[test]
fn ctrl_snaps_a_move_to_half_units_and_a_turn_to_fifteen_degrees() {
    let (mut h, _) = selected("gizmo-snap.scene.yaml");
    let start = pose(&mut h);
    let from = handle(&mut h, Part::Axis(0));
    let to = from + along_x(&mut h) * 70.0;
    drag(&mut h, from, to, Modifiers::CTRL);
    let by = (pose(&mut h).pos.x - start.pos.x).to_f64();
    assert!(by > 0.0 && by % 0.5 == 0.0, "{by}");
    key(&mut h, Key::E);
    let from = handle(&mut h, Part::Ring(1));
    drag(&mut h, from, from + egui::vec2(60.0, 10.0), Modifiers::CTRL);
    let orr_editor::viewport3d::gizmo::Orientation::Quat(q) = pose(&mut h).rot else { panic!() };
    let degrees = 2.0 * q.y.to_f64().atan2(q.w.to_f64()).to_degrees();
    assert!(degrees.abs() > 1.0 && (degrees / 15.0 - (degrees / 15.0).round()).abs() < 0.01, "{degrees}");
}

#[test]
fn rotate_and_scale_each_change_only_their_field() {
    let (mut h, _) = selected("gizmo-rotate-scale.scene.yaml");
    let start = pose(&mut h);
    key(&mut h, Key::E);
    assert_eq!(h.state().gizmo_tool(), Tool::Rotate);
    let from = handle(&mut h, Part::Ring(1));
    drag(&mut h, from, from + egui::vec2(50.0, 15.0), Modifiers::NONE);
    let turned = pose(&mut h);
    assert_ne!(turned.rot, start.rot);
    assert_eq!((turned.pos, turned.size), (start.pos, start.size));
    let orr_editor::viewport3d::gizmo::Orientation::Quat(q) = turned.rot else { panic!() };
    assert_eq!((q.x, q.z), (FP::ZERO, FP::ZERO), "the Y ring turns around world Y only");
    assert!((q.length_sq().to_f64() - 1.0).abs() < 0.001);
    assert_eq!(undo_steps(&h), 1);

    key(&mut h, Key::R);
    let from = handle(&mut h, Part::ScaleAxis(1));
    drag(&mut h, from, from + egui::vec2(0.0, -40.0), Modifiers::NONE);
    let scaled = pose(&mut h);
    let (Some(gizmo::Size::Box(was)), Some(gizmo::Size::Box(now))) = (turned.size, scaled.size) else { panic!() };
    assert!(now.y > was.y);
    assert_eq!((now.x, now.z, scaled.pos, scaled.rot), (was.x, was.z, turned.pos, turned.rot));
    let from = handle(&mut h, Part::ScaleAll);
    drag(&mut h, from, from + egui::vec2(40.0, 0.0), Modifiers::NONE);
    let Some(gizmo::Size::Box(all)) = pose(&mut h).size else { panic!() };
    assert!(all.x > now.x && all.y > now.y && all.z > now.z);
    assert_eq!(undo_steps(&h), 3);
}

#[test]
fn scaling_a_dynamic_body_updates_its_inertia_in_the_same_step() {
    let (mut h, target) = selected("gizmo-scale-mass.scene.yaml");
    let before = document(&mut h);
    let mass = |h: &mut Harness<'_, EditorApp>| {
        let editor = &mut h.state_mut().editor;
        let body = "orr_physics3d::Body";
        (common::field(editor, &target, body, "inv_mass"), common::field(editor, &target, body, "inv_inertia"))
    };
    key(&mut h, Key::R);
    let from = handle(&mut h, Part::ScaleAll);
    drag(&mut h, from, from + egui::vec2(60.0, 0.0), Modifiers::NONE);
    let Some(gizmo::Size::Box(half)) = pose(&mut h).size else { panic!() };
    assert!(half.x.to_f64() > 0.55, "{half:?}");
    let (inv_mass, Value::Vec3(inertia)) = mass(&mut h) else { panic!() };
    // A unit mass cube of half extent a has inertia 2 a^2 / 3.
    let expected = 1.5 / (half.x.to_f64() * half.x.to_f64());
    assert_eq!(inv_mass, Value::Fixed(FP::ONE));
    assert!((inertia.x.to_f64() - expected).abs() < expected * 0.02, "{inertia:?} {expected}");
    assert_eq!(undo_steps(&h), 1);
    assert!(h.state_mut().editor.undo());
    settle(&mut h);
    assert_eq!(document(&mut h), before);
}

#[test]
fn escape_focus_loss_and_a_lost_selection_restore_the_exact_bytes() {
    let (mut h, target) = selected("gizmo-cancel.scene.yaml");
    let before = document(&mut h);
    let text = scene_text(&mut h.state_mut().editor);
    for cancel in 0..3 {
        select(&mut h, "box_left");
        let from = handle(&mut h, Part::Axis(0));
        let to = from + along_x(&mut h) * 70.0;
        let start = pose(&mut h);
        press_and_move(&mut h, from, to, Modifiers::NONE);
        assert_ne!(pose(&mut h), start, "the host has the dragged value before the release");
        match cancel {
            0 => h.key_press(Key::Escape),
            1 => h.input_mut().focused = false,
            _ => h.state_mut().editor.select(None),
        }
        h.run_steps(2);
        settle(&mut h);
        h.input_mut().focused = true;
        h.event(Event::PointerMoved(to + egui::vec2(30.0, 0.0)));
        h.step();
        button(&mut h, to, false, Modifiers::NONE);
        settle(&mut h);
        assert_eq!(document(&mut h), before, "cancel {cancel}");
        assert_eq!(scene_text(&mut h.state_mut().editor), text);
        assert_eq!(undo_steps(&h), 0);
        assert!(!h.state().editor.in_gesture());
        if cancel < 2 {
            assert_eq!(h.state().editor.selection(), Some(&target), "the cancelled press does not pick");
        }
    }
}

#[test]
fn a_drag_back_to_the_start_and_a_plain_click_leave_no_undo_step() {
    let (mut h, target) = selected("gizmo-return.scene.yaml");
    let before = document(&mut h);
    let from = handle(&mut h, Part::Axis(0));
    let to = from + along_x(&mut h) * 70.0;
    press_and_move(&mut h, from, to, Modifiers::NONE);
    h.event(Event::PointerMoved(from));
    h.step();
    button(&mut h, from, false, Modifiers::NONE);
    settle(&mut h);
    drag(&mut h, from, from, Modifiers::NONE);
    assert_eq!(document(&mut h), before);
    assert_eq!(undo_steps(&h), 0);
    assert_eq!(h.state().editor.selection(), Some(&target));
}

#[test]
fn keys_are_ignored_in_a_text_field_with_a_modifier_and_in_play() {
    let (mut h, _) = selected("gizmo-keys.scene.yaml");
    assert_eq!(h.state().gizmo_tool(), Tool::Move);
    key(&mut h, Key::Q);
    assert_eq!(h.state().gizmo_tool(), Tool::None);
    key(&mut h, Key::R);
    assert_eq!(h.state().gizmo_tool(), Tool::Scale);
    key(&mut h, Key::W);
    assert_eq!(h.state().gizmo_tool(), Tool::Move);
    h.key_press_modifiers(Modifiers::CTRL, Key::E);
    h.run_steps(2);
    assert_eq!(h.state().gizmo_tool(), Tool::Move);
    h.get_by_label("Exact 3D transform").scroll_to_me();
    h.run_steps(30);
    h.get_by_label("Exact 3D transform").click();
    settle(&mut h);
    h.get_by_label("Position X").focus();
    h.run_steps(2);
    key(&mut h, Key::E);
    assert_eq!(h.state().gizmo_tool(), Tool::Move);
    h.key_press(Key::Enter);
    h.run_steps(2);

    assert!(h.state_mut().editor.start_play());
    settle(&mut h);
    key(&mut h, Key::E);
    assert_eq!(h.state().gizmo_tool(), Tool::Move);
    assert!(h.get_by_label("Rotate tool").accesskit_node().is_disabled());
    let before = h.state().editor.checksum();
    let pose = Pose::read(&h.state().editor.inspect().unwrap().components).unwrap();
    let camera = h.state().editor.camera3d.camera();
    let view = View { camera: &camera, rect: h.state().ui.viewport_rect.unwrap(), ppp: 1.0 };
    let tip = view.project([pose.origin()[0] + view.world_length(pose.origin(), 68.0).unwrap(), pose.origin()[1], pose.origin()[2]]).unwrap();
    drag(&mut h, tip, tip + egui::vec2(60.0, 0.0), Modifiers::NONE);
    assert_eq!(h.state().editor.checksum(), before, "no handles in Play");
}

#[test]
fn a_tool_without_a_field_is_disabled_and_has_no_handles() {
    // box_right loses its collider: it has a position and a rotation, and no size.
    let at = FIXTURE.rfind("    orr_physics3d::Collider:").unwrap();
    let mut h = harness_on("gizmo-no-collider.scene.yaml", &FIXTURE[..at]);
    select(&mut h, "box_right");
    assert!(h.get_by_label("Scale tool").accesskit_node().is_disabled());
    assert!(!h.get_by_label("Move tool").accesskit_node().is_disabled());
    key(&mut h, Key::R);
    let pose = pose(&mut h);
    assert!(!pose.supports(Tool::Scale) && pose.size.is_none());
    let before = document(&mut h);
    let camera = h.state().editor.camera3d.camera();
    let view = View { camera: &camera, rect: h.state().ui.viewport_rect.unwrap(), ppp: 1.0 };
    let center = view.project(pose.origin()).unwrap();
    drag(&mut h, center, center + egui::vec2(40.0, -40.0), Modifiers::NONE);
    assert_eq!(document(&mut h), before);
}

#[test]
fn an_entity_without_a_body_moves_through_its_transform() {
    let mut h = harness_on("gizmo-light.scene.yaml", FIXTURE);
    assert!(h.state_mut().editor.spawn_light(FPVec3::new(FP::from_int(-2), FP::from_int(2), FP::ZERO)));
    settle(&mut h);
    let start = pose(&mut h);
    assert!(!start.body);
    let from = handle(&mut h, Part::Axis(0));
    let to = from + along_x(&mut h) * 60.0;
    drag(&mut h, from, to, Modifiers::NONE);
    let moved = pose(&mut h);
    assert!(moved.pos.x > start.pos.x);
    assert_eq!((moved.pos.y, moved.pos.z, moved.rot, moved.size), (start.pos.y, start.pos.z, start.rot, start.size));
    assert_eq!(undo_steps(&h), 2, "the spawn and the move");

    key(&mut h, Key::E);
    let from = handle(&mut h, Part::Ring(1));
    drag(&mut h, from, from + egui::vec2(50.0, 10.0), Modifiers::CTRL);
    let turned = pose(&mut h);
    let (gizmo::Orientation::Degrees(was), gizmo::Orientation::Degrees(now)) = (moved.rot, turned.rot) else { panic!() };
    assert_eq!((now.x, now.z), (was.x, was.z));
    assert!(now.y != was.y && now.y.to_f64() % 15.0 == 0.0, "{now:?}");

    key(&mut h, Key::R);
    let from = handle(&mut h, Part::ScaleAxis(1));
    drag(&mut h, from, from + egui::vec2(0.0, -40.0), Modifiers::CTRL);
    let Value::Vec3(scale) = h.state_mut().editor.read_field(&orr_editor::editor::Owner::Component(orr_gfx::names::TRANSFORM.into()), "scale").unwrap() else { panic!() };
    assert!(scale.y > FP::ONE, "{scale:?}");
    assert_eq!((scale.x, scale.z), (FP::ONE, FP::ONE));
}
