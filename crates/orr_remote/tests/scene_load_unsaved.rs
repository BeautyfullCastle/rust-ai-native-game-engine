//! `scene.load` must not drop unsaved edits unless the caller says so.

use orr_edit::{EditorDoc, PlayController};
use orr_reflect::TypeRegistry;
use orr_remote::{call_local, Caps, ErpTarget, HostLimits, RpcError};
use orr_sim::Simulation;
use serde_json::{json, Value};

const SCENE: &str = "schema: orr.scene/1\nsingletons:\n  Score: { kills: [0,0,0,0,0,0,0,0] }\nentities:\n  e_00000001:\n    Position: { pos: [0,0] }\n    PlayerTag: { slot: 0 }\n";

struct Host {
    doc: EditorDoc,
    play: Option<PlayController<orr_testgame::Arena>>,
    limits: HostLimits,
}

impl Host {
    fn new() -> Self {
        let mut types = TypeRegistry::new();
        orr_testgame::register_reflect(&mut types);
        let doc = EditorDoc::from_yaml(SCENE, types, Simulation::<orr_testgame::Arena>::build_registry(), 42).unwrap();
        let limits = HostLimits { scene_path: Some("levels/arena.scene.yaml".into()), ..HostLimits::default() };
        Self { doc, play: None, limits }
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value, RpcError> {
        let mut target = ErpTarget { doc: &mut self.doc, play: &mut self.play };
        call_local(&mut target, &self.limits, "agent", Caps::ALL, method, &params)
    }

    fn move_to(&mut self, x: i64) {
        let params = json!({"entity": "e_00000001", "component": "Position", "path": "pos", "value": [x, 0]});
        self.call("world.patch", params).unwrap();
    }
}

#[test]
fn load_over_unsaved_edits_is_refused_and_changes_nothing() {
    let mut host = Host::new();
    host.move_to(1);
    host.move_to(2);
    let (text, checksum, history) = (host.doc.to_yaml(), host.doc.checksum(), host.doc.history());

    for params in [json!({"text": SCENE}), json!({"text": SCENE, "discard_unsaved": false})] {
        let error = host.call("scene.load", params).unwrap_err();
        assert_eq!(error.kind(), Some("unsaved_changes"));
        for part in ["2 unsaved edit(s)", "arena.scene.yaml", "scene.save", "discard_unsaved: true"] {
            assert!(error.message.contains(part), "{}", error.message);
        }
        assert_eq!(error.data.as_ref().unwrap()["unsaved_edits"], 2);
    }

    assert_eq!(host.doc.to_yaml(), text);
    assert_eq!(host.doc.checksum(), checksum);
    assert_eq!(host.doc.history(), history);
    assert!(host.doc.is_dirty() && host.doc.can_undo());
}

#[test]
fn discard_unsaved_loads_and_says_what_was_lost() {
    let mut host = Host::new();
    host.move_to(1);
    let loaded = host.call("scene.load", json!({"text": SCENE, "discard_unsaved": true})).unwrap();
    assert_eq!(loaded["discarded_unsaved_edits"], 1);
    assert_eq!(host.doc.to_yaml(), SCENE);
    assert!(!host.doc.is_dirty() && !host.doc.can_undo());
}

#[test]
fn a_clean_document_loads_as_before() {
    let mut host = Host::new();
    let same = host.call("scene.load", json!({"text": SCENE})).unwrap();
    assert!(same.get("discarded_unsaved_edits").is_none());

    host.move_to(1);
    host.call("history.undo", json!({})).unwrap();
    host.call("scene.load", json!({"text": SCENE})).unwrap();

    host.move_to(1);
    let saved = host.doc.save_yaml();
    let loaded = host.call("scene.load", json!({"text": saved})).unwrap();
    assert!(loaded.get("discarded_unsaved_edits").is_none());
}

#[test]
fn the_count_is_the_distance_from_the_saved_state() {
    let mut host = Host::new();
    host.move_to(1);
    host.move_to(2);
    host.doc.save_yaml();
    let count = |host: &mut Host| host.call("scene.load", json!({"text": SCENE})).unwrap_err().data.unwrap()["unsaved_edits"].clone();

    host.call("history.undo", json!({})).unwrap();
    assert_eq!(count(&mut host), 1, "one saved edit taken back");
    host.move_to(3);
    assert_eq!(count(&mut host), 2, "one taken back and one new");
}

#[test]
fn an_open_transaction_is_still_reported_first() {
    let mut host = Host::new();
    host.call("tx.begin", json!({})).unwrap();
    host.move_to(1);
    let error = host.call("scene.load", json!({"text": SCENE, "discard_unsaved": true})).unwrap_err();
    assert_eq!(error.kind(), Some("tx_open"));
}
