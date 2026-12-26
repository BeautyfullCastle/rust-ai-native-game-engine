//! An agent's `scene.load` against the person's unsaved edits.
#![allow(clippy::disallowed_types)]

mod common;

use common::*;
use orr_editor::editor::{default_scene_path, Editor};
use orr_editor::Owner;
use serde_json::json;

#[test]
fn an_agent_load_needs_the_flag_and_the_person_is_told() {
    let mut editor = Editor::open(&default_scene_path()).expect("open the scene");
    editor.sync();
    let text = std::fs::read_to_string(default_scene_path()).unwrap();
    assert!(editor.select_named("body_05"));
    editor.sync();
    assert!(editor.set_field(&Owner::Component(BODY.into()), "pos.x", fixed(2)));
    editor.sync();
    let edited = editor.checksum();

    let refused = editor.agent_client("claude").unwrap().call("scene.load", json!({"text": text}));
    assert!(refused.unwrap_err().to_string().contains("1 unsaved edit(s)"));
    editor.sync();
    assert!(editor.is_dirty());
    assert_eq!(editor.checksum(), edited);

    let params = json!({"text": text, "discard_unsaved": true});
    editor.agent_client("claude").unwrap().call("scene.load", params).unwrap();
    editor.sync();
    let told = editor.log().iter().any(|message| {
        message.text.contains("claude opened another scene") && message.text.contains("discarded 1 unsaved edit")
    });
    assert!(told, "{:?}", editor.log().iter().map(|m| &m.text).collect::<Vec<_>>());
    assert!(!editor.is_dirty());
}
