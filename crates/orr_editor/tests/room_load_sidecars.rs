//! An agent's `scene.load` against the person's unsaved Room camera edits.
#![cfg(feature = "room-project")]
#![allow(clippy::disallowed_types, clippy::float_arithmetic)]

use egui_kittest::Harness;
use orr_editor::{room_camera_panel::Panel, Editor, EditorApp, HostSpec};
use orr_reflect::Scene;
use orr_sample::{
    room_camera::Document,
    room_game::{RoomConfig, RoomEscapeV1},
    room_project::{self, PreparedRoomCamera, SEED},
};
use orr_sim::Simulation;
use std::fs;

#[test]
fn an_agent_load_keeps_unsaved_camera_edits() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let simulation = Simulation::<RoomEscapeV1>::new(RoomConfig, 60, SEED);
    let text = Scene::unbake(&room_project::types(), simulation.frame(), None).unwrap().to_yaml();
    let scene = root.join("room.scene.yaml");
    fs::write(&scene, &text).unwrap();
    let document = Document::readable_default();
    let camera = PreparedRoomCamera {
        path: root.join("room.camera.json"),
        bytes: document.to_bytes().unwrap(),
        manifest_path: root.join("orr.project.json"),
        manifest_bytes: b"{}".to_vec(),
        document: document.clone(),
    };
    fs::write(&camera.path, &camera.bytes).unwrap();
    fs::write(&camera.manifest_path, &camera.manifest_bytes).unwrap();

    let mut editor = Editor::start(&HostSpec::PreparedRoom { scene: scene.clone(), text: text.clone(), listen: None, debug_hooks: false }).unwrap();
    editor.sync();
    editor.install_room_camera(document.clone()).unwrap();
    let mut h = Harness::builder().with_size([1400.0, 1000.0]).build_eframe(move |_| {
        let mut app = EditorApp::new(editor, None);
        app.room_camera = Some(Panel::new(camera));
        app
    });
    let mut moved = document;
    moved.distance += 2.0;
    h.state_mut().room_camera.as_mut().unwrap().apply_document(moved).unwrap();
    h.run_steps(2);

    h.state_mut().editor.agent_client("claude").unwrap().call("scene.load", serde_json::json!({"text": text})).unwrap();
    for _ in 0..5 {
        h.state_mut().editor.sync();
        h.run_steps(2);
    }

    let panel = h.state_mut().room_camera.as_mut().expect("the unsaved camera panel was dropped");
    assert!(panel.dirty());
    panel.save().unwrap();
    assert!(!panel.dirty());
}
