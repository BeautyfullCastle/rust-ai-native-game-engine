//! A save must not overwrite a file with a scene that did not come from it, and a
//! load must not drop open proposals, unless the caller says so.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use orr_edit::{EditorDoc, PlayController};
use orr_reflect::TypeRegistry;
use orr_remote::{call_local, Caps, ErpTarget, HostLimits, RpcError};
use orr_sim::Simulation;
use serde_json::{json, Value};

const SCENE: &str = "schema: orr.scene/1\nsingletons:\n  Score: { kills: [0,0,0,0,0,0,0,0] }\nentities:\n  e_00000001:\n    Position: { pos: [0,0] }\n    PlayerTag: { slot: 0 }\n";
const OTHER: &str = "schema: orr.scene/1\nsingletons:\n  Score: { kills: [0,0,0,0,0,0,0,0] }\nentities:\n  e_00000002:\n    Position: { pos: [3,3] }\n    PlayerTag: { slot: 1 }\n";

struct Host {
    doc: EditorDoc,
    play: Option<PlayController<orr_testgame::Arena>>,
    limits: HostLimits,
    file: PathBuf,
}

impl Host {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!("orr_load_target_{}_{}.scene.yaml", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let file = std::env::temp_dir().join(name);
        std::fs::write(&file, SCENE).unwrap();
        let mut types = TypeRegistry::new();
        orr_testgame::register_reflect(&mut types);
        let doc = EditorDoc::from_yaml(SCENE, types, Simulation::<orr_testgame::Arena>::build_registry(), 42).unwrap();
        let limits = HostLimits { scene_path: Some(file.clone()), ..HostLimits::default() };
        Self { doc, play: None, limits, file }
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value, RpcError> {
        self.call_as("agent", method, params)
    }

    fn call_as(&mut self, client: &str, method: &str, params: Value) -> Result<Value, RpcError> {
        let mut target = ErpTarget { doc: &mut self.doc, play: &mut self.play };
        call_local(&mut target, &self.limits, client, Caps::ALL, method, &params)
    }

    fn disk(&self) -> String {
        std::fs::read_to_string(&self.file).unwrap()
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.file);
    }
}

#[test]
fn saving_a_scene_from_elsewhere_needs_to_be_asked_for() {
    let mut host = Host::new();
    let loaded = host.call("scene.load", json!({"text": OTHER})).unwrap();
    assert_eq!(loaded["not_from_scene_file"], true);
    assert!(host.doc.is_dirty());
    assert_eq!(host.doc.to_yaml(), OTHER);

    for params in [json!({"write": true}), json!({"write": true, "overwrite": false})] {
        let error = host.call("scene.save", params).unwrap_err();
        assert_eq!(error.kind(), Some("not_from_scene_file"));
        for part in ["orr_load_target_", "scene.load", "overwrite: true", "--overwrite"] {
            assert!(error.message.contains(part), "{}", error.message);
        }
        assert_eq!(host.disk(), SCENE);
    }

    host.call("scene.save", json!({"write": true, "overwrite": true})).unwrap();
    assert_eq!(host.disk(), OTHER);
    assert!(!host.doc.is_dirty());
    host.call("scene.save", json!({"write": true})).unwrap();
}

#[test]
fn edits_on_a_scene_from_elsewhere_do_not_reach_the_file_either() {
    let mut host = Host::new();
    host.call("scene.load", json!({"text": OTHER})).unwrap();
    host.call("world.patch", json!({"entity": "e_00000002", "component": "Position", "path": "pos", "value": [1, 0]})).unwrap();
    assert_eq!(host.call("scene.save", json!({"write": true})).unwrap_err().kind(), Some("not_from_scene_file"));
    host.call("history.undo", json!({})).unwrap();
    assert_eq!(host.call("scene.save", json!({"write": true})).unwrap_err().kind(), Some("not_from_scene_file"));
    assert_eq!(host.disk(), SCENE);
}

#[test]
fn naming_the_file_or_loading_it_again_allows_the_save() {
    let mut host = Host::new();
    host.limits.allow_scene_paths = true;
    host.call("scene.load", json!({"text": OTHER})).unwrap();
    let error = host.call("scene.save", json!({"write": true})).unwrap_err();
    assert!(error.message.contains("`path`"), "{}", error.message);

    let back = host.call("scene.load", json!({"text": SCENE.replace('\n', "\r\n")})).unwrap();
    assert!(back.get("not_from_scene_file").is_none());
    assert!(!host.doc.is_dirty());

    host.call("scene.load", json!({"text": OTHER})).unwrap();
    let file = host.file.display().to_string();
    host.call("scene.save", json!({"write": true, "path": file})).unwrap();
    assert_eq!(host.disk(), OTHER);
}

#[test]
fn a_host_without_a_scene_file_has_nothing_to_protect() {
    let mut host = Host::new();
    host.limits.scene_path = None;
    let loaded = host.call("scene.load", json!({"text": OTHER})).unwrap();
    assert!(loaded.get("not_from_scene_file").is_none());
    assert!(!host.doc.is_dirty());
}

#[test]
fn a_load_that_would_drop_proposals_is_refused() {
    let mut host = Host::new();
    for (client, label) in [("codex", "a"), ("codex", "b"), ("claude", "c")] {
        host.call_as(client, "proposal.begin", json!({"label": label})).unwrap();
    }

    let error = host.call("scene.load", json!({"text": OTHER})).unwrap_err();
    assert_eq!(error.kind(), Some("unsaved_changes"));
    for part in ["3 open proposal(s)", "agent:codex 2", "agent:claude 1", "discard_unsaved: true"] {
        assert!(error.message.contains(part), "{}", error.message);
    }
    assert_eq!(error.data.as_ref().unwrap()["open_proposals"], 3);
    assert_eq!(host.doc.list_proposals().len(), 3);

    let loaded = host.call("scene.load", json!({"text": OTHER, "discard_unsaved": true})).unwrap();
    assert_eq!(loaded["discarded_proposals"], 3);
    assert!(host.doc.list_proposals().is_empty());
}

#[test]
fn reloading_the_same_scene_drops_proposals_only_when_asked() {
    let mut host = Host::new();
    host.call("proposal.begin", json!({"label": "move"})).unwrap();

    assert_eq!(host.call("scene.load", json!({"text": SCENE})).unwrap_err().kind(), Some("unsaved_changes"));
    assert_eq!(host.doc.list_proposals().len(), 1);
    host.call("scene.load", json!({"text": SCENE, "discard_unsaved": true})).unwrap();
    assert!(host.doc.list_proposals().is_empty());
}
