//! A connected 3D game: the proposals of an agent are drawn in the 3D viewport before anyone accepts them.
// Positions on screen are view code.
#![allow(clippy::float_arithmetic)]

use super::*;
use egui_kittest::kittest::Queryable;
use egui_kittest::Harness;
use orr_editor::agent_ui::LBL_PREVIEW;
use orr_editor::viewport::{PREVIEW_ADDED, PREVIEW_CHANGED, PREVIEW_GHOST};
use orr_editor::viewport3d::YardFrame;
use orr_editor::EditorApp;
use orr_bridge::FrameView;

const BODY: &str = "orr_physics3d::Body";

fn settle(h: &mut Harness<'_, EditorApp>) {
    for _ in 0..3 {
        h.state_mut().editor.sync();
        h.run_steps(2);
    }
}

/// The centers of the shapes of a frame, in thousandths, sorted.
fn centers(yard: &YardFrame) -> Vec<[i32; 3]> {
    let mut at: Vec<[i32; 3]> = yard.items.iter().map(|item| milli(item.transform.pos.to_array())).collect();
    at.sort_unstable();
    at
}

fn milli(at: [f32; 3]) -> [i32; 3] {
    at.map(|v| (v * 1000.0) as i32)
}

/// The marks of the preview in one color.
fn marks(ed: &Editor, color: [f32; 4]) -> Vec<[i32; 3]> {
    ed.preview_marks3d().iter().filter(|mark| mark.color == color).map(|mark| milli(mark.item.transform.pos.to_array())).collect()
}

#[test]
fn a_proposal_is_previewed_in_3d_and_follows_the_agent() {
    let (_host, url, _scene) = serve::<Rolling>("Rolling", ROLLING_LEVEL, rolling_types, "hosted_3d_preview.scene.yaml");
    let mut agent = ErpClient::connect(&url, None).unwrap();
    let editor = attach(&url);
    let mut h = Harness::builder().with_size([1500.0, 900.0]).build_eframe(move |_cc| EditorApp::new(editor, None));
    settle(&mut h);
    let guid = |name: &str| common::guid_named(&h.state().editor, name).to_string();
    let (floor, block) = (guid("floor"), guid("crate"));
    let id = agent.call("proposal.begin", json!({"label": "tidy"})).unwrap()["id"].as_str().unwrap().to_string();
    let mut stage = |op: J| agent.call("proposal.apply", json!({"id": id, "ops": [op]})).unwrap();
    stage(json!({"op": "patch", "entity": block, "component": BODY, "path": "pos", "value": [-3, 1, 2]}));
    settle(&mut h);
    h.get_by_label("Agent").click();
    h.run_steps(3);
    h.get_by_label(LBL_PREVIEW).click();
    settle(&mut h);

    let ed = &h.state().editor;
    assert_eq!(ed.previewing(), Some(id.as_str()), "{:?}", errors(ed));
    assert_eq!(centers(ed.shown_yard_frame()), [[-3000, 1000, 2000], [0, -500, 0]]);
    assert_eq!(centers(ed.yard_frame()), [[0, -500, 0], [2000, 3000, 0]], "the level itself is unchanged");
    assert_eq!(marks(ed, PREVIEW_CHANGED), [[-3000, 1000, 2000]]);
    assert_eq!(marks(ed, PREVIEW_GHOST), [[2000, 3000, 0]], "a ghost at the old place");
    let way = ed.preview_marks3d().iter().find_map(|mark| mark.way).expect("a line from the old place");
    assert_eq!((milli(way.0), milli(way.1)), ([2000, 3000, 0], [-3000, 1000, 2000]));

    // The agent goes on: a new light, a removed floor and other ambient light, without another click.
    stage(json!({"op": "spawn", "name": "lamp", "components": {
        "orr_gfx::Transform3": {"position": [0, 4, 0], "rotation": [0, 0, 0], "scale": [1, 1, 1]},
        "orr_gfx::Light": {"kind": "point", "color": [1, 1, 1], "intensity": 3, "range": 9, "enabled": true}
    }}));
    stage(json!({"op": "despawn", "entity": floor}));
    stage(json!({"op": "singleton.patch", "name": "orr_gfx::Environment", "path": "ambient", "value": 7}));
    settle(&mut h);
    let ed = &h.state().editor;
    assert_eq!(centers(ed.shown_yard_frame()), [[-3000, 1000, 2000]]);
    assert_eq!(marks(ed, PREVIEW_ADDED), [[0, 4000, 0]], "a light has no shape, so a box marks it");
    assert_eq!(marks(ed, PREVIEW_GHOST), [[2000, 3000, 0], [0, -500, 0]]);
    let light = |yard: &YardFrame| yard.look.as_ref().map(|look| look.lighting).expect("a look");
    assert_ne!(light(ed.shown_yard_frame()), light(ed.yard_frame()), "the staged ambient light is shown");

    // Turned off, the level is back.
    h.get_by_label(LBL_PREVIEW).click();
    settle(&mut h);
    let ed = &h.state().editor;
    assert!(ed.staged_yard().is_none() && ed.preview_marks3d().is_empty());
    assert_eq!(centers(ed.shown_yard_frame()), [[0, -500, 0], [2000, 3000, 0]]);

    // Accepting it takes the preview away and leaves its result in the level.
    h.get_by_label(LBL_PREVIEW).click();
    settle(&mut h);
    assert!(h.state().editor.staged_yard().is_some());
    agent.call("proposal.accept", json!({"id": id})).unwrap();
    settle(&mut h);
    let ed = &h.state().editor;
    assert_eq!(ed.previewing(), None);
    assert_eq!(centers(ed.yard_frame()), [[-3000, 1000, 2000]]);
    assert_eq!(errors(ed), Vec::<&str>::new());
}

/// A user's 3D game with joints. Its first tick removes the entities that only have a place.
struct Swing;

impl Game for Swing {
    type Input = u32;
    type Command = ();
    type Event = ();
    type Config = ();

    fn register(builder: &mut ComponentRegistryBuilder) {
        Rolling::register(builder);
        orr_physics3d::register_joints(builder);
    }

    fn setup(_frame: &mut Frame, _config: &()) {}

    fn systems() -> Vec<Box<dyn System<Self>>> {
        fn_systems([drop_notes])
    }
}

fn drop_notes(ctx: &mut SimContext<Swing>) {
    let frame = &mut ctx.frame;
    let notes: Vec<Entity> = FrameView::of(frame).iter::<orr_gfx::Transform3>().map(|(entity, _)| entity).filter(|entity| frame.get::<orr_gfx::Light>(*entity).is_none()).collect();
    for note in notes {
        frame.despawn(note);
    }
}

fn swing_types() -> TypeRegistry {
    let mut types = rolling_types();
    orr_physics3d::register_joints_reflect(&mut types);
    types
}

#[test]
fn the_joints_and_lights_of_a_connected_game_keep_their_entities() {
    // The joint comes between the bodies it names.
    let first = "  e_00000000:
    name: note
    orr_gfx::Transform3: { position: [0, 9, 0], rotation: [0, 0, 0], scale: [1, 1, 1] }
";
    let last = "  e_00000003:
    name: lamp
    orr_gfx::Transform3: { position: [0, 4, 0], rotation: [0, 0, 0], scale: [1, 1, 1] }
    orr_gfx::Light: { color: [1, 1, 1], intensity: 3, range: 9, inner_angle: 20, outer_angle: 30, shadow_strength: 1, shadow_range: 0, shadow_softness: 1, shadow_sharp_range: 0, kind: point, enabled: true, cast_shadows: false, layers: [default], shadow_cascades: 1 }
  e_00000004:
    name: rope
    orr_physics3d::Joint: { a: e_00000001, b: e_00000009, anchor_a: [0, 0.5, 0], anchor_b: [0, 0, 0], length: 4, kind: rope, flags: [], axis_a: [0, 0, 0], lower: 0, upper: 0, motor_speed: 0, max_motor_torque: 0, swing: 0 }
";
    let level = ROLLING_LEVEL.replace("entities:\n", &format!("entities:\n{first}")).replace("e_00000002", "e_00000009") + last;
    let (_host, url, _scene) = serve::<Swing>("Swing", &level, swing_types, "hosted_3d_joints.scene.yaml");
    let mut agent = ErpClient::connect(&url, None).unwrap();
    let mut ed = attach(&url);
    let guid = |ed: &Editor, name: &str| common::guid_named(ed, name).to_string();
    let entity = |ed: &Editor, name: &str| ed.rows().iter().find(|row| row.name.as_deref() == Some(name)).unwrap().entity;
    let placed = |ed: &Editor| -> Vec<(Entity, [i32; 3], [i32; 3])> {
        ed.yard_frame().look.as_ref().unwrap().joints.iter().map(|joint| (joint.entity, milli(joint.anchor_a), milli(joint.anchor_b))).collect()
    };
    assert_eq!(placed(&ed), [(entity(&ed, "rope"), [0, 0, 0], [2000, 3000, 0])], "{:?}", errors(&ed));

    // A proposal draws them too: at the new place, with a ghost at the old one.
    let id = agent.call("proposal.begin", json!({"label": "hang"})).unwrap()["id"].as_str().unwrap().to_string();
    let op = json!({"op": "patch", "entity": guid(&ed, "rope"), "component": "orr_physics3d::Joint", "path": "anchor_b", "value": [0, 1, 0]});
    agent.call("proposal.apply", json!({"id": id, "ops": [op]})).unwrap();
    ed.sync();
    assert!(ed.set_preview(Some(id)));
    ed.sync();
    let mut list = orr_render::RenderList3D::default();
    ed.draw_preview_joints(&mut list);
    let ends: Vec<[i32; 3]> = [PREVIEW_CHANGED, PREVIEW_GHOST].iter().map(|color| milli(list.lines.iter().find(|line| line.color == *color).expect("a mark").b)).collect();
    assert_eq!(ends, [[2000, 4000, 0], [2000, 3000, 0]]);
    assert!(ed.set_preview(None));

    // The running game removes its first entity: the handles of the others stay, and the frame the
    // editor fills from the answer numbers them anew.
    ed.step(1);
    ed.sync();
    assert!(ed.rows().iter().all(|row| row.name.as_deref() != Some("note")) && ed.rows().len() == 4);
    assert_eq!(placed(&ed), [(entity(&ed, "rope"), [0, 0, 0], [2000, 3000, 0])]);
    let lights: Vec<Entity> = ed.yard_frame().look.as_ref().unwrap().lights.iter().map(|light| light.entity).collect();
    assert_eq!(lights, [entity(&ed, "lamp")]);
    assert_eq!(errors(&ed), Vec::<&str>::new());
}
