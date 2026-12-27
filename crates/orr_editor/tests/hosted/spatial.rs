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
