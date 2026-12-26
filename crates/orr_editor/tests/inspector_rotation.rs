//! The quaternion row of the Inspector (Euler degrees), driven by real egui events.
#![allow(clippy::disallowed_types, clippy::float_arithmetic)]

use egui::{accesskit::Role, Id, Key, Modifiers, Pos2};
use egui_kittest::{kittest::Queryable, Harness};
use orr_editor::game::EditorGame;
use orr_editor::inspector::{show_component, InspEvent};
use orr_editor::{Editor, EditorApp, Target};
use orr_fp::{FPQuat, FPVec3, FP};
use orr_reflect::{FieldDesc, TypeDesc, Value};

const YARD: &str = include_str!("../../../scenes/yard3d_authoring.scene.yaml");
const BODY: &str = "orr_physics3d::Body";

type App = Harness<'static, EditorApp>;

fn quat(value: &Value) -> [i64; 4] {
    let Value::Variant(kind, parts) = value else { panic!("not a quaternion: {value:?}") };
    assert_eq!(kind, "unit");
    std::array::from_fn(|i| match parts[i].1 {
        Value::Fixed(v) => v.raw(),
        _ => panic!("not fixed"),
    })
}

fn unit(parts: [FP; 4]) -> Value {
    Value::Variant("unit".into(), ["x", "y", "z", "w"].into_iter().zip(parts).map(|(n, v)| (n.into(), Value::Fixed(v))).collect())
}

/// Stored raw values of a rotation of `degrees` about one axis, within the rounding of fixed point.
fn assert_about(stored: [i64; 4], axis: usize, degrees: f64) {
    let half = degrees.to_radians() * 0.5;
    let mut want = [0.0, 0.0, 0.0, half.cos()];
    want[axis] = half.sin();
    for (have, want) in stored.iter().zip(want) {
        assert!((*have as f64 - want * 65536.0).abs() <= 3.0, "{stored:?} is not {degrees} about axis {axis}");
    }
}

/// The widgets on the line of `label`, left to right: the three number fields or their handles.
fn on_line<S>(h: &Harness<'_, S>, label: &str, handles: bool) -> Vec<(Pos2, String)> {
    let name = h.get_by_label(label).rect();
    let mut found: Vec<(Pos2, String)> = if handles {
        h.query_all_by_label("\u{2194}").map(|n| (n.rect().center(), String::new())).collect()
    } else {
        h.query_all_by_role(Role::TextInput).map(|n| (n.rect().center(), n.value().unwrap_or_default())).collect()
    };
    found.retain(|(at, _)| (at.y - name.center().y).abs() < 6.0 && at.x > name.center().x);
    found.sort_by(|a, b| a.0.x.total_cmp(&b.0.x));
    found
}

fn shown<S>(h: &Harness<'_, S>, label: &str) -> [String; 3] {
    let fields = on_line(h, label, false);
    assert_eq!(fields.len(), 3, "three fields on one line: {fields:?}");
    std::array::from_fn(|i| fields[i].1.clone())
}

fn type_axis<S>(h: &mut Harness<'_, S>, label: &str, axis: usize, text: &str) {
    let at = on_line(h, label, false)[axis].0;
    h.hover_at(at);
    h.drag_at(at);
    h.drop_at(at);
    h.run_steps(2);
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.run_steps(1);
    h.event(egui::Event::Text(text.into()));
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(3);
}

fn settle(h: &mut App) {
    for _ in 0..3 {
        h.state_mut().editor.sync();
        h.run_steps(2);
    }
}

fn app() -> (tempfile::TempDir, App, Target) {
    let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let path = root.path().join("level.scene.yaml");
    std::fs::write(&path, YARD).unwrap();
    let mut editor = Editor::open_game(&path, EditorGame::Yard3D).unwrap();
    assert!(editor.select_named("box_left"));
    let target = editor.selection().unwrap().clone();
    let mut h = Harness::builder().with_size([1500.0, 1200.0]).build_eframe(move |_| EditorApp::new(editor, None));
    settle(&mut h);
    (root, h, target)
}

fn stored(h: &mut App, target: &Target) -> [i64; 4] {
    quat(&h.state_mut().editor.field_of(target, BODY, "rot").unwrap())
}

fn entries(h: &App) -> usize {
    h.state().editor.history().entries.iter().filter(|e| !e.undone).count()
}

fn enter(h: &mut App, axis: usize, text: &str) {
    type_axis(h, "rot", axis, text);
    settle(h);
}

#[test]
fn a_typed_angle_stays_as_typed_and_is_one_undo_step() {
    let (_root, mut h, target) = app();
    assert_eq!(shown(&h, "rot"), ["0", "0", "0"]);
    let identity = stored(&mut h, &target);
    enter(&mut h, 1, "90");
    assert_eq!(shown(&h, "rot"), ["0", "90", "0"]);
    let turned = stored(&mut h, &target);
    assert_about(turned, 1, 90.0);
    assert_eq!(entries(&h), 1);

    assert!(h.state_mut().editor.undo());
    settle(&mut h);
    assert_eq!(stored(&mut h, &target), identity);
    assert_eq!(shown(&h, "rot"), ["0", "0", "0"]);
    assert!(h.state_mut().editor.redo());
    settle(&mut h);
    assert_eq!(stored(&mut h, &target), turned);
    assert_eq!(shown(&h, "rot"), ["0", "90", "0"]);

    // Outside -180..180 the number stays as typed and the equal rotation is stored.
    for (text, degrees) in [("370", 10.0), ("-90", -90.0)] {
        enter(&mut h, 1, text);
        assert_eq!(shown(&h, "rot"), ["0", text, "0"]);
        assert_about(stored(&mut h, &target), 1, degrees);
    }

    let before = (stored(&mut h, &target), entries(&h));
    enter(&mut h, 0, "north");
    assert_eq!((stored(&mut h, &target), entries(&h)), before);
    assert!(h.state().editor.log().iter().any(|m| m.error && m.text.contains("rot.x")));
    enter(&mut h, 0, "400000");
    assert_eq!((stored(&mut h, &target), entries(&h)), before);
    assert!(h.state().editor.log().iter().any(|m| m.error && m.text.contains("360000")));
}

#[test]
fn editing_one_axis_at_gimbal_lock_keeps_the_other_two() {
    let (_root, mut h, _) = app();
    enter(&mut h, 0, "90");
    enter(&mut h, 1, "30");
    enter(&mut h, 2, "20");
    assert_eq!(shown(&h, "rot"), ["90", "30", "20"]);
    enter(&mut h, 0, "-90");
    assert_eq!(shown(&h, "rot"), ["-90", "30", "20"]);
    assert_eq!(entries(&h), 4);
}

#[test]
fn a_change_from_outside_is_read_again() {
    let (_root, mut h, target) = app();
    enter(&mut h, 1, "370");
    // As the rotate tool or an agent writes it: a quaternion, 90 degrees about x.
    let half: FP = "0.70711".parse().unwrap();
    assert!(h.state_mut().editor.set_entity_field(&target, BODY, "rot", unit([half, FP::ZERO, FP::ZERO, half])));
    settle(&mut h);
    assert_eq!(shown(&h, "rot"), ["90", "0", "0"]);
    let q = FPQuat::from_axis_angle(FPVec3::Z, FP::HALF_PI);
    assert!(h.state_mut().editor.set_entity_field(&target, BODY, "rot", unit([q.x, q.y, q.z, q.w])));
    settle(&mut h);
    assert_eq!(shown(&h, "rot"), ["0", "0", "90"]);
    enter(&mut h, 1, "45");
    assert_eq!(shown(&h, "rot"), ["0", "45", "90"]);
    // Undo back to the typed value of before: its own numbers return.
    for _ in 0..3 {
        assert!(h.state_mut().editor.undo());
    }
    settle(&mut h);
    assert_eq!(shown(&h, "rot"), ["0", "370", "0"]);
}

#[test]
fn a_drag_on_an_angle_is_one_undo_step_and_keeps_the_other_axes() {
    let (_root, mut h, target) = app();
    enter(&mut h, 0, "90");
    enter(&mut h, 2, "20");
    let before = stored(&mut h, &target);
    let from = on_line(&h, "rot", true)[1].0;
    h.hover_at(from);
    h.drag_at(from);
    h.run_steps(2);
    for step in 1..=60 {
        h.hover_at(from + egui::vec2(step as f32 * 4.0, 0.0));
        h.state_mut().editor.sync();
        h.run_steps(1);
    }
    let during = shown(&h, "rot");
    assert_eq!((during[0].as_str(), during[2].as_str()), ("90", "20"));
    h.drop_at(from + egui::vec2(240.0, 0.0));
    settle(&mut h);
    let after = shown(&h, "rot");
    assert_eq!((after[0].as_str(), after[2].as_str()), ("90", "20"));
    assert!(after[1].parse::<f64>().unwrap() > 5.0, "{after:?}");
    assert_ne!(stored(&mut h, &target), before);
    assert_eq!(entries(&h), 3);
    assert!(h.state_mut().editor.undo());
    settle(&mut h);
    assert_eq!(stored(&mut h, &target), before);
    assert_eq!(shown(&h, "rot"), ["90", "0", "20"]);
}

#[test]
fn the_stored_quaternion_stays_reachable_when_folded_open() {
    let (_root, mut h, _) = app();
    assert!(h.query_by_label("w").is_none(), "folded at first");
    enter(&mut h, 1, "90");
    h.get_by_label("rot quaternion").click();
    settle(&mut h);
    let w = on_line(&h, "w", false);
    assert_eq!(w.len(), 1);
    assert!(w[0].1.starts_with("0.707"), "{w:?}");
}

#[derive(Default)]
struct Pair {
    disabled: bool,
    values: Vec<(String, Value)>,
    edits: Vec<String>,
}

/// Two quaternion fields of the 3D body's own type in one component.
fn pair() -> Harness<'static, Pair> {
    let (_root, app, _) = app();
    let body = app.state().editor.types().get(BODY).unwrap().desc().clone();
    let orr_reflect::Kind::Struct { fields, .. } = &body.kind else { panic!("Body is a struct") };
    let rot = fields.iter().find(|f| f.name == "rot").unwrap().ty.clone();
    let desc = TypeDesc::structure(64, vec![FieldDesc::new("first", 0, rot.clone()), FieldDesc::new("second", 32, rot)]);
    let identity = unit([FP::ZERO, FP::ZERO, FP::ZERO, FP::ONE]);
    let state = Pair { values: vec![("first".into(), identity.clone()), ("second".into(), identity)], ..Pair::default() };
    Harness::builder().with_size([500.0, 300.0]).build_ui_state(
        move |ui, state: &mut Pair| {
            let mut events = Vec::new();
            ui.add_enabled_ui(!state.disabled, |ui| show_component(ui, Id::new("pair"), &desc, &Value::Struct(state.values.clone()), &mut events));
            for event in events {
                if let InspEvent::Set { path, value } = event {
                    state.values.iter_mut().find(|(n, _)| *n == path).expect("the whole quaternion is set").1 = value;
                    state.edits.push(path);
                }
            }
        },
        state,
    )
}

#[test]
fn two_rotations_do_not_share_numbers_and_read_only_writes_nothing() {
    let mut h = pair();
    h.run_steps(2);
    type_axis(&mut h, "first", 0, "30");
    type_axis(&mut h, "second", 2, "400");
    assert_eq!(shown(&h, "first"), ["30", "0", "0"]);
    assert_eq!(shown(&h, "second"), ["0", "0", "400"]);
    assert_eq!(h.state().edits, ["first", "second"]);
    h.state_mut().disabled = true;
    h.run_steps(2);
    let from = on_line(&h, "first", true)[0].0;
    h.drag_at(from);
    h.run_steps(2);
    h.hover_at(from + egui::vec2(40.0, 0.0));
    h.run_steps(2);
    h.drop_at(from + egui::vec2(40.0, 0.0));
    h.run_steps(2);
    type_axis(&mut h, "first", 1, "5");
    assert_eq!(h.state().edits.len(), 2);
    assert_eq!(shown(&h, "first"), ["30", "0", "0"]);
}
