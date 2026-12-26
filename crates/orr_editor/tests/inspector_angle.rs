//! Fields with an angle unit (degrees over stored radians), driven by real egui events.
#![allow(clippy::disallowed_types, clippy::float_arithmetic)]

use egui::{accesskit::Role, Id, Key, Modifiers, Pos2};
use egui_kittest::{kittest::Queryable, Harness};
use orr_editor::game::EditorGame;
use orr_editor::inspector::{show_component, InspEvent};
use orr_editor::{Editor, EditorApp, Target};
use orr_fp::FP;
use orr_reflect::{FieldDesc, TypeDesc, Unit, Value};

const JOINTS: &str = include_str!("../../../scenes/joints_2d_demo.scene.yaml");
const YARD: &str = include_str!("../../../scenes/yard3d_authoring.scene.yaml");
const BODY: &str = "orr_physics::Body";
const JOINT: &str = "orr_physics::Joint";
/// Pi / 2 and pi in raw Q48.16.
const QUARTER: i64 = 102_944;

type App = Harness<'static, EditorApp>;

/// The number fields or drag handles on the line of `label`, left to right.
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

fn shown<S>(h: &Harness<'_, S>, label: &str) -> Vec<String> {
    on_line(h, label, false).into_iter().map(|f| f.1).collect()
}

fn type_at<S>(h: &mut Harness<'_, S>, label: &str, axis: usize, text: &str) {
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

fn app(scene: &str, game: EditorGame, name: &str) -> (tempfile::TempDir, App, Target) {
    let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let path = root.path().join("level.scene.yaml");
    std::fs::write(&path, scene).unwrap();
    let mut editor = Editor::open_game(&path, game).unwrap();
    assert!(editor.select_named(name));
    let target = editor.selection().unwrap().clone();
    let mut h = Harness::builder().with_size([1500.0, 1400.0]).build_eframe(move |_| EditorApp::new(editor, None));
    settle(&mut h);
    (root, h, target)
}

fn raw(h: &mut App, target: &Target, component: &str, path: &str) -> i64 {
    match h.state_mut().editor.field_of(target, component, path).unwrap() {
        Value::Fixed(v) => v.raw(),
        other => panic!("{path}: {other:?}"),
    }
}

fn entries(h: &App) -> usize {
    h.state().editor.history().entries.iter().filter(|e| !e.undone).count()
}

fn enter(h: &mut App, label: &str, axis: usize, text: &str) {
    type_at(h, label, axis, text);
    settle(h);
}

fn refused(h: &App, text: &str) -> bool {
    h.state().editor.log().iter().any(|m| m.error && m.text.contains(text))
}

fn undo(h: &mut App) {
    assert!(h.state_mut().editor.undo());
    settle(h);
}

#[test]
fn a_typed_angle_is_stored_in_radians_and_stays_as_typed() {
    let (_root, mut h, bar) = app(JOINTS, EditorGame::PhysGame, "pendulum_bar");
    let start = raw(&mut h, &bar, BODY, "angle");
    assert_eq!(start, 0);
    enter(&mut h, "angle", 0, "90");
    assert_eq!(shown(&h, "angle"), ["90"]);
    assert_eq!(raw(&mut h, &bar, BODY, "angle"), QUARTER);
    assert_eq!(entries(&h), 1);
    assert!(h.query_all_by_label("\u{B0}").count() >= 1, "the unit is in the row");

    undo(&mut h);
    assert_eq!((raw(&mut h, &bar, BODY, "angle"), shown(&h, "angle")[0].as_str()), (0, "0"));
    assert!(h.state_mut().editor.redo());
    settle(&mut h);
    assert_eq!((raw(&mut h, &bar, BODY, "angle"), shown(&h, "angle")[0].as_str()), (QUARTER, "90"));

    // More decimals than the display rounds to are remembered, across undo too.
    enter(&mut h, "angle", 0, "12.3456");
    assert_eq!(shown(&h, "angle"), ["12.3456"]);
    enter(&mut h, "angle", 0, "-45");
    assert_eq!(shown(&h, "angle"), ["-45"]);
    undo(&mut h);
    assert_eq!(shown(&h, "angle"), ["12.3456"]);

    for text in ["180", "-180"] {
        enter(&mut h, "angle", 0, text);
        assert_eq!(shown(&h, "angle"), [text]);
    }
}

#[test]
fn a_typed_value_out_of_range_is_refused_in_degrees() {
    let (_root, mut h, bar) = app(JOINTS, EditorGame::PhysGame, "pendulum_bar");
    enter(&mut h, "angle", 0, "181");
    assert_eq!((raw(&mut h, &bar, BODY, "angle"), entries(&h)), (0, 0));
    assert_eq!(shown(&h, "angle"), ["0"]);
    assert!(refused(&h, "angle: 181 is outside [-180, 180] degrees"));
    enter(&mut h, "omega", 0, "4000");
    assert!(refused(&h, "omega: 4000 is outside [-3437.75, 3437.75] degrees per second"));
    enter(&mut h, "angle", 0, "north");
    assert_eq!(entries(&h), 0);
    assert!(refused(&h, "'north' is not a plain decimal"));
}

#[test]
fn a_drag_is_one_undo_step_and_a_field_without_a_unit_is_unchanged() {
    let (_root, mut h, bar) = app(JOINTS, EditorGame::PhysGame, "pendulum_bar");
    enter(&mut h, "angle", 0, "30");
    let before = raw(&mut h, &bar, BODY, "angle");
    let from = on_line(&h, "angle", true)[0].0;
    h.hover_at(from);
    h.drag_at(from);
    h.run_steps(2);
    for step in 1..=40 {
        h.hover_at(from + egui::vec2(step as f32 * 4.0, 0.0));
        h.state_mut().editor.sync();
        h.run_steps(1);
    }
    h.drop_at(from + egui::vec2(160.0, 0.0));
    settle(&mut h);
    let text = shown(&h, "angle")[0].clone();
    assert!(text.parse::<f64>().unwrap() > 31.0, "{text}");
    assert!(text.split('.').nth(1).is_none_or(|d| d.len() <= 2), "a dragged angle shows two decimals: {text}");
    assert_eq!(entries(&h), 2);
    undo(&mut h);
    assert_eq!(raw(&mut h, &bar, BODY, "angle"), before);
    assert_eq!(shown(&h, "angle"), ["30"]);

    enter(&mut h, "linear_damping", 0, "2");
    assert_eq!(raw(&mut h, &bar, BODY, "linear_damping"), 2 << 16);
}

#[test]
fn joint_numbers_are_degrees_only_for_the_kind_that_makes_them_angles() {
    let (_root, mut h, pin) = app(JOINTS, EditorGame::PhysGame, "pendulum_pin");
    assert_eq!(shown(&h, "lower"), ["-57.3"]);
    assert_eq!(shown(&h, "upper"), ["57.3"]);
    assert_eq!(shown(&h, "length"), ["0"]);
    enter(&mut h, "lower", 0, "-90");
    assert_eq!(raw(&mut h, &pin, JOINT, "lower"), -QUARTER);
    assert_eq!(shown(&h, "lower"), ["-90"]);
    enter(&mut h, "motor_speed", 0, "180");
    assert_eq!(raw(&mut h, &pin, JOINT, "motor_speed"), 2 * QUARTER - 1);

    // A prismatic joint's limits are meters and its length is the angle of the axis.
    assert!(h.state_mut().editor.set_entity_field(&pin, JOINT, "kind", Value::Enum("prismatic".into())));
    settle(&mut h);
    assert!(shown(&h, "lower")[0].starts_with("-1.57"), "meters: {:?}", shown(&h, "lower"));
    enter(&mut h, "length", 0, "90");
    assert_eq!(raw(&mut h, &pin, JOINT, "length"), QUARTER);
    assert_eq!(shown(&h, "length"), ["90"]);
}

#[test]
fn an_angular_velocity_vector_and_a_singleton_are_degrees_per_second() {
    let (_root, mut h, cube) = app(YARD, EditorGame::Yard3D, "box_left");
    enter(&mut h, "omega", 1, "90");
    // A long label wraps z under it, exactly as for the unit-less inv_inertia.
    assert_eq!(shown(&h, "inv_inertia").len(), 2);
    assert_eq!(shown(&h, "omega"), ["0", "90"]);
    let omega = h.state_mut().editor.field_of(&cube, "orr_physics3d::Body", "omega").unwrap();
    let Value::Vec3(v) = omega else { panic!("{omega:?}") };
    assert_eq!([v.x.raw(), v.y.raw(), v.z.raw()], [0, QUARTER, 0]);

    let (_root, mut h, _) = app(JOINTS, EditorGame::PhysGame, "floor");
    h.get_all_by_label_contains("PhysicsState").next().unwrap().click();
    settle(&mut h);
    h.get_by_label("max_angular_speed").scroll_to_me();
    settle(&mut h);
    assert_eq!(shown(&h, "max_angular_speed"), ["3437.75"]);
}

#[derive(Default)]
struct One {
    disabled: bool,
    events: usize,
}

#[test]
fn a_read_only_angle_writes_nothing() {
    let desc = TypeDesc::structure(8, vec![FieldDesc::new("turn", 0, TypeDesc::fixed()).with_unit(Unit::Radians)]);
    let value = Value::Struct(vec![("turn".into(), Value::Fixed(FP::ONE))]);
    let mut h = Harness::builder().with_size([400.0, 200.0]).build_ui_state(
        move |ui, state: &mut One| {
            let mut events = Vec::new();
            ui.add_enabled_ui(!state.disabled, |ui| show_component(ui, Id::new("one"), &desc, &value, &mut events));
            state.events += events.iter().filter(|e| matches!(e, InspEvent::Set { .. })).count();
        },
        One { disabled: true, events: 0 },
    );
    h.run_steps(2);
    assert_eq!(shown(&h, "turn"), ["57.3"]);
    let from = on_line(&h, "turn", true)[0].0;
    h.drag_at(from);
    h.run_steps(2);
    h.hover_at(from + egui::vec2(40.0, 0.0));
    h.run_steps(2);
    h.drop_at(from + egui::vec2(40.0, 0.0));
    h.run_steps(2);
    type_at(&mut h, "turn", 0, "5");
    assert_eq!(h.state().events, 0);
    // Leaving the field without typing does not rewrite the rounded number.
    h.state_mut().disabled = false;
    h.run_steps(2);
    let at = on_line(&h, "turn", false)[0].0;
    h.drag_at(at);
    h.drop_at(at);
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(3);
    assert_eq!(h.state().events, 0);
}
