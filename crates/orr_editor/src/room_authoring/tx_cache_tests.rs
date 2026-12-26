use super::*;
use orr_remote::ErpClient;
use std::time::Duration;

fn room() -> (tempfile::TempDir, Editor) {
    use orr_sample::room_game::{RoomConfig, RoomEscapeV1};
    let temporary = tempfile::tempdir().unwrap();
    let path = temporary.path().join("room.scene.yaml");
    let sim = orr_sim::Simulation::<RoomEscapeV1>::new(RoomConfig, 60, 42);
    let text = orr_reflect::Scene::unbake(&orr_sample::room_project::types(), sim.frame(), None)
        .unwrap()
        .to_yaml();
    std::fs::write(&path, &text).unwrap();
    let mut editor = Editor::start(&crate::HostSpec::PreparedRoom {
        scene: path,
        text,
        listen: None,
        debug_hooks: false,
    })
    .unwrap();
    editor.sync();
    (temporary, editor)
}

// Makes the editor take in the open-transaction notice, as a slow commit does.
fn observe_open_tx(editor: &mut Editor, watcher: &mut ErpClient) -> Result<(), String> {
    loop {
        let note = watcher
            .wait_notification("watch.history", Duration::from_secs(20))
            .unwrap()
            .expect("open transaction notice");
        if note["params"]["in_tx"] == true {
            break;
        }
    }
    watcher.call("sim.state", J::Null).unwrap();
    editor.call("sim.state", J::Null)?;
    assert!(editor.history.in_tx);
    Ok(())
}

fn watcher(editor: &mut Editor) -> ErpClient {
    let mut watcher = editor.backend.agent_client("watcher").unwrap();
    watcher.call("watch.subscribe", json!({"topics":["history"]})).unwrap();
    watcher
}

#[test]
fn walls_read_after_slow_commit() {
    let (_temporary, mut editor) = room();
    let mut watcher = watcher(&mut editor);
    editor
        .room_authoring_transaction("observed", |editor| {
            observe_open_tx(editor, &mut watcher)
        })
        .unwrap();
    editor.read_room_walls().unwrap();
}

#[test]
fn walls_read_after_slow_rollback() {
    let (_temporary, mut editor) = room();
    let mut watcher = watcher(&mut editor);
    let error = editor
        .room_authoring_transaction("refused", |editor| {
            observe_open_tx(editor, &mut watcher)?;
            Err::<(), _>("refused on purpose".to_owned())
        })
        .unwrap_err();
    assert_eq!(error, "refused on purpose");
    editor.read_room_walls().unwrap();
}
