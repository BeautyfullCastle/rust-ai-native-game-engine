//! The Agent tab's model: proposals staged on the host (as an ERP agent
//! does), the view-only preview (the staged frame comes from the host as a
//! second frame stream), the feed filters and the script commands. No
//! window, no GPU. (The feed itself, fed by a real agent over a socket, is
//! tested in `erp.rs` and `agent_ui.rs`.)
#![allow(clippy::disallowed_types)]

mod common;

use common::*;
use orr_editor::agent::{summary_line, FeedFilter};
use orr_editor::editor::{Editor, Owner};
use orr_editor::viewport;
use orr_editor::{script, Target};
use orr_reflect::Value;
use orr_remote::json::value_to_json;
use serde_json::json;

/// An agent proposal that renames body_05 and moves it to `(x, y)`, staged by a client named `claude`.
fn rename_and_move(ed: &mut Editor, x: i32, y: i32) -> String {
    let guid = guid_named(ed, "body_05").to_string();
    let c = ed.agent_client("claude").unwrap();
    let id = c.call("proposal.begin", json!({"label": "rename+move"})).unwrap()["id"].as_str().unwrap().to_string();
    c.call(
        "proposal.apply",
        json!({"id": id, "ops": [
            {"op": "rename", "entity": guid, "name": "hero"},
            {"op": "patch", "entity": guid, "component": BODY, "path": "pos", "value": value_to_json(&vec2(x, y))},
        ]}),
    )
    .unwrap();
    ed.sync();
    id
}

fn count(l: &orr_render::RenderList, c: [f32; 4]) -> usize {
    l.lines.iter().filter(|x| x.color == c).count()
}

#[test]
fn a_proposal_made_on_the_host_appears_in_the_panel_list() {
    let mut ed = demo_editor();
    assert!(ed.proposals().is_empty());
    let id = rename_and_move(&mut ed, 2, 30);
    let list = ed.proposals();
    assert_eq!(list.len(), 1);
    let info = &list[0];
    assert_eq!((info.id.as_str(), info.label.as_str(), info.op_count, info.stale), (id.as_str(), "rename+move", 2, false));
    assert_eq!(info.origin, "agent:claude");
    let detail = ed.proposal_detail(&id).expect("the diff reached the editor");
    assert_eq!(summary_line(&detail.summary), "~ 1 rename, ~ 1 field");
    assert!(detail.diff.contains("+    pos: [2, 30]") || detail.diff.contains("+      pos: [2, 30]"), "{}", detail.diff);
    // The person edits something else: the proposal is marked stale but stays.
    ed.select_named("body_06");
    assert!(ed.set_field(&Owner::Component(BODY.into()), "pos.x", fixed(1)));
    ed.sync();
    assert!(ed.proposals()[0].stale);
    // Unknown ids are refused by the preview.
    assert!(!ed.set_preview(Some("p99".into())));
    assert_eq!(ed.previewing(), None);
    assert!(ed.status().is_some_and(|m| m.error));
}

#[test]
fn preview_switches_what_the_viewport_draws() {
    let mut ed = demo_editor();
    let guid = guid_named(&ed, "body_05");
    let t = Target::Guid(guid.clone());
    let id = rename_and_move(&mut ed, 2, 30);
    let before = xy(&field(&mut ed, &t, BODY, "pos"));
    let vp = (800, 600);
    let plain = ed.viewport_list(vp, &[]);
    assert_eq!(count(&plain, viewport::PREVIEW_CHANGED), 0);

    assert!(ed.set_preview(Some(id.clone())));
    ed.sync();
    assert_eq!(ed.previewing(), Some(id.as_str()));
    // The render list marks the changed entity with the preview color and draws a ghost at the old place.
    let marked = ed.viewport_list(vp, &[]);
    assert!(count(&marked, viewport::PREVIEW_CHANGED) > 0, "changed entity outlined");
    assert!(count(&marked, viewport::PREVIEW_GHOST) > 0, "ghost of the old position");
    // The document's own view is unchanged.
    assert_eq!(xy(&field(&mut ed, &t, BODY, "pos")), before);
    assert_eq!(ed.checksum(), doc_checksum(&mut ed));
    // The body is drawn at the staged place: a pick there finds it in the staged frame? (picking is on the document's frame).
    assert!(ed.pick(before).is_some());

    assert!(ed.set_preview(None));
    assert_eq!(count(&ed.viewport_list(vp, &[]), viewport::PREVIEW_CHANGED), 0);

    // Only in edit mode: play refuses, and an active preview does not show in play.
    assert!(ed.set_preview(Some(id.clone())));
    ed.step(1);
    assert_eq!(ed.previewing(), None);
    assert!(!ed.set_preview(Some(id)));
    assert!(ed.status().is_some_and(|m| m.error));
}

#[test]
fn the_staged_frame_really_comes_from_the_host() {
    let mut ed = demo_editor();
    let id = rename_and_move(&mut ed, 2, 30);
    assert!(ed.preview_bodies().is_none());
    assert!(ed.set_preview(Some(id)));
    ed.sync();
    // The staged frame has a body at (2, 30); the document's own frame has none there.
    let at = |bodies: &[orr_sample::physics_view::BodyView]| bodies.iter().any(|b| (b.pos[0] - 2.0).abs() < 1e-3 && (b.pos[1] - 30.0).abs() < 1e-3);
    assert!(at(ed.preview_bodies().expect("the staged frame arrived")), "staged frame");
    assert!(!at(ed.bodies()), "the document's frame is unchanged");
}

#[test]
fn preview_never_changes_the_document_or_the_history() {
    let mut ed = demo_editor();
    let original = scene_text(&mut ed);
    let id = rename_and_move(&mut ed, 2, 30);
    assert!(ed.set_preview(Some(id.clone())));
    ed.sync();
    assert_eq!(scene_text(&mut ed), original);
    assert!(ed.history().entries.is_empty());
    assert!(!ed.is_dirty());
    // A proposal that goes away (an agent rejects it) takes its preview with it.
    ed.agent_client("claude").unwrap().call("proposal.reject", json!({"id": id})).unwrap();
    ed.sync();
    assert_eq!(ed.previewing(), None);
    assert_eq!(ed.agent().preview(), None);
}

#[test]
fn filters_hide_reads_by_default() {
    let f = FeedFilter::default();
    assert!(f.edits && f.proposals && f.verify && f.sim && !f.reads);
}

#[test]
fn script_commands_stage_and_preview_without_an_approval_step() {
    let mut ed = demo_editor();
    let original = scene_text(&mut ed);
    let text = "
        propose --as claude wave tweak
        propose.rename last body_05 hero
        propose.set p1 body_05 orr_physics::Body pos 2 30
        preview p1
        agent_tab
    ";
    script::run_script(&mut ed, text).unwrap();
    let list = ed.proposals();
    assert_eq!(list.len(), 1);
    assert_eq!((list[0].label.as_str(), list[0].op_count), ("wave tweak", 2));
    assert_eq!(list[0].origin, "agent:claude");
    assert_eq!(ed.previewing(), Some(list[0].id.as_str()));
    assert!(ed.agent_mut().take_tab_request());
    assert_eq!(scene_text(&mut ed), original, "staging never touches the document");

    // The approval commands are gone.
    for gone in ["accept p1", "reject p1", "verify p1", "checks default"] {
        assert!(script::run_script(&mut ed, gone).is_err(), "{gone} should be an unknown command");
    }
    script::run_script(&mut ed, "preview off").unwrap();
    assert_eq!(ed.previewing(), None);
    assert!(script::run_script(&mut ed, "propose.set p9 body_05 orr_physics::Body pos 1 2").is_err());
    let _ = Value::Bool(true);
}

/// Joints are drawn from the staged frame too, with the same marks as bodies.
#[test]
fn a_preview_draws_and_marks_the_staged_joints() {
    use orr_editor::game::{EditorGame, JointView};
    let scene = concat!(env!("CARGO_MANIFEST_DIR"), "/../../scenes/joints_2d_demo.scene.yaml");
    let mut ed = Editor::open_game(std::path::Path::new(scene), EditorGame::PhysGame).unwrap();
    ed.sync();
    let vp = (800, 600);
    let guid = |ed: &Editor, name: &str| guid_named(ed, name).to_string();
    let base = |ed: &Editor, name: &str| -> JointView {
        let entity = ed.entity_of(&Target::Guid(guid_named(ed, name))).unwrap();
        *ed.joints().iter().find(|joint| joint.entity == entity).unwrap()
    };
    let [pin, motor, slider, spring] = ["pendulum_pin", "motor_pin", "slider_prismatic", "spring"].map(|name| base(&ed, name));
    let joint = |a: String, b: String| {
        json!({"orr_physics::Joint": {"a": a, "b": b, "anchor_a": [0, 0], "anchor_b": [0, 0], "length": 9, "kind": "rope", "flags": [], "lower": 0, "upper": 0, "motor_speed": 0, "max_motor_torque": 0}})
    };
    let ops = json!([
        {"op": "patch", "entity": guid(&ed, "pendulum_pin"), "component": "orr_physics::Joint", "path": "anchor_a", "value": [0, 2]},
        {"op": "despawn", "entity": guid(&ed, "motor_pin")},
        {"op": "patch", "entity": guid(&ed, "slider_prismatic"), "component": "orr_physics::Joint", "path": "b", "value": null},
        {"op": "patch", "entity": guid(&ed, "spring_weight"), "component": BODY, "path": "pos", "value": [20, 1]},
        {"op": "spawn", "name": "rope", "components": joint(guid(&ed, "pendulum_pivot"), guid(&ed, "motor_hub"))},
    ]);
    let agent = ed.agent_client("claude").unwrap();
    let id = agent.call("proposal.begin", json!({"label": "joints"})).unwrap()["id"].as_str().unwrap().to_string();
    agent.call("proposal.apply", json!({"id": id, "ops": ops})).unwrap();
    ed.sync();
    assert!(ed.preview_joints().is_none());
    assert!(ed.set_preview(Some(id)));
    ed.sync();
    assert_eq!(ed.preview_joints().expect("the staged frame arrived").len(), 3, "pin, spring and rope");
    assert_eq!(ed.joints().len(), 4, "the document keeps its joints");

    let list = ed.viewport_list(vp, &[]);
    let near = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs() < 1e-3 && (a[1] - b[1]).abs() < 1e-3;
    let drawn = |list: &orr_render::RenderList, a: [f32; 2], b: [f32; 2]| -> Vec<[f32; 4]> {
        list.lines.iter().filter(|line| near(line.a, a) && near(line.b, b)).map(|line| line.color).collect()
    };
    // Changed: at its new place, with a ghost at the old one.
    assert_eq!(drawn(&list, [pin.a[0], pin.a[1] + 2.0], pin.b), [viewport::PREVIEW_CHANGED]);
    assert_eq!(drawn(&list, pin.a, pin.b), [viewport::PREVIEW_GHOST]);
    // Removed, and left without a body: ghosts. Both anchors of these are on one spot, so their crosses tell.
    for gone in [motor, slider] {
        assert!(near(gone.a, gone.b));
        let cross = list.lines.iter().filter(|line| line.color == viewport::PREVIEW_GHOST && near([(line.a[0] + line.b[0]) / 2.0, (line.a[1] + line.b[1]) / 2.0], gone.a));
        assert!(cross.count() >= 3, "{gone:?}");
    }
    // Added.
    let rope = (pin.pose_a.pos, motor.pose_a.pos);
    assert_eq!(drawn(&list, rope.0, rope.1), [viewport::PREVIEW_ADDED]);
    // The spring only follows its body: no mark, until it is selected.
    assert_eq!(drawn(&list, spring.a, [20.0, 1.0]), [viewport::JOINT_COLOR]);
    assert_eq!(drawn(&list, spring.a, spring.b), Vec::<[f32; 4]>::new());
    assert!(ed.select_named("spring"));
    assert_eq!(drawn(&ed.viewport_list(vp, &[]), spring.a, [20.0, 1.0]), [viewport::HIGHLIGHT]);

    assert!(ed.set_preview(None));
    let list = ed.viewport_list(vp, &[]);
    assert_eq!(drawn(&list, pin.a, pin.b), [viewport::JOINT_COLOR]);
    assert_eq!(count(&list, viewport::PREVIEW_GHOST), 0);
}

/// The colors of the lines from `a` to `b`.
#[allow(clippy::float_arithmetic)]
fn lines_between(list: &orr_render::RenderList3D, a: [f32; 3], b: [f32; 3]) -> Vec<[f32; 4]> {
    let near = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-3);
    list.lines.iter().filter(|line| near(line.a, a) && near(line.b, b)).map(|line| line.color).collect()
}

/// The 3D view marks the joints of a proposal like the 2D view does.
#[test]
fn a_3d_preview_marks_the_staged_joints() {
    use orr_editor::game::EditorGame;
    let scene = concat!(env!("CARGO_MANIFEST_DIR"), "/../../scenes/joints_demo.scene.yaml");
    let mut ed = Editor::open_game(std::path::Path::new(scene), EditorGame::Yard3D).unwrap();
    ed.sync();
    let guid = |ed: &Editor, name: &str| guid_named(ed, name).to_string();
    let base = |name: &str| {
        let entity = ed.entity_of(&Target::Guid(guid_named(&ed, name))).unwrap();
        *ed.yard_frame().look.as_ref().unwrap().joints.iter().find(|joint| joint.entity == entity).unwrap()
    };
    let [slider, spring, hinge, cone] = ["prismatic", "spring", "hinge_motor", "ball_cone"].map(base);
    let up = |at: [f32; 3], by: f32| [at[0], at[1] + by, at[2]];
    let joint = "orr_physics3d::Joint";
    let rope = json!({joint: {"a": guid(&ed, "rail"), "b": guid(&ed, "hinge_post"), "anchor_a": [0, 0, 0], "anchor_b": [0, 0, 0], "length": 9, "kind": "rope", "flags": [],
        "axis_a": [0, 0, 0], "lower": 0, "upper": 0, "motor_speed": 0, "max_motor_torque": 0, "swing": 0}});
    let ops = json!([
        {"op": "patch", "entity": guid(&ed, "ball_cone"), "component": joint, "path": "anchor_a", "value": [0, 2, 0]},
        {"op": "despawn", "entity": guid(&ed, "hinge_motor")},
        {"op": "patch", "entity": guid(&ed, "prismatic"), "component": joint, "path": "b", "value": null},
        {"op": "patch", "entity": guid(&ed, "spring_weight"), "component": "orr_physics3d::Body", "path": "pos", "value": [20, 1, 0]},
        {"op": "spawn", "name": "rope", "components": rope},
    ]);
    let agent = ed.agent_client("claude").unwrap();
    let id = agent.call("proposal.begin", json!({"label": "joints"})).unwrap()["id"].as_str().unwrap().to_string();
    agent.call("proposal.apply", json!({"id": id, "ops": ops})).unwrap();
    ed.sync();
    assert!(ed.set_preview(Some(id)));
    // The staged frame and its rows come in separate answers.
    let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while ed.staged_yard().is_none() {
        assert!(std::time::Instant::now() < end, "the staged scene");
        std::thread::sleep(std::time::Duration::from_millis(1));
        ed.sync();
    }
    let drawn = |ed: &Editor| {
        let mut list = orr_render::RenderList3D::default();
        ed.draw_preview_joints(&mut list);
        list
    };
    let list = drawn(&ed);
    // Changed: at its new place, with a ghost at the old one.
    assert_eq!(lines_between(&list, up(cone.anchor_a, 2.0), cone.anchor_b), [viewport::PREVIEW_CHANGED]);
    assert_eq!(lines_between(&list, cone.anchor_a, cone.anchor_b), [viewport::PREVIEW_GHOST]);
    // Removed, and left without a body.
    assert_eq!(lines_between(&list, hinge.anchor_a, hinge.anchor_b), [viewport::PREVIEW_GHOST]);
    assert_eq!(lines_between(&list, slider.anchor_a, slider.anchor_b), [viewport::PREVIEW_GHOST]);
    // Added.
    assert_eq!(lines_between(&list, slider.anchor_a, hinge.anchor_a), [viewport::PREVIEW_ADDED]);
    // The spring only follows its body: no mark, until it is selected.
    assert_eq!(lines_between(&list, spring.anchor_a, [20.0, 1.0, 0.0]), [viewport::JOINT_COLOR]);
    assert_eq!(lines_between(&list, spring.anchor_a, spring.anchor_b), Vec::<[f32; 4]>::new());
    assert!(ed.select_named("spring"));
    assert_eq!(lines_between(&drawn(&ed), spring.anchor_a, [20.0, 1.0, 0.0]), [viewport::HIGHLIGHT]);

    assert!(ed.set_preview(None));
    assert!(drawn(&ed).lines.is_empty(), "without a preview the scene draws its own joints");
}
